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
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { PADDOCK } from './helpers.mjs';

const HOST = 'x86_64-unknown-linux-gnu';

function exe(path, body) {
  writeFileSync(path, `#!/bin/sh\n${body}\n`);
  chmodSync(path, 0o755);
}

/** A scratch repository with the real wrapper and kit scripts, stand-ins for rustc, cargo and sccache, and a runner store. */
function job() {
  const root = realpathSync(mkdtempSync(join(tmpdir(), 'dev-tool-lookup-')));
  const repo = join(root, 'repo');
  mkdirSync(join(repo, 'conformance', 'ci'), { recursive: true });
  mkdirSync(join(repo, 'tools', 'paddock-dev'), { recursive: true });
  copyFileSync(join(PADDOCK, 'dev'), join(repo, 'dev'));
  for (const s of ['kit.sh', 'dev-tool-cache.sh', 'cache-report.sh', 'job-isolation.sh', 'build-jobs.sh']) {
    copyFileSync(join(PADDOCK, 'conformance', 'ci', s), join(repo, 'conformance', 'ci', s));
  }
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
  exe(join(bin, 'cargo'), `echo "cargo $*" >> '${builds}'\nexit 1`);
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
    RUNNER_OS: 'Linux',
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
const kit = (j, ...a) => ['bash', join(j.repo, 'conformance', 'ci', 'kit.sh'), ...a];
const cache = (j, ...a) => ['bash', join(j.repo, 'conformance', 'ci', 'dev-tool-cache.sh'), ...a];

/** setup-rust's dev-tool-cache steps in a step that has the read token (ci.yml passes it to the setup-rust step only). */
function restore(j) {
  const key = j.step(cache(j, 'key'), TOKEN);
  assert.equal(key.status, 0, key.text);
  assert.equal(key.out.usable, 'true', key.text);
  j.publish(key.out.hash);
  const restored = j.step(cache(j, 'store-restore', key.out.hash), TOKEN);
  assert.equal(restored.out.hit, 'true', restored.text);
  return key.out.hash;
}

test('a Linux job whose tool was restored builds it zero times: the ui job\'s steps, token or not, run the restored tool', () => {
  const j = job();
  restore(j);
  // The order of ci.yml's ui job: setup-rust (token), node-caches (an action step: no token), a ./dev step (token), sccache-stats (no token).
  const steps = [
    ['setup-rust build-jobs', kit(j, 'build-jobs'), TOKEN],
    ['node-caches', kit(j, 'host', 'node-caches', 'ui', 'ui'), {}],
    ['./dev ci run ui tokens', ['bash', join(j.repo, 'dev'), 'ci', 'run', 'ui', 'tokens'], TOKEN],
    ['sccache-stats', kit(j, 'host', 'sccache-stats'), {}],
  ];
  for (const [name, args, env] of steps) {
    const r = j.step(args, env);
    assert.equal(r.status, 0, `${name}: ${r.text}`);
  }
  assert.deepEqual(j.builds(), [], 'no step of the job builds the tool again (budget: 0 cargo starts after a restore)');
  assert.deepEqual(j.runs(), ['ci build-jobs', 'ci node-caches --angular-dir ui --name ui', 'ci run ui tokens', 'ci sccache-stats'], 'every step ran the restored tool');
});

test('positive control: a job with no tool restored builds it, and the counter sees that build', () => {
  const j = job();
  const r = j.step(kit(j, 'host', 'sccache-stats'), {});
  assert.notEqual(r.status, 0, 'the stand-in cargo fails the build');
  assert.equal(j.builds().length, 1, `the budget counter sees a build: ${r.text}`);
});

test('a job without the read token anywhere builds from source in every step and records nothing (ADR 0022 section 3.3)', () => {
  const j = job();
  const key = j.step(cache(j, 'key'), {});
  assert.equal(key.out.usable, 'false', 'no token in the first step: nothing is restored');
  assert.equal(j.step(cache(j, 'no-download'), {}).status, 0, 'no token: build from source');
  assert.doesNotMatch(readFileSync(join(j.repo, '..', 'github-env'), 'utf8'), /PADDOCK_DEV_JOB_DOWNLOAD/, 'nothing is handed on');
  // Once a step of the job has the credential, the job has it: later steps without the token keep the tool where it was put.
  assert.notEqual(j.step(cache(j, 'no-download'), TOKEN).status, 0, 'a token: may download');
  assert.match(readFileSync(join(j.repo, '..', 'github-env'), 'utf8'), /^PADDOCK_DEV_JOB_DOWNLOAD=yes$/m);
  assert.notEqual(j.step(cache(j, 'no-download'), {}).status, 0, 'a later step without the token reads the job\'s answer');
  // An explicit PADDOCK_DEV_DOWNLOAD=0 (a tag or release job) always wins over the record.
  assert.equal(j.step(cache(j, 'no-download'), { PADDOCK_DEV_DOWNLOAD: '0' }).status, 0);
});

test('the job\'s answer is asked through one function: kit.sh and setup-rust carry no token test of their own', () => {
  const kitText = readFileSync(join(PADDOCK, 'conformance', 'ci', 'kit.sh'), 'utf8');
  const setup = readFileSync(join(PADDOCK, '.gitea', 'actions', 'setup-rust', 'action.yml'), 'utf8');
  for (const [name, text] of [['kit.sh', kitText], ['setup-rust', setup]]) {
    assert.doesNotMatch(text, /PADDOCK_DEV_TOKEN-\}\$\{GITHUB_TOKEN-\}/, `${name} decides "no download" itself; ask dev-tool-cache.sh no-download`);
  }
  assert.match(kitText, /dev-tool-cache\.sh" no-download/, 'kit.sh asks the one definition');
});
