// conformance/ci/kit.sh, the bootstrap shim that runs a kit step in Rust or, on the release path, through its shell script
// (docs/plans/ci-in-rust.md, WP-1): which implementation each situation gets, and that acquire and release pin the tool under the
// CI home. Fakes stand in for ./dev, the two scripts and rustc, in a scratch checkout (never the real runner or a real tool).
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, existsSync, mkdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { makeTempDir, PADDOCK } from './helpers.mjs';

const exe = (p, body) => {
  writeFileSync(p, `#!/bin/sh\n${body}\n`);
  chmodSync(p, 0o755);
};

/** A scratch checkout with kit.sh, a fake ./dev (it logs its arguments and the variables that steer it), and fake scripts. */
function checkout({ tools = true, rustc = true } = {}) {
  const root = realpathSync(makeTempDir('kit-'));
  mkdirSync(join(root, 'conformance', 'ci'), { recursive: true });
  mkdirSync(join(root, 'bin'));
  copyFileSync(join(PADDOCK, 'conformance', 'ci', 'kit.sh'), join(root, 'conformance', 'ci', 'kit.sh'));
  // kit.sh asks it whether the job may download the tool (the one lookup, tested below: "a Linux job whose tool was restored").
  copyFileSync(join(PADDOCK, 'conformance', 'ci', 'dev-tool-cache.sh'), join(root, 'conformance', 'ci', 'dev-tool-cache.sh'));
  const log = join(root, 'log');
  const note = (who) => `echo "${who} $* home=\${PADDOCK_DEV_HOME:-} target=\${PADDOCK_DEV_TARGET_DIR:-} dl=\${PADDOCK_DEV_DOWNLOAD:-} jobs=\${CARGO_BUILD_JOBS:-} pinned=\${PADDOCK_DEV:-} wrapper=\${RUSTC_WRAPPER:-}" >> '${log}'`;
  exe(join(root, 'dev'), `${note('dev')}\ncase "$*" in "--print-binary") echo "${root}/pinned-tool" ;; esac`);
  exe(join(root, 'pinned-tool'), note('pinned'));
  exe(join(root, 'conformance', 'ci', 'job-isolation.sh'), `${note('job-isolation.sh')}\ncase "$*" in "path tools") echo "${root}/ci-home/tools" ;; esac`);
  if (rustc) exe(join(root, 'bin', 'rustc'), 'exit 0');
  if (tools) {
    mkdirSync(join(root, 'tools', 'paddock-dev'), { recursive: true });
    writeFileSync(join(root, 'tools', 'paddock-dev', 'Cargo.toml'), '');
  }
  const git = spawnSync('git', ['init', '-q'], { cwd: root });
  assert.equal(git.status, 0);
  const run = (args, env = {}) => {
    writeFileSync(log, '');
    const r = spawnSync('sh', [join(root, 'conformance', 'ci', 'kit.sh'), ...args], {
      cwd: root,
      env: { PATH: `${join(root, 'bin')}:/usr/bin:/bin`, HOME: root, RUNNER_OS: 'macOS', GITHUB_ACTIONS: 'true', ...env },
      encoding: 'utf8',
    });
    return { ...r, log: readFileSync(log, 'utf8') };
  };
  return { root, run, done: () => rmSync(root, { recursive: true, force: true }) };
}

test('the kit picks Rust off the release path and the shell on it', () => {
  const c = checkout();
  try {
    assert.equal(c.run(['which']).stdout.trim(), 'dev', 'a branch run');
    assert.equal(c.run(['which'], { GITHUB_REF: 'refs/heads/main' }).stdout.trim(), 'dev');
    assert.equal(c.run(['which'], { GITHUB_REF: 'refs/tags/debrief-v1.2.0' }).stdout.trim(), 'shell', 'a tag run');
    assert.equal(c.run(['which'], { PADDOCK_DEV_DOWNLOAD: '0' }).stdout.trim(), 'shell', 'release jobs never download the tool');
  } finally {
    c.done();
  }
});

test('release-path is the one definition of a release or tag run, and names its trigger', () => {
  const c = checkout();
  try {
    const ask = (env) => { const r = c.run(['release-path'], env); return { out: r.stdout.trim(), why: r.stderr }; };
    assert.equal(ask({}).out, 'false', 'a branch run');
    assert.equal(ask({ GITHUB_REF: 'refs/heads/main' }).out, 'false');
    for (const [env, named] of [
      [{ GITHUB_REF: 'refs/tags/dyno-v1.2.0' }, /a tag run/],
      [{ PADDOCK_TAG_REHEARSAL: '1' }, /a tag rehearsal/],
      [{ PADDOCK_DEV_DOWNLOAD: '0' }, /PADDOCK_DEV_DOWNLOAD=0 \(a release run\)/],
    ]) {
      const r = ask(env);
      assert.equal(r.out, 'true', JSON.stringify(env));
      assert.match(r.why, named, 'the trigger is named');
    }
  } finally {
    c.done();
  }
});

test('where ./dev cannot run the shell runs: no tool in the checkout, no rustc', () => {
  for (const missing of [{ tools: false }, { rustc: false }]) {
    const c = checkout(missing);
    try {
      // PATH without rustc: /usr/bin and /bin have none on the machines that run these tests.
      assert.equal(c.run(['which']).stdout.trim(), 'shell', JSON.stringify(missing));
    } finally {
      c.done();
    }
  }
});

test('another repository using the actions (its checkout has no tools/paddock-dev) keeps the shell; a kept clone of this one gets Rust', () => {
  const c = checkout();
  const other = realpathSync(makeTempDir('kit-other-'));
  const run = (cwd) =>
    spawnSync('sh', [join(c.root, 'conformance', 'ci', 'kit.sh'), 'which'], {
      cwd,
      env: { PATH: `${join(c.root, 'bin')}:/usr/bin:/bin`, HOME: other },
      encoding: 'utf8',
    }).stdout.trim();
  try {
    spawnSync('git', ['init', '-q'], { cwd: other });
    assert.equal(run(other), 'shell');
    // The kept clone of a host job: the actions come from the bootstrap checkout, the steps run in another tree with the tool.
    mkdirSync(join(other, 'tools', 'paddock-dev'), { recursive: true });
    writeFileSync(join(other, 'tools', 'paddock-dev', 'Cargo.toml'), '');
    assert.equal(run(other), 'dev');
  } finally {
    c.done();
    rmSync(other, { recursive: true, force: true });
  }
});

