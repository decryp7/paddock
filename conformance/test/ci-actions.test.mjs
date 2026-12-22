// The composite actions and reusable workflows are YAML the runner only reads on CI, so their wiring is checked here: every
// run step names its shell, every script and local action they reference exists, every input they use or pass is declared.
// (The scripts themselves are tested in ci-scripts.test.mjs, tools/test and the release tests.)
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, existsSync, lstatSync, statSync, mkdirSync, readdirSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { basename, dirname, join, relative } from 'node:path';
import { pathToFileURL } from 'node:url';
import { describe, test } from 'node:test';
import { executableIn, platformId } from '../ci/install-test-browser.mjs';
import { isMain } from '../src/util/is-main.mjs';
import { productionLines } from '../src/util/rust-test-items.mjs';
import { parseSteps } from '../src/util/workflows.mjs';
import { conjuncts, expr, job as workflowJob, loadAction, loadWorkflow, needsOf, parseYaml, stepsOf } from './lib/workflow.mjs';
import { makeTempDir, PADDOCK, testLimitClass } from './helpers.mjs';
import { parse as parseYamlPackage } from 'yaml';

const ACTIONS = join(PADDOCK, '.gitea', 'actions');
const WORKFLOWS = join(PADDOCK, '.gitea', 'workflows');
const names = readdirSync(ACTIONS, { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => e.name).sort();
const read = (p) => readFileSync(p, 'utf8');

test('our own YAML reader reads every workflow and action as the yaml package does (the tag request relies on it)', () => {
  const files = [...readdirSync(WORKFLOWS).filter((f) => /\.ya?ml$/.test(f)).map((f) => join(WORKFLOWS, f)), ...names.map((n) => join(ACTIONS, n, 'action.yml'))];
  assert.ok(files.length > 30, `only ${files.length} files found`);
  // A block scalar's last line break is the one known difference (the reader always ends it with one).
  const trimmed = (v) => JSON.parse(JSON.stringify(v, (_, x) => (typeof x === 'string' ? x.trimEnd() : x)));
  for (const f of files) assert.deepEqual(trimmed(parseYaml(read(f))), trimmed(parseYamlPackage(read(f))), f);
});

/** Declared input names of an action.yml / a workflow_call block: keys at the first indent under `inputs:`. */
function declaredInputs(text) {
  const lines = text.split('\n');
  const at = lines.findIndex((l) => /^\s*inputs:\s*$/.test(l));
  if (at < 0) return [];
  const base = lines[at].length - lines[at].trimStart().length;
  const out = [];
  for (let i = at + 1; i < lines.length; i++) {
    const l = lines[i];
    if (l.trim() === '' || l.trim().startsWith('#')) continue;
    const indent = l.length - l.trimStart().length;
    if (indent <= base) break;
    if (indent === base + 2) out.push(l.trim().replace(/:.*$/, ''));
  }
  return out;
}

/** Keys of a step's `with:` block. */
function withKeys(stepText) {
  const lines = stepText.split('\n');
  const at = lines.findIndex((l) => /^\s*with:\s*$/.test(l));
  if (at < 0) return [];
  const base = lines[at].length - lines[at].trimStart().length;
  const keys = [];
  for (let i = at + 1; i < lines.length; i++) {
    const l = lines[i];
    if (l.trim() === '') continue;
    const indent = l.length - l.trimStart().length;
    if (indent <= base) break;
    if (indent === base + 2) keys.push(l.trim().replace(/:.*$/, ''));
  }
  return keys;
}

test('every action is a composite action with a name, a description and the README row', () => {
  assert.ok(names.length >= 15, names.join());
  const readme = read(join(ACTIONS, 'README.md'));
  for (const n of names) {
    const text = read(join(ACTIONS, n, 'action.yml'));
    assert.match(text, new RegExp(`^name: ${n}$`, 'm'), `${n}: name`);
    assert.match(text, /^description: ./m, `${n}: description`);
    assert.match(text, /^runs:\n {2}using: composite$/m, `${n}: composite`);
    assert.ok(readme.includes(`| \`${n}\``) || readme.includes(`\`${n}\`, `) || readme.includes(`, \`${n}\``), `${n} is in the README`);
  }
});

test('every run step of an action names its shell; every script it runs exists; every input it reads is declared', () => {
  for (const n of names) {
    const text = read(join(ACTIONS, n, 'action.yml'));
    for (const step of parseSteps(text)) {
      if (step.run) assert.match(step.text, /^\s*(?:-\s+)?(?:.*\n)*?\s*shell: (bash|pwsh)\s*$/m, `${n}: a run step has no shell (line ${step.line})`);
    }
    for (const m of text.matchAll(/\$\{\{ github\.action_path \}\}\/\.\.\/\.\.\/\.\.\/([\w./-]+)/g)) {
      assert.ok(existsSync(join(PADDOCK, m[1])), `${n}: ${m[1]} does not exist`);
    }
    const declared = declaredInputs(text);
    // `github.event.inputs.x` is the dispatching workflow's input, not this action's.
    for (const m of text.matchAll(/(?<!event\.)inputs\.([\w-]+)/g)) assert.ok(declared.includes(m[1]), `${n}: input ${m[1]} is used but not declared`);
  }
});

test('the scripts the actions run are executable programs of this package', () => {
  for (const f of ['plan.mjs', 'build-env.mjs', 'release-notes.mjs', 'install-test-browser.mjs', 'tauri-bundle.sh']) assert.ok(existsSync(join(PADDOCK, 'conformance/ci', f)), f);
  for (const f of ['host-cleanup.sh']) assert.ok(existsSync(join(PADDOCK, 'tools', f)), f);
});

const workflows = readdirSync(WORKFLOWS).filter((f) => f.startsWith('app-') && f.endsWith('.yml')).sort();

test('the reusable workflows are workflow_call workflows that use only actions, inputs and secrets that exist', () => {
  assert.deepEqual(workflows, ['app-fuzz.yml', 'app-release.yml']);
  for (const w of workflows) {
    const text = read(join(WORKFLOWS, w));
    assert.match(text, /^on:\n {2}workflow_call:/m, `${w}: workflow_call`);
    const declared = declaredInputs(text.slice(text.indexOf('workflow_call:')));
    assert.ok(declared.includes('paddock-ref'), `${w}: paddock-ref is an input`);
    for (const m of text.matchAll(/\$\{\{ inputs\.([\w-]+) \}\}/g)) assert.ok(declared.includes(m[1]), `${w}: input ${m[1]} is used but not declared`);
    for (const m of text.matchAll(/\$\{\{ secrets\.([A-Z_]+) \}\}/g)) assert.match(text, new RegExp(`^ {6}${m[1]}:`, 'm'), `${w}: secret ${m[1]} is not declared`);
    for (const step of parseSteps(text)) {
      const local = /^\.\/\.paddock\/\.gitea\/actions\/([\w-]+)$/.exec(step.uses ?? '');
      if (!local) continue;
      assert.ok(names.includes(local[1]), `${w}: action ${local[1]} does not exist`);
      const actionInputs = declaredInputs(read(join(ACTIONS, local[1], 'action.yml')));
      for (const key of withKeys(step.text)) assert.ok(actionInputs.includes(key), `${w}: ${local[1]} has no input ${key}`);
    }
    // Every job that uses an action of Paddock checks Paddock out first, at the ref the caller names.
    assert.match(text, /repository: decryp7\/paddock\n\s+ref: \$\{\{ inputs\.paddock-ref \}\}\n\s+path: \.paddock/, `${w}: checks out paddock at paddock-ref`);
  }
});

test('the release workflow cannot publish from anything but its own v* tag, and signs only with the secrets it declares', () => {
  const text = read(join(WORKFLOWS, 'app-release.yml'));
  assert.match(text, /release:\n(?:.*\n)*?\s+if: startsWith\(github\.ref, format\('refs\/tags\/\{0\}v', inputs\.tag-prefix\)\)/);
  const action = read(join(ACTIONS, 'publish-release', 'action.yml'));
  assert.match(action, /refs\/tags\/\$\{PREFIX\}v/);
  assert.match(action, /releases are published from a \$\{PREFIX\}v\* tag only \(rule 9\)/);
  assert.match(action, /version="\$\{tag#"\$PREFIX"\}"/, 'latest.json gets the version after the prefix');
});

// A host job's work folder is not where the build ran: on Windows stable-workspace keeps a clone at the stable path and the work
// folder stays, so a relative `dist/*` finds nothing and the bundle job fails after building (or uploads the wrong files).
test('in a job that moves the checkout (stable-workspace), every upload-artifact path starts at PADDOCK_WORKSPACE', () => {
  const stable = /uses: \.\/(?:\.paddock\/)?\.gitea\/actions\/(?:stable-workspace|kept-clone)/;
  let checked = 0;
  for (const file of readdirSync(WORKFLOWS).filter((x) => /\.ya?ml$/.test(x))) {
    for (const job of parseJobs(read(join(WORKFLOWS, file)))) {
      if (!stable.test(job.text)) continue;
      for (const step of parseSteps(job.text).filter((st) => /(actions\/|gitea-)upload-artifact@/.test(st.uses ?? ''))) {
        const path = /^\s+path: (.+)$/m.exec(step.text)?.[1] ?? '';
        // A path that is not a build output (a failure report under the app, uploaded `if: failure()`) is judged by its step.
        if (/if: failure\(\)/.test(step.text)) continue;
        if (/^\$\{\{ runner\.temp \}\}\//.test(path)) continue; // outside the checkout by construction
        assert.match(path, /^\$\{\{ env\.PADDOCK_WORKSPACE \|\| github\.workspace \}\}\//, `${file} ${job.id}: upload-artifact path "${path}" must start with the stable workspace`);
        checked += 1;
      }
    }
  }
  assert.ok(checked >= 1, 'app-release.yml at least');
});

// Every workflow and workflow template, not only the shared actions and the app workflows.
const allWorkflowFiles = () =>
  ['workflows', 'workflow-templates'].flatMap((d) =>
    readdirSync(join(PADDOCK, '.gitea', d)).filter((f) => /\.ya?ml$/.test(f)).map((f) => join(PADDOCK, '.gitea', d, f)));

// Gitea 28 lists only v4 artifacts, and the upstream v4 actions refuse a Gitea server (GHESNotSupportedError): only these forks
// work, pinned by digest because they have no tags (docs/research/2026-11-ci-artifacts-v4.md). ci.yml and the release path share them.
const ARTIFACT_FORKS = {
  'ChristopherHX/gitea-upload-artifact': '81f940d004763f986ba3582c007fd842dd5cb0d7',
  'ChristopherHX/gitea-download-artifact': '75635f32b4c1c41c4b3d64e8f85210112ed4c9c7',
};
const ARTIFACT_STEP = /^\s*(?:- )?uses:\s*(\S*(?:upload|download)-artifact)@(\S+)/gm;
const wrongArtifactSteps = (text) => [...text.matchAll(ARTIFACT_STEP)].filter(([, action, ref]) => ARTIFACT_FORKS[action] !== ref);

test('the shared actions follow the repo rules: no AI attribution text, Gitea-compatible artifact actions', () => {
  for (const f of [...names.map((n) => join(ACTIONS, n, 'action.yml')), ...workflows.map((w) => join(WORKFLOWS, w)), ...allWorkflowFiles()]) {
    const text = read(f);
    assert.doesNotMatch(text, /Co-Authored-By|Generated with/i, f);
    for (const [line, action, ref] of wrongArtifactSteps(text)) {
      assert.fail(`${f}: "${line.trim()}": ${action}@${ref} must be the Gitea v4 fork pinned to its digest (${ARTIFACT_FORKS[action] ?? 'no such fork'})`);
    }
  }
});

test('positive control: a v3, an upstream v4 or an unpinned artifact step is seen by the artifact-fork check', () => {
  assert.equal(wrongArtifactSteps('      - uses: actions/upload-artifact@v3\n').length, 1);
  assert.equal(wrongArtifactSteps('        uses: actions/download-artifact@9bc31d5ccc31df68ecc42ccf4149144866c47d8a # v3\n').length, 1);
  assert.equal(wrongArtifactSteps('      - uses: actions/upload-artifact@v4\n').length, 1);
  assert.equal(wrongArtifactSteps('      - uses: ChristopherHX/gitea-upload-artifact@main\n').length, 1);
  assert.equal(wrongArtifactSteps(`      - uses: ChristopherHX/gitea-upload-artifact@${ARTIFACT_FORKS['ChristopherHX/gitea-upload-artifact']} # v4\n`).length, 0);
});

test('no workflow, action or doc switches the compile cache by a repository variable any more (user decision 2026-11-21)', () => {
  const files = spawnSync('git', ['ls-files', '.gitea', 'docs', 'tools', 'conformance', 'scripts', 'AGENTS.md'], { cwd: PADDOCK, encoding: 'utf8' }).stdout.split('\n').filter(Boolean);
  assert.ok(files.length > 50, 'the file list was read');
  const hits = files.filter((f) => !/\.test\.mjs$/.test(f) && /\.(ya?ml|md|rs|mjs|sh|tsv|toml)$/.test(f) && read(join(PADDOCK, f)).includes('PADDOCK_CI_SCCACHE_BACKEND'));
  assert.deepEqual(hits, [], 'PADDOCK_CI_SCCACHE_BACKEND is gone: the default is s3, ci.yml\'s sccache_backend input overrides one run');
  // The override stays, and only as ci.yml's dispatch input.
  assert.match(read(join(WORKFLOWS, 'ci.yml')), /\n {6}sccache_backend:\n {8}description: /);
});

test('setup-rust declares the sccache backend inputs: s3 by default, Redis only when asked for', () => {
  const text = read(join(ACTIONS, 'setup-rust', 'action.yml'));
  const declared = declaredInputs(text);
  for (const i of ['sccache-backend', 'sccache-redis-endpoint', 'sccache-redis-db', 'sccache-s3-access-key-id', 'sccache-s3-secret-access-key', 'sccache-s3-endpoint', 'sccache-s3-bucket']) assert.ok(declared.includes(i), `${i} is declared`);
  // s3 is the default (user decision 2026-11-21); the dispatch input of ci.yml is the only one-run override, no Gitea variable.
  assert.match(text, /sccache-backend:\n(?:.*\n)*?\s+default: \$\{\{ github\.event\.inputs\.sccache_backend \|\| 's3' \}\}/);
  // The S3 guard asks the release condition itself (kit.sh release-path), never PADDOCK_DEV_DOWNLOAD, which the same step sets for a job with no read token.
  assert.match(text, /echo "release=\$\(bash "[^"\n]*kit\.sh" release-path\)" >> "\$GITHUB_OUTPUT"/);
  assert.match(text, /PADDOCK_CI_RELEASE: \$\{\{ steps\.kit\.outputs\.release \}\}/);
  // The S3 key reaches the one step that runs ./dev ci setup-rust, never $GITHUB_ENV or another step (conformance C141 checks the callers).
  assert.equal(text.split('PADDOCK_SCCACHE_S3_SECRET_ACCESS_KEY: ${{ inputs.sccache-s3-secret-access-key }}').length - 1, 1, 'one step receives the secret');
  assert.doesNotMatch(text, /GITHUB_ENV.*S3_SECRET/);
  assert.match(text, /BACKEND: \$\{\{ inputs\.sccache-backend \}\}/);
  assert.match(text, /REDIS_ENDPOINT: \$\{\{ inputs\.sccache-redis-endpoint \}\}/);
  assert.match(text, /sccache-backend must be auto, redis, local or s3/);
  assert.match(text, /sccache-backend is redis but sccache-redis-endpoint is empty/);
  const ci = read(join(WORKFLOWS, 'ci.yml'));
  assert.doesNotMatch(ci, /sccache-redis|SCCACHE_REDIS|sccache-backend/, 'Paddock CI no longer uses the shared Redis backend');
});

test('the sccache step uses the local disk: the runner home on a host, /sccache in a container, a cache that never fails a build', () => {
  const host = runSccacheStep({});
  assert.match(host, /^SCCACHE_DIR=.*\/\.paddock-ci\/sccache-s1$/m, 'the slot\'s own cache: one sccache server per local cache');
  assert.match(host, /^SCCACHE_CACHE_SIZE=10G$/m, 'the host budget (40 GB) divided between the 4 slots');
  assert.match(runSccacheStep({ PADDOCK_CI_SLOT: 's2', PADDOCK_CI_SLOTS: '3', PADDOCK_CI_SCCACHE_GB: '60' }), /^SCCACHE_DIR=.*\/sccache-s2$\n(?:.*\n)*?^SCCACHE_CACHE_SIZE=20G$/m);
  // User decision 677: a unix socket in the job's own folder, no port (run 10728: one port for every Linux job collided).
  assert.match(host, /^SCCACHE_SERVER_UDS=.*\/paddock-sccache\.sock$/m);
  assert.doesNotMatch(host, /SCCACHE_SERVER_PORT/);
  assert.match(host, /^SCCACHE_IGNORE_SERVER_IO_ERROR=1$/m);
  assert.match(host, /^CARGO_INCREMENTAL=0$/m);
  assert.doesNotMatch(host, /REDIS/);
  // The mount path is injected: the test never looks at the runner's real /sccache.
  const nomount = makeTempDir('paddock-nomount-');
  const linux = runSccacheStep({ RUNNER_OS: 'Linux', RUNNER_TEMP: nomount, PADDOCK_SCCACHE_MOUNT: join(nomount, 'absent-mount') });
  assert.match(linux, /^SCCACHE_DIR=.*paddock-nomount-\w+\/sccache$/m, 'no mount: a folder of the container');
  const mount = makeTempDir('paddock-mount-');
  const mounted = runSccacheStep({ RUNNER_OS: 'Linux', RUNNER_TEMP: nomount, PADDOCK_SCCACHE_MOUNT: mount });
  const escaped = mount.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  assert.match(mounted, new RegExp(`^SCCACHE_DIR=${escaped}/sccache-s1$`, 'm'), 'a writable mount gives the job its lane folder (ADR 0111)');
  assert.doesNotMatch(mounted, new RegExp(`^SCCACHE_DIR=${escaped}$`, 'm'), 'never the mount itself: sccache evicts any file below its folder');
  assert.match(mounted, /^SCCACHE_CACHE_SIZE=10G$/m, 'a lane has a fixed size, no budget divided by a count');
  const redis = runSccacheStep({ BACKEND: 'auto', REDIS_ENDPOINT: 'redis://h:6379', REDIS_DB: '' });
  assert.match(redis, /^SCCACHE_REDIS_ENDPOINT=redis:\/\/h:6379$/m);
  assert.match(redis, /^SCCACHE_REDIS_DB=5$/m);
  assert.doesNotMatch(redis, /SCCACHE_DIR/);
});

test('a sccache server that cannot start or answer leaves RUSTC_WRAPPER unset and the step green, so the job builds without the cache', () => {
  for (const shim of ['[ "$1" = --start-server ] && exit 1', '[ "$1" = --show-stats ] && exit 1']) {
    const r = runSccacheStep({}, shim);
    assert.doesNotMatch(r.env, /RUSTC_WRAPPER/, shim);
    assert.doesNotMatch(r.env, /CARGO_INCREMENTAL/, 'incremental builds stay on without the cache');
    assert.match(r.stdout, /::warning::the sccache server did not start/);
  }
});

// Run 6460 (job 12206): on the Windows host `rustup toolchain install stable` ended 0.4 s into "syncing channel updates" with
// exit 127 and no message (Git Bash reports 127 for a program Windows ended with an NTSTATUS crash code), the same step that
// passed 17 minutes earlier. Run the real step with a shim rustup.
function runToolchainStep(env, { toolchains = '', components = '', targets = '', installRc = 0 } = {}) {
  const dir = makeTempDir('paddock-rustup-');
  const text = read(join(ACTIONS, 'setup-rust', 'action.yml'));
  const at = text.indexOf('- name: Rust toolchain\n');
  const block = text.slice(at, text.indexOf('    # ./dev\'s own binary through the Actions cache', at));
  const body = block.slice(block.indexOf('run: |\n') + 'run: |\n'.length).split('\n').map((l) => l.slice(8)).join('\n');
  mkdirSync(join(dir, 'bin'));
  const calls = join(dir, 'calls');
  const lines = (v) => v.split(' ').filter(Boolean).join('\\n');
  writeFileSync(
    join(dir, 'bin', 'rustup'),
    [
      '#!/bin/sh',
      `echo "$*" >> '${calls}'`,
      'case "$1 $2" in',
      `  "toolchain list") printf '${lines(toolchains)}\\n' ;;`,
      `  "component list") printf '${lines(components)}\\n' ;;`,
      `  "target list") printf '${lines(targets)}\\n' ;;`,
      `  "toolchain install") echo "info: syncing channel updates" >&2; exit ${installRc} ;;`,
      'esac',
      'exit 0',
      '',
    ].join('\n'),
  );
  for (const tool of ['rustc', 'cargo', 'rustfmt']) writeFileSync(join(dir, 'bin', tool), `#!/bin/sh\necho ${tool} "\${FAKE_RUSTC:-0.1.0}"\n`);
  for (const f of ['rustup', 'rustc', 'cargo', 'rustfmt']) chmodSync(join(dir, 'bin', f), 0o755);
  writeFileSync(join(dir, 'step.sh'), body);
  const r = spawnSync('bash', ['-e', '-o', 'pipefail', join(dir, 'step.sh')], {
    env: {
      PATH: `${join(dir, 'bin')}:/usr/bin:/bin`,
      HOME: dir,
      RUNNER_OS: 'Windows',
      TOOLCHAIN: 'stable',
      COMPONENTS: 'clippy rustfmt',
      TARGETS: '',
      PADDOCK_DEV_SCRIPT: join(PADDOCK, 'dev'),
      ...env,
    },
    encoding: 'utf8',
  });
  return { status: r.status, out: r.stdout + r.stderr, calls: existsSync(calls) ? read(calls) : '' };
}

describe('the slow steps and the setup-rust steps run together', { concurrency: true }, () => {
// The step that hangs takes its whole limit (20 s of the register's "script-phase": the limit bounds every phase, so it cannot be short).
// It starts first in a group that runs together (`concurrency`), and the synchronous tests of the group (the setup-rust ones, 4 s each) run
// while its process waits: the file takes the time of the longest, not the sum, and a run of one selected test starts nothing else. The
// environment is its own: a folder, a PATH and a process of its own, no change to this process's.
// CI run 7467 (spotter, Windows): the step printed nothing for over an hour and blocked the runner. Every phase is bounded now:
// a hang ends in one ::error:: line that names the phase, and every phase logs its duration (ER-27).
test('stable-workspace ends a hung phase with one ::error:: line naming it, and logs the duration of every phase', async () => {
  const root = stableFixture();
  const bin = join(root, 'bin');
  mkdirSync(bin);
  // `mv` waits for ever, as on a runner where a process left from an earlier job holds a file.
  writeFileSync(join(bin, 'mv'), '#!/bin/sh\necho "waiting for a lock" >&2\nexec sleep 120\n', { mode: 0o755 });
  const limit = testLimitClass('script-phase').ms / 1000;
  const r = await new Promise((resolve) => {
    const child = spawn(...stableWorkspaceCommand('macOS', root, { PATH: `${bin}:/usr/bin:/bin`, PADDOCK_STABLE_WORKSPACE_TIMEOUT: String(limit) }));
    let stdout = '';
    child.stdout.on('data', (d) => { stdout += d; });
    child.on('close', (status) => resolve({ status, stdout }));
  });
  // The test asserts no elapsed time (ER-12): the one ::error:: line that names the phase proves the step ended by its limit, because the
  // sleeping mv would otherwise end it with the move done.
  assert.notEqual(r.status, 0);
  const errors = r.stdout.split('\n').filter((l) => l.startsWith('::error::'));
  assert.equal(errors.length, 1, r.stdout);
  assert.match(errors[0], new RegExp(`stable-workspace: 'move the checkout to .*decryp7_paddock-crate-s1' did not finish within ${limit} s`));
  assert.match(errors[0], /waiting for a lock/, 'the last output of the phase is in the message');
  assert.match(errors[0], /Next step:/);
  assert.match(r.stdout, /stable-workspace: resolve the job slot's kept folder: done in \d+ s/);
  assert.ok(!lstatSync(join(root, 'work', 'abc', 'hostexecutor')).isSymbolicLink());
});


// ADR 0090 D5(b): the version lives once, in the root rust-toolchain.toml; the step reads it when the job names no toolchain.
test('setup-rust takes its toolchain from rust-toolchain.toml unless the job names one, and the repo pins one', () => {
  const pin = read(join(PADDOCK, 'rust-toolchain.toml'));
  const channel = /^channel\s*=\s*"(\d+\.\d+\.\d+)"/m.exec(pin)?.[1];
  assert.ok(channel, 'rust-toolchain.toml pins an exact version, not a moving channel');
  assert.match(pin, /components\s*=\s*\[[^\]]*"rustfmt"[^\]]*"clippy"|components\s*=\s*\[[^\]]*"clippy"[^\]]*"rustfmt"/);
  const ws = makeTempDir('paddock-pin-');
  writeFileSync(join(ws, 'rust-toolchain.toml'), pin);
  const fromFile = runToolchainStep({ TOOLCHAIN: '', GITHUB_WORKSPACE: ws, RUNNER_OS: 'Linux' });
  assert.equal(fromFile.status, 0, fromFile.out);
  assert.match(fromFile.calls, new RegExp(`toolchain install ${channel.replace(/\./g, '\\.')} `));
  assert.match(fromFile.calls, new RegExp(`default ${channel.replace(/\./g, '\\.')}`));
  const named = runToolchainStep({ TOOLCHAIN: 'nightly', GITHUB_WORKSPACE: ws, RUNNER_OS: 'Linux' });
  assert.match(named.calls, /toolchain install nightly /, 'a job that names a toolchain keeps it');
  const none = runToolchainStep({ TOOLCHAIN: '', GITHUB_WORKSPACE: makeTempDir('paddock-nopin-'), RUNNER_OS: 'Linux' });
  assert.match(none.calls, /toolchain install stable /, 'no file: stable, as before');
});

// ./dev's run_bounded polls in tenths of a second: a command that has already ended costs a tenth, not a whole second (every
// `--install-toolchain` runs about eight bounded commands: 8 s of polling for no work, and three tests here paid it 3 times), and the
// limit still counts seconds. A fake `sleep` that logs its argument and returns at once makes the count exact, with no clock.
test('dev run_bounded polls in tenths of a second and keeps its limit in seconds', () => {
  const text = read(join(PADDOCK, 'dev'));
  const at = text.indexOf('run_bounded() {');
  const fn = text.slice(at, text.indexOf('\n}\n', at) + 3);
  assert.ok(at > 0 && fn.length > 40, 'run_bounded is found in ./dev');
  const dir = makeTempDir('paddock-bounded-');
  const bin = join(dir, 'bin');
  mkdirSync(bin);
  const flag = join(dir, 'flag');
  const log = join(dir, 'sleeps');
  // The first call also sets the flag the first command waits for, so the command ends only after a poll.
  writeFileSync(join(bin, 'sleep'), `#!/bin/sh\necho "$1" >> '${log}'\ntouch '${flag}'\nexit 0\n`, { mode: 0o755 });
  const run = (script) => spawnSync('sh', ['-c', `${fn}\n${script}`], { env: { PATH: `${bin}:/usr/bin:/bin` }, encoding: 'utf8' });
  // The fake sleep returns at once, so a small limit is spent in under a second and a slow child start would end as 124 on a busy
  // machine: a command that is meant to end gets a limit it cannot reach. Only the two 2 s calls below test the expiry itself.
  const ended = run(`run_bounded 100000 sh -c 'while [ ! -f "${flag}" ]; do :; done'; echo rc=$?`);
  assert.match(ended.stdout, /rc=0/, ended.stderr);
  const polls = read(log).trim().split('\n');
  assert.equal(polls[0], '0.1', 'the first poll is a tenth of a second');
  assert.ok(!polls.includes('1'), `no whole-second poll while fractions work: ${polls}`);
  // A command that never ends is stopped at its limit in seconds: 2 s are 20 tenths.
  rmSync(log);
  const hung = run(`run_bounded 2 sh -c 'while :; do :; done'; echo rc=$?`);
  assert.match(hung.stdout, /rc=124/, hung.stderr);
  assert.equal(read(log).trim().split('\n').length, 20, 'the limit is 2 s of tenth-second polls');
  // A `sleep` without fractions (it refuses `0.1`) polls by the whole second, and the limit still counts seconds: 2 s are exactly 2 calls.
  writeFileSync(join(bin, 'sleep'), `#!/bin/sh\ncase "$1" in *.*) exit 1;; esac\necho "$1" >> '${log}'\ntouch '${flag}'\nexit 0\n`, { mode: 0o755 });
  rmSync(log, { force: true });
  rmSync(flag, { force: true });
  const whole = run(`run_bounded 2 sh -c 'while :; do :; done'; echo rc=$?`);
  assert.match(whole.stdout, /rc=124/, whole.stderr);
  assert.deepEqual(read(log).trim().split('\n'), ['1', '1'], 'two whole-second polls end a 2 s limit');
  // ... and a command that ends during the first whole-second poll is waited for and its status returned.
  rmSync(log, { force: true });
  rmSync(flag, { force: true });
  const done = run(`run_bounded 100000 sh -c 'while [ ! -f "${flag}" ]; do :; done; exit 3'; echo rc=$?`);
  assert.match(done.stdout, /rc=3/, done.stderr);
  // How many polls it took depends on how fast the command starts (the fake sleep returns at once), so only their kind is asserted.
  const waited = read(log).trim().split('\n');
  assert.ok(waited.length >= 1 && waited.every((w) => w === '1'), `only whole-second polls: ${waited}`);
});

// A rust-toolchain.toml outranks `rustup default`, so the step settles on one toolchain with RUSTUP_TOOLCHAIN (which outranks the file):
// a job that names one (the fuzz jobs' dated nightly) runs it, and the CI image's `stable` is used as it is when it is the pinned version
// (a different name to rustup than the pinned version: using the file there downloads the toolchain on every run, without llvm-tools).
test('setup-rust settles the toolchain every later step runs through RUSTUP_TOOLCHAIN', () => {
  const pin = read(join(PADDOCK, 'rust-toolchain.toml'));
  const channel = /^channel\s*=\s*"(\d+\.\d+\.\d+)"/m.exec(pin)[1];
  const ws = makeTempDir('paddock-pin-');
  writeFileSync(join(ws, 'rust-toolchain.toml'), pin);
  const ghEnv = () => join(makeTempDir('paddock-ghenv-'), 'env');
  const image = join(ws, 'release');
  writeFileSync(image, 'paddock-ci image\n');
  const envOf = (f) => (existsSync(f) ? read(f) : '');

  const named = ghEnv();
  runToolchainStep({ TOOLCHAIN: 'nightly-2026-10-01', GITHUB_WORKSPACE: ws, GITHUB_ENV: named, RUNNER_OS: 'Linux' });
  assert.match(envOf(named), /^RUSTUP_TOOLCHAIN=nightly-2026-10-01$/m, 'a named toolchain beats the repo pin for every later step');

  const pinned = ghEnv();
  const fresh = runToolchainStep({ TOOLCHAIN: '', GITHUB_WORKSPACE: ws, GITHUB_ENV: pinned, RUNNER_OS: 'Linux' });
  assert.match(envOf(pinned), new RegExp(`^RUSTUP_TOOLCHAIN=${channel.replace(/\./g, '\\.')}$`, 'm'), fresh.out);

  // The image's stable is the pinned version: used as it is, nothing is installed, llvm-tools stays available.
  const match = ghEnv();
  const m = runToolchainStep(
    { TOOLCHAIN: '', GITHUB_WORKSPACE: ws, GITHUB_ENV: match, PADDOCK_CI_RELEASE_FILE: image, FAKE_RUSTC: channel, RUNNER_OS: 'Linux' },
    { components: 'clippy-x rustfmt-x', },
  );
  assert.equal(m.status, 0, m.out);
  assert.match(envOf(match), /^RUSTUP_TOOLCHAIN=stable$/m);
  assert.doesNotMatch(m.calls, /toolchain install/, 'no download when the image has the pinned version');

  // The image has the pinned version under its own name (the Dockerfile installs `<version>` and makes it the default): used as it is.
  const named1 = ghEnv();
  const nm = runToolchainStep(
    { TOOLCHAIN: '', GITHUB_WORKSPACE: ws, GITHUB_ENV: named1, PADDOCK_CI_RELEASE_FILE: image, FAKE_RUSTC: channel, RUNNER_OS: 'Linux' },
    { components: 'clippy-x rustfmt-x', toolchains: `${channel}-x86_64-unknown-linux-gnu` },
  );
  assert.doesNotMatch(nm.calls, /toolchain install/, 'no download when the image has the pinned version under its name');
  assert.match(envOf(named1), new RegExp(`^RUSTUP_TOOLCHAIN=${channel.replace(/\./g, '\\.')}$`, 'm'));

  // The image's stable is another version: the pinned one is installed.
  const other = ghEnv();
  const o = runToolchainStep(
    { TOOLCHAIN: '', GITHUB_WORKSPACE: ws, GITHUB_ENV: other, PADDOCK_CI_RELEASE_FILE: image, FAKE_RUSTC: '0.1.0', RUNNER_OS: 'Linux' },
    { components: 'clippy-x rustfmt-x' },
  );
  assert.match(o.calls, new RegExp(`toolchain install ${channel.replace(/\./g, '\\.')} `));
  assert.match(envOf(other), new RegExp(`^RUSTUP_TOOLCHAIN=${channel.replace(/\./g, '\\.')}$`, 'm'));
});
});

test('the dated-nightly fuzz workflow names its toolchain in the fuzz job only; no workflow sets RUSTUP_TOOLCHAIN for every job', () => {
  const wf = loadWorkflow('debrief-fuzz.yml');
  assert.match(String(wf.jobs.fuzz.env.RUSTUP_TOOLCHAIN), /^nightly-\d{4}-\d{2}-\d{2}$/);
  const wide = readdirSync(WORKFLOWS).filter((f) => /\.ya?ml$/.test(f)).filter((f) => loadWorkflow(f).env?.RUSTUP_TOOLCHAIN);
  assert.deepEqual(wide, [], 'a workflow-level RUSTUP_TOOLCHAIN reaches the jobs that run ./dev (they would build it under that toolchain)');
});

// rust-toolchain.toml outranks the `rustup default` that dtolnay/rust-toolchain sets, and names a version the garage image does not have
// (it would be downloaded on every run). A workflow that sets up Rust that way states which toolchain runs: RUSTUP_TOOLCHAIN.
test('every workflow that uses dtolnay/rust-toolchain also sets RUSTUP_TOOLCHAIN (the repo pins a toolchain file)', () => {
  const bad = readdirSync(WORKFLOWS)
    .filter((f) => /\.ya?ml$/.test(f))
    .filter((f) => /dtolnay\/rust-toolchain/.test(read(join(WORKFLOWS, f))) && !/RUSTUP_TOOLCHAIN/.test(read(join(WORKFLOWS, f))));
  assert.deepEqual(bad, [], 'set RUSTUP_TOOLCHAIN (`stable` for the garage image, the dated nightly for fuzzing) after dtolnay/rust-toolchain, or use setup-rust');
});

// The garage image has only `stable`: any step that reaches rustc before RUSTUP_TOOLCHAIN is set (build-jobs and job-isolation build
// ./dev, setup-rust, cargo, ./dev itself) makes rustup download the pinned version named by rust-toolchain.toml, on every run.
test('a job in the garage image sets RUSTUP_TOOLCHAIN for the whole job, or in a step before the first one that reaches rustc', () => {
  const reachesRustc = (st) =>
    /build-jobs|job-isolation|setup-rust|kept-clone|stable-workspace|app-gates|tauri-bundle|host-tools/.test(st.uses ?? '') ||
    /\bcargo\b|(^|[\s;&|])(\.\/)?dev(\s|$)|kit\.sh/.test(st.run ?? '');
  const sets = (st) => /RUSTUP_TOOLCHAIN=/.test(st.run ?? '');
  const bad = [];
  for (const f of readdirSync(WORKFLOWS).filter((x) => /\.ya?ml$/.test(x))) {
    const wf = loadWorkflow(f);
    for (const [id, j] of Object.entries(wf.jobs ?? {})) {
      const image = typeof j.container === 'string' ? j.container : j.container?.image ?? '';
      if (!/garage:/.test(image)) continue;
      if (j.env?.RUSTUP_TOOLCHAIN || wf.env?.RUSTUP_TOOLCHAIN) continue;
      const steps = stepsOf(j);
      const first = steps.findIndex(reachesRustc);
      if (first < 0) continue;
      const at = steps.findIndex(sets);
      if (at < 0 || at > first) bad.push(`${f}:${id}`);
    }
  }
  assert.deepEqual(bad, [], 'set RUSTUP_TOOLCHAIN in the job env (or in the first step) of these garage jobs');
});

test('a failed toolchain install fails the step with a message that names the cause, never a bare exit code', () => {
  const crashed = runToolchainStep({}, { installRc: 127 });
  assert.equal(crashed.status, 1, crashed.out);
  assert.match(crashed.out, /::error::rustup could not install the stable toolchain \(exit 127/);
  assert.match(crashed.out, /NTSTATUS/, 'on Windows, 127 is a crash of rustup, not a missing command');
  const failed = runToolchainStep({ RUNNER_OS: 'Linux' }, { installRc: 1 });
  assert.equal(failed.status, 1, failed.out);
  assert.match(failed.out, /::error::rustup could not install the stable toolchain \(exit 1\)/);
  assert.doesNotMatch(failed.out, /NTSTATUS/);
  // ER-26 (CI runs 8060, 8063): CI never uninstalls a toolchain (other jobs may be compiling with it); the error names the manual
  // repair, done with no jobs running.
  assert.doesNotMatch(failed.calls, /uninstall/);
  assert.match(failed.out, /with no jobs running, run 'rustup toolchain uninstall stable'/);
  assert.equal((failed.out.match(/::error::/g) ?? []).length, 1, 'one error line (ER-27)');
});

// docs/plans/ci-in-rust.md, step 1: setup-rust runs ./dev ci setup-rust, except on the release path until its own lane. A tag run
// or a run that never downloads the tool (release, rule 54 dispatch) keeps the shell steps; a job without the read credential
// builds ./dev from source. The Rust command's parity with these shell steps is tools/paddock-dev/tests/it/setup_rust.rs.
test('setup-rust uses ./dev only off the release path, and never a stored tool binary without the read credential', () => {
  const text = read(join(ACTIONS, 'setup-rust', 'action.yml'));
  const kit = text.slice(text.indexOf('- name: Implementation\n'), text.indexOf('- name: Compile cache and Tauri libraries'));
  assert.match(kit, /id: kit\n/);
  assert.match(kit, /conformance\/ci\/kit\.sh" which/, 'the choice is kit.sh\'s (the rule exists once: a tag run, PADDOCK_DEV_DOWNLOAD=0, no tool or rustc keep the shell steps)');
  const dev = text.slice(text.indexOf('- name: Compile cache and Tauri libraries'), text.indexOf('- name: Install sccache'));
  assert.match(dev, /if: steps\.kit\.outputs\.kit == 'dev'\n/);
  assert.match(dev, /then export PADDOCK_DEV_DOWNLOAD=0; fi\n(?:.*\n)*?\s+bash "\$\{\{ github\.action_path \}\}\/\.\.\/\.\.\/\.\.\/dev" ci setup-rust /);
  assert.match(dev, /if \[ -n "\$\{PADDOCK_DEV:-\}" \]; then\n\s+"\$PADDOCK_DEV" ci setup-rust /, 'the tool job-isolation pinned, not a second fetch');
  for (const step of ['Install sccache', 'sccache', 'Linux dependencies for Tauri']) {
    assert.match(text, new RegExp(`- name: ${step}\\n\\s+if: steps\\.kit\\.outputs\\.kit == 'shell'`), `${step}: only on the shell path`);
  }
  // The toolchain comes before the first ./dev of the action (./dev hashes and builds itself with it).
  assert.ok(text.indexOf('- name: Rust toolchain') < text.indexOf('- name: Compile cache and Tauri libraries'));
});

// Review of ci-in-rust step 1 (P1): ci.yml's wiki, throttle and crates jobs ran setup-rust's ./dev without the tag rule, so a rule 54
// dispatch could take a stored tool binary. Every job that uses the action from this repository carries the rule in its env.
test('every job that uses setup-rust sets the tag rule for ./dev (it runs ./dev ci setup-rust)', () => {
  const missing = [];
  let seen = 0;
  for (const file of readdirSync(WORKFLOWS).filter((f) => /\.ya?ml$/.test(f))) {
    for (const job of parseJobs(read(join(WORKFLOWS, file)))) {
      if (!/uses: \.\/(?:\.paddock\/)?\.gitea\/actions\/setup-rust\b/.test(job.text)) continue;
      seen++;
      if (!TAG_RULE.test(job.text.split('\n    steps:')[0])) missing.push(`${file}:${job.id}`);
    }
  }
  assert.ok(seen >= 15, `the jobs that use setup-rust are found (${seen})`);
  assert.deepEqual(missing, [], 'these jobs run setup-rust without PADDOCK_DEV_DOWNLOAD set by the tag rule in the job env');
  const kit = read(join(ACTIONS, 'setup-rust', 'action.yml'));
  assert.match(read(join(PADDOCK, 'conformance/ci/kit.sh')), /tools\/paddock-dev\/Cargo\.toml" \]; then echo "no tools\/paddock-dev in this checkout"[\s\S]*echo "shell \$why"/, 'a checkout without the tool (another repository) keeps the shell steps');
});

// docs/plans/ci-in-rust.md, WP-1: the build-jobs and job-isolation actions (and the path and port calls of workflows) run ./dev through
// conformance/ci/kit.sh, which keeps the shell on a tag run or when PADDOCK_DEV_DOWNLOAD=0. A workflow that runs on a tag has the
// tag rule in the env of every job that uses one of the three actions, so a rule 54 dispatch never takes a stored tool binary.
test('every job of a tag-triggered workflow that uses build-jobs, job-isolation or setup-rust sets the tag rule for ./dev', () => {
  const missing = [];
  let seen = 0;
  for (const file of readdirSync(WORKFLOWS).filter((f) => /\.ya?ml$/.test(f))) {
    const text = read(join(WORKFLOWS, file));
    if (!/^on:\n(?:(?:  .*)?\n)*?\s+tags:/m.test(text)) continue;
    for (const job of parseJobs(text)) {
      if (!/uses: \.\/(?:\.paddock\/)?\.gitea\/actions\/(?:build-jobs|job-isolation|setup-rust)\b/.test(job.text)) continue;
      seen++;
      if (!TAG_RULE.test(job.text.split('\n    steps:')[0])) missing.push(`${file}:${job.id}`);
    }
  }
  assert.ok(seen >= 10, `the jobs are found (${seen})`);
  assert.deepEqual(missing, [], 'these jobs run the kit without PADDOCK_DEV_DOWNLOAD set by the tag rule in the job env');
});

/** The workflows whose steps call conformance/ci/kit.sh, directly or through an action (followed through actions that use actions). */
export function kitCallers(actions, workflows) {
  const kit = new Set(Object.keys(actions).filter((n) => /kit\.sh/.test(actions[n].replace(/#.*$/gm, ''))));
  for (let grew = true; grew; ) {
    grew = false;
    for (const [n, text] of Object.entries(actions)) {
      if (!kit.has(n) && [...kit].some((k) => text.includes(`actions/${k}`))) {
        kit.add(n);
        grew = true;
      }
    }
  }
  return Object.entries(workflows)
    .filter(([, text]) => /kit\.sh/.test(text.replace(/#.*$/gm, '')) || [...kit].some((k) => new RegExp(`actions/${k}\\b`).test(text)))
    .map(([name]) => name);
}

// docs/plans/ci-in-rust.md, WP-1 review: the fallback switch (PADDOCK_CI_KIT=shell, a repository variable) only works if a step can
// see it. The workflow-level env hands the variable to every step of every job, including the steps of the composite actions.
test('every workflow with a step that calls kit.sh (directly or through an action) hands it ${{ vars.PADDOCK_CI_KIT }}', () => {
  const actions = Object.fromEntries(names.map((n) => [n, read(join(ACTIONS, n, 'action.yml'))]));
  const workflows = Object.fromEntries(readdirSync(WORKFLOWS).filter((f) => /\.ya?ml$/.test(f)).map((f) => [f, read(join(WORKFLOWS, f))]));
  const callers = kitCallers(actions, workflows);
  assert.ok(callers.length >= 10 && callers.includes('ci.yml') && callers.includes('debrief.yml'), `the callers are found (${callers})`);
  const missing = callers.filter((f) => !/^env:\n(?:(?:  .*)?\n)*?  PADDOCK_CI_KIT: \$\{\{ vars\.PADDOCK_CI_KIT \}\}/m.test(workflows[f]));
  assert.deepEqual(missing, [], 'these workflows lack `PADDOCK_CI_KIT: ${{ vars.PADDOCK_CI_KIT }}` in their top-level env');
});

test('the kit-caller finder follows actions that use actions and sees a workflow that only uses one', () => {
  const actions = { a: 'run: bash conformance/ci/kit.sh x', b: 'uses: ./.gitea/actions/a', c: 'run: echo' };
  const workflows = { 'x.yml': 'uses: ./.gitea/actions/b', 'y.yml': 'uses: ./.gitea/actions/c', 'z.yml': '# kit.sh in a comment only', 'w.yml': 'run: bash conformance/ci/kit.sh which' };
  assert.deepEqual(kitCallers(actions, workflows).sort(), ['w.yml', 'x.yml']);
});

test('setup-rust installs a pinned, checksum-verified sccache when the runner has none, for every supported OS and architecture', () => {
  const text = read(join(ACTIONS, 'setup-rust', 'action.yml'));
  const install = text.slice(text.indexOf('- name: Install sccache'), text.indexOf('- name: sccache\n'));
  assert.match(install, /command -v sccache[^\n]*exit 0/);
  assert.match(install, /VERSION=\d+\.\d+\.\d+/);
  for (const t of ['x86_64-unknown-linux-musl', 'aarch64-unknown-linux-musl', 'aarch64-apple-darwin', 'x86_64-pc-windows-msvc']) {
    assert.match(install, new RegExp(`T=${t};\\s+EXT=(tar\\.gz|zip);\\s+SUM=[0-9a-f]{64}`), `${t}: pinned with a SHA-256`);
  }
  assert.match(install, /checksum mismatch/);
  assert.match(install, /\$GITHUB_PATH/);
  assert.match(install, /RUNNER_TOOL_CACHE/);
});

test('the sccache-stats action prints the statistics and tolerates a missing sccache; every Rust job of Paddock CI uses both on every OS', () => {
  const stats = read(join(PADDOCK, 'conformance', 'ci', 'host', 'sccache-stats.sh'));
  assert.match(stats, /sccache --show-stats/);
  assert.match(stats, /command -v sccache/);
  assert.match(read(join(ACTIONS, 'sccache-stats', 'action.yml')), /kit\.sh" host sccache-stats/, 'through the kit shim (Rust, or this script on the release path)');
  const ci = read(join(WORKFLOWS, 'ci.yml'));
  // The jobs that build Rust, by name (a new job that builds Rust joins this list; a count would hide which one).
  const jobsUsing = (action) => {
    const found = [];
    let job = '';
    for (const line of ci.split('\n')) {
      const j = /^ {2}([a-z0-9-]+):\s*$/.exec(line);
      if (j) job = j[1];
      if (line.includes(`uses: ./.gitea/actions/${action}`)) found.push(job);
    }
    return found;
  };
  const rustJobs = ['paddock-dev', 'ui', 'e2e', 'e2e-webkit', 'conformance', 'tools', 'crates', 'crate', 'app', 'quick']; // quick: ./dev audit compare and the heavy tool; conformance: ./dev gates check (C100, ADR 0060)
  assert.deepEqual(jobsUsing('setup-rust'), rustJobs, 'setup-rust in every job that builds Rust');
  assert.deepEqual(jobsUsing('sccache-stats'), rustJobs, 'stats after each');
  assert.doesNotMatch(ci, /setup-rust\n\s+if: runner\.os/, 'no OS leg is left out');
  assert.doesNotMatch(ci, /dtolnay\/rust-toolchain/, 'one toolchain setup');
});

/** The first plain scalar in `text` (outside block scalars and comments) that a strict YAML parser (Gitea's go-yaml) rejects: `key: a: b`. */
export function strictPlainScalarProblem(text) {
  const lines = text.split('\n');
  let blockIndent = -1;
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (line.trim() === '') continue;
    const indent = line.length - line.trimStart().length;
    if (blockIndent >= 0) {
      if (indent > blockIndent) continue;
      blockIndent = -1;
    }
    if (line.trim().startsWith('#')) continue;
    const m = /^(\s*(?:- )*)([A-Za-z0-9_.-]+):(?:\s+(.*))?$/.exec(line);
    if (!m) continue;
    const value = (m[3] ?? '').trim();
    if (/^[|>][+-]?\d*(\s+#.*)?$/.test(value)) {
      blockIndent = indent + m[1].trimStart().length; // the block's lines are indented deeper than the key itself
      continue;
    }
    if (value === '' || /^["'[{&*!%@`]/.test(value)) continue;
    if (/:(\s|$)/.test(value)) return `line ${i + 1}: unquoted ": " in a plain value (quote it): ${line.trim().slice(0, 100)}`;
  }
  return null;
}

test('every action and workflow parses under a strict YAML reader (no ": " inside an unquoted value)', () => {
  const files = [
    ...names.map((n) => join(ACTIONS, n, 'action.yml')),
    ...readdirSync(WORKFLOWS).filter((f) => /\.ya?ml$/.test(f)).map((f) => join(WORKFLOWS, f)),
  ];
  assert.ok(files.length >= 20);
  for (const f of files) assert.equal(strictPlainScalarProblem(read(f)), null, f);
});

test('the strict reader check catches the sccache-stats mistake and leaves block scalars alone', () => {
  assert.match(strictPlainScalarProblem('name: x\ndescription: use `if: always()` here\n'), /line 2/);
  assert.equal(strictPlainScalarProblem('description: "use `if: always()` here"\n'), null);
  assert.equal(strictPlainScalarProblem('steps:\n  - run: |\n      echo "a: b"\n      x: y\n  - name: n\n'), null);
  assert.equal(strictPlainScalarProblem('on:\n  push:\nenv:\n  A: https://x/y\n'), null);
});

// sccache puts every CARGO_* variable into its cache key. The host runners' build folder differs per checkout, so CARGO_TARGET_DIR
// alone made every key unique (2% hits on macOS, 0% on Windows, 95-99% in containers). Run the real step with a shim sccache.
function runSccacheStep(env, shim = 'true') {
  const dir = makeTempDir('paddock-sccache-');
  const action = join(ACTIONS, 'setup-rust');
  const text = read(join(action, 'action.yml'));
  const at = text.indexOf('- name: sccache\n');
  const block = text.slice(at, text.indexOf('- name: Linux dependencies', at));
  const body = block.slice(block.indexOf('run: |\n') + 'run: |\n'.length).split('\n').map((l) => l.slice(8)).join('\n');
  mkdirSync(join(dir, 'bin'));
  writeFileSync(join(dir, 'bin', 'sccache'), `#!/bin/sh\n[ "$1" = --version ] && echo sccache 0.22.0\n${shim}\nexit 0\n`);
  chmodSync(join(dir, 'bin', 'sccache'), 0o755);
  writeFileSync(join(dir, 'step.sh'), body.replaceAll('${{ github.action_path }}', action));
  const ghEnv = join(dir, 'github-env');
  writeFileSync(ghEnv, '');
  const r = spawnSync('bash', ['-e', '-o', 'pipefail', join(dir, 'step.sh')], {
    env: { PATH: `${join(dir, 'bin')}:/usr/bin:/bin`, HOME: dir, RUNNER_OS: 'macOS', PADDOCK_CI_SLOT: 's1', GITHUB_ENV: ghEnv, BACKEND: 'auto', REDIS_ENDPOINT: '', REDIS_DB: '', ACTION_DIR: action, ...env },
    encoding: 'utf8',
  });
  assert.equal(r.status, 0, r.stderr + r.stdout);
  const written = readFileSync(ghEnv, 'utf8');
  return shim === 'true' ? written : { env: written, stdout: r.stdout };
}

// Run 6365: a `rustc-wrapper.cmd` between cargo and sccache broke every Windows build ("The command line is too long" for
// windows-sys): Windows starts a .cmd through cmd.exe, whose command line is 8191 characters at most.
test('no script sits between cargo and rustc: RUSTC_WRAPPER is sccache itself, whatever build folder the job has', () => {
  for (const env of [{}, { CARGO_TARGET_DIR: '/work/abc/.paddock-ci-target' }, { CARGO_BUILD_TARGET_DIR: '/x' }]) {
    assert.match(runSccacheStep(env), /^RUSTC_WRAPPER=sccache$/m, JSON.stringify(env));
  }
  const scripts = [];
  const walk = (dir) => {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      if (e.isDirectory()) walk(join(dir, e.name));
      else if (/\.(cmd|bat)$/i.test(e.name)) scripts.push(join(dir, e.name));
    }
  };
  walk(ACTIONS);
  assert.deepEqual(scripts, [], 'no cmd.exe script in the shared actions');
  const files = [...names.map((n) => join(ACTIONS, n, 'action.yml')), ...readdirSync(WORKFLOWS).filter((f) => /\.ya?ml$/.test(f)).map((f) => join(WORKFLOWS, f))];
  for (const f of files) {
    // sccache itself, the action's $WRAPPER, or an expression that picks sccache or nothing (`${{ ... && 'sccache' || '' }}`).
    for (const m of read(f).matchAll(/RUSTC_WRAPPER\s*[=:]\s*("?)(\$\{\{[^}]*\}\}|[^"\s>]*)/g)) {
      const v = m[2];
      const expr = /^\$\{\{/.test(v) && [...v.matchAll(/'([^']*)'/g)].every((q) => /^(sccache|ubuntu-latest|macos-latest|windows-latest)?$/.test(q[1]));
      assert.ok(expr || /^(sccache|\$WRAPPER)?$/.test(v), `${f}: RUSTC_WRAPPER=${v}; a wrapper script fails on Windows`);
    }
  }
});

// Run 8027 (job 37099): cargo 1.100's build-dir layout passes one `-L dependency=` per indirect dependency (313 for spotter_app_lib,
// about 38,000 characters); cargo falls back to an @argfile, but sccache 0.19 expands it and starts rustc with the whole command line,
// over CreateProcessW's 32,767 characters (os error 206, mozilla/sccache#2787). With the wrapper, Windows keeps cargo's legacy layout.
test('on Windows the sccache wrapper comes with cargo\'s legacy build-dir layout, elsewhere not', () => {
  const opt = /^__CARGO_TEMPORARY_BUILD_DIR_NEW_LAYOUT_OPT_OUT=1$/m;
  const redis = { BACKEND: 'redis', REDIS_ENDPOINT: 'redis://127.0.0.1:1' };
  const win = runSccacheStep({ ...redis, RUNNER_OS: 'Windows' });
  assert.match(win, /^RUSTC_WRAPPER=sccache$/m, win);
  assert.match(win, opt, win);
  const mac = runSccacheStep(redis);
  assert.doesNotMatch(mac, opt, mac);
  assert.match(mac, /^RUSTC_WRAPPER=sccache$/m, mac);
});

// The reminder for the workaround above, tied to its cause: a bump of the pinned sccache (Windows installs it through setup-rust, in
// the shell step and in `./dev ci setup-rust`) must decide whether the opt-out can go.
// Checked for 0.22.0 (decision 826 of 2026-12-20): the release notes of 0.21.0 and 0.22.0 name no change to response files, so the opt-out stays.
test('the sccache pin is still the release that expands cargo\'s @argfile (LEGACY_BUILD_DIR_LAYOUT)', () => {
  const shell = read(join(ACTIONS, 'setup-rust', 'action.yml')).match(/^\s*VERSION=(\S+)$/m)?.[1];
  const rust = read(join(PADDOCK, 'tools', 'paddock-dev', 'src', 'ci_setup_rust.rs')).match(/pub const SCCACHE_VERSION: &str = "([^"]+)";/)?.[1];
  for (const pin of [shell, rust]) {
    assert.equal(
      pin,
      '0.22.0',
      'sccache was bumped: check whether it now passes a response file through (mozilla/sccache#2787), then remove LEGACY_BUILD_DIR_LAYOUT or update this pin.',
    );
  }
});

/**
 * `text` followed by the text of every local composite action it uses (one level): a job that runs its steps through an action (the
 * `bundle-app` action's build folder, job temp folder and tool build) is judged on those steps too, so the rules below keep guarding
 * them where they moved to. Rules about the ORDER of a job's own steps (Git bash first on Windows) read the job, not this.
 */
function withLocalActions(text) {
  let out = text;
  for (const m of text.matchAll(/uses: \.\/\.gitea\/actions\/([A-Za-z0-9_-]+)/g)) {
    const f = join(PADDOCK, '.gitea', 'actions', m[1], 'action.yml');
    if (existsSync(f)) out += `\n${readFileSync(f, 'utf8')}`;
  }
  return out;
}

// One mechanism sets a job's build folder in every workflow: the shared build-folder action, which writes it to the Cargo
// workspace's .cargo/ci.toml (a kept folder on a host, target/ in a container). CARGO_TARGET_DIR would put it in sccache's
// key (every CARGO_* variable is hashed), a --config flag does not reach `tauri build`, and app copies drift (rule 43).
test('every job that builds Rust on a host sets its build folder with the build-folder action, in a stable checkout', () => {
  const uses = [];
  // Still on CARGO_TARGET_DIR, to move next: the release workflows of the reference apps. No other workflow may join them.
  const notYet = ['shell-demo-release.yml', 'workbench-demo-release.yml'];
  for (const file of readdirSync(WORKFLOWS).filter((x) => /\.ya?ml$/.test(x))) {
    const text = read(join(WORKFLOWS, file));
    const body = text.split('\n').filter((l) => !/^\s*#/.test(l)).join('\n');
    if (notYet.includes(file)) {
      // The release workflows run the build through the `bundle-app` action: its steps are where CARGO_TARGET_DIR is set now.
      assert.match(withLocalActions(body), /CARGO_TARGET_DIR/, `${file} moved onto the build-folder action: take it off the not-yet list`);
      continue;
    }
    assert.doesNotMatch(body, /PADDOCK_CARGO_TARGET|build\.target-dir|CARGO_(BUILD_)?TARGET_DIR\s*[=:]/, `${file}: the build folder is the build-folder action's, never a flag or a CARGO_* variable`);
    assert.doesNotMatch(body, /scripts\/ci\/build-folder\.sh/, `${file}: the shared action, not an app's copy`);
    for (const job of parseJobs(text)) {
      // app-release.yml reaches the kit through its .paddock checkout.
      const at = job.text.search(/uses: \.\/(?:\.paddock\/)?\.gitea\/actions\/build-folder/);
      if (at < 0) continue;
      const sw = job.text.search(/uses: \.\/(?:\.paddock\/)?\.gitea\/actions\/(?:stable-workspace|kept-clone)/);
      assert.ok(sw >= 0 && sw < at, `${file} ${job.id}: the stable checkout path before the build folder`);
      const ws = /workspace: \$\{\{ env\.PADDOCK_WORKSPACE \|\| github\.workspace \}\}\/([^\n]+)\n\s+name: (\S+)/.exec(job.text.slice(at));
      assert.ok(ws, `${file} ${job.id}: the workspace in the stable checkout, and a folder name`);
      uses.push(`${file}:${job.id}`);
      // The kit's jobs (ci.yml's app leg, app-release.yml) take the folder from an input or the matrix: build-folder.sh
      // checks the include at run time, and the app tests below check every app that lists a host OS.
      if (ws[1].startsWith('${{')) continue;
      const conf = read(join(PADDOCK, ws[1], '.cargo', 'config.toml'));
      assert.match(conf, /^include = \[.*\{ path = "ci\.toml", optional = true \}\]$/m, `${ws[1]}: .cargo/config.toml includes the job's ci.toml`);
      const ignored = spawnSync('git', ['check-ignore', '-q', join(ws[1], '.cargo', 'ci.toml')], { cwd: PADDOCK });
      assert.equal(ignored.status, 0, `${ws[1]}/.cargo/ci.toml is git-ignored`);
    }
  }
  for (const want of ['ci.yml:crate', 'ci.yml:app', 'app-release.yml:bundle', 'debrief.yml:rust-test-macos', 'debrief.yml:tauri-smoke', 'debrief.yml:bundle']) {
    assert.ok(uses.includes(want), `${want} sets its build folder with the action (found: ${uses.join(', ')})`);
  }
  const copies = spawnSync('git', ['ls-files', 'apps/*/scripts/ci/build-folder.sh'], { cwd: PADDOCK, encoding: 'utf8' });
  assert.equal(copies.stdout.trim(), '', 'no app keeps its own copy of the build-folder script (rule 43)');
});

// nextest writes its store (and its junit.xml) under the workspace's own target/nextest whatever the build folder is (docs/lessons.md:420; runs
// 11291, 11378, 11415 on Windows), so no workflow reads `$PADDOCK_BUILD_FOLDER/nextest`: every reader of a report goes through `ci test-results`
// (results_find knows both places). Seen twice (run-test's artifact step, ci.yml's keep comment).
const buildFolderNextest = (text) =>
  text
    .split('\n')
    .filter((l) => !/^\s*#/.test(l))
    .filter((l) => /(?:BUILD_FOLDER|build[- ]folder)[^\s/]*\/nextest\b/.test(l));

test('no workflow reads a nextest report from the build folder by path: ci test-results is the one reader', () => {
  // Positive control: the step run-test.yml had before run 11378 is found.
  assert.equal(buildFolderNextest('junit="${PADDOCK_BUILD_FOLDER:-}/nextest/ci/junit.xml"').length, 1);
  assert.equal(buildFolderNextest('# <build folder>/nextest/ci/junit.xml is a comment').length, 0);
  const files = readdirSync(WORKFLOWS).filter((x) => /\.ya?ml$/.test(x)).map((x) => join(WORKFLOWS, x));
  const actions = join(PADDOCK, '.gitea', 'actions');
  for (const a of readdirSync(actions, { withFileTypes: true })) if (a.isDirectory()) files.push(join(actions, a.name, 'action.yml'));
  for (const f of files) {
    const text = read(f);
    assert.deepEqual(buildFolderNextest(text), [], `${f}: a nextest path under the build folder; read reports through \`./dev ci test-results\``);
  }
});

// Run 6365: after stable-workspace linked the macOS work folder, `node <work folder>/.../install-test-browser.mjs` exited 0 and
// printed nothing. Node gives the main module's import.meta.url its real path, so `import.meta.url === pathToFileURL(argv[1])`
// was false and main() never ran; the real-browser test then failed with "CHROMIUM_TEST_PATH names no Chrome for Testing".
test('the test-browser installer runs, prints and exports the browser when it is started through a linked folder', () => {
  const root = makeTempDir('paddock-linked-');
  symlinkSync(PADDOCK, join(root, 'work'), 'dir');
  const dir = join(root, 'browser');
  const id = platformId();
  const exe = executableIn(dir, id);
  mkdirSync(dirname(exe), { recursive: true });
  writeFileSync(exe, '');
  writeFileSync(join(dir, '.pinned-version'), '1.2.3');
  writeFileSync(join(root, 'pin.json'), JSON.stringify({ version: '1.2.3', base: 'https://example.invalid', sums: { [id]: 'a'.repeat(64) } }));
  const ghEnv = join(root, 'github-env');
  writeFileSync(ghEnv, '');
  // The path as the action builds it: through the link and with `..` segments.
  const script = join(root, 'work', '.gitea', 'actions', 'install-test-browser', '..', '..', '..', 'conformance', 'ci', 'install-test-browser.mjs');
  const r = spawnSync(process.execPath, [script, '--pin', join(root, 'pin.json'), '--dir', dir, '--env-prefix', 'PADDOCK'], {
    env: { PATH: process.env.PATH, GITHUB_ENV: ghEnv },
    encoding: 'utf8',
  });
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, new RegExp(`^CHROMIUM_TEST_PATH=${exe.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}$`, 'm'));
  assert.match(read(ghEnv), /^CHROMIUM_TEST_PATH=.+\nPADDOCK_REQUIRE_TEST_BROWSER=1\n$/);
});

test('install-test-browser fails when the installer printed no CHROMIUM_TEST_PATH', () => {
  const text = read(join(ACTIONS, 'install-test-browser', 'action.yml'));
  const body = text.slice(text.indexOf('run: |\n') + 'run: |\n'.length).split('\n').map((l) => l.slice(8)).join('\n');
  const root = makeTempDir('paddock-itb-');
  mkdirSync(join(root, 'bin'));
  const run = (out) => {
    writeFileSync(join(root, 'bin', 'node'), `#!/bin/sh\n${out}\nexit 0\n`);
    chmodSync(join(root, 'bin', 'node'), 0o755);
    writeFileSync(join(root, 'step.sh'), body);
    return spawnSync('bash', ['-e', '-o', 'pipefail', join(root, 'step.sh')], {
      env: { PATH: `${join(root, 'bin')}:/usr/bin:/bin`, CATALOGUE: 'c.toml', PIN: '', RUST_SOURCE: '', PREFIX: 'PADDOCK', DIR: '/d', INSTALLER: '/i.mjs' },
      encoding: 'utf8',
    });
  };
  const silent = run('true');
  assert.notEqual(silent.status, 0, 'an installer that printed nothing fails the step');
  assert.match(silent.stdout, /::error::install-test-browser printed no CHROMIUM_TEST_PATH/);
  const ok = run('echo CHROMIUM_TEST_PATH=/b/chrome; echo PADDOCK_REQUIRE_TEST_BROWSER=1');
  assert.equal(ok.status, 0, ok.stdout + ok.stderr);
  assert.match(ok.stdout, /^CHROMIUM_TEST_PATH=\/b\/chrome$/m, 'the installer output is shown');
});

// The same mistake in any script: an entry point compared without resolving links does nothing when it is reached through one
// (a linked work folder, node_modules). Every script decides with isMain.
test('every Node script decides it is the main module with isMain, which resolves links', () => {
  const listed = spawnSync('git', ['ls-files', '*.mjs', '*.js'], { cwd: PADDOCK, encoding: 'utf8' });
  assert.equal(listed.status, 0, listed.stderr);
  // Paddock's own scripts, the demos' and Debrief's (its host jobs run from a linked checkout); another app's (apps/<app>/)
  // follow the rule when they move onto the shared scripts.
  const files = listed.stdout.split('\n').filter((f) => f && !f.includes('node_modules/') && !/^apps\/(?!shell-demo\/|workbench-demo\/|debrief\/)/.test(f));
  assert.ok(files.length > 50, `${files.length} scripts`);
  const naive = /import\.meta\.url\s*===|===\s*import\.meta\.url|fileURLToPath\(import\.meta\.url\)\s*===|===\s*fileURLToPath\(import\.meta\.url\)(?!\))|pathToFileURL\(process\.argv\[1\]/;
  const bad = files.filter((f) => naive.test(read(join(PADDOCK, f))) && !f.endsWith('ci-actions.test.mjs'));
  assert.deepEqual(bad, [], 'compare real paths: isMain(import.meta.url) from conformance/src/util/is-main.mjs');
  const root = makeTempDir('paddock-ismain-');
  writeFileSync(join(root, 'a.mjs'), '');
  symlinkSync(join(root, 'a.mjs'), join(root, 'b.mjs'));
  const url = pathToFileURL(realpathSync(join(root, 'a.mjs'))).href;
  assert.equal(isMain(url, join(root, 'b.mjs')), true, 'through a link');
  assert.equal(isMain(url, join(root, 'x', '..', 'a.mjs')), true, 'with .. segments');
  assert.equal(isMain(url, join(root, 'missing.mjs')), false);
  assert.equal(isMain(url, undefined), false);
  assert.equal(isMain(url, ''), false);
});

/** The step's command, arguments and options: for `spawnSync`, and for the one test that runs it beside others with `spawn`. */
function stableWorkspaceCommand(os, root, over = {}) {
  // The shell copy of the step (conformance/ci/host/stable-workspace.sh); the Rust command is held equal to it by tests/it/host_steps.rs.
  const script = join(PADDOCK, 'conformance', 'ci', 'host', 'stable-workspace.sh');
  return ['bash', ['-e', '-o', 'pipefail', script], {
    env: { PATH: '/usr/bin:/bin', HOME: join(root, 'home'), RUNNER_OS: os, PADDOCK_CI_SLOT: 's1', GITHUB_WORKSPACE: join(root, 'work', 'abc', 'hostexecutor'), GITHUB_ENV: join(root, 'github-env'), NAME: 'decryp7/paddock-crate', ...over },
    encoding: 'utf8',
    cwd: join(root, 'work', 'abc', 'hostexecutor'),
  }];
}

function runStableWorkspace(os, root, over) {
  return spawnSync(...stableWorkspaceCommand(os, root, over));
}

function stableFixture() {
  const root = realpathSync(makeTempDir('paddock-stable-'));
  mkdirSync(join(root, 'home'));
  mkdirSync(join(root, 'work', 'abc', 'hostexecutor'), { recursive: true });
  writeFileSync(join(root, 'work', 'abc', 'hostexecutor', 'Cargo.toml'), 'x');
  return root;
}

test('stable-workspace gives every run of a host job the same physical checkout path, however the runner named the work folder', () => {
  const root = stableFixture();
  const r = runStableWorkspace('macOS', root);
  assert.equal(r.status, 0, r.stderr);
  const link = join(root, 'work', 'abc', 'hostexecutor');
  const stable = join(root, 'home', '.paddock-ci', 'src', 'decryp7_paddock-crate-s1');
  assert.ok(lstatSync(link).isSymbolicLink());
  assert.equal(realpathSync(link), stable, 'the old path resolves to the stable folder (what cargo and rustc see as their working folder)');
  assert.equal(readFileSync(join(link, 'Cargo.toml'), 'utf8'), 'x');
  assert.match(readFileSync(join(root, 'github-env'), 'utf8'), new RegExp(`^PADDOCK_WORKSPACE=${stable}$`, 'm'), 'later steps build from the stable folder');
  assert.equal(runStableWorkspace('macOS', root).status, 0, 'a second run on the linked workspace is a no-op');
  // The next job: a new hashed work folder with a fresh checkout replaces the previous stable folder.
  mkdirSync(join(root, 'work', 'def', 'hostexecutor'), { recursive: true });
  writeFileSync(join(root, 'work', 'def', 'hostexecutor', 'Cargo.toml'), 'y');
  const again = runStableWorkspace('macOS', root, { GITHUB_WORKSPACE: join(root, 'work', 'def', 'hostexecutor') });
  assert.equal(again.status, 0, again.stderr);
  assert.equal(realpathSync(join(root, 'work', 'def', 'hostexecutor')), stable, 'same physical path as the job before');
  assert.equal(readFileSync(join(stable, 'Cargo.toml'), 'utf8'), 'y');
  // A concurrent job of the same name holds another slot: its own stable folder, never this one.
  mkdirSync(join(root, 'work', 'ghi', 'hostexecutor'), { recursive: true });
  writeFileSync(join(root, 'work', 'ghi', 'hostexecutor', 'Cargo.toml'), 'z');
  const other = runStableWorkspace('macOS', root, { GITHUB_WORKSPACE: join(root, 'work', 'ghi', 'hostexecutor'), PADDOCK_CI_SLOT: 's2' });
  assert.equal(other.status, 0, other.stderr);
  assert.equal(realpathSync(join(root, 'work', 'ghi', 'hostexecutor')), join(root, 'home', '.paddock-ci', 'src', 'decryp7_paddock-crate-s2'));
  assert.equal(readFileSync(join(stable, 'Cargo.toml'), 'utf8'), 'y', 'the first slot\'s checkout is untouched');
});

test('stable-workspace keeps a clone at the stable path at the checkout\'s commit where the work folder cannot move (Windows)', () => {
  const root = stableFixture();
  const ws = join(root, 'work', 'abc', 'hostexecutor');
  const git = (cwd, ...args) => {
    const r = spawnSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@t', '-c', 'init.defaultBranch=main', ...args], { cwd, encoding: 'utf8', env: { PATH: '/usr/bin:/bin', HOME: join(root, 'home') } });
    assert.equal(r.status, 0, r.stderr);
    return r.stdout.trim();
  };
  git(ws, 'init', '-q');
  git(ws, 'add', 'Cargo.toml');
  git(ws, 'commit', '-qm', 'one');
  // `mv` fails as it does on the Windows runner, which keeps a handle on the work folder.
  const bin = join(root, 'bin');
  mkdirSync(bin);
  writeFileSync(join(bin, 'mv'), '#!/bin/sh\necho "Device or resource busy" >&2\nexit 1\n', { mode: 0o755 });
  const run = () => runStableWorkspace('macOS', root, { PATH: `${bin}:/usr/bin:/bin` });
  const stable = join(root, 'home', '.paddock-ci', 'src', 'decryp7_paddock-crate-s1');
  const r = run();
  assert.equal(r.status, 0, r.stderr);
  assert.ok(!lstatSync(ws).isSymbolicLink(), 'the checkout stays where it was');
  assert.equal(readFileSync(join(stable, 'Cargo.toml'), 'utf8'), 'x');
  assert.equal(git(stable, 'rev-parse', 'HEAD'), git(ws, 'rev-parse', 'HEAD'));
  assert.match(readFileSync(join(root, 'github-env'), 'utf8'), new RegExp(`^PADDOCK_WORKSPACE=${stable}$`, 'm'));
  // The next run: a new commit, and a file the last build left in the clone is gone.
  writeFileSync(join(ws, 'Cargo.toml'), 'y');
  git(ws, 'commit', '-qam', 'two');
  writeFileSync(join(stable, 'left-over.rs'), '');
  assert.equal(run().status, 0);
  assert.equal(readFileSync(join(stable, 'Cargo.toml'), 'utf8'), 'y');
  assert.equal(git(stable, 'rev-parse', 'HEAD'), git(ws, 'rev-parse', 'HEAD'));
  assert.ok(!existsSync(join(stable, 'left-over.rs')));
});

// Runs 7706 to 7761 (d7-mac-mini, work folder on the internal disk, CI home on d7): `mv` across volumes copies the whole
// checkout, which took 7 to 293 s and nine times hit the 300 s bound, failing the job. On the runners whose work folder is on
// the CI home's volume the move took 0 to 4 s.
test('stable-workspace never copies the checkout to another volume: it says why and builds in place', () => {
  const root = stableFixture();
  const bin = join(root, 'bin');
  mkdirSync(bin);
  // The work folder and the CI home on two volumes (stat's device number; both the GNU and the BSD form end in the path).
  writeFileSync(join(bin, 'stat'), '#!/bin/sh\nfor a; do p="$a"; done\ncase "$p" in */work/*) echo 16777230 ;; *) echo 16777245 ;; esac\n', { mode: 0o755 });
  writeFileSync(join(bin, 'mv'), '#!/bin/sh\necho "mv must not run" >&2\nexit 1\n', { mode: 0o755 });
  writeFileSync(join(bin, 'git'), '#!/bin/sh\necho "git must not run" >&2\nexit 1\n', { mode: 0o755 });
  const r = runStableWorkspace('macOS', root, { PATH: `${bin}:/usr/bin:/bin` });
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /::warning::stable-workspace: the work folder .* is on another volume than .*decryp7_paddock-crate-s1/);
  assert.match(r.stdout, /host\.workdir_parent/, 'the warning names the runner setting that fixes it (host mode, not container)');
  assert.doesNotMatch(r.stdout + r.stderr, /must not run/);
  assert.ok(!lstatSync(join(root, 'work', 'abc', 'hostexecutor')).isSymbolicLink(), 'the checkout stays where it was');
  assert.ok(!existsSync(join(root, 'github-env')) || !/PADDOCK_WORKSPACE/.test(readFileSync(join(root, 'github-env'), 'utf8')), 'later steps build in the work folder');
});

// Review of c2179dba0: when stat cannot read either folder, both device numbers are empty and compared equal, so the step
// went on to `mv`. A volume that cannot be read is unknown: build in place, never risk the copy.
test('stable-workspace builds in place when it cannot tell the volumes', () => {
  const root = stableFixture();
  const bin = join(root, 'bin');
  mkdirSync(bin);
  writeFileSync(join(bin, 'stat'), '#!/bin/sh\necho "stat: not available here" >&2\nexit 1\n', { mode: 0o755 });
  writeFileSync(join(bin, 'mv'), '#!/bin/sh\necho "mv must not run" >&2\nexit 1\n', { mode: 0o755 });
  writeFileSync(join(bin, 'git'), '#!/bin/sh\necho "git must not run" >&2\nexit 1\n', { mode: 0o755 });
  const r = runStableWorkspace('macOS', root, { PATH: `${bin}:/usr/bin:/bin` });
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /::warning::stable-workspace: .*could not be read/);
  assert.doesNotMatch(r.stdout + r.stderr, /must not run/);
  assert.ok(!lstatSync(join(root, 'work', 'abc', 'hostexecutor')).isSymbolicLink(), 'the checkout stays where it was');
});

test('stable-workspace logs the duration of the phases of a successful move', () => {
  const root = stableFixture();
  const r = runStableWorkspace('macOS', root);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /stable-workspace: move the checkout to .*: done in \d+ s/);
  assert.match(r.stdout, /stable-workspace: link .* to .*: done in \d+ s/);
});

test('stable-workspace leaves Linux containers alone and never fails a job it cannot help', () => {
  const root = stableFixture();
  assert.equal(runStableWorkspace('Linux', root).status, 0);
  assert.ok(!lstatSync(join(root, 'work', 'abc', 'hostexecutor')).isSymbolicLink());
  // The stable root cannot be created (a file is in the way), or the job holds no slot: warn and build in place.
  mkdirSync(join(root, 'blocked'));
  writeFileSync(join(root, 'blocked', 'src'), '');
  const r = runStableWorkspace('macOS', root, { PADDOCK_CI_HOME: join(root, 'blocked') });
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /::warning::stable-workspace: /);
  const noSlot = runStableWorkspace('macOS', root, { PADDOCK_CI_SLOT: '' });
  assert.equal(noSlot.status, 0, noSlot.stderr);
  assert.match(noSlot.stdout, /::warning::stable-workspace: no kept folder of this job's slot/);
  assert.ok(!existsSync(join(root, 'github-env')) || !/PADDOCK_WORKSPACE/.test(readFileSync(join(root, 'github-env'), 'utf8')), 'later steps build in the work folder');
  assert.ok(!lstatSync(join(root, 'work', 'abc', 'hostexecutor')).isSymbolicLink(), 'the checkout stays where it was');
  assert.equal(readFileSync(join(root, 'work', 'abc', 'hostexecutor', 'Cargo.toml'), 'utf8'), 'x');
});

test('CI moves the checkout to a stable path on the host runners only, after Git bash is on PATH on Windows', () => {
  const ci = read(join(WORKFLOWS, 'ci.yml'));
  const jobs = parseJobs(ci).filter((j) => j.text.includes('uses: ./.gitea/actions/kept-clone'));
  assert.deepEqual(jobs.map((j) => j.id), ['paddock-dev', 'crate', 'app'], 'the developer tool (first: the longest job, 2026-11-25), the crate job and the apps\' host legs');
  for (const job of jobs) {
    const at = job.text.indexOf('uses: ./.gitea/actions/kept-clone');
    assert.match(job.text.slice(at, at + 160), /\n\s+if: runner\.os != 'Linux'/, `${job.id}: host runners only; on Windows \`shell: bash\` before Git bash is on PATH resolves to WSL`);
    const gitBash = job.text.indexOf('Git bash on PATH');
    assert.ok(gitBash > 0 && gitBash < at, `${job.id}: Git bash is on PATH before any later step needs bash`);
    assert.equal(job.text.split('uses: ./.gitea/actions/kept-clone').length - 1, 1);
  }
});

test('the test browser of a host job lives in a kept folder of its job slot, outside the checkout that stable-workspace moves', () => {
  const ci = read(join(WORKFLOWS, 'ci.yml'));
  const dirs = [...ci.matchAll(/PADDOCK_TEST_BROWSER_DIR=(\S+)/g)].map((m) => m[1]);
  assert.equal(dirs.length, 2, 'the crate job\'s and the app leg\'s own (per app)');
  for (const d of dirs) assert.equal(d, '$dir"', 'the folder job-isolation.sh gives');
  assert.equal([...ci.matchAll(/dir="\$\(bash conformance\/ci\/kit\.sh isolation path browser (paddock|"\$APP")\)"/g)].length, 2, 'the kept folder `browser` of the job slot');
  assert.ok(ci.indexOf('PADDOCK_TEST_BROWSER_DIR') < ci.indexOf('uses: ./.gitea/actions/install-test-browser'), 'the folder is chosen before the browser is installed');
});

test('the WebKit job runs on Linux in the CI image when the planner says so (a v* tag, the nightly, the webkit input) and runs the three WebKit projects', () => {
  const ci = read(join(WORKFLOWS, 'ci.yml'));
  const on = ci.match(/^on:\n((?:[ \t]+.*\n|\n)+)/m)?.[1] ?? '';
  assert.match(on, /push:\n\s+branches: \[main\]\n\s+tags: \["v\*"\]/, 'a push is only main or a v* tag');
  const job = ci.match(/^  e2e-webkit:\n((?:    .*\n|\n)+)/m)?.[1] ?? '';
  assert.notEqual(job, '', 'the e2e-webkit job exists');
  // The CI Mac is a LaunchDaemon with no window server (ADR 0120, user decision 2026-11-25), where Playwright's WebKit cannot
  // register with WindowServer: the job runs Playwright's WebKit on Linux, in the image that bakes it in.
  assert.match(job, /^    runs-on: ubuntu-latest$/m);
  assert.match(job, /^      image: dev\.decryptology\.net\/decryp7\/paddock-ci:v\d+$/m);
  assert.doesNotMatch(job, /macos|caffeinate/);
  // One expression for WebKit (ADR 0113): the planner's `webkit` output (plan_ci::wants_webkit: a tag, the nightly, the webkit input),
  // which the scope the run declares also reads. The workflow keeps no second condition that could drift from it. The Chromium reference
  // job reads the same value (user, 2026-11-24: the reference apps' browser jobs are the nightly's, never a branch's or a train's).
  for (const id of ['e2e-webkit', 'e2e']) {
    const block = ci.match(new RegExp(`^  ${id}:\\n((?:    .*\\n|\\n)+)`, 'm'))?.[1] ?? '';
    const cond = block.match(/^    if: (.*)$/m)?.[1] ?? '';
    assert.match(cond, /needs\.plan\.outputs\.webkit == 'true'/, `${id}: the planner decides whether it runs`);
    assert.doesNotMatch(cond, /pull_request|inputs\.webkit|github\.ref/);
  }
  for (const project of ['gallery-webkit', 'shell-demo-webkit', 'workbench-demo-webkit']) assert.match(job, new RegExp(`--project=${project}`));
  assert.match(job, /PADDOCK_WEBKIT: "1"/, 'the projects exist only with PADDOCK_WEBKIT');
});

test('the nextest ci profile has no time limit of its own: every test has the default profile\'s one guard (C114; user decision 693)', () => {
  const text = read(join(PADDOCK, 'crates', '.config', 'nextest.toml'));
  const ci = text.slice(text.indexOf('[profile.ci]\n') + '[profile.ci]\n'.length);
  assert.doesNotMatch(ci.slice(0, ci.search(/^\[/m)), /^slow-timeout/m, 'the ci profile inherits the one guard');
  assert.match(text, /^\[profile\.default\]\n(?:#.*\n)*slow-timeout = \{ period = "60s", terminate-after = 15 \}$/m, 'SLOW at 60 s, stopped at 15 minutes');
});

test('the shared UI Playwright config never retries a test (rule 5: a flaky test is fixed, not retried)', () => {
  const text = read(join(PADDOCK, 'ui', 'playwright.config.ts'));
  const retries = [...text.matchAll(/^\s*retries:\s*(.+?),?$/gm)].map((m) => m[1]);
  assert.deepEqual(retries, ['0'], 'every retries setting is 0, also on CI');
});

test('paddock-dev has the same nextest ci profile as the crates, with no time limit of its own', () => {
  const text = read(join(PADDOCK, 'tools', 'paddock-dev', '.config', 'nextest.toml'));
  const ci = text.slice(text.indexOf('[profile.ci]\n') + '[profile.ci]\n'.length);
  const own = ci.slice(0, ci.search(/^\[/m));
  assert.doesNotMatch(own, /^slow-timeout/m, 'the ci profile inherits the one guard (C114)');
  assert.match(own, /^retries = 1$/m, 'one retry only (ER-12)');
  assert.match(own, /^flaky-result = "fail"$/m, 'a test that needed its retry still fails the run (ER-12)');
  assert.match(text, /\[profile\.ci\.junit\]/);
});

/** Runs host-tools' script with a PATH of shims; `nextest` is the version the shim `cargo-nextest` reports. */
function runHostTools(os, { kept = null, onPath = null, curl = null } = {}) {
  const root = realpathSync(makeTempDir('paddock-host-tools-'));
  const body = read(join(PADDOCK, 'conformance', 'ci', 'host', 'host-tools.sh'));
  const version = /^VERSION=(\S+)$/m.exec(body)[1];
  const shim = (dir, v) => {
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, 'cargo-nextest'), `#!/bin/sh\necho "cargo-nextest ${v}"\n`, { mode: 0o755 });
  };
  const bin = join(root, 'bin');
  mkdirSync(bin);
  // Any download fails the test: a kept or image copy must not be fetched again.
  writeFileSync(join(bin, 'curl'), curl ?? '#!/bin/sh\necho "curl was called" >&2\nexit 7\n', { mode: 0o755 });
  // The download loop waits between tries; a no-op `sleep` first on PATH keeps the test from waiting (no real sleeps).
  writeFileSync(join(bin, 'sleep'), '#!/bin/sh\nexit 0\n', { mode: 0o755 });
  if (kept) shim(join(root, 'home', '.paddock-ci', 'tools', 'cargo-nextest', version), kept === 'pin' ? version : kept);
  if (onPath) shim(bin, onPath === 'pin' ? version : onPath);
  const r = spawnSync('bash', ['-e', '-o', 'pipefail', join(PADDOCK, 'conformance', 'ci', 'host', 'host-tools.sh')], {
    env: { PATH: `${bin}:/usr/bin:/bin`, HOME: join(root, 'home'), RUNNER_OS: os, PADDOCK_CI_SLOT: 's1', GITHUB_PATH: join(root, 'github-path') },
    encoding: 'utf8',
  });
  return { ...r, root, version };
}

test('host-tools keeps the pinned cargo-nextest on a host and checks the version on every runner', () => {
  const kept = runHostTools('macOS', { kept: 'pin' });
  assert.equal(kept.status, 0, kept.stderr + kept.stdout);
  assert.match(kept.stdout, /kept in .*tools\/cargo-nextest\//, 'no download when the pinned version is there');
  assert.match(readFileSync(join(kept.root, 'github-path'), 'utf8'), new RegExp(`tools/cargo-nextest/${kept.version.replace(/\./g, '\\.')}$`, 'm'));
  const linux = runHostTools('Linux', { onPath: 'pin' });
  assert.equal(linux.status, 0, linux.stderr + linux.stdout);
  const other = runHostTools('Linux', { onPath: '0.0.1' });
  assert.notEqual(other.status, 0);
  assert.match(other.stdout, /cargo-nextest is 0\.0\.1 on this runner, the pin is/);
  const missing = runHostTools('macOS');
  assert.notEqual(missing.status, 0, 'a missing copy is downloaded (the curl shim fails here)');
  assert.match(missing.stderr, /curl was called/);
});

test('host-tools: a curl that exits 0 and writes no file is a failed download, not a checksum of nothing', () => {
  // The macOS 27.3 curl does this after a failed transfer with --retry (docs/lessons.md); the `[ -f ]` check of the loop sees it.
  const r = runHostTools('macOS', { curl: '#!/bin/sh\necho "curl: (22) The requested URL returned error: 404" >&2\nexit 0\n' });
  assert.notEqual(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout + r.stderr, /cargo-nextest .* download failed/);
  assert.doesNotMatch(r.stdout + r.stderr, /checksum mismatch/);
});

test('the host-tools pin is a release version with SHA-256 sums', () => {
  const pin = /^\s*VERSION=(\S+)$/m.exec(read(join(PADDOCK, 'conformance', 'ci', 'host', 'host-tools.sh')))[1];
  assert.match(pin, /^\d+\.\d+\.\d+$/);
  for (const sum of read(join(PADDOCK, 'conformance', 'ci', 'host', 'host-tools.sh')).matchAll(/SUM=(\S+);/g)) assert.match(sum[1], /^[0-9a-f]{64}$/);
});

// ---- The apps on the shared kit (ci.yml's app leg through paddock.ci.json, <app>-release.yml through app-release.yml) ----
import { parseJobs } from '../src/util/workflows.mjs';
const KIT_APPS = ['pitcrew', 'spotter', 'pitwall', 'dyno'];
const ciContract = (app) => JSON.parse(read(join(PADDOCK, 'apps', app, 'paddock.ci.json')));

/** Runs conformance/ci/build-folder.sh for `os` on a scratch Cargo workspace; returns what it wrote. */
function runBuildFolder(os, { include = true, name = 'spotter-rust', slot = 's1' } = {}) {
  const root = realpathSync(makeTempDir('paddock-build-folder-'));
  const ws = join(root, 'ws');
  mkdirSync(join(ws, '.cargo'), { recursive: true });
  writeFileSync(join(ws, '.cargo', 'config.toml'), include ? 'include = [{ path = "ci.toml", optional = true }]\n' : '[alias]\n');
  writeFileSync(join(ws, '.cargo', 'ci.toml'), '# left by an earlier job\n');
  const r = spawnSync('bash', [join(PADDOCK, 'conformance', 'ci', 'build-folder.sh'), ws, name], {
    env: { PATH: '/usr/bin:/bin', HOME: join(root, 'home'), RUNNER_OS: os, PADDOCK_CI_SLOT: slot, GITHUB_ENV: join(root, 'github-env') },
    encoding: 'utf8',
  });
  const env = existsSync(join(root, 'github-env')) ? readFileSync(join(root, 'github-env'), 'utf8') : '';
  const ci = existsSync(join(ws, '.cargo', 'ci.toml')) ? readFileSync(join(ws, '.cargo', 'ci.toml'), 'utf8') : null;
  return { ...r, root, ws, env, ci };
}

test('build-folder keeps a host job\'s build folder outside the checkout as cargo configuration, and target/ in a container', () => {
  const mac = runBuildFolder('macOS');
  assert.equal(mac.status, 0, mac.stderr + mac.stdout);
  const kept = join(mac.root, 'home', '.paddock-ci', 'target-spotter-rust-s1');
  assert.equal(
    mac.ci.split('\n').slice(1).join('\n'),
    `[build]\ntarget-dir = '${kept}'\n[target.'cfg(all())']\nrustflags = ['--remap-path-prefix=${kept}=/paddock-target']\n`,
    'cargo reads the folder from the included ci.toml, and the folder is remapped to one fixed name (the same bytes in any slot)',
  );
  assert.match(mac.env, new RegExp(`^PADDOCK_BUILD_FOLDER=${kept}$`, 'm'));
  assert.ok(existsSync(kept), 'the kept folder exists');
  const linux = runBuildFolder('Linux');
  assert.equal(linux.status, 0, linux.stderr + linux.stdout);
  assert.equal(
    linux.ci.split('\n').slice(1).join('\n'),
    `[target.'cfg(all())']\nrustflags = ['--remap-path-prefix=${linux.ws}/target=/paddock-target']\n`,
    'a container builds in cargo\'s default target/ (no target-dir); the old file is replaced by the remap',
  );
  assert.match(linux.env, new RegExp(`^PADDOCK_BUILD_FOLDER=${linux.ws}/target$`, 'm'));
  const missing = runBuildFolder('macOS', { include: false });
  assert.notEqual(missing.status, 0, 'a workspace whose config does not include ci.toml would silently build elsewhere');
  assert.match(missing.stdout, /must include the job's build folder/);
  const bad = runBuildFolder('macOS', { name: 'a b' });
  assert.notEqual(bad.status, 0);
  const second = runBuildFolder('macOS', { slot: 's2' });
  assert.match(second.env, /^PADDOCK_BUILD_FOLDER=.*\/\.paddock-ci\/target-spotter-rust-s2$/m, 'a concurrent job of the same name builds in its own slot');
  const noSlot = runBuildFolder('macOS', { slot: '' });
  assert.notEqual(noSlot.status, 0, 'a host job without a slot could share a folder: it fails');
  assert.match(noSlot.stderr, /holds no slot/);
});

test('every app workspace has a nextest ci profile with one retry and no time limit of its own (the default profile\'s one guard, C114)', () => {
  for (const app of KIT_APPS) {
    const file = join(PADDOCK, 'apps', app, '.config', 'nextest.toml');
    const text = read(file);
    const ci = text.slice(text.indexOf('[profile.ci]\n') + '[profile.ci]\n'.length);
    assert.doesNotMatch(ci.slice(0, ci.search(/^\[/m)), /^slow-timeout/m, `${app}: the ci profile inherits the one guard (user decision 693)`);
    assert.match(ci, /^retries = 1$/m, `${app}: one retry only (ER-12)`);
    assert.match(ci, /^flaky-result = "fail"$/m, `${app}: a retry must not turn the run green (ER-12)`);
  }
});

test('every e2e job of every kit app, ci.yml and debrief.yml runs on a port no other job uses', () => {
  const ports = [];
  for (const app of KIT_APPS) {
    const c = ciContract(app);
    const shards = c.e2eShards ?? 1;
    for (const line of c.e2e ?? []) {
      const range = /PORT=\$\(\((\d+) \+ E2E_INDEX\)\)/.exec(line);
      if (range) for (let i = 1; i <= shards; i += 1) ports.push([`${app} e2e shard ${i}`, Number(range[1]) + i]);
      else if (/PORT=\d+/.test(line)) ports.push([`${app} e2e`, Number(/PORT=(\d+)/.exec(line)[1])]);
      else if (/playwright test/.test(line)) assert.fail(`${app}: "${line}" names no port: another job could hold the default`);
    }
    for (const line of c.e2eWebkit ?? []) {
      const m = /PORT=(\d+)/.exec(line);
      if (m) ports.push([`${app} webkit`, Number(m[1])]);
      else if (/playwright test/.test(line)) assert.fail(`${app}: "${line}" names no port`);
    }
  }
  for (const file of ['ci.yml', 'debrief.yml']) {
    for (const m of read(join(WORKFLOWS, file)).matchAll(/^\s*\w*PORT: (.+)$/gm)) {
      for (const n of m[1].matchAll(/['"](\d{4})['"]/g)) ports.push([`${file} ${m[0].trim()}`, Number(n[1])]);
      for (const n of m[1].matchAll(/"(\d{3})\$\{\{ matrix\.shard \}\}"/g)) for (const sh of [1, 2]) ports.push([`${file} ${m[0].trim()} shard ${sh}`, Number(`${n[1]}${sh}`)]);
    }
  }
  assert.ok(ports.length >= 10, `found the ports (${ports.length})`);
  const seen = new Map();
  for (const [who, port] of ports) {
    assert.ok(!seen.has(port), `port ${port} is used by both "${seen.get(port)}" and "${who}"`);
    seen.set(port, who);
  }
});

test('app-gates tests last-packages apart on Linux only, and a host leg leaves them out of clippy and tests; no doc tests run', () => {
  const gates = read(join(ACTIONS, 'app-gates', 'action.yml'));
  assert.match(gates, /for pkg in \$LAST_PACKAGES; do exclude\+=\(--exclude "\$pkg"\); last\+=\(-p "\$pkg"\); done/, 'one list feeds the exclusions and the separate run');
  assert.match(gates, /scope=\(--workspace\)/, 'the default scope is the whole workspace');
  assert.match(gates, /sel=\("\$\{scope\[@\]\}" \$\{exclude\[@\]\+"\$\{exclude\[@\]\}"\}/, 'the workspace run never includes them');
  assert.match(gates, /if \[ "\$RUNNER_OS" = Linux \] && \[ \$\{#last\[@\]\} -gt 0 \]; then\n\s+sel=\(\$\{last\[@\]\+"\$\{last\[@\]\}"\}/, 'Linux runs them after the rest');
  assert.match(gates, /step cargo clippy "\$\{scope\[@\]\}" \$\{hostexclude\[@\]\+"\$\{hostexclude\[@\]\}"\}/, 'clippy: excluded on a host only');
  assert.doesNotMatch(gates, /cargo test\b[^\n]*--doc/, 'doc tests are off (crates/README.md, "Doctests")');
  assert.match(read(join(WORKFLOWS, 'ci.yml')), /rust-checks: \$\{\{ matrix\.rust_checks \}\}/, 'ci.yml hands rustChecks to app-gates');
  assert.match(read(join(WORKFLOWS, 'ci.yml')), /host-rust-checks: \$\{\{ matrix\.host_rust_checks \}\}/, 'ci.yml hands hostRustChecks to app-gates');
  assert.match(read(join(WORKFLOWS, 'ci.yml')), /notices: \$\{\{ matrix\.notices \}\}/, 'ci.yml hands the notices check to app-gates');
  assert.match(read(join(WORKFLOWS, 'ci.yml')), /last-packages: \$\{\{ matrix\.last_packages \}\}/, 'ci.yml hands the contract field to app-gates');
});

test('hostTests (OS-scoped tests): a host leg builds and tests only its packages, Linux never does, and the nightly runs everything', () => {
  const gates = read(join(ACTIONS, 'app-gates', 'action.yml'));
  assert.match(gates, /if \[ "\$RUNNER_OS" != Linux \] && \[ "\$TESTS_ONLY" != true \]; then\n\s+if \[ -n "\$HOST_PACKAGES" \]/, 'only a host leg that is not a rerun of failed tests is scoped');
  assert.match(gates, /for pkg in \$HOST_PACKAGES; do scope\+=\(-p "\$pkg"\); done; exclude=\(\); hostexclude=\(\)/, '--exclude only goes with --workspace');
  const ci = read(join(WORKFLOWS, 'ci.yml'));
  assert.match(ci, /host-packages: \$\{\{ matrix\.host_packages \}\}/, 'ci.yml hands the packages to app-gates');
  assert.match(ci, /host-filter: \$\{\{ matrix\.host_filter \}\}/, 'ci.yml hands the filterset to app-gates');
  assert.match(ci, /TEST_PACKAGES: \$\{\{ matrix\.test_packages \}\}/, 'the crate leg reads its packages from the plan');
  // ER-42: read through the workflow parser, not by counting text: the test step of each of the two jobs reads its filterset from the plan.
  const ciWorkflow = loadWorkflow('ci.yml');
  for (const id of ['crate', 'paddock-dev']) {
    const testSteps = stepsOf(workflowJob(ciWorkflow, id)).filter((st) => st.env?.TEST_FILTER === '${{ matrix.test_filter }}');
    assert.equal(testSteps.length, 1, `the ${id} leg reads its filterset from the plan, in one step`);
  }
  assert.match(ci, /PLAN_FULL_OS: /, 'the plan knows when a run is a full every-OS run');
  assert.match(read(join(WORKFLOWS, 'nightly.yml')), /os_full: true/, 'the nightly asks for every package on every OS');
  assert.doesNotMatch(read(join(WORKFLOWS, 'ci.yml')), /tools-macos/, 'the VM tooling job is gone');
});

test('app-gates reports every failed check: the steps after a failed check still run', () => {
  const gates = read(join(ACTIONS, 'app-gates', 'action.yml'));
  for (const name of ['Rust checks', 'Rust (', 'UI (', 'End-to-end tests']) {
    const at = gates.indexOf(`- name: ${name}`);
    assert.ok(at > 0, name);
    assert.match(gates.slice(at, at + 300), /if: \$\{\{ !cancelled\(\) && env\.PADDOCK_JOB_ABORTED != '1' && steps\.prepare\.outcome != 'failure' && /, `${name} runs after an earlier check failed, but not after the job's setup (kit.sh job_setup) failed`);
  }
});

// The kit apps: what their old workflow asserted, now asserted on the contract and the thin release caller.
test('a kit app lists the OS legs its old workflow had, keeps its build folder out of the checkout, and releases through app-release.yml', () => {
  for (const app of KIT_APPS) {
    const contract = ciContract(app);
    assert.ok(!contract.workflow, `${app}: a leg of ci.yml, no workflow of its own`);
    assert.deepEqual(contract.os, ['ubuntu-latest', 'windows-latest', 'macos-latest'], `${app}: Rust on every OS`);
    if (contract.os.some((os) => os !== 'ubuntu-latest')) {
      const dir = join(PADDOCK, 'apps', app, contract.cargo);
      assert.match(read(join(dir, '.cargo', 'config.toml')), /^include = \[\{ path = "ci\.toml", optional = true \}\]$/m, `${app}: .cargo/config.toml includes the job's build folder`);
      assert.match(read(join(PADDOCK, 'apps', app, '.gitignore')), /^\.cargo\/ci\.toml$/m, `${app}: the job's ci.toml is never committed`);
    }
    assert.match(read(join(PADDOCK, 'apps', app, 'app', 'angular.json')), /"cache": \{ "enabled": true, "environment": "all" \}/, `${app}: Angular keeps its cache in CI`);
    assert.equal(existsSync(join(WORKFLOWS, `${app}.yml`)), false, `${app}: no copy of the gates beside ci.yml`);
    for (const copy of ['scripts/release', 'scripts/ci/macos-verify-bundle.sh', 'scripts/commit-lint.mjs', 'scripts/export-diagrams.sh', 'scripts/check-index.mjs']) {
      assert.equal(existsSync(join(PADDOCK, 'apps', app, copy)), false, `${app}: ${copy} is the kit's (rule 42/43)`);
    }
    const wf = read(join(WORKFLOWS, `${app}-release.yml`));
    // A release never publishes past red or skipped gates on a tag; the installers of a push or a dispatch wait on nothing that can be skipped
    // (Gitea 28.2 skips a job whose need was skipped, whatever its `if`).
    // A per-machine app (its installer embeds paddock-setup.exe) also waits for paddock-setup's Windows tests (user decision 301): the only tests of the
    // elevated updater's refusals, run by setup-windows-tests.yml; a tag is not released past them, and a runner that cannot run them stops it (ER-33).
    const perMachine = wf.includes('stage-paddock-setup.mjs');
    assert.match(wf, new RegExp(`\\n  release:\\n(?:.*\\n)*?    needs: \\[plan, gates${perMachine ? ', setup-windows-tests' : ''}\\]\\n    if: \\$\\{\\{ needs\\.plan\\.outputs\\.run == 'true' && startsWith\\(github\\.ref, 'refs/tags/${app}-v'\\) && needs\\.gates\\.result == 'success'${perMachine ? " && needs\\.setup-windows-tests\\.result == 'success'" : ''} \\}\\}`), `${app}: the release job needs green gates on a tag`);
    assert.match(wf, /\n  installers:\n(?:.*\n)*?    needs: \[plan\]\n    if: \$\{\{ needs\.plan\.outputs\.run == 'true' && !startsWith\(github\.ref, 'refs\/tags\/'\) \}\}/, `${app}: the installers wait only on the plan`);
    assert.match(wf, new RegExp(`gates:\\n(?:.*\\n)*?\\s+if: .*startsWith\\(github\\.ref, 'refs/tags/${app}-v'\\)`), `${app}: a tag always runs the gates`);
    assert.match(wf, /cancel-in-progress: true/, `${app}: a newer push supersedes (a tag has its own ref)`);
    // Every sidecar the bundle carries (bundle.externalBin) is started from the built macOS app.
    const tauriConf = JSON.parse(read(join(PADDOCK, 'apps', app, 'app', 'src-tauri', 'tauri.conf.json')));
    // One name:args per line (a block) or a single one.
    const block = /sidecars: \|\n((?:[ ]{8,}\S.*\n)+)/.exec(wf)?.[1] ?? /sidecars: (.+)/.exec(wf)?.[1] ?? '';
    const listed = block.split(/\s+/).filter(Boolean).map((x) => x.split(':')[0]);
    for (const bin of tauriConf.bundle.externalBin ?? []) assert.ok(listed.includes(bin.split('/').pop()), `${app}: ${bin} is started by the macOS verify (sidecars: ${listed})`);
    assert.match(wf, new RegExp(`tags: \\["${app}-v\\*"\\]`), `${app}: its own tag`);
    assert.match(wf, /uses: \.\/\.gitea\/workflows\/app-release\.yml\n\s+with:\n\s+paddock-ref: \$\{\{ github\.sha \}\}/, `${app}: the shared release, from this commit`);
    assert.match(wf, new RegExp(`tag-prefix: ${app}-\\n\\s+latest-tag: ${app}-latest`), `${app}: its tags and the moving release the updater reads`);
    for (const k of ['SIGNING_PRIVATE_KEY', 'SIGNING_PRIVATE_KEY_PASSWORD', 'UPDATER_PUBKEY']) {
      assert.match(wf, new RegExp(`TAURI_${k}: \\$\\{\\{ secrets\\.PADDOCK_TAURI_${k} \\}\\}`), `${app}: the family's ${k} reaches the kit under its Tauri name`);
    }
    assert.doesNotMatch(wf, /TRANSITION_SIGNING_KEY|OLD_REPO|--newest/, `${app}: one key for the family, no bridge release in the old repo`);
    assert.match(wf, /Existing installs/, `${app}: the First launch notes say to reinstall once`);
    const conf = JSON.parse(read(join(PADDOCK, 'apps', app, 'app', 'src-tauri', 'tauri.conf.json')));
    // An app on the shared shell reads its feed from the `UPDATE_FEED` constant of its Rust updater (paddock-updater), not from the plugin config.
    const feeds = conf.plugins?.updater?.endpoints ?? [/pub const UPDATE_FEED: &str = "([^"]+)";/.exec(read(join(PADDOCK, 'apps', app, 'app', 'src-tauri', 'src', 'lib.rs')))?.[1]];
    assert.deepEqual(feeds, [`https://dev.decryptology.net/decryp7/paddock/releases/download/${app}-latest/latest.json`], `${app}: the updater reads only Paddock's ${app}-latest`);
  }
});

test("Spotter's real-browser tests use the image's Chrome for Testing on Linux: Spotter's pin is the image's", () => {
  const version = (text) => /^version = "([^"]+)"$/m.exec(text)?.[1];
  const spotter = version(read(join(PADDOCK, 'apps', 'spotter', 'crates', 'spotter-render', 'src', 'chromium-manifest.toml')));
  assert.equal(spotter, version(read(join(PADDOCK, 'crates', 'paddock-chromium', 'src', 'chromium.toml'))), 'the image installs paddock-chromium\'s pin');
  assert.match(read(join(PADDOCK, 'ci-image', 'Dockerfile')), new RegExp(`ARG CHROME_VERSION=${spotter.replace(/\./g, '\\.')}\\n`), 'the image carries that build');
  const contract = ciContract('spotter');
  assert.deepEqual(contract.testBrowser, { envPrefix: 'SPOTTER', catalogue: 'apps/spotter/crates/spotter-render/src/chromium-manifest.toml', noSandboxOnLinux: true }, 'the leg installs Spotter\'s pin on the hosts and points SPOTTER_TEST_BROWSER at it');
  assert.ok(existsSync(join(PADDOCK, contract.testBrowser.catalogue)));
  assert.equal(contract.display, true, 'the renderer\'s window is a real off-screen one: a virtual display on Linux');
  const ci = read(join(WORKFLOWS, 'ci.yml'));
  assert.match(ci, /echo "\$\{PREFIX\}_TEST_BROWSER=\$CHROMIUM_TEST_PATH"/, 'the tests launch the pinned build');
  assert.match(ci, /echo "\$\{PREFIX\}_REQUIRE_TEST_BROWSER=1"/, 'a missing browser fails the run');
  assert.match(ci, /kit\.sh isolation path browser "\$APP"/, 'a kept host folder of the app and the job slot (two jobs may run on a host at once)');
  assert.match(read(join(ACTIONS, 'app-gates', 'action.yml')), /xvfb-run --auto-servernum .* dbus-run-session --\)/, 'the tests run under a virtual display');
  assert.match(contract.processPatterns.join('\n'), /test-browser-spotter-\{slot\}/, 'host cleanup ends browsers started from the test-browser folder of the app and this job\'s slot');
  assert.match(read(join(PADDOCK, 'apps', 'spotter', '.config', 'nextest.toml')), /filter = "package\(spotter-render\) & binary\(real_browser\)"\ntest-group = "real-browser"/, 'real browsers take turns under nextest too');
});

test('the real-browser tests of the crates and of Debrief take turns under nextest (one Chrome cold start at a time)', () => {
  for (const [file, pkg] of [
    [join(PADDOCK, 'crates', '.config', 'nextest.toml'), 'paddock-chromium'],
    [join(PADDOCK, 'apps', 'debrief', '.config', 'nextest.toml'), 'chromium-driver'],
  ]) {
    const text = read(file);
    assert.match(text, /^real-browser = \{ max-threads = 1 \}$/m, `${file}: the real-browser group runs one at a time`);
    assert.ok(
      text.includes(`filter = 'package(${pkg}) & binary(it) & test(/^real_browser::/)'\ntest-group = 'real-browser'`),
      `${file}: ${pkg}'s real_browser tests are in the group`,
    );
  }
  // Debrief's shell has real-browser tests of its own (the research browser): they take turns with chromium-driver's (CI 7963).
  assert.ok(
    read(join(PADDOCK, 'apps', 'debrief', '.config', 'nextest.toml')).includes(
      "filter = 'package(debrief-app) & kind(lib) & test(/^browser::renderer::tests::real_browser::/)'\ntest-group = 'real-browser'",
    ),
    "Debrief's research-browser tests are in the real-browser group",
  );
});

test("a kit app's end-to-end legs and failure report: ci.yml forwards the shard, the webkit input and uploads the report from the stable workspace", () => {
  const ci = read(join(WORKFLOWS, 'ci.yml'));
  assert.match(ci, /e2e-checks: \$\{\{ matrix\.e2e_checks \}\}\n\s+e2e-shard: \$\{\{ matrix\.e2e_shard \}\}/);
  const step = /- uses: ChristopherHX\/gitea-upload-artifact@\S+ # v4\n\s+if: failure\(\) && matrix\.e2e_artifacts != ''\n[\s\S]*?\n\n/.exec(ci)?.[0] ?? '';
  assert.match(step, /path: \$\{\{ env\.PADDOCK_WORKSPACE \|\| github\.workspace \}\}\/\$\{\{ matrix\.e2e_artifacts \}\}/, 'under the stable workspace');
  assert.match(step, /name: \$\{\{ matrix\.app \}\}-\$\{\{ matrix\.e2e_leg \|\| 'ui' \}\}-results-\$\{\{ strategy\.job-index \}\}/, 'one name per leg');
  // `./dev ci run` derives E2E_INDEX (i of i/N) from E2E_SHARD (tools/paddock-dev/src/ci_run/tests.rs); the step hands it the shard.
  assert.match(read(join(ACTIONS, 'app-gates', 'action.yml')), /E2E_SHARD: \$\{\{ inputs\.e2e-shard \}\}\n[\s\S]*?\.\/dev ci run "\$APP" "\$E2E_PHASE"/);
  assert.equal(ciContract('spotter').e2eArtifacts, 'apps/spotter/app/.angular/playwright-results', "the folder the old spotter.yml uploaded");
});

test('a manual ci.yml run can ask for WebKit (workflow_dispatch input), compared as a boolean or a string', () => {
  const ci = read(join(WORKFLOWS, 'ci.yml'));
  const dispatch = /^  workflow_dispatch:\n((?:    .*\n|\n)+)/m.exec(ci)?.[1] ?? '';
  assert.match(dispatch, /^      webkit:\n(?:        .*\n)*?        type: boolean\n        default: false/m, 'workflow_dispatch has a webkit input');
  assert.match(ci, /PLAN_WEBKIT: \$\{\{ \(inputs\.webkit == true \|\| inputs\.webkit == 'true'\) && '1' \|\| '' \}\}/, 'the plan job turns the input into the WebKit leg');
  assert.match(ci, /name: app-\$\{\{ matrix\.app \}\}\$\{\{ matrix\.e2e_leg != '' && format\('-\{0\}', matrix\.e2e_leg\) \|\| '' \}\}/, 'parallel legs of one app never share an Angular cache');
  // That a release workflow's gates job asks for no WebKit on a manual dispatch (decision 382) is `contracts.rs`'s test, which reads the YAML through its parser.
});

function runNodeCaches(os, env = {}) {
  const root = realpathSync(makeTempDir('paddock-node-caches-'));
  mkdirSync(join(root, 'ws', 'ui', '.angular', 'cache'), { recursive: true });
  writeFileSync(join(root, 'ws', 'ui', '.angular', 'cache', 'stale'), '');
  const r = spawnSync('bash', ['-e', '-o', 'pipefail', join(PADDOCK, 'conformance', 'ci', 'host', 'node-caches.sh')], {
    env: { PATH: '/usr/bin:/bin', HOME: join(root, 'home'), RUNNER_OS: os, PADDOCK_CI_SLOT: 's1', GITHUB_WORKSPACE: join(root, 'ws'), GITHUB_ENV: join(root, 'github-env'), ANGULAR_DIR: 'ui', NAME: 'e2e-1', RUNNER_TEMP: join(root, 'temp'), PADDOCK_CI_MOUNT: join(root, 'no-mount'), ...env },
    encoding: 'utf8',
  });
  assert.equal(r.status, 0, r.stderr + r.stdout);
  const written = existsSync(join(root, 'github-env')) ? readFileSync(join(root, 'github-env'), 'utf8') : '';
  return { root, stdout: r.stdout, written };
}

test('node-caches keeps the caches in the host slot\'s folders, or in a container\'s own job folders, and never writes the shared mount', () => {
  const host = runNodeCaches('macOS');
  const kept = join(host.root, 'home', '.paddock-ci');
  assert.match(host.written, new RegExp(`^npm_config_cache=${kept}/npm-s1$`, 'm'));
  assert.equal(realpathSync(join(host.root, 'ws', 'ui', '.angular', 'cache')), join(kept, 'angular', 'e2e-1-s1'), 'one Angular cache per job, shard and job slot');
  // A container: the runner's old mount exists and is writable, and is not used (ADR 0111); actions/cache fills the job's own folders.
  const mount = join(host.root, 'mount');
  mkdirSync(mount);
  const linux = runNodeCaches('Linux', { PADDOCK_CI_MOUNT: mount });
  assert.match(linux.written, new RegExp(`^npm_config_cache=${linux.root}/temp/node-caches/npm$`, 'm'));
  assert.equal(realpathSync(join(linux.root, 'ws', 'ui', '.angular', 'cache')), join(linux.root, 'temp', 'node-caches', 'angular'));
  assert.deepEqual(readdirSync(mount), [], 'nothing is written to the shared mount');
  assert.match(read(join(PADDOCK, 'ui', 'angular.json')), /"cache": \{ "enabled": true, "environment": "all" \}/, 'Angular keeps its cache in CI too');
});

test('the node-caches action keys npm by OS, Node and the lockfile and Angular by the lockfile and the sources, each cache pinned and summarised', () => {
  const action = read(join(ACTIONS, 'node-caches', 'action.yml'));
  assert.match(action, /key: npm-v1\$\{\{ inputs\.key-scope && format\('-\{0\}', inputs\.key-scope\) \|\| '' \}\}-\$\{\{ runner\.os \}\}-\$\{\{ runner\.arch \}\}-node-\$\{\{ steps\.node\.outputs\.version \}\}-\$\{\{ hashFiles\('package-lock\.json'\) \}\}\n\s+restore-keys:/, 'npm may fall back to an older cache');
  const ng = (/id: angular-cache[\s\S]*?(?=\n    - name:)/.exec(action)?.[0] ?? '').replace(/^\s*#.*$/gm, '');
  assert.match(ng, /hashFiles\('package-lock\.json'\)[\s\S]*hashFiles\(format\('\{0\}\/projects\/\*\*'/, 'the Angular key holds the lockfile and the sources');
  assert.match(ng, /restore-keys: \|\n\s+ng-v1-[^\n]*hashFiles\('package-lock\.json'\) \}\}-(?:\n|$)/, 'the Angular cache is content-addressed: an entry of the same lockfile may be restored partly, one of another lockfile never');
  assert.doesNotMatch(action.replace(/^(\s*#.*|description:.*)$/gm, ''), /\/sccache/, 'no use of the shared mount');
  assert.match(action, /Cache summary[\s\S]*GITHUB_STEP_SUMMARY/, 'key and hit or miss in the job summary');
});

// Debrief's workflow (.gitea/workflows/debrief.yml) on the same speed rules as ci.yml (Paddock lessons, "Test and build speed").
const debriefYml = () => read(join(WORKFLOWS, 'debrief.yml'));
/** A job's block (its lines indented under `  <name>:`) in a workflow. */
const jobBlock = (text, name) => text.match(new RegExp(`^  ${name}:\\n((?:    .*\\n|\\n)+)`, 'm'))?.[1] ?? '';
/** The non-comment lines of a workflow (a comment may name what is not done). */
const code = (text) => text.split('\n').filter((l) => !/^\s*#/.test(l)).join('\n');

test('Debrief builds Rust through sccache in every Rust job, with the build folder as cargo configuration, never CARGO_TARGET_DIR', () => {
  const yml = debriefYml();
  const rustJobs = ['rust-lint', 'rust-test', 'rust-test-macos', 'plugin-sdk', 'tauri-smoke', 'bundle'];
  for (const job of rustJobs) {
    const block = jobBlock(yml, job);
    assert.notEqual(block, '', `the ${job} job exists`);
    assert.match(block, /uses: \.\/\.gitea\/actions\/setup-rust\n(?!\s+if:)/, `${job}: setup-rust (sccache) on every OS`);
    assert.match(block, /uses: \.\/\.gitea\/actions\/sccache-stats\n\s+if: always\(\)/, `${job}: sccache-stats last`);
  }
  const body = code(yml);
  assert.doesNotMatch(body, /CARGO_(BUILD_)?TARGET_DIR/, 'sccache hashes every CARGO_* variable: no build folder variable');
  assert.doesNotMatch(body, /RUSTC_WRAPPER/, 'setup-rust sets sccache itself as the wrapper; never a .cmd script (CI 6365)');
  assert.doesNotMatch(body, /dtolnay\/rust-toolchain|decryp7\/garage:|actions\/setup-node|playwright install/, 'the shared actions and the paddock-ci image');
  // The kept build folder of the host legs is cargo configuration that cargo itself reads (.cargo/ci.toml, included).
  assert.match(read(join(PADDOCK, 'apps', 'debrief', '.cargo', 'config.toml')), /include = \[[^\]]*\{ path = "ci\.toml", optional = true \}/);
  for (const job of ['rust-test-macos', 'tauri-smoke', 'bundle']) assert.match(jobBlock(yml, job), /uses: \.\/\.gitea\/actions\/build-folder\n/, `${job}: the build folder (the shared action)`);
  assert.match(jobBlock(yml, 'tauri-smoke'), /DEBRIEF_E2E_APP=\$PADDOCK_BUILD_FOLDER\/debug\/debrief-app\$ext/, 'the smoke starts the app from the job\'s build folder');
});

test('Debrief\'s host legs build from a stable checkout path, after Git bash is on PATH on Windows', () => {
  const yml = debriefYml();
  for (const job of ['rust-test-macos', 'tauri-smoke', 'bundle']) {
    const block = jobBlock(yml, job);
    const at = block.indexOf('uses: ./.gitea/actions/stable-workspace');
    assert.ok(at > 0, `${job} uses stable-workspace`);
    const gitBash = block.indexOf('Git bash on PATH');
    if (gitBash >= 0) assert.ok(gitBash < at, `${job}: Git bash is on PATH before stable-workspace`);
    assert.ok(at < block.indexOf('uses: ./.gitea/actions/setup-rust'), `${job}: the stable path before the first build`);
    // Every cargo step builds from the stable path (sccache keys a compile on its working folder).
    for (const step of block.split(/\n      - /).filter((st) => /\n\s+run: .*\bcargo (nextest run|test|build|clippy)\b/.test(`\n${st}`) || /^\s*run: .*\bnpm run e2e:tauri:build|npx tauri build/.test(st))) {
      assert.match(step, /working-directory: \$\{\{ env\.PADDOCK_WORKSPACE \|\| github\.workspace \}\}/, `${job}: ${step.split('\n')[0]}`);
    }
  }
});

test('Debrief runs its installers and real-app smoke tests only on main, debrief-v* tags, the nightly run and bundles: true', () => {
  const yml = debriefYml();
  const on = yml.match(/^on:\n((?:[ \t]+.*\n|\n)+)/m)?.[1] ?? '';
  assert.match(on, /workflow_dispatch:\n\s+inputs:\n\s+bundles:\n(?:\s+.*\n)*?\s+type: boolean\n\s+default: false/, 'a manual run asks for them');
  const full = jobBlock(yml, 'plan').match(/^      full: \$\{\{ (.*) \}\}$/m)?.[1] ?? '';
  assert.notEqual(full, '', 'the plan job says whether this is a full run');
  assert.match(full, /github\.event_name == 'schedule'/);
  assert.match(full, /startsWith\(github\.ref, 'refs\/tags\/debrief-v'\)/);
  assert.match(full, /github\.event_name == 'push' && github\.ref == 'refs\/heads\/main'/);
  assert.match(full, /github\.event_name == 'workflow_dispatch' && \(inputs\.bundles == true/);
  assert.doesNotMatch(full, /pull_request/);
  for (const job of ['tauri-smoke', 'bundle']) {
    // Full runs only; a since_run rerun of failures runs it only when it is one of the jobs that rerun (plan_since.rs).
    const gate = `contains(fromJSON(needs.plan.outputs.rerun_jobs || '["${job}"]'), '${job}')`;
    const parts = conjuncts(workflowJob(loadWorkflow('debrief.yml'), job).if);
    for (const want of ["needs.plan.outputs.run == 'true'", "needs.plan.outputs.full == 'true'", gate]) assert.ok(parts.includes(want), `${job}: full runs only (${want}); its if has: ${parts.join(' && ')}`);
  }
  // The smoke runs after the bundle and the macOS Rust tests (its macOS start-up benchmark is a timing gate that must not share
  // the runner with this run's heavy builds); a failed bundle or test leg does not skip it, a failed rust-lint does.
  const smoke = workflowJob(loadWorkflow('debrief.yml'), 'tauri-smoke');
  const smokeIf = conjuncts(smoke.if);
  for (const want of ['!cancelled()', "needs.rust-lint.result == 'success'"]) assert.ok(smokeIf.includes(want), `tauri-smoke: ${want}; its if has: ${smokeIf.join(' | ')}`);
  for (const n of ['bundle', 'rust-test-macos']) assert.ok(needsOf(smoke).includes(n), `tauri-smoke: after ${n}`);
  // The release needs them, and a tag run is always a full run.
  assert.ok(['bundle', 'tauri-smoke'].every((n) => needsOf(workflowJob(loadWorkflow('debrief.yml'), 'release')).includes(n)));
});

test('Debrief\'s end-to-end tests run sharded on the image\'s browsers with kept caches, WebKit only on full runs', () => {
  const block = jobBlock(debriefYml(), 'e2e');
  // The shards come from the plan job: every shard, or the failed ones in a since_run rerun of failures.
  const wf = loadWorkflow('debrief.yml');
  assert.equal(expr(workflowJob(wf, 'e2e').strategy.matrix.include), 'fromJSON(needs.plan.outputs.e2e_shards)');
  const planRun = stepsOf(workflowJob(wf, 'plan')).map((st) => st.run ?? '').join('\n');
  const shards = JSON.parse(planRun.match(/e2e_shards=(\[[^\]]*\])/)?.[1] ?? '[]').map((l) => l.shard);
  assert.ok(shards.length >= 2, 'sharded');
  assert.deepEqual(shards, shards.map((_, i) => i + 1));
  assert.match(block, new RegExp(`--shard=\\$\\{\\{ matrix\\.shard \\}\\}/${shards.length} `), 'every shard runs its part');
  assert.match(block, /uses: \.\/\.gitea\/actions\/node-caches\n\s+with:\n\s+angular-dir: apps\/debrief\/app\n\s+name: debrief-e2e-\$\{\{ matrix\.shard \}\}/, 'one Angular cache per shard');
  assert.match(block, /DEBRIEF_E2E_PORT: "435\$\{\{ matrix\.shard \}\}"/, 'one port per shard');
  assert.match(block, /needs\.plan\.outputs\.full != 'true' && '--project=chromium'/, 'branch runs test in Chromium only (rule 3)');
  // The W0 shell baseline is a manual, macOS-only baseline: never in the default projects (CI 6381 failed every screenshot).
  const pw = read(join(PADDOCK, 'apps', 'debrief', 'app', 'playwright.config.ts'));
  assert.match(pw, /name: 'chromium', testIgnore: SHELL_BASELINE/);
  assert.match(pw, /name: 'webkit', testIgnore: \[PROD_CSP, SHELL_BASELINE\]/);
  assert.match(pw, /\.\.\.\(BASELINE\n?\s*\?/, 'its projects exist only with DEBRIEF_SHELL_BASELINE');
});

// Debrief's shell tests each start the plugins binary and its plugin processes; fourteen at once loaded the Mac runner to
// 116 and pushed five ai::tests past 90 s (CI 7096). They run in a bounded group, chosen by the whole binary so a new test
// joins it without a list to keep (rule 51, ER-20).
test('Debrief\'s shell tests, which start plugin processes, run in a group of at most six, chosen by their binary', () => {
  const text = read(join(PADDOCK, 'apps', 'debrief', '.config', 'nextest.toml'));
  const group = text.match(/^app-plugin-processes = \{ max-threads = (\d+) \}$/m);
  assert.ok(group, 'the app-plugin-processes test group exists');
  assert.ok(Number(group[1]) >= 1 && Number(group[1]) <= 6, `at most six at a time (is ${group[1]})`);
  const overrides = text.split(/^\[\[profile\.\w+\.overrides\]\]$/m).slice(1);
  const mine = overrides.filter((o) => /^test-group = 'app-plugin-processes'$/m.test(o));
  assert.equal(mine.length, 1, 'one override puts tests in the group');
  assert.match(mine[0], /^filter = 'package\(debrief-app\) & kind\(lib\)'$/m, 'the whole lib binary, not a list of names');
  for (const o of overrides) {
    // The one exception: the shell's real-browser tests (one module) take turns with chromium-driver's in the real-browser group.
    const realBrowser = /^test-group = 'real-browser'$/m.test(o) && /test\(\/\^browser::renderer::tests::real_browser::\/\)/.test(o);
    if (/^test-group = /m.test(o) && !/app-plugin-processes/.test(o) && !realBrowser) {
      assert.doesNotMatch(o, /package\(debrief-app\)/, 'no other group takes the shell tests');
    }
  }
});

// Debrief's store-duck waivers (the differential, analysis and large-folder suites) each import whole sample workspaces;
// five at once beside the rest of the workspace on a shared Mac runner pushed three past their 180 s waiver (CI 7822).
// They take turns two at a time instead of getting a longer limit (ER-12).
test('Debrief\'s heavy DuckDB store suites run at most two at a time, in the override that holds their waiver', () => {
  const text = read(join(PADDOCK, 'apps', 'debrief', '.config', 'nextest.toml'));
  const group = text.match(/^duck-heavy = \{ max-threads = (\d+) \}$/m);
  assert.ok(group, 'the duck-heavy test group exists');
  assert.ok(Number(group[1]) >= 1 && Number(group[1]) <= 2, `at most two at a time (is ${group[1]})`);
  const overrides = text.split(/^\[\[profile\.\w+\.overrides\]\]$/m).slice(1);
  const mine = overrides.filter((o) => /^test-group = 'duck-heavy'$/m.test(o));
  assert.equal(mine.length, 1, 'one override puts tests in the group');
  assert.match(mine[0], /package\(debrief-store-duck\) & binary\(it\)/, 'the store-duck suites');
  assert.doesNotMatch(mine[0].split(/^\[/m)[0], /^slow-timeout/m, 'no time budget of its own: the one guard applies (C114)');
});

test('ci.yml runs the icon tests and `install.mjs --check` in steps of the ui job that the plan feeds', () => {
  const ci = read(join(WORKFLOWS, 'ci.yml'));
  assert.match(ci, /icons: \$\{\{ steps\.plan\.outputs\.icons \}\}/, 'the plan job exports the icons output');
  const at = ci.indexOf('\n  ui:\n');
  assert.ok(at > 0, 'ci.yml has a ui job');
  const job = ci.slice(at + 1, ci.indexOf('\n  # ', at + 1) > 0 ? ci.indexOf('\n  # ', at + 1) : undefined);
  assert.doesNotMatch(job.match(/^    if: (.*)$/m)?.[1] ?? '', /outputs\.(ui|eslint|icons)/, 'the job asks no project: each check step asks its own (C100)');
  for (const phase of ['tests', 'installed']) {
    assert.match(job, new RegExp(`if: needs\\.plan\\.outputs\\.icons == 'true'\\n        env:\\n          ACTIONS_RUNTIME_TOKEN: ''\\n        run: \\./dev ci run icons ${phase}`), `the icons ${phase} step runs when the plan says icons`);
  }
  const contract = JSON.parse(read(join(PADDOCK, 'icons', 'paddock.ci.json')));
  assert.deepEqual(contract.tests, ['cd icons', 'npm test'], 'the contract holds the icon tests');
  assert.deepEqual(contract.installed, ['node icons/tools/install.mjs --check'], 'and install.mjs --check');
});

// cmd reads `echo CARGO_BUILD_JOBS=8>>"%GITHUB_ENV%"` as a redirect of handle 8, so the variable was never set (the logs showed
// `CARGO_BUILD_JOBS=`). A digit directly before `>>` must be written `(echo NAME=8)>>file`.
test('no cmd echo puts a digit directly before a redirect in a workflow or an action', () => {
  const files = [
    ...readdirSync(WORKFLOWS).filter((f) => /\.ya?ml$/.test(f)).map((f) => join(WORKFLOWS, f)),
    ...readdirSync(ACTIONS, { withFileTypes: true })
      .filter((d) => d.isDirectory() && existsSync(join(ACTIONS, d.name, 'action.yml')))
      .map((d) => join(ACTIONS, d.name, 'action.yml')),
  ];
  const bad = [];
  for (const f of files) {
    read(f).split('\n').forEach((line, i) => {
      if (/^\s*echo\s[^()\n]*\d>>?/.test(line)) bad.push(`${f.slice(PADDOCK.length)}:${i + 1}: ${line.trim()}`);
    });
  }
  assert.deepEqual(bad, [], 'write (echo NAME=8)>>"%GITHUB_ENV%" so cmd does not read 8>> as a handle redirect');
});

test("app-release runs an app's own bundle check on Linux and macOS, after the installers and before the seal check, with the bundle folder", () => {
  const wf = read(join(WORKFLOWS, 'app-release.yml'));
  const at = wf.indexOf("- name: The app's own bundle check");
  assert.ok(at > wf.indexOf('actions/tauri-bundle') && at < wf.indexOf('actions/macos-verify'), 'between the build and the seal check');
  const step = wf.slice(at, wf.indexOf('\n\n', at));
  assert.match(step, /if: inputs\.bundle-check != '' && runner\.os != 'Windows'/, 'Windows has no run paths to check');
  assert.match(step, /run: bash "\$CHECK" "\$PADDOCK_BUILD_FOLDER\/dist\/bundle"/, 'the folder the installers were built in');
  const dyno = read(join(WORKFLOWS, 'dyno-release.yml'));
  const script = /bundle-check: (\S+)/.exec(dyno)?.[1];
  assert.ok(script && existsSync(join(PADDOCK, script)), "Dyno's check script exists");
});

test('every host job that keeps a build folder is health-checked at its start by the build-folder action, with no fixed size cap (decision 805)', () => {
  const ci = read(join(WORKFLOWS, 'ci.yml'));
  const rel = read(join(WORKFLOWS, 'app-release.yml'));
  const runTest = read(join(WORKFLOWS, 'run-test.yml'));
  // The fixed 20 GiB cap deleted the macOS kept paddock-dev folder's incremental data on every run: no workflow applies a cap any more.
  assert.doesNotMatch(ci, /actions\/prune-build-folder/, 'ci.yml has no prune step');
  assert.doesNotMatch(runTest, /actions\/prune-build-folder/, 'run-test.yml has no prune step');
  assert.doesNotMatch(ci + rel + runTest, /max-gb:/, 'no workflow gives a size cap');
  assert.match(rel, /- uses: \.\/\.gitea\/actions\/prune-build-folder\n\s+if: always\(\) && runner\.os != 'Linux'\n\s+with:\n\s+drop-bundles: "true"/, "app-release's bundle job still drops the installers on the hosts after the upload");
  assert.ok(rel.indexOf('actions/prune-build-folder') > rel.indexOf('gitea-upload-artifact'), 'only after the installers are uploaded');
  const build = read(join(ACTIONS, 'build-folder', 'action.yml'));
  assert.match(build, /kit\.sh" host health/, 'the build-folder action runs ./dev health check through the kit shim');
  assert.match(build, /\|\| echo "::warning::health did not run/, 'and a failure of it never fails the job');
  const action = read(join(ACTIONS, 'prune-build-folder', 'action.yml'));
  assert.match(action, /kit\.sh" host prune-build-folder "\$MAX_GB" "\$DROP_BUNDLES"/, 'through the kit shim: ./dev ci prune-build-folder, or the shell on the release path');
  assert.match(action, /default: "none"/, 'no size cap by default: the size is ./dev health\'s to judge');
  const kit = read(join(PADDOCK, 'conformance', 'ci', 'kit.sh'));
  assert.match(kit, /dir="\$\{PADDOCK_BUILD_FOLDER:-\}"/, 'only the job\'s own build folder');
  assert.match(kit, /prune-ci-build-folder\.sh" "\$dir" "\$\{1:-20\}"/, 'through the guard that accepts only target-* in the CI home');
  assert.match(kit, /health\) dev_top health check/, 'health is `./dev health check`, which never fails');
});

// host-cleanup removes $TMPDIR/<prefix>* on a user's Mac: a kit app's prefix must name only what its tests create.
// Product code only: the test items of a file are read item by item (withoutTestItems), never from the first `#[cfg(test)]` on
// (rule 131).
function tempPrefixesIn(text) {
  const found = [];
  const lines = productionLines(text).join('\n');
  for (const m of lines.matchAll(/temp_dir\(\)[\s\S]{0,40}?\.join\(\s*(?:format!\()?"([A-Za-z][\w-]*)/g)) found.push(m[1]);
  for (const m of lines.matchAll(/\.prefix\(\s*(?:&format!\()?"([\w-]+)/g)) found.push(m[1]);
  for (const m of lines.matchAll(/\.join\(format!\("([A-Za-z][\w]*-[\w-]*)/g)) found.push(m[1]);
  return found;
}

function runtimeTempPrefixes(app) {
  const found = [];
  const walk = (dir) => {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      if (e.name === 'target' || e.name === 'node_modules' || e.name === 'tests') continue;
      const f = join(dir, e.name);
      if (e.isDirectory()) walk(f);
      else if (e.name.endsWith('.rs') && !/(^|_)tests?\.rs$/.test(e.name)) {
        for (const prefix of tempPrefixesIn(read(f))) found.push([relative(PADDOCK, f), prefix]);
      }
    }
  };
  walk(join(PADDOCK, 'apps', app));
  return found;
}

test('the temp-prefix scan reads a file item by item: a prefix below a test module is found, one inside it is not', () => {
  const real = read(join(PADDOCK, 'apps', 'dyno', 'crates', 'dyno-agent', 'src', 'bench_child.rs'));
  assert.ok(real.includes('#[cfg(test)]'), 'a real Dyno file with a test module');
  const planted = `${real}\nfn leak() { let _ = std::env::temp_dir().join("dyno-it-planted"); }\n`;
  assert.ok(tempPrefixesIn(planted).includes('dyno-it-planted'), 'below the test module');
  assert.ok(!tempPrefixesIn('#[cfg(test)]\nmod t { fn x() { let _ = std::env::temp_dir().join("dyno-it-test"); } }\n').length, 'inside it');
  assert.ok(tempPrefixesIn('#[cfg(test)]\nmod tests;\nfn a() { let _ = std::env::temp_dir().join("dyno-it-below"); }\n').includes('dyno-it-below'), 'a `mod tests;` hides nothing');
});

test("a kit app's host-cleanup temp sweep is <app>-it- and is a prefix of no temp folder its product creates at run time", () => {
  assert.match(read(join(WORKFLOWS, 'ci.yml')), /uses: \.\/\.gitea\/actions\/host-cleanup\n(?:.*\n)*?\s+temp-prefix: \$\{\{ matrix\.app \}\}-it-\n/, 'ci.yml sweeps <app>-it-');
  assert.match(read(join(WORKFLOWS, 'app-release.yml')), /actions\/host-cleanup\n(?:.*\n)*?\s+temp-prefix: \$\{\{ inputs\.app-id \}\}-it-\n/, 'app-release.yml sweeps <app>-it-');
  const dyno = runtimeTempPrefixes('dyno').map(([, p]) => p);
  assert.ok(dyno.includes('dyno-bench-'), `the scan finds Dyno's own scratch folders (${dyno})`);
  for (const app of KIT_APPS) {
    const sweep = `${app}-it-`;
    for (const [file, prefix] of runtimeTempPrefixes(app)) {
      assert.ok(!prefix.startsWith(sweep), `${file}: the product creates ${prefix}*, which the sweep ${sweep}* would delete on a user's machine`);
    }
  }
});

test('app-gates: every step that builds or checks Rust on a host leg runs from the stable workspace (the Rust step and hostRustChecks)', () => {
  const gates = read(join(ACTIONS, 'app-gates', 'action.yml'));
  const steps = gates.split(/\n    - name: /).slice(1);
  // A step that runs cargo itself, or the host's command list, must use the stable checkout path (sccache keys on the working folder).
  const hostSteps = steps.filter((st) => /\bcargo (fmt|clippy|nextest|test|deny)\b/.test(st) || /inputs\.host-rust-checks/.test(st.split('run:')[0]));
  assert.ok(hostSteps.length >= 2, 'the Rust step and the host checks step were found');
  for (const st of hostSteps) assert.match(st, /working-directory: \$\{\{ env\.PADDOCK_WORKSPACE \|\| github\.workspace \}\}/, st.split('\n')[0]);
});

test("app-gates runs every command list through `./dev ci run <app> <phase>` (the executor's own cases are tools/paddock-dev/src/ci_run/tests.rs)", () => {
  const gates = read(join(ACTIONS, 'app-gates', 'action.yml'));
  assert.doesNotMatch(gates, /bash -euo pipefail -c "\$COMMANDS"/, 'no anonymous bash -c over a command list');
  assert.doesNotMatch(gates, /run-commands\.sh/, 'the script is gone: the executor replaced it');
  assert.doesNotMatch(gates, /COMMANDS:/, 'the lists are read from the contract, not passed through the environment');
  const phases = [...gates.matchAll(/\.\/dev ci run "\$APP" (?:"\$E2E_PHASE"|(\w+))/g)].map((m) => m[1] ?? 'e2e|e2eWebkit');
  assert.deepEqual(phases, ['prepare', 'checks', 'rustChecks', 'hostRustChecks', 'ui', 'e2e|e2eWebkit'], 'prepare, checks, rust-checks, host-rust-checks, ui and e2e');
  assert.ok(!existsSync(join(PADDOCK, 'conformance', 'ci', 'run-commands.sh')), 'deleted');
});

// ---- A job's own temp folder (ER-14, 2026-10-29) ----
// The Mac runner's Debrief job scanned the runner user's shared temp folder, which the agents' local test runs on the same
// Mac use too: a local run that died made a CI job fail with leaks it did not cause, and the CI tests wrote there too.

/**
 * Runs conformance/ci/job-tmpdir.sh (the one implementation: the job-tmpdir action and job-isolation's acquire and release
 * call it) in a fake runner folder. The socket base goes under a scratch folder (PADDOCK_SOCKET_ROOT), never the real /tmp.
 */
function runJobTmpdir(mode, { os = 'macOS', root = realpathSync(makeTempDir('paddock-job-tmpdir-')), extra = {} } = {}) {
  if (mode !== 'sweep') mkdirSync(join(root, 'runner-temp'), { recursive: true });
  mkdirSync(join(root, 'sockets'), { recursive: true });
  const envFile = join(root, 'github-env');
  if (!existsSync(envFile)) writeFileSync(envFile, '');
  const r = spawnSync('bash', [join(PADDOCK, 'conformance', 'ci', 'job-tmpdir.sh'), mode], {
    env: { PATH: '/usr/bin:/bin', RUNNER_OS: os, RUNNER_TEMP: join(root, 'runner-temp'), GITHUB_ENV: envFile, PADDOCK_SOCKET_ROOT: join(root, 'sockets'), ...extra },
    encoding: 'utf8',
  });
  const exported = Object.fromEntries(read(envFile).split('\n').filter(Boolean).map((l) => [l.slice(0, l.indexOf('=')), l.slice(l.indexOf('=') + 1)]));
  return { ...r, root, exported };
}

test('the Removable Volumes sentence is the same in job-isolation.sh, job-tmpdir.sh and volume.rs', () => {
  const sentence = (text) => /re-grant it in .*?, then rerun/.exec(text)?.[0];
  const sources = ['conformance/ci/job-isolation.sh', 'conformance/ci/job-tmpdir.sh', 'tools/paddock-dev/src/ci_isolation/volume.rs'];
  const found = sources.map((f) => sentence(read(join(PADDOCK, f))));
  assert.ok(found.every(Boolean), `each file has the sentence: ${JSON.stringify(found)}`);
  assert.equal(new Set(found).size, 1, `one distinct sentence in three files: ${JSON.stringify(found)}`);
  assert.equal(sentence('no such text'), undefined, 'positive control: a file without it finds nothing');
});

test('job-tmpdir on macOS says Removable Volumes access first when the runner cannot look at its temp folder, not that it does not exist', { skip: process.getuid?.() === 0 }, () => {
  const root = realpathSync(makeTempDir('paddock-job-tmpdir-'));
  const locked = join(root, 'locked');
  mkdirSync(locked);
  chmodSync(locked, 0o000);
  let r;
  try {
    r = runJobTmpdir('setup', { root, extra: { RUNNER_TEMP: join(locked, 'runner-temp') } });
  } finally {
    chmodSync(locked, 0o755);
  }
  assert.equal(r.status, 1);
  assert.match(r.stderr, /Removable Volumes access lost for the runner: cannot look at .*locked\/runner-temp/, r.stderr);
  assert.doesNotMatch(r.stderr, /does not exist/);
  const missing = runJobTmpdir('setup', { root, extra: { RUNNER_TEMP: join(root, 'no-such-folder') } });
  assert.match(missing.stderr, /does not exist/, 'a folder that is simply missing keeps its own message');
  assert.doesNotMatch(missing.stderr, /Removable Volumes/);
});

test('job-tmpdir: the job\'s temp folder is the runner\'s per-job folder, and its sockets get a short private folder of their own', () => {
  const first = runJobTmpdir('setup');
  assert.equal(first.status, 0, first.stderr + first.stdout);
  const temp = join(first.root, 'runner-temp');
  assert.equal(first.exported.PADDOCK_JOB_TEMP, temp, 'one name and one path: the runner deletes the folder after the job');
  assert.equal(first.exported.TMPDIR, temp, 'what Rust, Node and the tests use for temp folders');
  assert.equal(first.exported.TMP, undefined, 'TMP and TEMP only on Windows');
  // Socket paths are limited to about 100 bytes; the runner's folder is long, so a short base per job, never shared /tmp.
  const base = first.exported.PADDOCK_SOCKET_BASE;
  assert.match(base ?? '', new RegExp(`^${join(first.root, 'sockets').replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}/pd-[A-Za-z0-9]{8}$`), 'mktemp -d, a name nobody else holds');
  assert.equal(statSync(base).mode & 0o777, 0o700, 'private from the moment it exists');
  assert.equal(read(join(base, '.owner')), `${temp}\n`, 'names the job folder it belongs to');
  // A second setup in the job (acquire after the action, or twice) keeps the same folder.
  const again = runJobTmpdir('setup', { root: first.root, extra: { PADDOCK_SOCKET_BASE: base } });
  assert.equal(again.status, 0, again.stderr);
  assert.equal(read(join(first.root, 'github-env')).split('\n').filter((l) => l.startsWith('PADDOCK_SOCKET_BASE=')).at(-1), `PADDOCK_SOCKET_BASE=${base}`);
  writeFileSync(join(base, 'left'), '');
  assert.equal(runJobTmpdir('remove', { root: first.root, extra: { PADDOCK_SOCKET_BASE: base } }).status, 0);
  assert.ok(!existsSync(base), 'the socket folder goes at the end of the job (the runner removes its own folder)');
  assert.equal(runJobTmpdir('remove', { root: first.root, extra: { PADDOCK_SOCKET_BASE: base } }).status, 0, 'already gone: nothing to do');
  const win = runJobTmpdir('setup', { os: 'Windows' });
  assert.equal(win.exported.TMP, win.exported.PADDOCK_JOB_TEMP, 'Windows reads TMP and TEMP');
  assert.equal(win.exported.TEMP, win.exported.PADDOCK_JOB_TEMP);
  assert.equal(win.exported.PADDOCK_SOCKET_BASE, undefined, 'named pipes on Windows: no socket folder');
  assert.notEqual(runJobTmpdir('other').status, 0, 'an unknown mode fails');
  assert.match(read(join(ACTIONS, 'job-tmpdir', 'action.yml')), /bash "\$\{\{ github\.action_path \}\}\/\.\.\/\.\.\/\.\.\/conformance\/ci\/job-tmpdir\.sh" "\$MODE"/, 'the action runs the script');
  const iso = read(join(PADDOCK, 'conformance', 'ci', 'job-isolation.sh'));
  assert.match(iso, /bash "\$here\/job-tmpdir\.sh" setup/, 'acquire sets the folders through the same script');
  assert.match(iso, /bash "\$here\/job-tmpdir\.sh" sweep/, 'acquire sweeps the folders of killed jobs');
  assert.match(iso, /bash "\$here\/job-tmpdir\.sh" remove/, 'release removes them through it');
});

/** A fake `diskutil` on PATH that reports Internal=<internal> for every volume (the real one is not run, ER-14). */
function fakeDiskutil(root, internal) {
  const bin = join(root, 'fake-bin');
  mkdirSync(bin, { recursive: true });
  writeFileSync(join(bin, 'diskutil'), `#!/bin/sh\necho '<?xml version="1.0"?><plist><dict><key>Internal</key>'\necho '\t<${internal}/>'\necho '</dict></plist>'\n`);
  chmodSync(join(bin, 'diskutil'), 0o755);
  return bin;
}

test('job-tmpdir: on macOS an external work volume gets the job folder on the internal disk, logged with its reason, removed and swept', () => {
  const root = realpathSync(makeTempDir('paddock-job-tmpdir-'));
  const bin = fakeDiskutil(root, 'false');
  const internal = join(root, 'internal-tmp');
  const extra = { PATH: `${bin}:/usr/bin:/bin`, PADDOCK_INTERNAL_TMP_ROOT: internal };
  // RUNNER_TEMP is <workdir>/<hash>/tmp, as the runner makes it.
  const runnerTemp = join(root, 'runner-temp');
  const r = runJobTmpdir('setup', { root, extra });
  assert.equal(r.status, 0, r.stderr);
  const want = join(internal, basename(dirname(runnerTemp)));
  assert.equal(r.exported.TMPDIR, want, 'TMPDIR is on the internal disk');
  assert.equal(r.exported.PADDOCK_JOB_TEMP, want);
  assert.ok(statSync(want).isDirectory());
  assert.equal(statSync(want).mode & 0o777, 0o700);
  assert.match(r.stderr, /job-tmpdir: temp folder .* on the internal disk, not .*external.*TCC/, 'one line names the path and the reason (ER-27)');
  assert.equal(read(join(r.exported.PADDOCK_SOCKET_BASE, '.owner')), `${want}\n`, 'the sockets belong to the internal folder');
  // remove deletes both (the runner knows only its own folder)
  writeFileSync(join(want, 'left'), '');
  const rm = runJobTmpdir('remove', { root, extra: { ...extra, PADDOCK_JOB_TEMP: want, PADDOCK_SOCKET_BASE: r.exported.PADDOCK_SOCKET_BASE } });
  assert.equal(rm.status, 0, rm.stderr);
  assert.ok(!existsSync(want), 'the internal job folder goes at the end of the job');
  assert.ok(existsSync(runnerTemp), 'the runner folder is the runner\'s');
  // sweep: a job killed before its remove, runner folder gone
  const killed = runJobTmpdir('setup', { root, extra });
  assert.equal(killed.status, 0, killed.stderr);
  rmSync(runnerTemp, { recursive: true });
  const sw = runJobTmpdir('sweep', { root, extra });
  assert.equal(sw.status, 0, sw.stderr);
  assert.ok(!existsSync(want), 'swept when the runner folder is gone');
  assert.match(sw.stderr, /removed the internal job folder/);
  assert.equal(readdirSync(internal).length, 0, 'the owner file goes too');
});

test('job-tmpdir: on macOS an internal volume keeps the runner folder, on other systems the check never runs', () => {
  const root = realpathSync(makeTempDir('paddock-job-tmpdir-'));
  const bin = fakeDiskutil(root, 'true');
  const extra = { PATH: `${bin}:/usr/bin:/bin`, PADDOCK_INTERNAL_TMP_ROOT: join(root, 'internal-tmp') };
  const r = runJobTmpdir('setup', { root, extra });
  assert.equal(r.status, 0, r.stderr);
  assert.equal(r.exported.TMPDIR, join(root, 'runner-temp'));
  assert.ok(!existsSync(join(root, 'internal-tmp')));
  assert.match(r.stderr, /is the runner's own: its volume is internal/);
  const ext = fakeDiskutil(realpathSync(makeTempDir('paddock-job-tmpdir-')), 'false');
  for (const os of ['Linux', 'Windows']) {
    const o = runJobTmpdir('setup', { os, extra: { PATH: `${ext}:/usr/bin:/bin`, PADDOCK_INTERNAL_TMP_ROOT: join(root, 'other') } });
    assert.equal(o.exported.TMPDIR, join(o.root, 'runner-temp'), `${os} is unchanged`);
  }
});

test('job-tmpdir: a socket folder that is a link, has another name or is outside the root is never used or removed (another user\'s folder fails the same check, -O, which a test cannot fake without root)', () => {
  const f = runJobTmpdir('setup');
  const sockets = join(f.root, 'sockets');
  const elsewhere = join(f.root, 'elsewhere');
  mkdirSync(elsewhere);
  writeFileSync(join(elsewhere, 'keep'), '');
  symlinkSync(elsewhere, join(sockets, 'pd-linkedxx'));
  mkdirSync(join(sockets, 'other-name'));
  for (const bad of [join(sockets, 'pd-linkedxx'), elsewhere, join(sockets, 'other-name'), join(sockets, 'pd-missing', 'x')]) {
    const setup = runJobTmpdir('setup', { root: f.root, extra: { PADDOCK_SOCKET_BASE: bad } });
    const remove = runJobTmpdir('remove', { root: f.root, extra: { PADDOCK_SOCKET_BASE: bad } });
    if (existsSync(bad)) {
      assert.notEqual(setup.status, 0, `setup refuses ${bad}`);
      assert.notEqual(remove.status, 0, `remove refuses ${bad}`);
    }
  }
  assert.ok(existsSync(join(elsewhere, 'keep')), 'nothing behind the link was removed');
  assert.ok(existsSync(join(sockets, 'other-name')));
});

test('job-tmpdir: sweep removes the socket folders of jobs whose folder is gone, and only those', () => {
  const live = runJobTmpdir('setup');
  const sockets = join(live.root, 'sockets');
  const liveBase = live.exported.PADDOCK_SOCKET_BASE;
  const dead = join(sockets, 'pd-deadjob1');
  mkdirSync(dead, { mode: 0o700 });
  writeFileSync(join(dead, '.owner'), `${join(live.root, 'work', 'gone', 'tmp')}\n`);
  const noOwner = join(sockets, 'pd-noowner');
  mkdirSync(noOwner, { mode: 0o700 });
  const r = runJobTmpdir('sweep', { root: live.root });
  assert.equal(r.status, 0, r.stderr);
  assert.ok(!existsSync(dead), 'its job folder is gone: removed');
  assert.ok(existsSync(liveBase), 'a running job\'s folder stays');
  assert.ok(existsSync(noOwner), 'no .owner: not ours to judge, kept');
});

/** The jobs of every workflow with the OS they run on: 'container' (a Linux container), 'host' (macOS or Windows) or 'none'. */
function jobsWithHost() {
  const out = [];
  for (const file of readdirSync(WORKFLOWS).filter((f) => f.endsWith('.yml'))) {
    for (const job of parseJobs(read(join(WORKFLOWS, file)))) {
      const runsOn = /^ {4}runs-on: (.+)$/m.exec(job.text)?.[1] ?? '';
      const kind = !runsOn ? 'none' : runsOn.trim() === 'ubuntu-latest' ? 'container' : 'host';
      out.push({ file, job, kind, where: `${file}:${job.id}` });
    }
  }
  return out;
}
const setsJobTemp = (text) => /- uses: \.\/(?:\.paddock\/)?\.gitea\/actions\/job-isolation\n(?!\s+if: always\(\)\n\s+with:\n\s+mode: release)/.test(text) || /- uses: \.\/(?:\.paddock\/)?\.gitea\/actions\/job-tmpdir\n(?!\s+if: always\(\)\n\s+with:\n\s+mode: remove)/.test(text);

test('every job that runs check-temp-leaks gets its temp and socket folders first, checks only them (shared /tmp only in a container), and removes them last', () => {
  let checked = 0;
  for (const { job, kind, where } of jobsWithHost()) {
    if (!job.text.includes('check-temp-leaks.mjs')) continue; // the script itself, not its own tests (check-temp-leaks.test.mjs)
    checked += 1;
    const first = job.text.indexOf('check-temp-leaks.mjs');
    const setup = Math.max(job.text.search(/- uses: \.\/(?:\.paddock\/)?\.gitea\/actions\/job-isolation\n(?!\s+if: always)/), job.text.search(/- uses: \.\/(?:\.paddock\/)?\.gitea\/actions\/job-tmpdir\n(?!\s+if: always)/));
    assert.ok(setsJobTemp(job.text) && setup >= 0 && setup < first, `${where}: job-isolation (a host) or job-tmpdir before its first check-temp-leaks`);
    for (const [, args] of job.text.matchAll(/check-temp-leaks\.mjs([^\n]*)/g)) {
      assert.match(args, /--dir "\$PADDOCK_JOB_TEMP" --socket-dir "\$PADDOCK_SOCKET_BASE"/, `${where}: check-temp-leaks${args} scans the job's own folders`);
      if (kind === 'host') assert.doesNotMatch(args, /--shared/, `${where}: on a host /tmp is shared with local runs: no --shared`);
    }
    const end = Math.max(job.text.search(/- uses: \.\/(?:\.paddock\/)?\.gitea\/actions\/job-isolation\n\s+if: always\(\)\n\s+with:\n\s+mode: release/), job.text.search(/- uses: \.\/(?:\.paddock\/)?\.gitea\/actions\/job-tmpdir\n\s+if: always\(\)\n\s+with:\n\s+mode: remove/));
    assert.ok(end > job.text.lastIndexOf('check-temp-leaks.mjs'), `${where}: removes the folders after its last check, if: always()`);
  }
  assert.ok(checked >= 3, `found the jobs (${checked})`);
});

test('every job on a macOS or Windows host gets the job temp folder (job-isolation acquire or job-tmpdir), and only job-tmpdir.sh sets TMPDIR', () => {
  // Exempt, with the reason: a job that checks nothing out and writes no file (none now).
  const exempt = new Map();
  for (const { job, kind, where } of jobsWithHost()) {
    if (kind !== 'host' || exempt.has(where)) continue;
    assert.ok(setsJobTemp(withLocalActions(job.text)), `${where}: runs on a host without its own TMPDIR (the runner user's temp folder is local runs' too)`);
  }
  for (const where of exempt.keys()) assert.ok(jobsWithHost().some((j) => j.where === where && !j.job.text.includes('actions/checkout')), `${where}: still exempt (no checkout)`);
  // One owner (ER-22): no workflow, action or CI script writes TMPDIR, TMP or TEMP itself. The check also refuses a local
  // `TMP=` assignment and an `echo TEMP=` line, which cannot be told from a writer by text: rename the variable or reword the
  // line, never weaken the rule (a step's `TMP=` also changes TMP for its child processes on Windows).
  const listed = spawnSync('git', ['ls-files', '.gitea', 'conformance/ci', 'apps/*/scripts/ci'], { cwd: PADDOCK, encoding: 'utf8' });
  assert.equal(listed.status, 0, listed.stderr);
  const files = listed.stdout.split('\n').filter((f) => f && !/\.test\.mjs$|\.md$/.test(f));
  assert.ok(files.length > 10, `the files to check were listed (${files.length})`);
  const found = files.filter((f) => f !== 'conformance/ci/job-tmpdir.sh').flatMap((f) => tempWriterLines(read(join(PADDOCK, f))).map((l) => `${f}: ${l.trim()}`));
  assert.deepEqual(found, [], 'only conformance/ci/job-tmpdir.sh sets the temp folder variables');
});

/**
 * What may run before a host job has its own temp folder. On a Windows host Git bash's /tmp is the shared temp folder of the runner's
 * user, and run 11070 (dev-tool-prebuild) lost it in the middle of a script ("could not find /tmp, please create!", then `mktemp`
 * failed): only the job's own folder is the job's to keep. So the rule is a short list, not a search for what a script uses (a script
 * or an action that makes a temp file is not seen by a search of the workflow text: dev-tool-publish.sh, the gitleaks action).
 * Before the step that sets the folder (job-tmpdir, job-isolation's acquire, or build-jobs, which starts with job-tmpdir) a host job may
 * have only: a checkout, a `cmd` step (Git bash on PATH), and the named steps below, each with the reason it needs no temp file.
 */
const OWN_TEMP_STEP = /^\.\/(?:\.paddock\/)?\.gitea\/actions\/(?:job-tmpdir|job-isolation|build-jobs)$/;
// A setter with an `if:` of its own does not count: it may be skipped on the OS the job runs on (the `if: runner.os != 'Linux'` inside
// build-jobs is in the action, not on the job's step).
const setsOwnTemp = (step) => OWN_TEMP_STEP.test(step.uses ?? '') && !['release', 'remove'].includes(step.with?.mode) && step.if === undefined;
const GIT_BASH_STEP = 'Git bash on PATH (Windows)';
// The step is early only while it is this one: its name alone could hide any script behind the name.
const GIT_BASH_RUN = [
  'if not exist "%ProgramFiles%\\Git\\bin\\bash.exe" (echo Git for Windows is not installed on this runner & exit /b 1)',
  'echo %ProgramFiles%\\Git\\bin>>"%GITHUB_PATH%"',
].join('\n');
const isGitBashStep = (s) => s.name === GIT_BASH_STEP && s.shell === 'cmd' && (s.run ?? '').trim() === GIT_BASH_RUN;
const stepLabel = (step) => step.name ?? step.uses ?? (step.run ?? '').trim().split('\n')[0].slice(0, 80);
const EARLY_STEPS = new Map([
  ['app-release.yml:bundle:Rehearsal guard', 'reads two environment variables and prints; no file'],
  ['app-release.yml:bundle:The kit is this commit', 'compares two environment values; no file'],
  ['debrief.yml:tauri-smoke:Git bash on PATH (Windows)', 'cmd: prints whoami and checks bash.exe exists; no file; switches to the shared step with the next change to debrief.yml'],
  ['debrief.yml:bundle:Git bash on PATH (Windows)', 'cmd: prints whoami and checks bash.exe exists; no file; switches to the shared step with the next change to debrief.yml'],
  ['run-test.yml:run-test:Check the inputs', 'validates inputs with `case`; no file'],
  // decision 853 of 2026-12-21: the three RUSTUP_TOOLCHAIN=stable entries are replaced by the three guard entries below (none writes anything).
  ['shell-demo-release.yml:bundle:The image\'s Rust is the pinned one (Linux)', 'reads rust-toolchain.toml and rustc --version and prints; no file; Linux only'],
  ['workbench-demo-release.yml:bundle:The image\'s Rust is the pinned one (Linux)', 'reads rust-toolchain.toml and rustc --version and prints; no file; Linux only'],
  ['ci.yml:bundle:The image\'s Rust is the pinned one (Linux)', 'reads rust-toolchain.toml and rustc --version and prints; no file; Linux only'],
  ['ci.yml:bundle:This run\'s ./dev (Linux)', 'unpacks one artifact through receive-artifacts into the tool folder and compares its SHA-256; no temp file of the checkout; Linux only, never a tag'],
  ['shell-demo-release.yml:bundle:Build folder of the job (macOS)', 'one line to GITHUB_ENV'],
  ['workbench-demo-release.yml:bundle:Build folder of the job (macOS)', 'one line to GITHUB_ENV'],
  ['ci.yml:bundle:Build folder of the job (macOS)', 'one line to GITHUB_ENV'],
]);
// The installer jobs run their steps through the composite `bundle-app` action (rule 54, decision 784 e): its steps are the job's, in its
// order, so the check reads them in place of the one `uses:` line (a composite that is itself a setter, like job-isolation, is never opened).
const EXPANDED_ACTIONS = new Set(['bundle-app']);
const expandedSteps = (steps) =>
  steps.flatMap((s) => {
    const m = /^\.\/\.gitea\/actions\/([\w-]+)$/.exec(s.uses ?? '');
    return m && EXPANDED_ACTIONS.has(m[1]) ? parseYamlPackage(read(join(ACTIONS, m[1], 'action.yml'))).runs.steps : [s];
  });
/** The labels of the steps of a host job that come before its own temp folder and are not on the short list. */
const stepsBeforeOwnTemp = (steps, where, allowed = EARLY_STEPS) => {
  const at = steps.findIndex(setsOwnTemp);
  return (at < 0 ? steps : steps.slice(0, at))
    .filter((s) => !/^actions\/checkout@/.test(s.uses ?? '') && !isGitBashStep(s))
    .map(stepLabel)
    .filter((label) => !allowed.has(`${where}:${label}`));
};

test('only a checkout, a cmd step and the named early steps come before a host job has its own temp folder (positive controls included)', () => {
  const shaped = (...steps) => steps;
  // The reviewer's two examples: a script that makes a temp file, and an action that does.
  const publish = shaped({ run: 'bash conformance/ci/dev-tool-publish.sh --ci-tier x' }, { uses: './.gitea/actions/job-tmpdir' });
  const gitleaks = shaped({ uses: './.gitea/actions/gitleaks' }, { uses: './.gitea/actions/build-jobs' });
  const never = shaped({ run: 'blog=$(mktemp)' });
  const fine = shaped({ uses: 'actions/checkout@abc' }, { name: 'Git bash on PATH (Windows)', shell: 'cmd', run: GIT_BASH_RUN }, { uses: './.gitea/actions/job-isolation' }, { run: 'mktemp' });
  // The right name with another script, or another shell, is not the Git bash step.
  const named = shaped({ name: 'Git bash on PATH (Windows)', shell: 'cmd', run: 'bash -c mktemp > %TEMP%\\x' }, { uses: './.gitea/actions/job-tmpdir' });
  const otherShell = shaped({ name: 'Git bash on PATH (Windows)', shell: 'bash', run: GIT_BASH_RUN }, { uses: './.gitea/actions/job-tmpdir' });
  // A cmd step that starts bash and writes to %TEMP% is not the Git bash step.
  const cmdBash = shaped({ name: 'Make a temp file', shell: 'cmd', run: 'bash -c mktemp > %TEMP%\\x' }, { uses: './.gitea/actions/job-tmpdir' });
  // A setter that may be skipped does not count.
  const skipped = shaped({ uses: './.gitea/actions/job-isolation', if: "runner.os == 'macOS'" }, { run: 'mktemp' });
  assert.deepEqual(stepsBeforeOwnTemp(publish, 'x.yml:j'), ['bash conformance/ci/dev-tool-publish.sh --ci-tier x']);
  assert.deepEqual(stepsBeforeOwnTemp(gitleaks, 'x.yml:j'), ['./.gitea/actions/gitleaks']);
  assert.deepEqual(stepsBeforeOwnTemp(never, 'x.yml:j'), ['blog=$(mktemp)'], 'no step that sets the folder at all');
  assert.deepEqual(stepsBeforeOwnTemp(cmdBash, 'x.yml:j'), ['Make a temp file']);
  assert.deepEqual(stepsBeforeOwnTemp(named, 'x.yml:j'), ['Git bash on PATH (Windows)'], 'the name alone is not enough');
  assert.deepEqual(stepsBeforeOwnTemp(otherShell, 'x.yml:j'), ['Git bash on PATH (Windows)'], 'nor is the name with another shell');
  assert.deepEqual(stepsBeforeOwnTemp(skipped, 'x.yml:j'), ['./.gitea/actions/job-isolation', 'mktemp'], 'a setter with an if is not the setup');
  assert.deepEqual(stepsBeforeOwnTemp(fine, 'x.yml:j'), [], 'a checkout, a cmd step, then the folder: fine, and what follows is free');
  assert.deepEqual(stepsBeforeOwnTemp(never, 'x.yml:j', new Map([['x.yml:j:blog=$(mktemp)', 'reason']])), [], 'a listed step is allowed');
  assert.deepEqual(stepsBeforeOwnTemp(shaped({ uses: './.gitea/actions/job-isolation', with: { mode: 'release' } }), 'x.yml:j'), ['./.gitea/actions/job-isolation'], 'a release is not the setup');
  const found = [];
  const used = new Set();
  for (const file of readdirSync(WORKFLOWS).filter((f) => f.endsWith('.yml'))) {
    const jobs = parseYamlPackage(read(join(WORKFLOWS, file))).jobs ?? {};
    for (const { where, kind, job } of jobsWithHost().filter((j) => j.file === file && j.kind === 'host')) {
      const steps = expandedSteps(jobs[job.id]?.steps ?? []);
      for (const label of stepsBeforeOwnTemp(steps, where)) found.push(`${where}: ${label}`);
      for (const s of steps) if (EARLY_STEPS.has(`${where}:${stepLabel(s)}`)) used.add(`${where}:${stepLabel(s)}`);
    }
  }
  assert.deepEqual(found, [], 'a host job runs a step before its own temp folder that is not on the short list (EARLY_STEPS, with a reason)');
  assert.deepEqual([...EARLY_STEPS.keys()].filter((k) => !used.has(k)), [], 'an entry of the short list names a step that is not there any more');
});

test('build-jobs starts with the job temp folder step (before its own bash and the ./dev tool cache), on macOS and Windows, never in a Linux container', () => {
  const steps = parseYamlPackage(read(join(ACTIONS, 'build-jobs', 'action.yml'))).runs.steps;
  assert.equal(steps[0].uses, './.gitea/actions/job-tmpdir', 'its first step');
  assert.equal(steps[0].if, "runner.os != 'Linux'", 'not in a Linux container (one job per host there; its TMPDIR is its own already)');
  assert.ok(!steps[0].with || !steps[0].with.mode || steps[0].with.mode === 'setup');
  assert.ok(steps.findIndex((s) => s.uses === './.gitea/actions/dev-tool-cache') > 0, 'before the ./dev tool cache');
});

/**
 * The lines of a file that set TMPDIR, TMP or TEMP for later steps or child processes (comment lines ignored): in a file that
 * mentions GITHUB_ENV every `[echo|printf] [quote]VAR=` line (a heredoc body included), an export, a YAML env key, a line
 * that appends VAR= to GITHUB_ENV, and the PowerShell forms ($env:VAR = ..., Add-Content/Out-File to $env:GITHUB_ENV).
 */
function tempWriterLines(text) {
  const env = /GITHUB_ENV/.test(text);
  return text.split('\n').filter((l) => !l.trimStart().startsWith('#')).filter((l) =>
    (env && /^\s*(echo|printf)?\s*['"]?(TMPDIR|TMP|TEMP)=/.test(l)) ||
    /\$env:(TMPDIR|TMP|TEMP)\s*=/i.test(l) ||
    (/\b(Add-Content|Out-File)\b/i.test(l) && /\$env:GITHUB_ENV/i.test(l) && /(TMPDIR|TMP|TEMP)=/.test(l)) ||
    /\bexport\s+(TMPDIR|TMP|TEMP)=/.test(l) ||
    /^\s+(TMPDIR|TMP|TEMP):\s/.test(l) ||
    /\b(TMPDIR|TMP|TEMP)=[^\n]*>>\s*"?(\$\{?GITHUB_ENV|%GITHUB_ENV%)/.test(l));
}

test('the single-writer check catches every way a step can set the temp folder, and nothing else', () => {
  const caught = [
    ['echo', 'run: |\n  echo "TMPDIR=$t" >> "$GITHUB_ENV"'],
    ['echo in a block', 'run: |\n  {\n    echo "TMP=$t"\n  } >> "$GITHUB_ENV"'],
    ['printf', "printf 'TEMP=%s\\n' \"$t\" >> \"$GITHUB_ENV\""],
    ['cmd', 'echo TMP=C:\\t>>"%GITHUB_ENV%"'],
    ['heredoc', 'cat >> "$GITHUB_ENV" <<EOF\nTMPDIR=/x\nEOF'],
    ['export', 'export TMPDIR=/x'],
    ['YAML env key', 'env:\n  TMPDIR: /x'],
    ['PowerShell assignment', '$env:TEMP = "C:\\t"'],
    ['PowerShell Add-Content', 'Add-Content -Path $env:GITHUB_ENV -Value "TMP=C:\\t"'],
    ['PowerShell Out-File', '"TEMP=C:\\t" | Out-File -Append -FilePath $env:GITHUB_ENV'],
  ];
  for (const [what, text] of caught) assert.ok(tempWriterLines(text).length > 0, `${what}: ${text}`);
  for (const [what, text] of [
    ['a local variable', 'tmp=$(mktemp -d)\necho "PATH=x" >> "$GITHUB_ENV"'],
    ['a comment', '# echo "TMPDIR=x" >> "$GITHUB_ENV"'],
    ['reading it', 'echo "temp folder: $TMPDIR"\n>> "$GITHUB_ENV"'],
    ['another variable', 'echo "MY_TMPDIR_HINT=x" >> "$GITHUB_ENV"'],
  ]) assert.deepEqual(tempWriterLines(text), [], what);
});

/** Every file that may run on a host runner and so must ask ci-home.sh for the CI home: all workflows, all shared actions, the shared
 * and the apps' CI scripts. */
function ciFiles() {
  const listed = spawnSync('git', ['ls-files', '.gitea/workflows/*.yml', '.gitea/actions/*/action.yml', 'conformance/ci/*.sh', 'apps/*/scripts/ci/*'], { cwd: PADDOCK, encoding: 'utf8' });
  assert.equal(listed.status, 0, listed.stderr);
  return listed.stdout.split('\n').filter((f) => f && !f.endsWith('.test.mjs') && f !== 'conformance/ci/ci-home.sh');
}

/** Script lines (not comments or descriptions) that spell out the default cache root. Exceptions are explicit: the Windows
 * %USERPROFILE% lines (cmd cannot run the bash script) and the demos' own CARGO_TARGET_DIR lines. */
function hardCodedCacheRoot() {
  const exempt = (f, l) => /%USERPROFILE%/.test(l) || (/^\.gitea\/workflows\/(shell|workbench)-demo-release\.yml$/.test(f) && /CARGO_TARGET_DIR=/.test(l));
  const found = [];
  for (const f of ciFiles()) {
    for (const l of read(join(PADDOCK, f)).split('\n')) {
      if (/^\s*(#|description:)/.test(l) || exempt(f, l)) continue;
      if (/\$HOME\/\.paddock-ci|\$\{HOME\}\/\.paddock-ci|PADDOCK_CI_HOME:-|~\/\.paddock-ci/.test(l)) found.push(`${f}: ${l.trim()}`);
    }
  }
  return found;
}

test('ci-home.sh is always assigned first: no workflow or action line takes it inside another command (bash -e would not stop)', () => {
  const found = [];
  for (const f of ciFiles()) {
    for (const l of read(join(PADDOCK, f)).split('\n')) {
      if (/^\s*#/.test(l)) continue;
      if (/\$\([^)]*ci-home\.sh/.test(l) && !/^\s*[A-Za-z_]\w*="\$\(bash [^#]*ci-home\.sh"?\)"\s*(#.*)?$/.test(l)) found.push(`${f}: ${l.trim()}`);
    }
  }
  assert.deepEqual(found, [], 'assign first (home="$(bash .../ci-home.sh)"), then use $home');
});

test('ci-home: PADDOCK_CI_HOME relocates the CI home, a missing relocated home stops the job, and nothing hard-codes the default', () => {
  const root = realpathSync(makeTempDir('paddock-ci-home-'));
  const run = (env) => spawnSync('bash', [join(PADDOCK, 'conformance', 'ci', 'ci-home.sh')], { env: { PATH: '/usr/bin:/bin', ...env }, encoding: 'utf8' });
  const def = run({ HOME: join(root, 'home') });
  assert.equal(def.status, 0, def.stderr);
  assert.equal(def.stdout.trim(), join(root, 'home', '.paddock-ci'));
  assert.ok(existsSync(join(root, 'home', '.paddock-ci')), 'the default home is created on first use');
  const disk = join(root, 'disk');
  const gone = run({ HOME: join(root, 'home'), PADDOCK_CI_HOME: disk });
  assert.notEqual(gone.status, 0, 'an unmounted relocated home must stop the job');
  assert.match(gone.stderr, /PADDOCK_CI_HOME .* does not exist: is its disk mounted/);
  assert.equal(gone.stdout, '', 'nothing is printed for a later step to use');
  assert.ok(!existsSync(disk), 'the relocated home is not recreated');
  mkdirSync(disk);
  const there0 = run({ HOME: join(root, 'home'), PADDOCK_CI_HOME: disk + '/' });
  assert.equal(there0.stdout.trim(), disk, 'a trailing slash is normalised');
  const rel = run({ HOME: join(root, 'home'), PADDOCK_CI_HOME: 'disk' });
  assert.notEqual(rel.status, 0, 'a relative PADDOCK_CI_HOME is refused');
  assert.match(rel.stderr, /not an absolute path/);
  assert.equal(rel.stdout, '');
  symlinkSync(disk, join(root, 'link'));
  assert.equal(run({ HOME: join(root, 'home'), PADDOCK_CI_HOME: join(root, 'link') }).stdout.trim(), disk, 'a link is resolved');
  const there = run({ HOME: join(root, 'home'), PADDOCK_CI_HOME: disk });
  assert.equal(there.stdout.trim(), disk);
  // build-folder follows it (and fails the same way).
  const ws = join(root, 'ws');
  mkdirSync(join(ws, '.cargo'), { recursive: true });
  writeFileSync(join(ws, '.cargo', 'config.toml'), 'include = [{ path = "ci.toml", optional = true }]\n');
  const bf = (home) => spawnSync('bash', [join(PADDOCK, 'conformance', 'ci', 'build-folder.sh'), ws, 'x-app'], {
    env: { PATH: '/usr/bin:/bin', HOME: join(root, 'home'), RUNNER_OS: 'macOS', GITHUB_ENV: join(root, 'env'), PADDOCK_CI_HOME: home, PADDOCK_CI_SLOT: 's1' }, encoding: 'utf8' });
  assert.equal(bf(disk).status, 0);
  assert.ok(existsSync(join(disk, 'target-x-app-s1')), 'the job slot\'s build folder in the relocated home');
  assert.notEqual(bf(join(root, 'unmounted')).status, 0);
  assert.ok(!existsSync(join(root, 'unmounted')));
  assert.deepEqual(hardCodedCacheRoot(), [], 'one implementation: ask conformance/ci/ci-home.sh');
});

// ---- macOS' bash 3.2 (`shell: bash` on the Mac host runner is /bin/bash 3.2.57) ----

/**
 * The lines of a shell script that bash 3.2 cannot parse: an apostrophe inside `${VAR:?...}`, `:-`, `:+` or `:=` within
 * double quotes (3.2 takes it as the start of a quoted word), and a `case` with unparenthesised patterns inside `$(...)`
 * (3.2 takes the pattern's `)` as the end of the command substitution; write the patterns as `(a)`). Comments are ignored.
 */
function bash32Traps(text) {
  const lines = text.split('\n');
  const found = [];
  const code = (l) => l.replace(/(^|\s)#.*$/, '');
  // An apostrophe in the word of ${VAR:-word} (any of :? :- :+ := and their colon-less forms) inside double quotes, outside
  // a $(...) within the word, where it is fine.
  const apostropheInWord = (l) => {
    let quoted = false;
    for (let k = 0; k < l.length; k += 1) {
      if (l[k] === '\\') {
        k += 1;
        continue;
      }
      if (l[k] === '"') quoted = !quoted;
      if (!quoted || l[k] !== '$' || l[k + 1] !== '{') continue;
      const m = /^\$\{([A-Za-z_][A-Za-z0-9_]*|[0-9]+|[@*#?$!-]):?[-?+=]/.exec(l.slice(k));
      if (!m) continue;
      let depth = 0;
      for (let j = k + m[0].length; j < l.length; j += 1) {
        if (l[j] === '$' && l[j + 1] === '(') {
          depth += 1;
          j += 1;
        } else if (depth > 0 && l[j] === ')') depth -= 1;
        else if (depth === 0 && l[j] === '}') break;
        else if (depth === 0 && l[j] === "'") return true;
      }
    }
    return false;
  };
  lines.forEach((l, i) => {
    if (apostropheInWord(code(l))) found.push(`${i + 1}: ${l.trim()}`);
  });
  // Inside an open $( ... ), a case whose pattern lines do not start with "(".
  let depth = 0;
  let inCase = false;
  lines.forEach((raw, i) => {
    const l = code(raw);
    if (inCase && !/^\s*esac\b/.test(l)) {
      // A pattern line's ")" is not a closing parenthesis: no counting on it.
      if (/^\s*[^\s(][^)]*\)(\s|$)/.test(l)) found.push(`${i + 1}: ${raw.trim()}`);
      if (/^\s*\(?[^)]*\)(\s|$)/.test(l)) return;
    }
    if (inCase && /^\s*esac\b/.test(l)) inCase = false;
    for (let k = 0; k < l.length; k += 1) {
      if (l[k] === '$' && l[k + 1] === '(') {
        depth += 1;
        k += 1;
      } else if (depth > 0 && l[k] === '(') depth += 1;
      else if (depth > 0 && l[k] === ')') depth -= 1;
    }
    if (depth > 0 && /\bcase\b.*\bin\s*$/.test(l)) inCase = true;
  });
  return found;
}

test('the bash 3.2 check finds both traps and passes their safe forms', () => {
  for (const [what, text] of [
    [':? with an apostrophe', 'x="${A:?the runner\'s folder}"'],
    [':- with an apostrophe', 'echo "${A:-it\'s}"'],
    [':+ with an apostrophe', 'echo "${A:+it\'s set}"'],
    [':= with an apostrophe', 'echo "${A:=it\'s}"'],
    ['a positional parameter', 'echo "${1:-it\'s}"'],
    ['without the colon', 'echo "${A-it\'s}"'],
    ['case in $(...)', 'x=$(case "$1" in\n  a) echo A ;;\n  *) echo B ;;\nesac)'],
  ]) assert.ok(bash32Traps(text).length > 0, what);
  for (const [what, text] of [
    ['no apostrophe', 'x="${A:?the folder of the runner}"'],
    ['outside double quotes', "x=${A:-'it'}"],
    ['quotes inside a $(...) in the word', 'app="${1:-$(find "$b" -name \'*.app\' | head -1)}"'],
    ['$(...) inside a case branch', 'case "$1" in\n  a) y="$(echo B)" ;;\nesac'],
    ['parenthesised patterns in $(...)', 'x=$(case "$1" in\n  (a) echo A ;;\n  (*) echo B ;;\nesac)'],
    ['a comment', "# echo \"${A:-it's}\""],
  ]) assert.deepEqual(bash32Traps(text), [], what);
});

/** The tracked *.sh files a workflow or action runs (named in any of their texts by file name: over-selecting is safe). */
function scriptsRunByCi() {
  const listed = spawnSync('git', ['ls-files', '*.sh', '.gitea'], { cwd: PADDOCK, encoding: 'utf8' });
  assert.equal(listed.status, 0, listed.stderr);
  const files = listed.stdout.split('\n').filter(Boolean);
  const ci = files.filter((f) => /^\.gitea\/(workflows\/[^/]+\.ya?ml|actions\/[^/]+\/action\.ya?ml)$/.test(f)).map((f) => read(join(PADDOCK, f))).join('\n');
  return files.filter((f) => f.endsWith('.sh') && new RegExp(`(^|[/\\s"'$])${posixBase(f).replace(/[.]/g, '\\.')}(?![A-Za-z0-9_.-])`).test(ci));
}
const posixBase = (f) => f.split('/').pop();

/** The bash run blocks a macOS host runs: every bash step of a shared action, and every bash step of a job that can run on macOS. */
function macRunBlocks() {
  const out = [];
  const bashSteps = (where, text) => {
    for (const st of parseSteps(text)) {
      if (!st.run || /^\s*shell:\s*(cmd|pwsh|powershell)\b/m.test(st.text)) continue;
      out.push({ where: `${where} step ${st.name ?? st.line}`, run: st.run.replace(/\$\{\{[^}]*\}\}/g, 'X') });
    }
  };
  for (const a of readdirSync(ACTIONS)) {
    const file = join(ACTIONS, a, 'action.yml');
    if (existsSync(file)) bashSteps(`.gitea/actions/${a}`, read(file));
  }
  for (const { file, job } of jobsWithHost()) {
    const runsOn = /^ {4}runs-on: (.+)$/m.exec(job.text)?.[1] ?? '';
    if (/macos|matrix\.os|inputs\./.test(runsOn) && (!/matrix\.os/.test(runsOn) || /macos/.test(job.text))) bashSteps(`${file}:${job.id}`, job.text);
  }
  return out;
}

test('the CI scripts and macOS run blocks parse under macOS\' bash 3.2: neither trap, and /bin/bash -n -O extglob where it exists', () => {
  const files = scriptsRunByCi();
  for (const must of ['conformance/ci/job-isolation.sh', 'conformance/ci/job-tmpdir.sh', 'conformance/release/macos-verify-bundle.sh', 'scripts/demo/verify-macos.sh']) {
    assert.ok(files.includes(must), `${must} is found as run by CI`);
  }
  const blocks = macRunBlocks();
  assert.ok(blocks.length > 20, `found the macOS run blocks (${blocks.length})`);
  const traps = [
    ...files.flatMap((f) => bash32Traps(read(join(PADDOCK, f))).map((t) => `${f}:${t}`)),
    ...blocks.flatMap((b) => bash32Traps(b.run).map((t) => `${b.where}:${t}`)),
  ];
  assert.deepEqual(traps, [], 'bash 3.2 cannot parse these lines');
  if (!existsSync('/bin/bash')) return;
  // extglob always on: job-isolation.sh turns it on before the code that needs it, and -n does not run shopt.
  const parse = (text) => spawnSync('/bin/bash', ['-n', '-O', 'extglob'], { input: text, encoding: 'utf8' });
  for (const f of files) {
    const r = parse(read(join(PADDOCK, f)));
    assert.equal(r.status, 0, `${f}: ${r.stderr}`);
  }
  for (const b of blocks) {
    const r = parse(b.run);
    assert.equal(r.status, 0, `${b.where}: ${r.stderr}`);
  }
});

test('every release workflow whose app imports @decryp7/paddock-ui builds the shared UI (prepare) before the app build', () => {
  const callers = readdirSync(WORKFLOWS).filter((f) => f !== 'app-release.yml' && /-release\.yml$/.test(f) && read(join(WORKFLOWS, f)).includes('./.gitea/workflows/app-release.yml'));
  assert.ok(callers.includes('dyno-release.yml'), 'the callers of app-release.yml are found');
  const importsShared = (dir) => {
    // The app build's own imports: the specs and the test setup are not built into the installer (Pitcrew's specs use the shared test kit only).
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      const p = join(dir, e.name);
      if (e.isDirectory() ? importsShared(p) : /\.ts$/.test(e.name) && !/\.spec\.ts$|^test-setup\.ts$/.test(e.name) && read(p).includes('@decryp7/paddock-ui')) return true;
    }
    return false;
  };
  for (const f of callers) {
    const text = read(join(WORKFLOWS, f));
    const appDir = /^\s*app-dir:\s*(apps\/\S+)/m.exec(text)?.[1];
    assert.ok(appDir, `${f} names its app-dir`);
    if (!importsShared(join(PADDOCK, appDir, 'src'))) continue;
    const prepare = /^\s*prepare:\s*(.+)$/m.exec(text)?.[1] ?? '';
    assert.match(prepare, /build -w ui/, `${f}: ${appDir} imports @decryp7/paddock-ui, which resolves from ui/dist, so the bundle job needs prepare: npm run build -w ui`);
  }
});

// No machine numbers (user decisions 605 to 607, 612, 613, 652): the agents' local cap of two rustc (ER-24) once leaked into CI scripts, and
// each runner class spelled its own number. Now no job, thread or worker number is set by our tooling in any environment: each tool
// uses its own default, the operating system shares the machine, and the runner's own capacity is the only number of jobs.
// conformance/ci/build-jobs.sh (and `./dev ci build-jobs`, held equal by tools/paddock-dev/tests/it/build_jobs.rs) only logs the load.
const buildJobs = (env, args = []) =>
  spawnSync('bash', [join(PADDOCK, 'conformance/ci/build-jobs.sh'), ...args], {
    encoding: 'utf8',
    env: { PATH: process.env.PATH, HOME: process.env.HOME, ...env },
  });

test('build-jobs sets no job, thread or worker number for any runner class, split or caller variable', () => {
  const cases = [
    {},
    { RUNNER_OS: 'Linux' },
    { RUNNER_OS: 'macOS' },
    { RUNNER_OS: 'Windows' },
    { RUNNER_OS: 'Linux', CARGO_BUILD_JOBS: '3' },
    { PADDOCK_CI_BUILD_JOBS: '9', PADDOCK_CI_TEST_THREADS: '9', PADDOCK_CI_TEST_WORKERS: '9' },
  ];
  for (const env of cases) {
    for (const args of [[], ['3']]) {
      const dir = makeTempDir('build-jobs-');
      const envFile = join(dir, 'github-env');
      const r = buildJobs({ ...env, GITHUB_ENV: envFile }, args);
      assert.equal(r.status, 0, r.stderr);
      assert.equal(r.stdout, '', `no assignment is printed: ${JSON.stringify(env)}`);
      assert.equal(existsSync(envFile) ? read(envFile) : '', '', `nothing is appended to GITHUB_ENV: ${JSON.stringify(env)}`);
      assert.match(r.stderr, /^build-jobs: host at the start of the job: .*No job, thread or worker number is set/, r.stderr);
      rmSync(dir, { recursive: true, force: true });
    }
  }
});

test('no nextest profile sets test-threads: nextest uses its own default (every core) in every environment', () => {
  // Every nextest config of the repository, found through git (tools/throttle and the demos included), never from a hand list.
  const configs = spawnSync('git', ['ls-files', '--', '*/.config/nextest*.toml', '.config/nextest*.toml'], { cwd: PADDOCK, encoding: 'utf8' }).stdout.split('\n').filter(Boolean);
  assert.ok(configs.length >= 9 && configs.some((f) => f.startsWith('tools/throttle/')) && configs.some((f) => f.endsWith('nextest-demos.toml')), configs.join(', '));
  for (const f of configs) {
    const code = read(join(PADDOCK, f)).split('\n').filter((l) => !/^\s*#/.test(l)).join('\n');
    assert.doesNotMatch(code, /^\s*test-threads\s*=/m, `${f}: test-threads is a machine number; a test group names the resource it protects instead`);
  }
});

const workflowFiles = () => readdirSync(WORKFLOWS).filter((x) => /\.ya?ml$/.test(x));
const uncommented = (text) => text.split('\n').filter((l) => !/^\s*#/.test(l)).join('\n');

// A lint on the NAMES, not on digits: no CI file assigns ANY value to a variable that sizes a machine's work, whatever the value is
// (a number, `$jobs`, `$((a/b))`, `$(nproc)`, `${{ inputs.n }}`). Only a plain pass-through (`X="$X"`) and log text (an `echo` that writes to no
// file) are allowed. `--test-threads`, `max-parallel` and a fixed cargo `-j N` are flagged too, except where a reason stands in SIZING_ALLOWED.
const SIZING_NAMES = 'CARGO_BUILD_JOBS|NEXTEST_TEST_THREADS|RUST_TEST_THREADS|VITEST_MAX_WORKERS|PADDOCK_E2E_WORKERS|PADDOCK_TEST_CONCURRENCY|PADDOCK_CI_(?:BUILD_JOBS|TEST_THREADS|TEST_WORKERS|JOBS_PER_HOST|RESERVED_CORES|RESERVED_RAM_MB|RUSTC_MB|CORES|RAM_MB)';
const SIZING_ALLOWED = {
  '.gitea/workflows/setup-windows-tests.yml': { '--test-threads': 'the tests of tests/vm start programs and share one registry root: one at a time (a resource shared by tests, not a machine number)' },
};
const stripCode = (line) => line.replace(/^\s*(#|\/\/|rem\b).*$/i, '');
/** `file:line` of every line that sets a sizing variable to anything but itself, or carries a thread, parallel or `-j` number. */
export function sizingAssignments(files) {
  const offenders = [];
  const named = new RegExp(`\\b(${SIZING_NAMES})\\b`, 'g');
  for (const [f, text] of Object.entries(files)) {
    const lines = text.split('\n');
    lines.forEach((line, i) => {
      const code = stripCode(line);
      const at = `${f}:${i + 1}: ${line.trim()}`;
      const redirects = /(>>|[^=!<-]>\s*["']?[$\w./{])/.test(code);
      const isLog = /^\s*(echo|say|printf|console\.(log|warn|error))\b/.test(code) && !redirects;
      // An echo inside a `{ ...; } >> "$GITHUB_ENV"` block has its redirect on a later line: a file that writes GITHUB_ENV within a few lines
      // of it counts as writing it.
      const nearEnvFile = lines.slice(Math.max(0, i - 2), i + 10).some((l) => />>?\s*["']?\$\{?GITHUB_ENV/.test(l));
      for (const m of code.matchAll(named)) {
        const name = m[1];
        const rest = code.slice(m.index + name.length);
        const assigns =
          /^["']?\s*(=|:(?=\s|$))/.test(rest) ||
          new RegExp(`\\b(put|emit|export|set)\\s+["']?${name}\\b(?!["']?\\s*$)`).test(code) ||
          new RegExp(`\\.env\\(\\s*["']${name}["']`).test(code) ||
          new RegExp(`env(\\.${name}|\\[["']${name}["']\\])\\s*=`).test(code);
        if (!assigns || (isLog && !nearEnvFile && !/GITHUB_ENV/.test(code))) continue;
        const value = rest.replace(/^["']?\s*[=:]\s*/, '');
        // The plain pass-through: the value is the variable itself, nothing computed.
        if (new RegExp(`^["']?\\$\\{?${name}(:-)?\\}?["']?\\s*$`).test(value)) continue;
        offenders.push(at);
        break;
      }
      const allowed = SIZING_ALLOWED[f] ?? {};
      for (const [token, re] of [
        ['--test-threads', /--test-threads\b/],
        ['max-parallel', /\bmax-parallel\b/],
        ['--test-concurrency', /--test-concurrency\b/],
        ['--maxWorkers', /--max-?workers\b/i],
        ['--build-jobs', /--build-jobs\b/],
        ['-j', /\bcargo\b(?!\s+mutants)[^\n]*\s(-j\s*\S|-j\$|--jobs\b)/],
      ]) {
        if (re.test(code) && !allowed[token]) offenders.push(at);
      }
    });
  }
  return [...new Set(offenders)];
}

test('CI sets no job, thread or worker variable and no cargo command passes a fixed -j', () => {
  // Positive control (ER-33): each way of setting one is seen; a caller's own variable passed on is not.
  const seen = (text, f = 'a.sh') => sizingAssignments({ [f]: text }).length;
  for (const bad of [
    'env:\n  CARGO_BUILD_JOBS: 4\n',
    'env:\n  NEXTEST_TEST_THREADS: ${{ inputs.threads }}\n',
    'echo "NEXTEST_TEST_THREADS=2" >> "$GITHUB_ENV"\n',
    'echo "NEXTEST_TEST_THREADS=$threads" >> "$GITHUB_ENV"\n',
    'put NEXTEST_TEST_THREADS "$t" why\n',
    'export CARGO_BUILD_JOBS=$((cores / 2))\n',
    'CARGO_BUILD_JOBS=$(nproc)\n',
    'CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"\n',
    'cmd.env("RUST_TEST_THREADS", n)\n',
    'process.env.VITEST_MAX_WORKERS = String(w)\n',
    'cargo build -j 2\n',
    'cargo nextest run --test-threads 3\n',
    'strategy:\n  max-parallel: 2\n',
    'cargo build -j$N\n',
    'cargo build -j "$JOBS"\n',
    'cargo test --jobs 4\n',
    'npx vitest run --maxWorkers=3\n',
    'node --test --test-concurrency=4 x\n',
    'tool --build-jobs 3\n',
    '{\n  echo "CARGO_BUILD_JOBS=$n"\n  echo "NEXTEST_TEST_THREADS=$n"\n} >> "$GITHUB_ENV"\n',
    'make && CARGO_BUILD_JOBS=4 cargo build\n',
    'make; export NEXTEST_TEST_THREADS=2\n',
    'process.env["VITEST_MAX_WORKERS"] = "2"\n',
    'env:\n  PADDOCK_TEST_CONCURRENCY: 4\n',
  ]) assert.equal(seen(bad) > 0, true, bad);
  // A reason in SIZING_ALLOWED lets exactly its token through in exactly its file.
  assert.equal(seen('cargo test -- --test-threads 1\n', '.gitea/workflows/setup-windows-tests.yml'), 0);
  assert.equal(seen('cargo test -- --test-threads 1\n', '.gitea/workflows/other.yml'), 1);
  for (const ok of [
    'CARGO_BUILD_JOBS="$CARGO_BUILD_JOBS"\n',
    'echo "CARGO_BUILD_JOBS=$CARGO_BUILD_JOBS (set earlier)"\n',
    '# CARGO_BUILD_JOBS=4 in a comment\n',
    'description: "CARGO_BUILD_JOBS, NEXTEST_TEST_THREADS and PADDOCK_E2E_WORKERS are left to each tool"\n',
  ]) assert.equal(seen(ok), 0, ok);
  const files = {};
  const walk = (dir) => {
    for (const e of readdirSync(join(PADDOCK, dir), { withFileTypes: true })) {
      const p = `${dir}/${e.name}`;
      if (e.isDirectory()) walk(p);
      else if (/\.(ya?ml|sh|mjs)$/.test(e.name)) files[p] = read(join(PADDOCK, p));
    }
  };
  walk('.gitea');
  walk('conformance/ci');
  for (const f of workflowFiles()) {
    for (const m of read(join(WORKFLOWS, f)).matchAll(/\b(scripts\/[\w./-]+\.(?:sh|mjs))\b/g)) if (existsSync(join(PADDOCK, m[1]))) files[m[1]] = read(join(PADDOCK, m[1]));
  }
  assert.deepEqual(sizingAssignments(files), [], 'no machine number in CI: every tool uses its own default');
});

test('every job that runs cargo sets its build jobs (build-jobs or setup-rust); a host job before it takes a slot', () => {
  const builds = /\bcargo\s+(build|test|nextest|clippy|check|llvm-cov|mutants|fuzz|install|rustc|run|bench|doc|tauri)\b|\btauri build\b|actions\/(app-gates|tauri-bundle)\b|\bcargo\s+"\$\{[^}]+\}"\s+(clippy|test)\b/;
  const missing = [];
  for (const file of workflowFiles()) {
    for (const job of parseJobs(read(join(WORKFLOWS, file)))) {
      const t = uncommented(job.text);
      // A caller of a reusable workflow: the called workflow's jobs are checked themselves.
      if (/^\s{4}uses: \.\//m.test(t)) continue;
      // At least one of them unconditional (no `if:` of its own), so a skipped step never leaves the job without its jobs.
      const unconditional = /- uses: \.\/(?:\.?paddock\/)?\.gitea\/actions\/(build-jobs|setup-rust)[^\n]*\n(?!\s+if:)/;
      if (builds.test(t) && !unconditional.test(t)) missing.push(`${file} ${job.id}`);
      const iso = t.search(/uses: \.\/(?:\.paddock\/)?\.gitea\/actions\/job-isolation\s*\n/);
      if (iso < 0 || !/runs-on:[^\n]*(macos|windows|\$\{\{)/.test(t)) continue;
      const bj = t.search(/uses: \.\/(?:\.paddock\/)?\.gitea\/actions\/build-jobs\b/);
      assert.ok(bj >= 0 && bj < iso, `${file} ${job.id}: build-jobs before job-isolation (which builds paddock-dev with cargo)`);
    }
  }
  assert.deepEqual(missing, [], 'these jobs run cargo without build-jobs or setup-rust');
  const setup = read(join(ACTIONS, 'setup-rust', 'action.yml'));
  assert.match(setup, /bash "\$\{\{ github\.action_path \}\}\/\.\.\/\.\.\/\.\.\/conformance\/ci\/kit\.sh" build-jobs/);
  // ./dev ci build-jobs needs rustc: it comes after the toolchain step (kit.sh falls back to the script where there is none).
  assert.ok(setup.indexOf('- name: Rust toolchain') < setup.indexOf('- name: Build jobs for this runner'), 'build-jobs after the toolchain');
  assert.match(read(join(ACTIONS, 'build-jobs', 'action.yml')), /conformance\/ci\/kit\.sh" build-jobs "\$SPLIT"/, 'the build-jobs action runs ./dev ci build-jobs through the kit shim');
});

test('every workflow step that runs the ui Playwright config provides every port variable that config requires on CI', () => {
  const config = read(join(PADDOCK, 'ui', 'playwright.config.ts'));
  const required = [...config.matchAll(/e2ePort\('([A-Z_]+)'/g)].map((m) => m[1]);
  assert.ok(required.length >= 3, 'ui/playwright.config.ts names its port variables with e2ePort');
  let checked = 0;
  for (const f of readdirSync(WORKFLOWS).filter((n) => n.endsWith('.yml'))) {
    const text = read(join(WORKFLOWS, f));
    const uiShard = /^\s*working-directory: ui\s*$/m;
    for (const step of text.split(/\n\s*- (?=name:|uses:|run:)/)) {
      if (!/playwright test/.test(step) || !uiShard.test(step)) continue;
      checked++;
      for (const name of required) {
        assert.match(step, new RegExp(`\\b${name}\\b`), `${f}: a step runs the ui Playwright config without setting ${name} (e2ePort refuses a default on CI)`);
      }
    }
  }
  assert.ok(checked >= 2, 'the check found the release workflows\' ui Playwright steps');
});

test('the plan job guard keeps CI green under the documented C100 rollback (--warn) and fails when the line is gone', () => {
  const ci = read(join(WORKFLOWS, 'ci.yml'));
  const at = ci.indexOf('- name: C100 stays wired');
  assert.ok(at > 0, 'the guard step exists');
  const block = /run: \|\n((?: {10}.*\n|\n)+)/.exec(ci.slice(at))[1].replace(/^ {10}/gm, '');
  const run = (line) => {
    const dir = makeTempDir('guard-');
    mkdirSync(join(dir, '.gitea', 'workflows'), { recursive: true });
    for (const f of ['ci.yml', 'nightly.yml']) writeFileSync(join(dir, '.gitea', 'workflows', f), `jobs:\n  x:\n    steps:\n${line}\n`);
    const r = spawnSync('bash', ['-c', block], { cwd: dir, encoding: 'utf8' });
    rmSync(dir, { recursive: true, force: true });
    return r;
  };
  assert.equal(run('        run: ./dev gates check').status, 0);
  assert.equal(run('        run: ./dev gates check --warn').status, 0, 'the rollback of ADR 0060');
  const gone = run('        run: echo nothing');
  assert.equal(gone.status, 1);
  assert.match(gone.stdout, /::error file=.*C100 is not wired/);
});

// libFuzzer writes the inputs it finds to the FIRST corpus folder; the cached folder must come first or the corpus never grows.
// Two fuzz dirs with the same lock hash (or none) must not restore each other's caches: both keys name the fuzz dir.
test('app-fuzz.yml writes new inputs to the cached corpus and keys its caches by fuzz dir', () => {
  const text = read(join(WORKFLOWS, 'app-fuzz.yml'));
  const run = text.match(/cargo fuzz run "\$target" (\S+) (\S+) --/);
  assert.ok(run, 'the fuzz run step is found');
  assert.equal(run[1], '"corpus/$target"', 'the first corpus folder is the cached one (libFuzzer writes new inputs there)');
  const keys = [...text.matchAll(/^\s+(?:key|restore-keys): (.*)$/gm)].map((m) => m[1]);
  assert.ok(keys.length >= 4, 'the build and corpus caches have keys and restore keys');
  for (const k of keys) assert.match(k, /inputs\.fuzz-dir/, `cache key without the fuzz dir: ${k}`);
});

test('no workflow passes every secret on (`secrets: inherit`): a called workflow gets the secrets it names, nothing else', () => {
  const dir = join(PADDOCK, '.gitea', 'workflows');
  const files = readdirSync(dir).filter((f) => f.endsWith('.yml'));
  assert.ok(files.length > 10, `found the workflows (${files.length})`);
  for (const f of files) {
    const lines = readFileSync(join(dir, f), 'utf8').split('\n').filter((l) => !l.trim().startsWith('#'));
    assert.ok(!lines.some((l) => /^\s*secrets:\s*inherit\b/.test(l)), `${f}: \`secrets: inherit\` hands the signing keys to every called job; name each secret`);
  }
});

// Decision 383: only a tag (or its rehearsal) is a release. A rule-54 run (the throwaway ref's dispatch of each app's release workflow) and
// a manual run with gates build the same jobs on a branch: they take the prebuilt ./dev and the shared compile cache like any branch run.
const TAG_ONLY = /PADDOCK_DEV_DOWNLOAD: \$\{\{ (?:startsWith\(github\.ref, 'refs\/tags\/'\)|\(startsWith\(github\.ref, 'refs\/tags\/'\) \|\| matrix\.os != 'ubuntu-latest'\)) && '0' \|\| '' \}\}/;
const TAG_OR_REHEARSAL = /PADDOCK_DEV_DOWNLOAD: \$\{\{ \(startsWith\(github\.ref, 'refs\/tags\/'\) \|\| inputs\.rehearsal == true(?: \|\| matrix\.os != 'ubuntu-latest')?\) && '0' \|\| '' \}\}/;

test('only a tag run builds ./dev from source: publish jobs say "0", installer and gate jobs the tag rule, never `inputs.release` (decision 383)', () => {
  const dir = join(PADDOCK, '.gitea', 'workflows');
  const jobsOf = (file) => parseJobs(readFileSync(join(dir, file), 'utf8'));
  // The jobs that publish: they run only on a tag (or stand in for it in a rehearsal), so they keep the literal.
  const publish = { 'app-release.yml': ['release', 'rehearse-release'], 'debrief.yml': ['release'] };
  for (const [file, ids] of Object.entries(publish)) {
    for (const id of ids) {
      const job = jobsOf(file).find((j) => j.id === id);
      assert.ok(job, `${file}: job ${id} exists`);
      assert.match(job.text, /\n    env:\n(?:      .*\n|\s*\n)*?      PADDOCK_DEV_DOWNLOAD: "0"/, `${file}:${id}: a publish job builds the tool from source`);
    }
  }
  // Every other job of a release workflow (installers, gates, plan, units) builds from source on a tag only.
  let checked = 0;
  for (const file of readdirSync(dir).filter((f) => f.endsWith('-release.yml') || f === 'debrief.yml')) {
    for (const job of jobsOf(file)) {
      if ((publish[file] ?? []).includes(job.id) || !/PADDOCK_DEV_DOWNLOAD:/.test(job.text)) continue;
      const rule = file === 'app-release.yml' ? TAG_OR_REHEARSAL : TAG_ONLY;
      for (const line of job.text.split('\n').filter((l) => /^\s*PADDOCK_DEV_DOWNLOAD:/.test(l))) {
        assert.match(line, rule, `${file}:${job.id}: a rule-54 or manual run of this job is not a release: ${line.trim()}`);
      }
      checked += 1;
    }
  }
  assert.ok(checked >= 8, `found the release workflows' build jobs (${checked})`);
  // ci.yml and the actions: a run with \`release: true\` (rule 54's gates) on a branch downloads the tool like any branch run.
  let tagJobs = 0;
  for (const job of jobsOf('ci.yml').filter((j) => j.text.includes('\n      PADDOCK_DEV_TOKEN:'))) {
    assert.match(job.text, TAG_ONLY, `ci.yml:${job.id}: only a run for a tag builds the tool from source`);
    tagJobs += 1;
  }
  assert.equal(tagJobs, 4, 'the ci.yml jobs that read the prebuilt tool with the credential at job level: two that take a host slot, crates and quick (the heavy tool and audit steps; setup-rust runs ./dev); ui (with the ESLint preset and icons steps), e2e, e2e-webkit (on Linux since 2026-11-25, ADR 0120) and tools (`./dev ci run`) and conformance set it on their ./dev steps only (WP-3 review), the app legs on the steps that make ./dev');
  // The landing run's installer job (rule 54, decision 784 e) is the one job of ci.yml that holds no read credential, and this is why:
  // its steps run `tauri build` of the commit's own code (build scripts, proc macros), so no secret may be in its environment (ER-54).
  // On a tag and on its Linux leg PADDOCK_DEV_DOWNLOAD is 0 (the kit takes its shell route, kit.sh release_reason); on the macOS and Windows
  // legs of a landing it is `local` (ADR 0022 amendment): the host's `bin` cache by content hash, no store, no token. Either way the job
  // is NOT "no ./dev": on a host `job-isolation acquire` runs the host's tool for its slot (run 11185: a Windows leg waited 2 m 45 s for its
  // build) and job-record runs it on every runner, so the job's text must not claim otherwise (the claim was false once and nothing caught it).
  const landingBundle = jobsOf('ci.yml').find((j) => j.id === 'bundle');
  assert.ok(landingBundle, 'ci.yml has the landing run\'s bundle job');
  assert.equal(
    loadWorkflow('ci.yml').jobs.bundle.env.PADDOCK_DEV_DOWNLOAD,
    "${{ startsWith(github.ref, 'refs/tags/') && '0' || 'local' }}",
    'ci.yml:bundle: 0 on a tag, local on every leg of every other run',
  );
  assert.doesNotMatch(landingBundle.text, /no \.\/dev is built or started|builds and runs no \.\/dev|pays no tool build/, 'ci.yml:bundle: a host leg runs the built tool for its slot, so the text must not say no ./dev runs');
  assert.match(readFileSync(join(PADDOCK, 'conformance', 'ci', 'job-isolation.sh'), 'utf8'), /dev_tool ci slot acquire/, 'positive control: the shell route of job-isolation acquire does run the tool, which is what the text above says');
  assert.doesNotMatch(landingBundle.text, /PADDOCK_DEV_TOKEN|secrets\./, 'ci.yml:bundle holds no secret');
  const root = join(PADDOCK, '.gitea');
  const texts = [...workflowTexts()].map(([f, t]) => [f, t]);
  for (const d of readdirSync(join(root, 'actions'))) {
    const f = join(root, 'actions', d, 'action.yml');
    if (existsSync(f)) texts.push([join('actions', d), readFileSync(f, 'utf8')]);
  }
  const fromRelease = texts.flatMap(([f, t]) => t.split('\n').filter((l) => /PADDOCK_DEV_DOWNLOAD:.*inputs\.release\b/.test(l)).map((l) => `${f}: ${l.trim()}`));
  assert.deepEqual(fromRelease, [], 'no workflow or action makes a `release` input (rule 54, a manual gates run) build ./dev from source');
});

test('a macOS or Windows installer leg of a release workflow keeps the shell path: a branch run never builds ./dev there (decision 383, run 10226)', () => {
  // Measured on workbench-demo-release.yml, run 10226 against 10219: with the tool no longer forced to source on every leg, the
  // macOS bundle leg built ./dev in 68 s and the Windows one in 163 s (whole jobs +122 s and +133 s) on the two single-machine runners
  // rule 54 waits for; before, the shell path made no ./dev there (0 s and 4 s). Only the Linux leg gains (147 s to 9 s), so only it drops "0".
  const dir = join(PADDOCK, '.gitea', 'workflows');
  const OFF_LINUX = /matrix\.os != 'ubuntu-latest'/;
  let legs = 0;
  for (const file of readdirSync(dir).filter((f) => f.endsWith('-release.yml') || f === 'debrief.yml')) {
    for (const job of parseJobs(readFileSync(join(dir, file), 'utf8')).filter((j) => j.id === 'bundle')) {
      if (!/(macos|windows)-latest/.test(job.text)) continue; // no macOS or Windows leg
      const lines = job.text.split('\n').filter((l) => /^\s*PADDOCK_DEV_DOWNLOAD:/.test(l));
      assert.equal(lines.length, 1, `${file}:${job.id}: one PADDOCK_DEV_DOWNLOAD line`);
      assert.ok(
        /PADDOCK_DEV_DOWNLOAD: "0"/.test(lines[0]) || OFF_LINUX.test(lines[0]),
        `${file}:${job.id}: the macOS and Windows legs must keep PADDOCK_DEV_DOWNLOAD "0" (\`matrix.os != 'ubuntu-latest'\` in the expression): ${lines[0].trim()}`,
      );
      legs += 1;
    }
  }
  assert.ok(legs >= 4, `found the release workflows' bundle jobs with a macOS or Windows leg (${legs}: app-release, debrief, the two demos)`);
});

test('dev-tool.yml publishes only from main, in every job (ADR 0022: the store is written only by main)', () => {
  const jobs = parseJobs(readFileSync(join(PADDOCK, '.gitea', 'workflows', 'dev-tool.yml'), 'utf8'));
  assert.ok(jobs.length >= 2, 'the publish jobs');
  for (const job of jobs) assert.match(job.text, /\n    if: \$\{\{ github\.ref == 'refs\/heads\/main'/, `dev-tool.yml:${job.id}: runs only on refs/heads/main`);
});

const TAG_RULE = /PADDOCK_DEV_DOWNLOAD: (?:"0"|\$\{\{ \(startsWith\(github\.ref, 'refs\/tags\/'\) \|\| inputs\.rehearsal == true(?: \|\| matrix\.os != 'ubuntu-latest')?\) && '0' \|\| '' \}\}|\$\{\{ \(startsWith\(github\.ref, 'refs\/tags\/'\) \|\| matrix\.os != 'ubuntu-latest'\) && '0' \|\| '' \}\}|\$\{\{ startsWith\(github\.ref, 'refs\/tags\/'\) && '0' \|\| '' \}\}|\$\{\{ startsWith\(github\.ref, 'refs\/tags\/'\) && '0' \|\| 'local' \}\}|\$\{\{ \(inputs\.release == true \|\| startsWith\(github\.ref, 'refs\/tags\/'\)\) && '0' \|\| '' \}\}|\$\{\{ \(inputs\.release == 'true' \|\| startsWith\(github\.ref, 'refs\/tags\/'\)\) && '0' \|\| '' \}\})/;

/**
 * Where a tag run could still download the tool (ADR 0022: tag jobs bypass every cache). Two rules, both on parsed jobs and steps:
 * (token) the rule sits in the same env block as PADDOCK_DEV_TOKEN, or in the job env when the token is on a step; (usage) every job
 * that runs ./dev (a `./dev` command, or job-isolation, which runs it) has the rule in its job env, or in the step's own env for a
 * `./dev` command. The plan action is covered by its own file (token rule) since it sets the rule where it runs ./dev.
 */
function tagRuleProblems(file, text, isAction = false) {
  const problems = [];
  if (isAction) {
    if (/PADDOCK_DEV_TOKEN:/.test(text) && !TAG_RULE.test(text)) problems.push(`${file}: PADDOCK_DEV_TOKEN without the tag rule`);
    return problems;
  }
  for (const job of parseJobs(text)) {
    const head = job.text.split('\n    steps:')[0];
    const jobRule = TAG_RULE.test(head);
    // `local` (ADR 0022 amendment) is the cache-only mode of a job that holds no read credential: beside a token or a secret it would be a
    // job that may download under a name that says it does not.
    if (/'local'/.test(job.text) && /PADDOCK_DEV_TOKEN|secrets\./.test(job.text)) problems.push(`${file}:${job.id}: PADDOCK_DEV_DOWNLOAD local beside a token or a secret`);
    if (/\n    env:\n(?:      .*\n|\s*\n)*?      PADDOCK_DEV_TOKEN:/.test(`${head}\n`) && !jobRule) problems.push(`${file}:${job.id}: the job env has PADDOCK_DEV_TOKEN but not the tag rule`);
    for (const step of parseSteps(job.text)) {
      const own = TAG_RULE.test(step.text);
      if (/^\s*PADDOCK_DEV_TOKEN:/m.test(step.text) && !own && !jobRule) problems.push(`${file}:${job.id}:${step.line}: a step env has PADDOCK_DEV_TOKEN but neither it nor the job has the tag rule`);
      if (/actions\/(?:job-isolation|bundle-app)\b/.test(step.text) && !jobRule) problems.push(`${file}:${job.id}:${step.line}: job-isolation runs ./dev, the job env has no tag rule`);
      if (/(?:^|[\s"(=;&|])\.\/dev\s/m.test(step.text.split('\n').filter((l) => !l.trim().startsWith('#')).join('\n')) && !own && !jobRule) problems.push(`${file}:${job.id}:${step.line}: runs ./dev without the tag rule in the step or job env`);
    }
  }
  return problems;
}

function workflowTexts() {
  const root = join(PADDOCK, '.gitea');
  const out = new Map();
  for (const f of readdirSync(join(root, 'workflows')).filter((n) => n.endsWith('.yml') && n !== 'dev-tool.yml')) out.set(join('workflows', f), readFileSync(join(root, 'workflows', f), 'utf8'));
  return out;
}

test('every place a tag run could download ./dev says it must not (token rule and usage rule, parsed jobs and steps)', () => {
  const root = join(PADDOCK, '.gitea');
  const problems = [];
  for (const [file, text] of workflowTexts()) problems.push(...tagRuleProblems(file, text));
  for (const d of readdirSync(join(root, 'actions'))) {
    const f = join(root, 'actions', d, 'action.yml');
    if (existsSync(f)) problems.push(...tagRuleProblems(join('actions', d), readFileSync(f, 'utf8'), true));
  }
  assert.deepEqual(problems, []);
  // The plan action runs ./dev for every release workflow: it must carry the rule itself.
  assert.match(readFileSync(join(root, 'actions', 'plan', 'action.yml'), 'utf8'), TAG_RULE, 'the plan action has the tag rule');
  // The Debrief host jobs that run ./dev through job-isolation get the token and the rule too.
  const debrief = parseJobs(workflowTexts().get(join('workflows', 'debrief.yml')));
  for (const id of ['rust-test-macos', 'tauri-smoke']) {
    const job = debrief.find((j) => j.id === id);
    assert.ok(job, `debrief.yml:${id} exists`);
    assert.match(job.text, /PADDOCK_DEV_TOKEN:/, `debrief.yml:${id}: reads the prebuilt tool`);
  }
});

test('the tag-rule check sees a mutated workflow: a token without the rule, and a ./dev user without any', () => {
  const texts = workflowTexts();
  // Token rule: the rule removed from every env of ci.yml (its plan step and jobs keep the token).
  const ci = texts.get(join('workflows', 'ci.yml'));
  const noRule = ci.split('\n').filter((l) => !TAG_RULE.test(l)).join('\n');
  const tokenProblems = tagRuleProblems('ci.yml', noRule);
  assert.ok(tokenProblems.some((p) => p.includes('PADDOCK_DEV_TOKEN')), `token rule reports: ${tokenProblems.join(' | ')}`);
  // Usage rule: a release workflow whose bundle job no longer sets PADDOCK_DEV_DOWNLOAD (it has no token at all).
  const shell = texts.get(join('workflows', 'shell-demo-release.yml'));
  const usageProblems = tagRuleProblems('shell-demo-release.yml', shell.replace(/^ {6}PADDOCK_DEV_DOWNLOAD: .*\n/gm, ''));
  assert.ok(usageProblems.some((p) => p.includes('job-isolation runs ./dev')), `usage rule reports: ${usageProblems.join(' | ')}`);
  // `local` beside a token is a finding; `local` in a job without one is not.
  const localJob = ci.replace(/\n  bundle:\n/, '\n  bundle:\n').replace(/(\n  bundle:[\s\S]*?\n    env:\n)/, '$1      PADDOCK_DEV_TOKEN: ${{ secrets.BUILD_INPUTS_TOKEN }}\n');
  assert.ok(tagRuleProblems('ci.yml', localJob).some((p) => p.includes('local beside a token')), 'local beside PADDOCK_DEV_TOKEN is reported');
  assert.ok(!tagRuleProblems('ci.yml', ci).some((p) => p.includes('local beside')), 'positive control: the real bundle job has none');
  // And a direct `./dev` step without the rule (the plan job's: its job and its step set it).
  const plan = ci.replace(/^ {6}(?: {4})?PADDOCK_DEV_DOWNLOAD:.*\n/gm, '');
  assert.ok(tagRuleProblems('ci.yml', plan).some((p) => p.includes('runs ./dev')), 'a ./dev step without the rule is reported');
});

import { bashBeforeGitBash } from '../src/util/windows-bash.mjs';

test('no Windows host job runs a bash step before Git bash is on PATH (there bash is WSL: run 7880)', () => {
  const bad = [];
  for (const f of readdirSync(WORKFLOWS).filter((n) => n.endsWith('.yml'))) {
    for (const v of bashBeforeGitBash(read(join(WORKFLOWS, f)))) bad.push(`${f}: job ${v.job}, step "${v.step}" (${v.why})`);
  }
  assert.deepEqual(bad, []);
});

test('the bash-before-Git-bash check flags the 7880 shape and passes the fixed order, Linux-only steps and non-Windows jobs', () => {
  const wf = (steps, runsOn = '${{ matrix.os }}') => `jobs:\n  bundle:\n    runs-on: ${runsOn}\n    defaults:\n      run:\n        shell: bash\n    steps:\n${steps}`;
  const check = `      - name: The kit is this commit\n        run: |\n          echo hi\n`;
  const gitBash = `      - name: Git bash on PATH (Windows)\n        if: runner.os == 'Windows'\n        shell: cmd\n        run: |\n          echo x\n`;
  assert.equal(bashBeforeGitBash(wf(check + gitBash)).length, 1, 'positive control: bash step first');
  assert.equal(bashBeforeGitBash(wf(check)).length, 1, 'positive control: no Git bash step at all');
  assert.equal(bashBeforeGitBash(wf(`      - uses: ./.gitea/actions/build-jobs\n` + gitBash)).length, 1, 'positive control: composite action first');
  assert.deepEqual(bashBeforeGitBash(wf(gitBash + check)), []);
  assert.deepEqual(bashBeforeGitBash(wf(check.replace('        run', "        if: runner.os == 'Linux'\n        run") + gitBash)), []);
  assert.deepEqual(bashBeforeGitBash(wf(check, 'ubuntu-latest')), []);
});

// 2026-11-15 (user): the nightly's disk summary scanned the dev-targets folder, which a CI runner does not have, so it measured
// nothing; `./dev disk report` gives the same on the machine. No workflow or composite action step scans or reports the dev
// folders, in any spelling of the tool (./dev, dev, paddock-dev, $PADDOCK_DEV, bash ./dev).
const DEV_DISK = /(?:^|[\s;&|("'/])(?:\.\/)?(?:dev|paddock-dev(?:\.exe)?|"?\$\{?PADDOCK_DEV\}?"?)\s+disk\s+(?:scan|report)\b/m;

test('the dev-disk matcher knows every spelling of the tool', () => {
  for (const s of ['./dev disk scan', 'bash ./dev disk report --summary', 'dev disk scan', '"$PADDOCK_DEV" disk report', '${PADDOCK_DEV} disk scan', '/x/paddock-dev disk report', 'a && ./dev disk scan']) assert.match(s, DEV_DISK, s);
  for (const s of ['./dev disk check', 'echo dev disks', './dev diskscan', './dev ci run x']) assert.doesNotMatch(s, DEV_DISK, s);
});

test('no workflow or composite action step runs ./dev disk scan or ./dev disk report (a runner has no dev-targets folder)', () => {
  const found = [];
  for (const f of readdirSync(WORKFLOWS).filter((x) => /\.ya?ml$/.test(x))) {
    for (const [id, j] of Object.entries(loadWorkflow(f).jobs ?? {})) {
      for (const s of stepsOf(j)) if (DEV_DISK.test(String(s.run ?? ''))) found.push(`${f}: ${id}`);
    }
  }
  for (const n of names) {
    for (const s of stepsOf(loadAction(n))) if (DEV_DISK.test(String(s.run ?? ''))) found.push(`actions/${n}`);
  }
  assert.ok(names.length > 10, 'the composite actions are read');
  assert.deepEqual(found, [], 'remove these steps: run `./dev disk report` locally instead');
});

/** The workflow, action and template files under .gitea, each with its text. */
function giteaYaml() {
  const out = [];
  const walk = (dir) => {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      const p = join(dir, e.name);
      if (e.isDirectory()) walk(p);
      else if (/\.ya?ml$/.test(e.name)) out.push([relative(PADDOCK, p), read(p)]);
    }
  };
  walk(join(PADDOCK, '.gitea'));
  return out;
}

// ER-26: a floating `@v4` follows whatever the tag points at; the digest is what was verified (v4.3.0, 2026-11-20).
const CACHE_USE = /^\s*(?:-\s+)?uses:\s*actions\/cache(?:\/restore|\/save)?@(\S+)(.*)$/gm;
test('every actions/cache use under .gitea is pinned to the verified digest, with its version in a comment', () => {
  let uses = 0;
  for (const [file, text] of giteaYaml()) {
    for (const m of text.matchAll(CACHE_USE)) {
      uses++;
      assert.equal(m[1], '0057852bfaa89a56745cba8c7296529d2fc39830', `${file}: actions/cache is pinned to the v4.3.0 digest, not '${m[1]}'`);
      assert.match(m[2], /#\s*v4\.3\.0\s*$/, `${file}: the version is in a comment`);
    }
  }
  assert.ok(uses >= 25, `the pattern saw ${uses} uses: a pattern that sees none passes on nothing (ER-12)`);
  // Positive control: the pattern does see a floating tag.
  assert.equal([...'      - uses: actions/cache/save@v4\n'.matchAll(CACHE_USE)][0][1], 'v4');
});

test('no setup action or workflow uses the shared /sccache mount as a writable folder of its own, except the lanes setup-rust makes below it', () => {
  const offenders = [];
  for (const [file, text] of giteaYaml()) {
    const code = text.split('\n').filter((l) => !/^\s*(#|description:)/.test(l)).join('\n');
    if (/["'\s=]\/sccache(?!-)[\w/.-]*/.test(code) && file !== '.gitea/actions/setup-rust/action.yml') offenders.push(file);
  }
  assert.deepEqual(offenders, [], 'ADR 0111: shared state goes through a keyed cache or an artifact');
});

// ADR 0115, run 8576: setup-rust's build-jobs step ran ./dev (which builds the tool from source when it is missing) before the tool
// cache's restore, so 42 of 44 jobs rebuilt it in 130-176 s and the cache was never saved. Read through the workflow accessor
// (ER-42), not by grepping the files: the first step that runs ./dev is after the step that restores the tool.
const runsDev = (step) => typeof step.run === 'string' && /kit\.sh"? (?:build-jobs|host|isolation|build-env)|\/dev"? ci |\.\/dev ci /.test(step.run);
const usesToolCache = (step) => step.uses === './.gitea/actions/dev-tool-cache';

/** The index of the first step that runs ./dev and of the step that restores the tool, in an action's steps. */
function devOrder(steps) {
  return { firstDev: steps.findIndex(runsDev), restore: steps.findIndex(usesToolCache) };
}

for (const name of ['setup-rust', 'node-caches', 'build-jobs']) {
  test(`${name}: the dev tool cache is restored before the first ./dev call`, () => {
    const { firstDev, restore } = devOrder(stepsOf(loadAction(name)));
    assert.ok(firstDev >= 0, `${name} calls ./dev in a step (the finder sees it)`);
    assert.ok(restore >= 0, `${name} uses the dev-tool-cache action`);
    assert.ok(restore < firstDev, `${name}: the tool cache (step ${restore}) comes before its first ./dev call (step ${firstDev})`);
  });
}

test('the order check sees a ./dev call before the restore (positive control)', () => {
  const bad = [{ run: 'bash conformance/ci/kit.sh build-jobs' }, { uses: './.gitea/actions/dev-tool-cache' }];
  const { firstDev, restore } = devOrder(bad);
  assert.ok(restore > firstDev, 'the finder puts the ./dev call first, so the test above would fail');
  assert.equal(devOrder([{ uses: './.gitea/actions/dev-tool-cache' }, ...bad.slice(0, 1)]).restore, 0);
});

// The same order, over every Linux job of every workflow (the three tests above read three actions): a job's first ./dev call
// builds the tool from source (130-176 s) unless the tool cache restored it first, and the plan job that every other job needs
// is the one that seeds the cache, so a run on a new hash builds it once, not 30 times in parallel (download audit 2026-11-24:
// the plan, commits and licence jobs never used the cache; a hash's first run missed in every job at once). Local actions are
// expanded in order; a step's `env:` and a `dev-token` input reach the actions it calls, as on the runner.
const ACTION_REF = /^\.\/\.gitea\/actions\/(.+)$/;
const DEV_CALL = /kit\.sh"? (?:build-jobs|host|isolation|build-env)|\/dev"? ci |\.\/dev[ "]|\bbash "[^"]*\/dev" |\bbash (?:\.\/)?dev /;
/** The ordered ./dev calls and tool-cache uses of a job, with whether a download token reaches each (the job's, a step's or an input). */
export function toolOrder(steps, token, load, depth = 0) {
  const out = [];
  for (const s of steps) {
    const reach = s.env?.PADDOCK_DEV_TOKEN || s.with?.['dev-token'] || token;
    if (usesToolCache(s)) {
      if (String(s.if ?? '').trim() === 'false') continue; // a restore that never runs restores nothing
      out.push({ kind: 'cache', token: Boolean(reach), step: s.name || s.uses });
      continue;
    }
    const m = typeof s.uses === 'string' ? ACTION_REF.exec(s.uses) : null;
    if (m && depth < 4) { out.push(...toolOrder(stepsOf(load(m[1])), reach, load, depth + 1)); continue; }
    // `./dev --wrapper-hash` prints the hash of the wrapper's inputs and stops: it neither builds nor starts the tool (the header of `dev`)
    if (typeof s.run === 'string' && DEV_CALL.test(s.run.replace(/\.\/dev --wrapper-hash(?![\w-])/g, ''))) out.push({ kind: 'dev', token: Boolean(reach), step: s.name || s.run.split('\n')[0].slice(0, 60) });
  }
  return out;
}
/** Why a job does not use the tool cache before its first ./dev call, or '' when it does (or never could: it builds from source). */
export function toolCacheProblem(job, wfEnv, load) {
  const env = { ...wfEnv, ...job.env };
  if (String(env.PADDOCK_DEV_DOWNLOAD ?? '').replace(/["']/g, '') === '0') return '';   // builds from source by contract (ADR 0022 section 3.3)
  // `local` (ADR 0022 amendment) reads the host's cache and holds no token, so it is checked for the order without one.
  const local = /'local'/.test(String(env.PADDOCK_DEV_DOWNLOAD ?? ''));
  const order = toolOrder(stepsOf(job), env.PADDOCK_DEV_TOKEN, load);
  const dev = order.findIndex((x) => x.kind === 'dev');
  if (dev < 0 || (!order[dev].token && !local)) return '';                              // no ./dev call, or no download credential at all
  const cache = order.findIndex((x) => x.kind === 'cache');
  if (cache < 0 || cache > dev) return `the first ./dev call (${order[dev].step}) comes ${cache < 0 ? 'with no tool cache in the job' : 'before the tool cache'}`;
  if (!order[cache].token && !local) return `the tool cache (${order[cache].step}) gets no download token, so it reports usable=false and nothing is restored or saved`;
  return '';
}
const RELEASE_PATH = new Set(['tag.yml', 'tag-rehearsal.yml', 'throttle-release.yml']);   // a tag's own gates and a release build the tool from source
test('every Linux job restores the dev tool, with a download token, before its first ./dev call', () => {
  const problems = [];
  let jobs = 0;
  for (const file of readdirSync(WORKFLOWS).filter((f) => f.endsWith('.yml') && !RELEASE_PATH.has(f))) {
    const wf = loadWorkflow(file);
    for (const [id, job] of Object.entries(wf.jobs ?? {})) {
      const runsOn = String(job['runs-on'] ?? '');
      if (!job.steps || /macos|windows/.test(runsOn)) continue;
      jobs++;
      const why = toolCacheProblem(job, wf.env, loadAction);
      if (why) problems.push(`${file} job ${id}: ${why}`);
    }
  }
  assert.ok(jobs >= 30, `the check saw ${jobs} Linux jobs: one that sees none passes on nothing (ER-12)`);
  assert.deepEqual(problems, [], 'a ./dev call before the restore builds the tool in this job (130-176 s) and leaves nothing to save: put the dev-tool-cache use (env PADDOCK_DEV_TOKEN) first');
});
test('the job order check sees a ./dev call before the restore, a restore with no token, and passes a correct job (positive controls)', () => {
  const load = () => ({ runs: { steps: [] } });
  const tc = { uses: './.gitea/actions/dev-tool-cache' };
  const dev = { run: './dev plan --ci' };
  const tok = { PADDOCK_DEV_TOKEN: 'x' };
  assert.match(toolCacheProblem({ env: tok, steps: [dev, tc] }, {}, load), /before the tool cache/);
  assert.match(toolCacheProblem({ env: tok, steps: [dev] }, {}, load), /no tool cache in the job/);
  assert.match(toolCacheProblem({ steps: [{ ...tc, name: 'c' }, { ...dev, env: tok }] }, {}, load), /gets no download token/);
  assert.equal(toolCacheProblem({ env: tok, steps: [tc, dev] }, {}, load), '');
  assert.equal(toolCacheProblem({ env: { ...tok, PADDOCK_DEV_DOWNLOAD: '0' }, steps: [dev] }, {}, load), '', 'a source-built job needs no cache');
  // a call inside a local action is found in order
  const nested = (n) => (n === 'a' ? { runs: { steps: [dev] } } : { runs: { steps: [] } });
  assert.match(toolCacheProblem({ env: tok, steps: [{ uses: './.gitea/actions/a' }, tc] }, {}, nested), /before the tool cache/);
  assert.match(toolCacheProblem({ steps: [{ uses: './.gitea/actions/a', env: tok }] }, {}, nested), /no tool cache/, 'a step env token reaches the call inside the action');
  const cached = (n) => (n === 'a' ? { runs: { steps: [tc, dev] } } : { runs: { steps: [] } });
  assert.equal(toolCacheProblem({ steps: [{ uses: './.gitea/actions/a', env: tok }] }, {}, cached), '', 'an action that restores first is fine');
  // A `local` job (no token) is checked for the order too, in every spelling of a ./dev start.
  const localEnv = { PADDOCK_DEV_DOWNLOAD: "${{ startsWith(github.ref, 'refs/tags/') && '0' || 'local' }}" };
  const isolation = (n) => (n === 'job-isolation' ? { runs: { steps: [{ run: 'bash "${{ github.action_path }}/../../../conformance/ci/kit.sh" isolation "$MODE"' }] } } : { runs: { steps: [] } });
  assert.match(toolCacheProblem({ env: localEnv, steps: [{ uses: './.gitea/actions/job-isolation' }, tc] }, {}, isolation), /before the tool cache/, 'job-isolation before the restore');
  assert.match(toolCacheProblem({ env: localEnv, steps: [{ run: 'bash conformance/ci/kit.sh build-env' }, tc] }, {}, load), /before the tool cache/, 'kit.sh build-env before the restore');
  assert.match(toolCacheProblem({ env: localEnv, steps: [{ run: 'bash dev ci build-jobs' }, tc] }, {}, load), /before the tool cache/, 'bash dev before the restore');
  assert.match(toolCacheProblem({ env: localEnv, steps: [{ ...tc, if: 'false' }, dev] }, {}, load), /no tool cache in the job/, 'a restore with if: false restores nothing');
  assert.match(toolCacheProblem({ env: localEnv, steps: [dev] }, {}, load), /no tool cache in the job/, 'a local job without any restore');
  assert.equal(toolCacheProblem({ env: localEnv, steps: [tc, dev] }, {}, load), '', 'a local job that restores first is fine, with no token anywhere');
});

test('the dev-tool-cache action restores, verifies, saves and reports from the restore step\'s own outputs', () => {
  const steps = stepsOf(loadAction('dev-tool-cache'));
  const text = JSON.stringify(steps);
  const verify = steps.find((s) => s.id === 'verify');
  assert.match(verify.run, /steps\.restore\.outputs\.cache-hit/);
  assert.match(verify.run, /steps\.restore\.outputs\.cache-matched-key/);
  assert.match(steps.find((s) => s.id === 'save').if, /steps\.verify\.outputs\.save == 'true'/);
  assert.match(text, /PADDOCK_DEV_TOOL_CACHE_DONE/, 'a later use in the same job does nothing');
});

// User decision 109: the runner-local store comes before the Actions cache, and only the plan job writes it.
test('dev-tool-cache reads the runner store before the Actions cache, skips the cache on a store hit, and only a producer writes the store', () => {
  const action = loadAction('dev-tool-cache');
  const steps = stepsOf(action);
  const at = (id) => steps.findIndex((s) => s.id === id);
  assert.ok(at('store') > at('key') && at('store') < at('restore'), 'key, then the store, then the Actions cache');
  assert.match(steps[at('restore')].if, /steps\.store\.outputs\.hit != 'true'/, 'a store hit never calls the cache service');
  assert.match(steps[at('verify')].run, /steps\.store\.outputs\.hit == 'true'/, 'a store hit is verified like a restored one');
  const keep = steps.find((s) => /dev-tool-store publish/.test(s.run ?? ''));
  assert.ok(keep, 'a step keeps the verified tool in the store');
  assert.match(keep.if, /inputs\.producer == 'true'/, 'only a producer writes the store');
  assert.equal(keep['continue-on-error'], true, 'the store never fails the job');
  assert.equal(action.inputs.producer.default, 'false', 'a job is a consumer unless it says otherwise');
});

test('dev-tool-cache saves and confirms only for the producer: every other job restores only', () => {
  const steps = stepsOf(loadAction('dev-tool-cache'));
  for (const id of ['save', 'confirm']) {
    assert.match(steps.find((s) => s.id === id).if, /inputs\.producer == 'true'/, `${id} runs only in the producer`);
  }
  assert.match(JSON.stringify(steps.find((s) => /summary/.test(s.run ?? '') && s.env)?.env), /"SAVES":"\$\{\{ inputs\.producer \}\}"/, 'the summary knows whether this job saves');
  // Positive control of the reader: the restore steps themselves are not gated on the producer.
  assert.doesNotMatch(steps.find((s) => s.id === 'restore').if, /producer/);
  assert.doesNotMatch(steps.find((s) => s.id === 'store').if, /producer/);
});

test('the breaker: the probe comes first, and every actions/cache step of dev-tool-cache and node-caches is skipped when it found the service down', () => {
  const down = /env\.PADDOCK_ACTIONS_CACHE_DOWN != '1'/;
  const dtc = stepsOf(loadAction('dev-tool-cache'));
  assert.equal(dtc[0].id, 'probe', 'the probe is the first step, before any cache call');
  assert.match(dtc[0].run, /dev-tool-cache\.sh" probe/);
  const cacheSteps = [...dtc, ...stepsOf(loadAction('node-caches'))].filter((st) => /^actions\/cache(?:\/(?:save|restore))?@/.test(st.uses ?? ''));
  assert.equal(cacheSteps.length, 5, 'restore, save and confirm of the tool, npm and Angular: the finder sees them all');
  for (const st of cacheSteps) assert.match(st.if ?? '', down, `${st.id}: skipped when the cache service is down`);
  // Positive control: a cache step without the guard is seen.
  assert.doesNotMatch("runner.os == 'Linux'", down);
});

// No action or workflow step hard-codes `producer: true` but the plan action and ci.yml's plan job (its first step is the dev-tool-cache
// use), and which job of ci.yml produces is checked through the job model in Rust (tools/paddock-dev/src/run_scope/expected.rs,
// exactly_one_job_of_ci_yml_produces_the_dev_tool).
test('only the plan action and ci.yml plan job pass producer: true to dev-tool-cache (the one writer)', () => {
  const producers = [];
  for (const n of names) {
    for (const s of stepsOf(loadAction(n))) if (usesToolCache(s) && String(s.with?.producer) === 'true') producers.push(`actions/${n}`);
  }
  for (const file of readdirSync(WORKFLOWS).filter((f) => f.endsWith('.yml'))) {
    for (const [id, job] of Object.entries(loadWorkflow(file).jobs ?? {})) {
      for (const s of stepsOf(job)) if (usesToolCache(s) && String(s.with?.producer) === 'true') producers.push(`${file}:${id}`);
    }
  }
  assert.deepEqual(producers, ['actions/plan', 'ci.yml:plan'], 'the plan action and ci.yml plan job are the hard-coded producers');
});

// ADR 0115: every `actions/cache` step is followed, in its own job, by a step that reports it (the cache-report action, or for the
// workflow template that runs in other repositories, a step named "Cache report" / "Cache save report" that prints the same line).
// The step reads the cache step's id, so the report is of its own outputs. Read through the YAML reader (ER-42).
const isCacheStep = (st) => /^actions\/cache(?:\/(?:save|restore))?@/.test(st.uses ?? '');
const reports = (st, id) => (st.uses === './.gitea/actions/cache-report' || /^Cache (?:save )?report$/.test(st.name ?? '')) && JSON.stringify(st).includes(`steps.${id}.`);

/** Every list of steps of the repository's workflows, templates and actions: [file, steps]. */
function stepLists() {
  const out = [];
  const dirs = [[WORKFLOWS, 'jobs'], [join(PADDOCK, '.gitea', 'workflow-templates'), 'jobs']];
  for (const [dir] of dirs) {
    for (const f of readdirSync(dir).filter((x) => /\.ya?ml$/.test(x))) {
      const doc = parseYaml(read(join(dir, f)));
      for (const [id, j] of Object.entries(doc.jobs ?? {})) out.push([`${basename(dir)}/${f}:${id}`, stepsOf(j)]);
    }
  }
  for (const n of names) out.push([`actions/${n}`, stepsOf(loadAction(n))]);
  return out;
}

/** The cache steps that no step right after them reports: `file: id-or-index`. */
function unreportedCacheSteps(lists) {
  const bad = [];
  for (const [file, steps] of lists) {
    steps.forEach((st, i) => {
      if (!isCacheStep(st)) return;
      const next = steps[i + 1];
      if (!st.id || !next || !reports(next, st.id)) bad.push(`${file}: step ${i + 1} (${st.id ?? 'no id'})`);
    });
  }
  return bad;
}

test('every actions/cache step is reported by the step after it, from its own id (the list of unreported steps is empty)', () => {
  const lists = stepLists();
  const total = lists.reduce((n, [, steps]) => n + steps.filter(isCacheStep).length, 0);
  assert.ok(total >= 30, `the finder sees the cache steps (${total})`);
  // dev-tool-cache and node-caches report in their own summary steps (conformance/test/dev-tool-cache.test.mjs and above).
  const own = ['actions/dev-tool-cache', 'actions/node-caches'];
  const bad = unreportedCacheSteps(lists.filter(([f]) => !own.includes(f)));
  assert.deepEqual(bad, [], 'put the cache-report action right after the cache step (ADR 0115)');
});

test('the unreported-step finder sees a cache step with no report after it (positive control)', () => {
  const steps = [{ id: 'c', uses: 'actions/cache@abc' }, { run: 'echo' }];
  assert.equal(unreportedCacheSteps([['x', steps]]).length, 1);
  assert.equal(unreportedCacheSteps([['x', [{ uses: 'actions/cache/save@abc' }, { uses: './.gitea/actions/cache-report' }]]]).length, 1, 'a step with no id cannot be reported');
  const ok = [steps[0], { uses: './.gitea/actions/cache-report', with: { hit: '${{ steps.c.outputs.cache-hit }}' } }];
  assert.deepEqual(unreportedCacheSteps([['x', ok]]), []);
});


// `./dev` takes its tree from the current folder. A step that calls the tool through PADDOCK_WORKSPACE (the job's kept clone) but names no
// working directory runs it from the runner's start-up folder: on Windows another, small clone, so that clone's tool runs (its own hash and
// perhaps its own download) instead of the kept clone's (job-record's two steps did, until this test).
/** The script's lines that are not comments. */
const scriptCode = (run) => String(run ?? '').split('\n').filter((l) => !l.trim().startsWith('#')).join('\n');
/** True when the script runs the tool through the job's kept clone (`"${PADDOCK_WORKSPACE:-...}/dev"` or `"$root/dev"`). */
const callsDevThroughWorkspace = (step) => /PADDOCK_WORKSPACE/.test(scriptCode(step?.run)) && /(\}|\$root)\/dev["']/.test(scriptCode(step?.run));
/** True for a step whose script runs `dev` from the folder PADDOCK_WORKSPACE names and whose working directory is not that folder. */
function devWithoutWorkspaceFolder(step) {
  // Named as the working directory, or entered by the script before it calls dev (a composite action gets no `env.` context, C184).
  const entered = /^\s*cd\s+"(\$root|\$\{PADDOCK_WORKSPACE[^}]*\})"\s*$/m.test(scriptCode(step?.run));
  return callsDevThroughWorkspace(step) && !entered && !/PADDOCK_WORKSPACE/.test(String(step['working-directory'] ?? ''));
}
test('every composite-action step that runs dev through PADDOCK_WORKSPACE names that folder as its working directory', () => {
  const bad = [];
  let seen = 0;
  for (const name of names) {
    for (const [i, st] of stepsOf(loadAction(name)).entries()) {
      if (callsDevThroughWorkspace(st)) seen++;
      if (devWithoutWorkspaceFolder(st)) bad.push(`${name}: step ${i + 1} (${st.name ?? st.id ?? 'unnamed'})`);
    }
  }
  assert.deepEqual(bad, []);
  assert.ok(seen >= 2, `the test saw ${seen} such steps: the reader is broken`);
  // Positive control: the step as it stood is found, and naming the folder clears it.
  const step = { run: '"${PADDOCK_WORKSPACE:-$GITHUB_WORKSPACE}/dev" ci job-record write' };
  assert.equal(devWithoutWorkspaceFolder(step), true);
  assert.equal(devWithoutWorkspaceFolder({ ...step, 'working-directory': '${{ env.PADDOCK_WORKSPACE || github.workspace }}' }), false);
  assert.equal(devWithoutWorkspaceFolder({ run: `cd "\${PADDOCK_WORKSPACE:-$GITHUB_WORKSPACE}"\n${step.run}` }), false);
});

// The landing's bundle legs and the prebuilt `./dev` (ADR 0022 amendment "local"; run 11206: five of six legs compiled ./dev from source,
// 86 to 313 s each). The mode is read from the YAML and the scripts as data.
const BUNDLE_DOWNLOAD = "${{ startsWith(github.ref, 'refs/tags/') && '0' || 'local' }}";
/** The value of the bundle job's env for a ref and a runner: the one expression shape it uses, evaluated. */
function bundleDownload(expression, ref, os) {
  assert.equal(expression, BUNDLE_DOWNLOAD, `the expression has an unexpected shape: ${expression}`);
  return ref.startsWith('refs/tags/') ? '0' : 'local';
}

test('the bundle job builds from source on a tag, and reads the shared tool folder on every leg of every other event', () => {
  const env = loadWorkflow('ci.yml').jobs.bundle.env.PADDOCK_DEV_DOWNLOAD;
  assert.equal(env, BUNDLE_DOWNLOAD);
  for (const os of ['ubuntu-latest', 'macos-latest', 'windows-latest']) assert.equal(bundleDownload(env, 'refs/tags/shell-demo-v1.0.0', os), '0', `a tag run on ${os}`);
  for (const [ref, what] of [['refs/heads/main', 'a push to main'], ['refs/heads/train/2026-12-20-aa', 'a train push'], ['refs/heads/feature/x', 'a dispatch of a branch']]) {
    for (const os of ['ubuntu-latest', 'macos-latest', 'windows-latest']) assert.equal(bundleDownload(env, ref, os), 'local', `${what} on ${os}`);
  }
});

/** The places that set `local`, in workflows and actions other than ci.yml. */
function localUsers(files) {
  return files.filter(([, text]) => /PADDOCK_DEV_DOWNLOAD:[^\n]*'?local\b/.test(text)).map(([name]) => name);
}

test('no release workflow and no action gets the value `local`: a tag or release build stays source-only', () => {
  const files = readdirSync(WORKFLOWS).filter((f) => /\.ya?ml$/.test(f) && f !== 'ci.yml').map((f) => [f, read(join(WORKFLOWS, f))]);
  for (const d of readdirSync(join(PADDOCK, '.gitea', 'actions'))) {
    const f = join(PADDOCK, '.gitea', 'actions', d, 'action.yml');
    if (existsSync(f)) files.push([`actions/${d}`, read(f)]);
  }
  assert.ok(files.length > 30, `the check read ${files.length} files`);
  assert.deepEqual(localUsers(files), []);
  // Positive control: the same finder sees a workflow that sets it.
  assert.deepEqual(localUsers([['x.yml', "env:\n  PADDOCK_DEV_DOWNLOAD: ${{ github.ref && '0' || 'local' }}\n"], ['y.yml', 'env:\n  PADDOCK_DEV_DOWNLOAD: "0"\n']]), ['x.yml']);
});

/** Whether any step text starts ./dev, in every spelling the tool-order check knows (its one definition of a ./dev start). */
const startsDev = (run) => toolOrder([{ run }], undefined, loadAction).some((x) => x.kind === 'dev');
const withoutComments = (text) => text.split('\n').filter((l) => !l.trim().startsWith('#')).join('\n');

test('nothing that makes an installer starts ./dev: the prebuilt tool cannot end up in one', () => {
  const scripts = ['bundle.sh', 'verify-macos.sh'].map((f) => [f, read(join(PADDOCK, 'scripts', 'demo', f))]);
  const stepsOfAction = (a) => stepsOf(loadAction(a)).filter((s) => typeof s.run === 'string').map((s) => [`${a}: ${s.name ?? s.run.split('\n')[0]}`, s.run]);
  // bundle-app's own run steps are the ones that make and check the installers; build-jobs and job-isolation are the job's set-up
  // and clean-up steps, which do start the tool, and they are separate actions.
  const checked = [...scripts, ...stepsOfAction('bundle-app'), ...stepsOfAction('sidecar-self-test')];
  assert.ok(checked.length >= 6, `the check read ${checked.length} scripts and steps`);
  // The one step that starts the tool, named with its reason: `kit.sh isolation path target` asks the host's tool for the kept build folder
  // of the Windows leg. It runs before bundle.sh, writes only a variable of the job, and nothing of the tool reaches an installer.
  const EXEMPT = 'bundle-app: Kept build folder (Windows)';
  assert.ok(checked.some(([name]) => name === EXEMPT), `the exempt step ${EXEMPT} exists`);
  assert.ok(startsDev(withoutComments(checked.find(([name]) => name === EXEMPT)[1])), 'the exemption is still needed');
  assert.deepEqual(checked.filter(([name, text]) => name !== EXEMPT && startsDev(withoutComments(text))).map(([name]) => name), []);
  // Positive control: the finder sees a step that does start it.
  assert.ok(startsDev('bash conformance/ci/kit.sh build-jobs'), 'kit.sh');
  assert.ok(startsDev('./dev ci job-record write'), './dev');
  assert.ok(startsDev('bash dev ci x'), 'bash dev');
  assert.ok(!startsDev('bash scripts/demo/bundle.sh "$APP" "$BUNDLES"'), 'bundle.sh');
});

// The Linux installer leg stops at once when the image's default Rust is not the pinned one, with the next step in one line (no silent
// toolchain download, no installers with another compiler than the tests).
test('bundle-app on Linux fails before any kit step when the image default Rust is not the channel of rust-toolchain.toml', (t) => {
  const steps = stepsOf(loadAction('bundle-app'));
  const idx = steps.findIndex((s) => s.name === "The image's Rust is the pinned one (Linux)");
  assert.equal(idx, 0, 'it is the first step of the action, before build-jobs and job-isolation');
  assert.equal(steps[idx].if, "runner.os == 'Linux'");
  const root = makeTempDir('rust-pin-');
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const bin = join(root, 'bin');
  mkdirSync(bin);
  writeFileSync(join(root, 'rust-toolchain.toml'), '[toolchain]\nchannel = "1.100.0"\nprofile = "minimal"\n');
  const run = (have) => {
    writeFileSync(join(bin, 'rustc'), `#!/bin/sh\necho "rustc ${have} (abc 2026-01-01)"\n`);
    chmodSync(join(bin, 'rustc'), 0o755);
    return spawnSync('bash', ['-e', '-o', 'pipefail', '-c', steps[idx].run], { cwd: root, encoding: 'utf8', env: { PATH: `${bin}:/usr/bin:/bin` } });
  };
  const same = run('1.100.0');
  assert.equal(same.status, 0, same.stdout + same.stderr);
  const other = run('1.99.1');
  assert.equal(other.status, 1, other.stdout + other.stderr);
  const lines = (other.stdout + other.stderr).split('\n').filter((l) => l.startsWith('::error::'));
  assert.equal(lines.length, 1, 'one error line');
  assert.match(lines[0], /default Rust is 1\.99\.1 but rust-toolchain\.toml pins 1\.100\.0: rebuild the CI image .* bump ci-image\/VERSION/);
  // fail closed, as Gitea runs a bash step (-e -o pipefail): no rustc on PATH and no rust-toolchain.toml each end non-zero with one error line
  const failsClosed = (what, dir, path, pattern) => {
    const r = spawnSync('bash', ['-e', '-o', 'pipefail', '-c', steps[idx].run], { cwd: dir, encoding: 'utf8', env: { PATH: path } });
    assert.notEqual(r.status, 0, `${what}: ${r.stdout}${r.stderr}`);
    const errs = (r.stdout + r.stderr).split('\n').filter((l) => l.startsWith('::error::'));
    assert.equal(errs.length, 1, `${what}: one error line`);
    assert.match(errs[0], pattern, what);
  };
  const emptyBin = join(root, 'empty-bin');
  mkdirSync(emptyBin);
  failsClosed('no rustc', root, `${emptyBin}:/usr/bin:/bin`, /default Rust is missing but rust-toolchain\.toml pins 1\.100\.0: rebuild the CI image/);
  const bare = join(root, 'bare');
  mkdirSync(bare);
  failsClosed('no rust-toolchain.toml', bare, `${bin}:/usr/bin:/bin`, /pins nothing: rebuild the CI image/);
  // "Toolchain present" compares the repository's own compiler with the pin the same way, rustup's auto-install off
  // the host legs install the pin themselves, so "Toolchain present" holds on macOS and Windows too
  const rustStep = steps.find((s) => s.name === 'Rust version of the family (host legs)');
  assert.equal(rustStep?.if, "runner.os != 'Linux'");
  const dtolnay = steps.find((s) => /^dtolnay\/rust-toolchain@/.test(s.uses ?? ''));
  assert.equal(dtolnay?.if, "runner.os != 'Linux'");
  assert.equal(dtolnay.with.toolchain, '${{ steps.rust.outputs.toolchain }}');
  assert.equal(steps.find((s) => s.name === 'Toolchain present').if, undefined, 'it runs on every OS');
  const present = steps.find((s) => s.name === 'Toolchain present');
  assert.match(present.run, /RUSTUP_AUTO_INSTALL=0 rustc --version/);
  const runPresent = (have) => {
    writeFileSync(join(bin, 'rustc'), `#!/bin/sh\necho "rustc ${have} (abc 2026-01-01)"\n`);
    writeFileSync(join(bin, 'cargo'), '#!/bin/sh\necho "cargo x"\n');
    writeFileSync(join(bin, 'node'), '#!/bin/sh\necho "v24"\n');
    for (const b of ['rustc', 'cargo', 'node']) chmodSync(join(bin, b), 0o755);
    return spawnSync('bash', ['-e', '-o', 'pipefail', '-c', present.run], { cwd: root, encoding: 'utf8', env: { PATH: `${bin}:/usr/bin:/bin` } });
  };
  assert.equal(runPresent('1.100.0').status, 0);
  const wrong = runPresent('1.99.1');
  assert.equal(wrong.status, 1);
  assert.match(wrong.stdout + wrong.stderr, /::error::rustc in the repository is 1\.99\.1 but rust-toolchain\.toml pins 1\.100\.0/);
});

// The hand-over of the plan job's ./dev to the Linux installer legs (the two inline steps of ci.yml), run with stand-ins: the leg uses the
// file only when its SHA-256 and its own embedded hash are the plan job's; every other case is a warning, an exit 0 and nothing placed.
test('the plan job hands its ./dev over and the Linux leg accepts it only with the plan job\'s SHA-256 and hash', (t) => {
  const wf = loadWorkflow('ci.yml');
  const keep = stepsOf(wf.jobs.plan).find((s) => s.id === 'devtool');
  const take = stepsOf(wf.jobs.bundle).find((s) => s.name === "This run's ./dev (Linux)");
  assert.ok(keep && take, 'both steps exist');
  const upload = stepsOf(wf.jobs.plan).find((s) => s.name === "Hand over this run's ./dev");
  for (const [what, st] of [['plan step', keep], ['leg step', take]]) assert.match(String(st.if), /!startsWith\(github\.ref, 'refs\/tags\/'\)/, `${what}: never on a tag run`);
  // a release run: the plan step is off (so no hash is output and the leg step is skipped); the leg's own `if` cannot name `inputs.release`
  // (decision 383: installer jobs follow the tag rule only), so only the plan step's clause is asserted
  assert.match(String(keep.if), /inputs\.release != true/, 'the plan step is off on a release run');
  assert.match(String(wf.jobs.plan.outputs.dev_tool_hash), /steps\.hand-over-dev\.outcome == 'success'/, 'the outputs name a hash only after a successful upload');
  assert.match(String(upload.if), /steps\.devtool\.outputs\.hash != ''/, 'the upload runs only when the plan step handed a tool over (it is skipped on a tag run)');
  for (const [what, st] of [['plan step', keep], ['plan upload', upload], ['leg step', take]]) assert.equal(st['continue-on-error'], true, `${what}: never fails the job`);
  assert.equal(stepsOf(wf.jobs.bundle).findIndex((s) => s.name === "This run's ./dev (Linux)") < stepsOf(wf.jobs.bundle).findIndex((s) => String(s.uses ?? '').endsWith('/actions/bundle-app')), true, 'it comes before bundle-app');
  // The shape of `./dev --wrapper-hash` on stdout: the hash, then `clean` or `dirty` (the stand-in prints exactly this; the contract test
  // below runs the real `dev` and pins it, so a stand-in can never drift from the interface it stands for)
  const H = '0123456789abcdef0123456789abcdef01234567';
  const root = makeTempDir('hand-over-');
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const sh = (name, text) => {
    writeFileSync(join(root, 'bin', name), `#!/bin/sh\n${text}\n`);
    chmodSync(join(root, 'bin', name), 0o755);
  };
  mkdirSync(join(root, 'bin'));
  mkdirSync(join(root, 'repo'));
  sh('rustc', 'echo "host: x86_64-unknown-linux-gnu"');
  sh('sha256sum', 'shasum -a 256 "$@"'); // the runner image has sha256sum
  sh('dev', `[ "$1" = --wrapper-hash ] && { echo 'dev: hash ${H} inputs: stand-in' >&2; echo ${H}; echo clean; }`);
  // the stand-in tool leaves a marker when it is started: a file must never be run before its digest is checked
  const started = join(root, 'tool-started');
  const tool = (hash) => `#!/bin/sh\n: >> ${JSON.stringify(started)}\n[ "$1 $2" = "self hash" ] && echo "embedded ${hash}"\n`;
  const place = (home, hash, body) => {
    mkdirSync(join(home, 'bin', H), { recursive: true });
    writeFileSync(join(home, 'bin', H, 'paddock-dev-x86_64-unknown-linux-gnu'), body ?? tool(hash));
    chmodSync(join(home, 'bin', H, 'paddock-dev-x86_64-unknown-linux-gnu'), 0o755);
  };
  const env = (home, extra = {}) => ({ PATH: `${join(root, 'bin')}:/usr/bin:/bin`, HOME: root, PADDOCK_DEV_HOME: home, RUNNER_TEMP: root, GITHUB_OUTPUT: join(root, 'out'), ...extra });
  const run = (step, e) => spawnSync('bash', ['--noprofile', '--norc', '-eo', 'pipefail', '-c', step.run], { cwd: join(root, 'repo'), encoding: 'utf8', env: e });
  // plan side: the tool of the hash is found, copied, and its hash and SHA-256 are the step's outputs
  const planHome = join(root, 'plan-home');
  place(planHome, H);
  writeFileSync(join(root, 'out'), '');
  // the plan step calls ./dev: the stand-in `dev` is first on PATH, the repo has `./dev` too
  sh('dev', `[ "$1" = --wrapper-hash ] && { echo 'dev: hash ${H} inputs: stand-in' >&2; echo ${H}; echo clean; }`);
  writeFileSync(join(root, 'repo', 'dev'), `#!/bin/sh\n[ "$1" = --wrapper-hash ] && { echo 'dev: hash ${H} inputs: stand-in' >&2; echo ${H}; echo clean; }\n`);
  chmodSync(join(root, 'repo', 'dev'), 0o755);
  const planned = run(keep, env(planHome));
  assert.equal(planned.status, 0, planned.stdout + planned.stderr);
  const out = readFileSync(join(root, 'out'), 'utf8');
  const sha = /^sha256=([0-9a-f]{64})$/m.exec(out)?.[1];
  assert.match(out, new RegExp(`^hash=${H}$`, 'm'));
  assert.ok(sha, out);
  // no tool for the hash: a warning, exit 0, no outputs
  writeFileSync(join(root, 'out'), '');
  const none = run(keep, env(join(root, 'empty-home')));
  assert.equal(none.status, 0);
  assert.match(none.stdout, new RegExp(`::warning::dev-tool hand-over: no tool for hash ${H}`));
  assert.equal(readFileSync(join(root, 'out'), 'utf8'), '');
  // leg side: only the download is replaced. The stand-in `node` runs the REAL parseArgs and writeNew of conformance/ci/receive-artifacts.mjs
  // on the argv the step builds (the same paths the real run refuses: an absolute entry leaves the working folder), and writes the
  // received body where the entry says, relative to the folder the step ran the receiver in (ER-33: a stand-in must not hide the guard).
  const receiver = join(PADDOCK, 'conformance', 'ci', 'receive-artifacts.mjs');
  writeFileSync(
    join(root, 'receive-stand-in.mjs'),
    `import { readFileSync } from 'node:fs';\nimport { parseArgs, writeNew } from ${JSON.stringify(receiver)};\n` +
      `const { artifacts } = parseArgs(process.argv.slice(3));\n` +
      `for (const a of artifacts) for (const path of a.entries.values()) writeNew(path, readFileSync(process.env.RECEIVED));\n`,
  );
  const legEnv = (home, body, wantSha, wantHash = H) => {
    const received = join(root, 'received');
    writeFileSync(received, body);
    sh('node', `exec ${JSON.stringify(process.execPath)} ${JSON.stringify(join(root, 'receive-stand-in.mjs'))} "$@"`);
    return env(home, { WANT_HASH: wantHash, WANT_SHA256: wantSha, RECEIVED: received, GITHUB_WORKSPACE: join(root, 'repo') });
  };
  const legPlace = (home) => join(home, 'bin', H, 'paddock-dev-x86_64-unknown-linux-gnu');
  const goodHome = join(root, 'leg-good');
  // the SHA of the stand-in body is whatever the plan step computed from the same body
  const same = readFileSync(join(planHome, 'bin', H, 'paddock-dev-x86_64-unknown-linux-gnu'));
  rmSync(started, { force: true });
  const good = run(take, legEnv(goodHome, same, sha));
  assert.ok(existsSync(started), 'a file that passed both checks was started');
  assert.doesNotMatch(good.stdout, /wrapper-hash is/, 'no warning when the leg\'s own wrapper hash is the plan job\'s');
  assert.equal(good.status, 0, good.stdout + good.stderr);
  assert.ok(existsSync(legPlace(goodHome)), 'the file is placed');
  assert.match(good.stdout, new RegExp(`dev-tool hand-over: ${H} for x86_64-unknown-linux-gnu in place`));
  rmSync(started, { force: true });
  const badSha = run(take, legEnv(join(root, 'leg-sha'), same, '0'.repeat(64)));
  assert.ok(!existsSync(started), 'a file whose SHA-256 is not the plan job\'s is never run');
  assert.equal(badSha.status, 0);
  assert.match(badSha.stdout, /::warning::dev-tool hand-over: its SHA-256 is not the plan job's/);
  assert.ok(!existsSync(legPlace(join(root, 'leg-sha'))), 'nothing placed on a wrong SHA-256');
  const otherBody = tool('zzz999');
  const otherSha = spawnSync('shasum', ['-a', '256'], { input: otherBody, encoding: 'utf8' }).stdout.split(' ')[0];
  const badHash = run(take, legEnv(join(root, 'leg-hash'), otherBody, otherSha));
  assert.equal(badHash.status, 0);
  assert.match(badHash.stdout, new RegExp(`::warning::dev-tool hand-over: it is not built for hash ${H}`));
  assert.ok(!existsSync(legPlace(join(root, 'leg-hash'))), 'nothing placed for another hash');
});

test('bundle-app gives a tag run a fresh npm cache, after the job temp folder is set and before anything installs', () => {
  const steps = parseYamlPackage(read(join(ACTIONS, 'bundle-app', 'action.yml'))).runs.steps;
  const at = steps.findIndex((s) => s.name === 'Fresh npm cache (tag)');
  assert.ok(at > 0, 'the step exists');
  assert.equal(steps[at].if, "startsWith(github.ref, 'refs/tags/')", 'a tag only');
  assert.equal(steps[at].run.trim(), 'bash conformance/ci/tag-node-caches.sh');
  const isolation = steps.findIndex((s) => s.uses === './.gitea/actions/job-isolation');
  assert.ok(isolation >= 0 && isolation < at, 'after job-isolation, which sets the job temp folder (so it needs no entry on the early-steps list)');
  const build = steps.findIndex((s) => typeof s.run === 'string' && /scripts\/demo\/bundle\.sh/.test(s.run));
  assert.ok(build > at, 'before bundle.sh runs npm ci');
});

// The interface the hand-over steps and their stand-in `dev` depend on, pinned against the real `dev` (the stand-in once printed one bare line
// and hid that the real output has two): stdout is the hash, then `clean` or `dirty`; the explanation goes to stderr.
test('the real ./dev --wrapper-hash prints the hash and then clean or dirty on stdout, the shape the hand-over steps read', () => {
  const r = spawnSync('./dev', ['--wrapper-hash'], { cwd: join(import.meta.dirname, '..', '..'), encoding: 'utf8' });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stdout, /^[0-9a-f]{40}\n(clean|dirty)\n$/, JSON.stringify(r.stdout));
  assert.match(r.stderr, /^dev: hash [0-9a-f]{40} inputs:/m, 'the explanation is on stderr, not stdout');
});