test('build-jobs: Rust with no core limit for the tool\'s own first build, on a release run too (no shell twin)', () => {
  const c = checkout();
  try {
    let r = c.run(['build-jobs', '3'], { GITHUB_TOKEN: 't' });
    assert.match(r.log, /^dev ci build-jobs 3 .* jobs= /m, r.log);
    r = c.run(['build-jobs'], { CARGO_BUILD_JOBS: '7', GITHUB_TOKEN: 't' });
    assert.match(r.log, /jobs=7 /, 'a variable the caller set reaches the tool\'s build as it is');
    // A release run builds the tool from source and runs the step in Rust as well: no download, no core limit.
    r = c.run(['build-jobs', '2'], { PADDOCK_DEV_DOWNLOAD: '0' });
    assert.match(r.log, /^dev ci build-jobs 2 home=.* dl=0 jobs= /m, r.log);
    r = c.run(['build-jobs'], { GITHUB_REF: 'refs/tags/x-v1' });
    assert.match(r.log, /^dev ci build-jobs .*jobs= /m, r.log);
  } finally {
    c.done();
  }
});

test('a job without the read credential builds the tool from source and never downloads a stored binary', () => {
  const c = checkout();
  try {
    assert.match(c.run(['build-jobs']).log, /dl=0 /);
    assert.match(c.run(['build-jobs'], { GITHUB_TOKEN: 't' }).log, /dl= /, 'with a credential the default stays');
    assert.match(c.run(['build-jobs'], { PADDOCK_DEV_TOKEN: 't' }).log, /dl= /);
  } finally {
    c.done();
  }
});

test('isolation acquire: the tool is fetched once, under the CI home\'s tools folder found in shell, and pinned; release runs the pinned tool', () => {
  const c = checkout();
  try {
    let r = c.run(['isolation', 'acquire'], { GITHUB_TOKEN: 't', RUSTC_WRAPPER: 'sccache' });
    assert.equal(r.status, 0, r.stderr);
    const lines = r.log.trim().split('\n');
    assert.match(lines[0], /^job-isolation\.sh path tools /, 'the folder is found without the tool');
    assert.match(lines[1], new RegExp(`^dev --print-binary home=${c.root}/ci-home/tools/paddock-dev target=${c.root}/ci-home/tools/paddock-dev-target `), 'the first and only ./dev call has its home under the CI home');
    assert.match(lines[2], new RegExp(`^pinned ci isolation acquire .*pinned=${c.root}/pinned-tool`), 'acquire runs the tool it pins, with PADDOCK_DEV set');
    assert.equal(lines.length, 3, r.log);
    assert.ok(lines.every((l) => !/wrapper=sccache/.test(l)), 'the job\'s compiler wrapper never reaches ./dev or the tool');
    r = c.run(['isolation', 'release'], { PADDOCK_DEV: join(c.root, 'pinned-tool'), GITHUB_TOKEN: 't' });
    assert.match(r.log, /^pinned ci isolation release /, 'release runs the pinned tool: no build after the job\'s temp folder is gone');
    assert.doesNotMatch(r.log, /^dev /m);
    r = c.run(['isolation', 'release'], { GITHUB_TOKEN: 't', RUSTC_WRAPPER: 'sccache' });
    assert.match(r.log, /^dev ci isolation release home=.*paddock-dev target=.* wrapper=\n/m, 'without a pin release still builds under the CI home, without the wrapper');
  } finally {
    c.done();
  }
});

test('build-jobs and value commands on a host also keep the tool under the CI home, never the runner\'s', () => {
  const c = checkout();
  try {
    let r = c.run(['build-jobs'], { GITHUB_TOKEN: 't' });
    assert.match(r.log, new RegExp(`^job-isolation\\.sh path tools`));
    assert.match(r.log, new RegExp(`dev ci build-jobs  ?home=${c.root}/ci-home/tools/paddock-dev `), r.log);
    r = c.run(['isolation', 'path', 'target', 'a'], { GITHUB_TOKEN: 't' });
    assert.match(r.log, new RegExp(`^dev ci isolation path target a home=${c.root}/ci-home/tools/paddock-dev `, 'm'), r.log);
  } finally {
    c.done();
  }
});

// Run 9054: the paddock-dev (windows-latest) job built the tool at its first kit step under the CI home, then built the same hash again
// (137 s) in the checkout for a plain `./dev ci test-cost` step, which had no PADDOCK_DEV_HOME. The first kit step of a host job hands
// the CI home's tools folder to every later step through GITHUB_ENV, so a plain ./dev finds the binary kept there by its hash.
test('on a host the first kit step hands the CI home\'s tools folder to the job\'s later steps; Linux, a person\'s machine and an explicit home are left alone', () => {
  const c = checkout();
  try {
    const env = join(c.root, 'github-env');
    // The tools folder only: the job's download answer (PADDOCK_DEV_JOB_DOWNLOAD) is tested below ("a Linux job whose tool was restored").
    const folders = () => readFileSync(env, 'utf8').split('\n').filter((l) => l && !l.startsWith('PADDOCK_DEV_JOB_DOWNLOAD=')).map((l) => `${l}\n`).join('');
    writeFileSync(env, '');
    let r = c.run(['build-jobs'], { GITHUB_TOKEN: 't', GITHUB_ENV: env });
    assert.equal(r.status, 0, r.stderr);
    assert.equal(
      folders(),
      `PADDOCK_DEV_HOME=${c.root}/ci-home/tools/paddock-dev\nPADDOCK_DEV_TARGET_DIR=${c.root}/ci-home/tools/paddock-dev-target\n`,
    );
    for (const extra of [{ RUNNER_OS: 'Linux' }, { GITHUB_ACTIONS: '' }, { PADDOCK_DEV_HOME: join(c.root, 'mine') }]) {
      writeFileSync(env, '');
      r = c.run(['build-jobs'], { GITHUB_TOKEN: 't', GITHUB_ENV: env, ...extra });
      assert.equal(r.status, 0, r.stderr);
      assert.equal(folders(), '', JSON.stringify(extra));
    }
  } finally {
    c.done();
  }
});

test('a person\'s machine (no GITHUB_ACTIONS) never gets the CI home\'s tools folder: the tool stays where ./dev puts it', () => {
  const c = checkout();
  try {
    const r = c.run(['build-jobs'], { GITHUB_ACTIONS: '', GITHUB_TOKEN: 't', RUNNER_OS: 'macOS' });
    assert.doesNotMatch(r.log, /job-isolation\.sh path tools/, r.log);
    assert.match(r.log, /^dev ci build-jobs  ?home= target= /m, r.log);
  } finally {
    c.done();
  }
});

test('PADDOCK_CI_KIT=shell is the fallback switch: every step runs its script, and the choice and its reason are logged', () => {
  const c = checkout();
  try {
    let r = c.run(['build-jobs', '2'], { PADDOCK_CI_KIT: 'shell' });
    assert.match(r.log, /^dev ci build-jobs 2 /m, r.log, 'build-jobs has no shell route');
    assert.match(r.stderr, /^kit: shell \(PADDOCK_CI_KIT=shell\)$/m, r.stderr);
    r = c.run(['isolation', 'acquire'], { PADDOCK_CI_KIT: 'shell' });
    assert.match(r.log, /^job-isolation\.sh acquire /, r.log);
    assert.equal(c.run(['which'], { PADDOCK_CI_KIT: 'shell' }).stdout.trim(), 'shell');
    // Every reason is named.
    assert.match(c.run(['which'], { GITHUB_REF: 'refs/tags/v1' }).stderr, /kit: shell \(a tag run\)/);
    assert.match(c.run(['which'], { PADDOCK_DEV_DOWNLOAD: '0' }).stderr, /kit: shell \(PADDOCK_DEV_DOWNLOAD=0/);
    assert.match(c.run(['which']).stderr, /kit: dev \(/);
  } finally {
    c.done();
  }
});

test('a job with a pinned tool looks for no toolchain and no download again, and a release run keeps the shell', () => {
  const c = checkout();
  try {
    // A rustc that would say it was asked: each look costs a second or more on Windows.
    exe(join(c.root, 'bin', 'rustc'), `echo asked >> "${c.root}/rustc-asked"`);
    exe(join(c.root, 'bin', 'rustup'), 'exit 0');
    const pinned = { PADDOCK_DEV: join(c.root, 'pinned-tool'), RUSTC_WRAPPER: 'sccache' };
    const r = c.run(['host', 'host-tools'], pinned);
    assert.equal(r.status, 0, r.stderr);
    assert.match(r.stderr, /^kit: dev \(the tool this job pinned\)$/m, r.stderr);
    assert.match(r.log, /^pinned ci host-tools .*wrapper= *$/m, r.log);
    assert.doesNotMatch(r.log, /^dev /m, 'the wrapper is not started, not even for the toolchain');
    assert.ok(!existsSync(join(c.root, 'rustc-asked')), 'rustc is not asked');
    assert.match(c.run(['host', 'host-tools']).log, /^dev --ensure-toolchain /m, 'a job without a pin asks as before');
    assert.match(c.run(['which'], { ...pinned, PADDOCK_DEV: join(c.root, 'gone') }).stderr, /kit: dev \(\.\/dev/, 'a pin that is gone counts as none');
    assert.equal(c.run(['which'], { ...pinned, GITHUB_REF: 'refs/tags/x-v1' }).stdout.trim(), 'shell');
    assert.equal(c.run(['which'], { ...pinned, PADDOCK_CI_KIT: 'shell' }).stdout.trim(), 'shell');
  } finally {
    c.done();
  }
});

test('a checkout whose ./dev wrapper is missing, or with no rustc, keeps the shell and says why', () => {
  const c = checkout();
  try {
    rmSync(join(c.root, 'dev'));
    const r = c.run(['which']);
    assert.equal(r.stdout.trim(), 'shell');
    assert.match(r.stderr, /no \.\/dev wrapper/);
  } finally {
    c.done();
  }
  const d = checkout({ rustc: false });
  try {
    assert.match(d.run(['which']).stderr, /kit: shell \(no rustc on PATH\)/);
  } finally {
    d.done();
  }
});

test('isolation in a Linux container takes no slot and fetches no tool; value commands use the pinned tool or the wrapper', () => {
  const c = checkout();
  try {
    assert.equal(c.run(['isolation', 'acquire'], { RUNNER_OS: 'Linux' }).log, '');
    assert.equal(c.run(['isolation', 'release'], { RUNNER_OS: 'Linux' }).log, '');
    let r = c.run(['isolation', 'path', 'target', 'app'], { RUNNER_OS: 'Linux', GITHUB_TOKEN: 't' });
    assert.match(r.log, /^dev ci isolation path target app /, r.log);
    r = c.run(['isolation', 'port', 'webkit'], { PADDOCK_DEV: join(c.root, 'pinned-tool') });
    assert.match(r.log, /^pinned ci isolation port webkit /, r.log);
  } finally {
    c.done();
  }
});

test('isolation on the release path runs job-isolation.sh with the arguments it was given', () => {
  const c = checkout();
  try {
    const r = c.run(['isolation', 'path', 'npm'], { PADDOCK_DEV_DOWNLOAD: '0' });
    assert.match(r.log, /^job-isolation\.sh path npm /, r.log);
    assert.equal(c.run(['isolation', 'acquire'], { GITHUB_REF: 'refs/tags/v1.0.0' }).log.startsWith('job-isolation.sh acquire'), true);
  } finally {
    c.done();
  }
});

test('an unknown step is a usage error', () => {
  const c = checkout();
  try {
    assert.equal(c.run(['nothing']).status, 2);
  } finally {
    c.done();
  }
});

// ---- host steps (docs/plans/ci-in-rust.md, WP-4): `kit.sh host <step> <args>` ----

/** The checkout of `checkout()` plus fake host scripts that log their name, arguments and the inputs they read from the environment. */
function hostCheckout() {
  const c = checkout();
  const log = join(c.root, 'log');
  const note = (who) => `echo "${who} $* name=\${NAME:-} angular=\${ANGULAR_DIR-unset}" >> '${log}'`;
  mkdirSync(join(c.root, 'conformance', 'ci', 'host'), { recursive: true });
  mkdirSync(join(c.root, 'tools'), { recursive: true });
  for (const step of ['stable-workspace', 'node-caches', 'host-tools', 'sccache-stats']) exe(join(c.root, 'conformance', 'ci', 'host', `${step}.sh`), note(`host/${step}.sh`));
  exe(join(c.root, 'conformance', 'ci', 'build-folder.sh'), note('build-folder.sh'));
  for (const s of ['kept-clone.sh', 'guardian-as-user.sh']) exe(join(c.root, 'conformance', 'ci', s), note(s));
  for (const s of ['prune-build-folders.sh', 'prune-ci-build-folder.sh', 'host-cleanup.sh']) exe(join(c.root, 'tools', s), note(s));
  return c;
}

test('kit.sh host runs a host step as ./dev ci <step> off the release path, with the action inputs as options', () => {
  const c = hostCheckout();
  try {
    // The tool's own folder is asked of job-isolation.sh first on a host (tools_home): that call is not the step.
    const dev = (args, env = {}) =>
      c.run(['host', ...args], env).log.trim().split('\n').filter((l) => !l.startsWith('job-isolation.sh ')).map((l) => l.replace(/ home=.*$/, ''));
    assert.deepEqual(dev(['stable-workspace', 'org/repo-job']), ['dev ci stable-workspace --name org/repo-job']);
    assert.deepEqual(dev(['node-caches', 'ui', 'e2e-1']), ['dev ci node-caches --angular-dir ui --name e2e-1']);
    assert.deepEqual(dev(['node-caches', '', 'e2e-1']), ['dev ci node-caches --angular-dir  --name e2e-1'], 'an empty angular dir keeps only npm');
    assert.deepEqual(dev(['host-tools']), ['dev ci host-tools']);
    assert.deepEqual(dev(['kept-clone', 'org/repo-job', 'lean', 'false']), ['dev ci kept-clone --name org/repo-job --profile lean']);
    assert.deepEqual(dev(['kept-clone', 'org/repo-job', 'bundle', 'true']), ['dev ci kept-clone --name org/repo-job --profile bundle --fresh'], 'a tag run asks for a new clone');
    assert.deepEqual(dev(['guardian-as-user'], { RUNNER_OS: 'Linux' }), ['dev ci guardian-as-user']);
    assert.deepEqual(dev(['build-folder', '/ws', 'app-job']), ['dev ci build-folder /ws app-job']);
    assert.deepEqual(dev(['prune-build-folder', '20', 'false']), ['dev ci prune-build-folder --max-gb 20']);
    assert.deepEqual(dev(['prune-build-folder', '5', 'true']), ['dev ci prune-build-folder --max-gb 5 --drop-bundles']);
    assert.deepEqual(dev(['prune-folder', '/x', '7']), ['dev ci prune-folder /x 7']);
    assert.deepEqual(dev(['host-cleanup', '--id', 'pitwall', '--process-pattern', '{build}/x']), ['dev ci host-cleanup --id pitwall --process-pattern {build}/x']);
    // The tool the job pinned is used as it is.
    assert.deepEqual(dev(['host-tools'], { PADDOCK_DEV: join(c.root, 'pinned-tool') }), ['pinned ci host-tools']);
  } finally {
    c.done();
  }
});

test('kit.sh host runs the shell a step had on a tag run, a run that never downloads the tool, and PADDOCK_CI_KIT=shell', () => {
  const c = hostCheckout();
  try {
    for (const env of [{ GITHUB_REF: 'refs/tags/pitwall-v1.1.0' }, { PADDOCK_DEV_DOWNLOAD: '0' }, { PADDOCK_CI_KIT: 'shell' }]) {
      const sh = (args, more = {}) => c.run(['host', ...args], { ...env, ...more }).log.trim();
      assert.equal(sh(['stable-workspace', 'org/repo-job']), 'host/stable-workspace.sh  name=org/repo-job angular=unset', JSON.stringify(env));
      assert.equal(sh(['node-caches', 'ui', 'e2e-1']), 'host/node-caches.sh  name=e2e-1 angular=ui');
      assert.equal(sh(['node-caches', '', 'e2e-1']), 'host/node-caches.sh  name=e2e-1 angular=');
      assert.match(sh(['host-tools']), /^host\/host-tools\.sh /);
      assert.equal(sh(['kept-clone', 'org/repo-job', 'lean', 'true']), 'kept-clone.sh  name=org/repo-job angular=unset', 'NAME, PROFILE and FRESH are the script\'s inputs');
      assert.match(sh(['guardian-as-user'], { RUNNER_OS: 'Linux' }), /^guardian-as-user\.sh /);
      assert.match(sh(['build-folder', '/ws', 'app-job']), /^dev ci build-folder \/ws app-job /m, 'build-folder has no shell twin: Rust on every run');
      assert.match(sh(['prune-folder', '/x', '7']), /^prune-build-folders\.sh \/x 7 /);
      assert.match(sh(['host-cleanup', '--id', 'x']), /^host-cleanup\.sh --id x /);
      assert.match(sh(['prune-build-folder', '5', 'true'], { PADDOCK_BUILD_FOLDER: '/ci/target-x-s1' }), /^prune-ci-build-folder\.sh \/ci\/target-x-s1 5 --drop-bundles /);
      assert.match(sh(['prune-build-folder', '20', 'false'], { PADDOCK_BUILD_FOLDER: '/ci/target-x-s1' }), /^prune-ci-build-folder\.sh \/ci\/target-x-s1 20 name=/m);
    }
  } finally {
    c.done();
  }
});

test('kit.sh host fetches no tool for what has nothing to do: a Linux container for stable-workspace, no sccache for sccache-stats', () => {
  const c = hostCheckout();
  try {
    assert.equal(c.run(['host', 'stable-workspace', 'x'], { RUNNER_OS: 'Linux' }).log, '', 'neither the tool nor the script ran');
    assert.equal(c.run(['host', 'kept-clone', 'x', 'lean', 'false'], { RUNNER_OS: 'Linux' }).log, '', 'a Linux container has a fixed workspace');
    assert.equal(c.run(['host', 'sccache-stats']).log, '', 'no sccache on PATH');
    exe(join(c.root, 'bin', 'sccache'), 'exit 0');
    assert.match(c.run(['host', 'sccache-stats']).log, /^dev ci sccache-stats/m, 'with sccache the step runs');
    assert.equal(c.run(['host', 'bogus']).status, 2, 'an unknown step is a usage error');
    assert.equal(c.run(['host']).status, 2);
  } finally {
    c.done();
  }
});

test('a failed setup step (build-jobs, isolation acquire) marks the job aborted in GITHUB_ENV and says so; a good one leaves it alone', () => {
  const c = checkout();
  try {
    const env = join(c.root, 'github-env');
    writeFileSync(env, '');
    // The wrapper could not build the tool (run 8027: crate on Windows went on to run its tests without isolation).
    exe(join(c.root, 'dev'), 'exit 1');
    for (const args of [['build-jobs'], ['isolation', 'acquire']]) {
      writeFileSync(env, '');
      const r = c.run(args, { GITHUB_ENV: env });
      assert.equal(r.status, 1, `${args}: ${r.stderr}`);
      assert.match(r.stderr, /::error::A job setup step failed \(exit 1/, `${args}: ${r.stderr}`);
      assert.match(readFileSync(env, 'utf8'), /^PADDOCK_JOB_ABORTED=1$/m, `${args} marks the job`);
    }
    exe(join(c.root, 'dev'), 'case "$*" in "--print-binary") echo "$0-none" ;; esac');
    writeFileSync(env, '');
    const ok = c.run(['build-jobs'], { GITHUB_ENV: env });
    assert.equal(ok.status, 0, ok.stderr);
    assert.doesNotMatch(readFileSync(env, 'utf8'), /PADDOCK_JOB_ABORTED/, 'a good setup step marks nothing');
  } finally {
    c.done();
  }
});

test('on a CI host with rustup the pinned toolchain is ensured before the first step runs, and not without rustup or off CI', () => {
  const c = checkout();
  try {
    // dev logs its arguments; the kit must call `--ensure-toolchain` first (run 8034: build-jobs ran before the pinned Rust was installed).
    exe(join(c.root, 'bin', 'rustup'), 'exit 0');
    let r = c.run(['build-jobs'], { GITHUB_TOKEN: 't' });
    const lines = r.log.trim().split('\n');
    assert.match(lines[0], /^dev --ensure-toolchain /, r.log);
    assert.match(r.log, /^dev ci build-jobs /m, r.log);
    // A failed install is a warning, not the end: the step runs and fails with its own message if Rust is missing.
    exe(join(c.root, 'dev'), 'echo "dev $*" >> "' + join(c.root, 'log') + '"; case "$1" in --ensure-toolchain) exit 2 ;; esac');
    r = c.run(['which']);
    assert.match(r.stderr, /::warning::kit\.sh: the pinned Rust toolchain could not be installed/, r.stderr);
    // No rustup, or not a CI job: ./dev is not asked.
    rmSync(join(c.root, 'bin', 'rustup'));
    assert.doesNotMatch(c.run(['which']).log, /ensure-toolchain/);
    exe(join(c.root, 'bin', 'rustup'), 'exit 0');
    assert.doesNotMatch(c.run(['which'], { GITHUB_ACTIONS: '' }).log, /ensure-toolchain/);
  } finally {
    c.done();
  }
});

test('a rustup shim that cannot run is not rustc: the shell kit is chosen (run 8034 review)', () => {
  const c = checkout();
  try {
    exe(join(c.root, 'bin', 'rustc'), 'echo "error: toolchain is not installed" >&2; exit 1');
    const r = c.run(['which']);
    assert.equal(r.stdout.trim(), 'shell');
    assert.match(r.stderr, /rustc does not run in this checkout/);
    exe(join(c.root, 'bin', 'rustc'), 'exit 0');
    assert.equal(c.run(['which']).stdout.trim(), 'dev', 'a rustc that runs keeps the Rust kit');
  } finally {
    c.done();
  }
});

test('after a failed toolchain install the job is marked, later steps neither retry nor use ./dev, and cleanup still runs in shell', () => {
  const c = checkout();
  try {
    const env = join(c.root, 'github-env');
    writeFileSync(env, '');
    exe(join(c.root, 'bin', 'rustup'), 'exit 0');
    exe(join(c.root, 'bin', 'rustc'), 'exit 1');
    exe(join(c.root, 'dev'), `echo "dev $*" >> "${join(c.root, 'log')}"; case "$1" in --ensure-toolchain) exit 2 ;; esac`);
    let r = c.run(['build-jobs'], { GITHUB_ENV: env, GITHUB_TOKEN: 't' });
    assert.equal(r.status, 0, r.stderr);
    assert.ok(readFileSync(env, 'utf8').startsWith('PADDOCK_TOOLCHAIN_FAILED=1\nPADDOCK_CI_KIT=shell\n'), 'the failure is written first; the step itself then ran ./dev and wrote its own lines');
    assert.match(r.log, /^dev --ensure-toolchain/m);
    assert.match(r.log, /^dev ci build-jobs$/m, 'the step itself ran in Rust (build-jobs has no shell twin)');
    // The next steps of the job see the variables the runner took from GITHUB_ENV.
    const later = { PADDOCK_TOOLCHAIN_FAILED: '1', PADDOCK_CI_KIT: 'shell', GITHUB_ENV: env };
    for (const args of [['isolation', 'release'], ['host', 'host-cleanup', '--id', 'x']]) {
      r = c.run(args, later);
      assert.doesNotMatch(r.log, /ensure-toolchain|^dev/m, `${args}: no second install attempt, no ./dev: ${r.log}`);
    }
  } finally {
    c.done();
  }
});

// `kit.sh portable file-bytes` with an unreadable folder, through both stat flavours. A fake `find` without -printf stands in for
// a find that cannot read `locked/` (it lists the rest, says so and exits 1, as GNU find does), so the case runs even as root, who
// reads a 000 folder (CI's Linux containers run as root, where the host_steps parity test cannot make it). A fake `stat` answers as
// GNU (`-c`; its `-f` prints file-system lines, the shape that once summed to about 1.2e10) or as BSD (`-f`; no `-c`). Both must sum
// the readable files only, a hard link once: the flavour is probed from the tool, never taken from a failed call.
test('portable file-bytes and file-allocated: an unreadable folder counts 0 with GNU and with BSD stat, whatever find exits', () => {
  const root = realpathSync(makeTempDir('kit-portable-'));
  try {
    const bin = join(root, 'bin');
    const tree = join(root, 'tree');
    mkdirSync(bin);
    mkdirSync(join(tree, 'x', 'incremental'), { recursive: true });
    mkdirSync(join(tree, 'locked'));
    writeFileSync(join(tree, 'x', 'a'), Buffer.alloc(5000));
    writeFileSync(join(tree, 'x', 'incremental', 'b'), Buffer.alloc(3000));
    writeFileSync(join(tree, 'locked', 'c'), Buffer.alloc(4000));
    spawnSync('ln', [join(tree, 'x', 'a'), join(tree, 'x', 'hl')]);
    const realFind = ['/usr/bin/find', '/bin/find'].find((p) => spawnSync(p, ['/', '-maxdepth', '0']).status === 0);
    exe(
      join(bin, 'find'),
      `for a; do [ "$a" = -printf ] && { echo "find: unknown predicate '-printf'" >&2; exit 1; }; done
d=$1; shift
${realFind} "$d" -path '*/locked' -prune -o "$@"
echo "find: '$d/locked': Permission denied" >&2
exit 1`,
    );
    const statJs = join(root, 'stat.mjs');
    writeFileSync(
      statJs,
      `import { statSync } from 'node:fs';
const [flag, fmt, ...files] = process.argv.slice(2);
const gnu = process.env.FAKE_STAT === 'gnu';
if (flag === (gnu ? '-f' : '-c')) {
  if (gnu) { for (const f of files) console.log('  File: "' + f + '"\\n    ID: 12e9a8b7c6d5e4f3 Namelen: 255     Type: ext2/ext3\\nBlocks: Total: 61202703   Free: 4513312'); process.exit(0); }
  console.error('stat: illegal option -- c'); process.exit(1);
}
for (const f of files) {
  const s = statSync(f);
  // A folder answers as on ext4, 4 KiB and 8 blocks, whatever this machine's file system gives it: a lister that lets folders
  // through (no -type f) is then wrong everywhere, not only on ext4 (CI run 8138).
  const [size, blocks] = s.isDirectory() ? [4096, 8] : [s.size, s.blocks];
  console.log(fmt.replace('%d', s.dev).replace('%i', s.ino).replace(gnu ? '%s' : '%z', size).replace('%s', size).replace('%b', blocks).replace('%B', 512));
}`,
    );
    exe(join(bin, 'stat'), `exec '${process.execPath}' '${statJs}' "$@"`);
    // Folders allocate blocks too (4 KiB each on ext4): only the readable files' own blocks count, the hard link once.
    const allocated = ['x/a', 'x/incremental/b'].reduce((n, f) => n + statSync(join(tree, f)).blocks * 512, 0);
    for (const flavour of ['gnu', 'bsd']) {
      for (const [what, want] of [['file-bytes', 8000], ['file-allocated', allocated], ['file-sizes', `8000 ${allocated}`]]) {
        const r = spawnSync('sh', [join(PADDOCK, 'conformance', 'ci', 'kit.sh'), 'portable', what, tree], {
          env: { PATH: `${bin}:/usr/bin:/bin`, HOME: root, FAKE_STAT: flavour },
          encoding: 'utf8',
        });
        assert.equal(r.status, 0, `${flavour} ${what}: ${r.stderr}`);
        assert.equal(r.stdout.trim(), String(want), `${flavour} ${what}: the readable files, the hard link once (${r.stderr})`);
      }
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

// A Linux CI job finds its ./dev tool once (rule 85 budget style): after setup-rust's dev-tool-cache step restored the tool for the job's
// hash, no later step builds it again. Runs 10412, 10431, 10443 and 10452 built it a second time in the `ui` job's node-caches step and in
// the `tools` job's sccache-stats step (172 to 225 s each): those steps run through conformance/ci/kit.sh in an action step that has no read
// token, kit.sh decided "no token, so build from source" (PADDOCK_DEV_DOWNLOAD=0) on its own, and the wrapper then looked in bin-source/
// instead of bin/, where the restore had put the tool. The third instance of "a CI step finds ./dev by another path than the one it
// restored" (runs 9054 and 10233, kit.sh). The one decision is `dev-tool-cache.sh no-download`, made once per job and handed to every
// later step through GITHUB_ENV, and every caller asks it.
//
// The job is simulated with the real wrapper (./dev), the real kit.sh and dev-tool-cache.sh in a scratch repository, a stand-in rustc
// (the hash needs `rustc -vV`) and a stand-in cargo that only counts: a build is any start of cargo.
const HOST = 'x86_64-unknown-linux-gnu';

/** A scratch repository with the real wrapper and kit scripts, stand-ins for rustc, cargo and sccache, and a runner store. The folder
 * is removed when the test `t` ends, passed or failed: it holds a git repository with no remote, which `./dev worktree clean` keeps
 * ("it has no remote branch"), so a left one stranded under tt/ after every landing (six on 2026-12-18). */
function linuxJob(t, { os = 'Linux', cargoBuilds = false } = {}) {
  const root = realpathSync(makeTempDir('dev-tool-lookup-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const repo = join(root, 'repo');
  mkdirSync(join(repo, 'conformance', 'ci'), { recursive: true });
  mkdirSync(join(repo, 'tools', 'paddock-dev'), { recursive: true });
  copyFileSync(join(PADDOCK, 'dev'), join(repo, 'dev'));
  for (const s of ['kit.sh', 'dev-tool-cache.sh', 'cache-report.sh', 'job-isolation.sh', 'kept-folders.txt', 'ci-home.sh']) {
    copyFileSync(join(PADDOCK, 'conformance', 'ci', s), join(repo, 'conformance', 'ci', s));
  }
  writeFileSync(join(repo, '.gitignore'), 'target/\n');
  writeFileSync(join(repo, 'tools', 'paddock-dev', 'inputs.txt'), 'tools/paddock-dev\n');
  writeFileSync(join(repo, 'tools', 'paddock-dev', 'Cargo.toml'), '[package]\nname = "paddock-dev"\n');
  const git = (...a) => spawnSync('git', ['-C', repo, '-c', 'user.name=t', '-c', 'user.email=t@t', '-c', 'commit.gpgsign=false', ...a], { encoding: 'utf8' });
  git('init', '-q');
  git('add', '.');
  assert.equal(git('commit', '-qm', 'fixture').status, 0);

  const bin = join(root, 'bin');
  mkdirSync(bin);
  const builds = join(root, 'builds.log');
  const runs = join(root, 'runs.log');
  exe(join(bin, 'rustc'), `printf 'rustc 1.100.0 (0123456789ab 2026-01-01)\\nbinary: rustc\\ncommit-hash: 0123456789abcdef0123456789abcdef01234567\\nhost: ${HOST}\\nrelease: 1.100.0\\n'`);
  if (cargoBuilds) {
    // A cargo that builds: it leaves a stand-in tool where the wrapper's `--config build.target-dir=...` says, which answers `self hash`
    // (its own hash comes from PADDOCK_DEV_HASH, as cargo's build script gets it), the slot acquire and logs every other start.
    exe(join(bin, 'cargo'), [
      `echo "cargo $*" >> '${builds}'`,
      `t=$(printf '%s' "$*" | sed -n "s/.*build.target-dir='\\([^']*\\)'.*/\\1/p")`,
      'mkdir -p "$t/release"',
      `printf '#!/bin/sh\\nif [ "$1 $2" = "self hash" ]; then echo "embedded %s"; exit 0; fi\\nif [ "$1 $2" = "self sweep-holds" ]; then exit 0; fi\\nif [ "$1 $2 $3" = "ci slot acquire" ]; then echo "s1 tok"; exit 0; fi\\necho "$*" >> %s\\n' "$PADDOCK_DEV_HASH" '${runs}' > "$t/release/paddock-dev"`,
      'chmod +x "$t/release/paddock-dev"',
    ].join('\n'));
  } else {
    exe(join(bin, 'cargo'), `echo "cargo $*" >> '${builds}'\nexit 1`);
  }
  exe(join(bin, 'sccache'), 'exit 0');
  for (const d of ['home', 'cargo-home', 'rustup-home', 'store']) mkdirSync(join(root, d));
  const genv = join(root, 'github-env');
  writeFileSync(genv, '');
  const base = {
    PATH: `${bin}:/usr/bin:/bin`,
    HOME: join(root, 'home'),
    CARGO_HOME: join(root, 'cargo-home'),
    RUSTUP_HOME: join(root, 'rustup-home'),
    GITHUB_ACTIONS: 'true',
    RUNNER_OS: os,
    RUNNER_ARCH: 'X64',
    GITHUB_ENV: genv,
    PADDOCK_DEV_TOOL_STORE: join(root, 'store'),
    // ci.yml's job-level value off a tag: empty.
    PADDOCK_DEV_DOWNLOAD: '',
  };
  /** One step: the job's environment, what earlier steps wrote to GITHUB_ENV, then the step's own `env:` (which wins, as on the runner). */
  const step = (args, stepEnv = {}) => {
    const fromJob = Object.fromEntries(readFileSync(genv, 'utf8').split('\n').filter((l) => l.includes('=')).map((l) => [l.slice(0, l.indexOf('=')), l.slice(l.indexOf('=') + 1)]));
    const outputs = join(root, 'output');
    writeFileSync(outputs, '');
    const r = spawnSync(args[0], args.slice(1), { cwd: repo, env: { ...base, ...fromJob, GITHUB_OUTPUT: outputs, ...stepEnv }, encoding: 'utf8' });
    const out = Object.fromEntries(readFileSync(outputs, 'utf8').split('\n').filter(Boolean).map((l) => [l.slice(0, l.indexOf('=')), l.slice(l.indexOf('=') + 1)]));
    return { status: r.status, text: `${r.stdout}${r.stderr}`, out };
  };
  /** The tool the plan job published to the runner store for <hash>: it answers `self hash` and logs every other start. */
  const publish = (hash) => {
    mkdirSync(join(root, 'store', hash), { recursive: true });
    exe(join(root, 'store', hash, `paddock-dev-${HOST}`), `if [ "$1 $2" = "self hash" ]; then echo "embedded ${hash}"; exit 0; fi\necho "$*" >> '${runs}'`);
  };
  const count = (file) => (existsSync(file) ? readFileSync(file, 'utf8').split('\n').filter(Boolean) : []);
  return { repo, step, publish, builds: () => count(builds), runs: () => count(runs) };
}

const TOKEN = { PADDOCK_DEV_TOKEN: 'read-token' };
const kitIn = (j, ...a) => ['bash', join(j.repo, 'conformance', 'ci', 'kit.sh'), ...a];
const cacheIn = (j, ...a) => ['bash', join(j.repo, 'conformance', 'ci', 'dev-tool-cache.sh'), ...a];

/** setup-rust's dev-tool-cache steps in a step that has the read token (ci.yml passes it to the setup-rust step only). */
function restoreTool(j) {
  const key = j.step(cacheIn(j, 'key'), TOKEN);
  assert.equal(key.status, 0, key.text);
  assert.equal(key.out.usable, 'true', key.text);
  j.publish(key.out.hash);
  const restored = j.step(cacheIn(j, 'store-restore', key.out.hash), TOKEN);
  assert.equal(restored.out.hit, 'true', restored.text);
  return key.out.hash;
}

test('a simulated job removes its scratch folder, git repository included, when its test ends (no stranded dev-tool-lookup-* in tt/)', async (t) => {
  let root = '';
  await t.test('the job', (st) => {
    root = join(linuxJob(st).repo, '..');
    assert.ok(existsSync(join(root, 'repo', '.git')), 'the job made its repository');
  });
  assert.equal(existsSync(root), false, `${root} is left after its test: \`./dev worktree clean\` keeps it ("it has no remote branch")`);
});

test('a Linux job whose tool was restored builds it zero times: the ui job\'s steps, token or not, run the restored tool', (t) => {
  const j = linuxJob(t);
  restoreTool(j);
  // The order of ci.yml's ui job: setup-rust (token), node-caches (an action step: no token), a ./dev step (token), sccache-stats (no token).
  const steps = [
    ['setup-rust build-jobs', kitIn(j, 'build-jobs'), TOKEN],
    ['node-caches', kitIn(j, 'host', 'node-caches', 'ui', 'ui'), {}],
    ['./dev ci run ui tokens', ['bash', join(j.repo, 'dev'), 'ci', 'run', 'ui', 'tokens'], TOKEN],
    ['sccache-stats', kitIn(j, 'host', 'sccache-stats'), {}],
  ];
  for (const [name, args, env] of steps) {
    const r = j.step(args, env);
    assert.equal(r.status, 0, `${name}: ${r.text}`);
  }
  assert.deepEqual(j.builds(), [], 'no step of the job builds the tool again (budget: 0 cargo starts after a restore)');
  assert.deepEqual(j.runs(), ['ci build-jobs', 'ci node-caches --angular-dir ui --name ui', 'ci run ui tokens', 'ci sccache-stats'], 'every step ran the restored tool');
});

// The landing's macOS and Windows bundle legs (ADR 0022 amendment "local"): build-jobs, the slot's acquire and the job-record step each
// start ./dev, and the job builds it ONCE. Run 11206 built it twice per Windows leg (313 s and 168 s): the shell route used the CI
// home's folder for the slot and the default folder for job-record. On the `./dev` route `tools_home` writes the folder to GITHUB_ENV, so
// every later step finds the tool the first one built. Red with that write removed.
const bundleHostSteps = (j) => [
  ['build-jobs', kitIn(j, 'build-jobs')],
  ['acquire', kitIn(j, 'isolation', 'acquire')],
  ['job-record', ['bash', join(j.repo, 'dev'), 'ci', 'job-record', 'write']],
];
const LOCAL = { PADDOCK_DEV_DOWNLOAD: 'local', GITHUB_TOKEN: 'job-token-must-not-be-sent' };

test('a local host job builds the tool once over build-jobs, the slot acquire and job-record', (t) => {
  const j = linuxJob(t, { os: 'macOS', cargoBuilds: true });
  for (const [name, args] of bundleHostSteps(j)) {
    const r = j.step(args, LOCAL);
    assert.equal(r.status, 0, `${name}: ${r.text}`);
    assert.doesNotMatch(r.text, /job-token-must-not-be-sent/);
  }
  assert.equal(j.builds().length, 1, `one build in the whole job: ${j.builds().join(' | ')}`);
  assert.deepEqual(j.runs(), ['ci build-jobs', 'ci isolation acquire', 'ci job-record write'], 'every step ran the one tool');
});

test('positive control: without the GITHUB_ENV write of tools_home the same job builds twice', (t) => {
  const j = linuxJob(t, { os: 'macOS', cargoBuilds: true });
  const kit = join(j.repo, 'conformance', 'ci', 'kit.sh');
  const text = readFileSync(kit, 'utf8');
  const cut = text.split('\n').filter((l) => !/PADDOCK_DEV_HOME=%s\\nPADDOCK_DEV_TARGET_DIR=%s/.test(l)).join('\n');
  assert.notEqual(cut, text, 'the control removed the write');
  writeFileSync(kit, cut);
  for (const [name, args] of bundleHostSteps(j)) {
    const r = j.step(args, LOCAL);
    assert.equal(r.status, 0, `${name}: ${r.text}`);
  }
  assert.equal(j.builds().length, 2, `the build counter sees the second build: ${j.builds().join(' | ')}`);
});

test('PADDOCK_DEV_DOWNLOAD=local is no release run, and 0 and every value the kit does not know are one (ADR 0022 amendment "local")', () => {
  const c = checkout();
  try {
    const ask = (value) => c.run(['release-path'], { PADDOCK_DEV_DOWNLOAD: value }).stdout.trim();
    for (const v of ['', '1', 'local']) assert.equal(ask(v), 'false', `${JSON.stringify(v)} is not a release run`);
    for (const v of ['0', 'banana', 'false', 'LOCAL', 'no']) assert.equal(ask(v), 'true', `${v} is the strict side`);
    assert.equal(c.run(['which'], { PADDOCK_DEV_DOWNLOAD: 'local' }).stdout.trim(), 'dev', 'local takes the ./dev route');
    assert.equal(c.run(['which'], { PADDOCK_DEV_DOWNLOAD: 'banana' }).stdout.trim(), 'shell', 'an unknown value takes the release route');
    // A tag ref wins over `local`, whatever else the job sets.
    const tag = c.run(['release-path'], { PADDOCK_DEV_DOWNLOAD: 'local', GITHUB_REF: 'refs/tags/shell-demo-v1.0.0' });
    assert.equal(tag.stdout.trim(), 'true', 'a tag run stays a release run');
  } finally {
    c.done();
  }
});

test('positive control: a job with no tool restored builds it, and the counter sees that build', (t) => {
  const j = linuxJob(t);
  const r = j.step(kitIn(j, 'host', 'sccache-stats'), {});
  assert.notEqual(r.status, 0, 'the stand-in cargo fails the build');
  assert.equal(j.builds().length, 1, `the budget counter sees a build: ${r.text}`);
});

test('a job without the read token anywhere builds from source in every step and records nothing (ADR 0022 section 3.3)', (t) => {
  const j = linuxJob(t);
  const key = j.step(cacheIn(j, 'key'), {});
  assert.equal(key.out.usable, 'false', 'no token in the first step: nothing is restored');
  assert.equal(j.step(cacheIn(j, 'no-download'), {}).status, 0, 'no token: build from source');
  assert.doesNotMatch(readFileSync(join(j.repo, '..', 'github-env'), 'utf8'), /PADDOCK_DEV_JOB_DOWNLOAD/, 'nothing is handed on');
  // Once a step of the job has the credential, the job has it: later steps without the token keep the tool where it was put.
  assert.notEqual(j.step(cacheIn(j, 'no-download'), TOKEN).status, 0, 'a token: may download');
  assert.match(readFileSync(join(j.repo, '..', 'github-env'), 'utf8'), /^PADDOCK_DEV_JOB_DOWNLOAD=yes$/m);
  assert.notEqual(j.step(cacheIn(j, 'no-download'), {}).status, 0, 'a later step without the token reads the job\'s answer');
  // An explicit PADDOCK_DEV_DOWNLOAD=0 (a tag or release job) always wins over the record.
  assert.equal(j.step(cacheIn(j, 'no-download'), { PADDOCK_DEV_DOWNLOAD: '0' }).status, 0);
  // `local` is not the build-from-source answer (the shared cache is read, nothing is downloaded), with or without a token; an unknown
  // value is 0, the strict side.
  assert.notEqual(j.step(cacheIn(j, 'no-download'), { PADDOCK_DEV_DOWNLOAD: 'local' }).status, 0, 'local without a token');
  assert.notEqual(j.step(cacheIn(j, 'no-download'), { PADDOCK_DEV_DOWNLOAD: 'local', ...TOKEN }).status, 0, 'local with a token');
  assert.equal(j.step(cacheIn(j, 'no-download'), { PADDOCK_DEV_DOWNLOAD: 'banana', ...TOKEN }).status, 0, 'an unknown value is 0');
});

test('the job\'s answer is asked through one function: kit.sh and setup-rust carry no token test of their own', () => {
  const kitText = readFileSync(join(PADDOCK, 'conformance', 'ci', 'kit.sh'), 'utf8');
  const setup = readFileSync(join(PADDOCK, '.gitea', 'actions', 'setup-rust', 'action.yml'), 'utf8');
  for (const [name, text] of [['kit.sh', kitText], ['setup-rust', setup]]) {
    assert.doesNotMatch(text, /PADDOCK_DEV_TOKEN-\}\$\{GITHUB_TOKEN-\}/, `${name} decides "no download" itself; ask dev-tool-cache.sh no-download`);
  }
  assert.match(kitText, /dev-tool-cache\.sh" no-download/, 'kit.sh asks the one definition');
});
