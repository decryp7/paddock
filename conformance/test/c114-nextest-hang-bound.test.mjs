import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { test } from 'node:test';
import { boundProblem, durationSeconds, ownLimitProblems } from '../src/checks/C114-nextest-hang-bound.mjs';
import { findingsOf, makeApp } from './helpers.mjs';

const git = (root, ...args) => execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.invalid', ...args], { cwd: root, encoding: 'utf8' });
const tracked = (files) => {
  const root = makeApp(files);
  git(root, 'init', '-q');
  git(root, 'add', '.');
  return root;
};
const WS = '[workspace]\nmembers = []\n';
const BOUNDED = '[profile.default]\nslow-timeout = { period = "60s", terminate-after = 15 }\n';

test('C114 reads durations and wants the one guard in the default profile: SLOW at 60 s, stopped at 15 minutes (user decisions 693, 707)', () => {
  assert.equal(durationSeconds('30s'), 30);
  assert.equal(durationSeconds('2m'), 120);
  assert.ok(Number.isNaN(durationSeconds('soon')));
  assert.equal(boundProblem(BOUNDED), null);
  assert.equal(boundProblem('[profile.default]\nslow-timeout = { period = "1m", terminate-after = 15 }\n'), null, 'the same guard in other units');
  assert.match(boundProblem('[profile.default]\nslow-timeout = { period = "30s", terminate-after = 4 }\n'), /120 s/, 'a tighter guard is refused');
  assert.match(boundProblem('[profile.default]\nslow-timeout = { period = "60s", terminate-after = 30 }\n'), /1800 s/, 'a looser one too');
  assert.match(boundProblem('[profile.default]\nslow-timeout = { period = "30s", terminate-after = 30 }\n'), /SLOW after 30 s/, 'the SLOW report is at 60 s');
  assert.match(boundProblem('[profile.ci]\nretries = 0\n'), /no \[profile\.default\]/);
  assert.match(boundProblem('[profile.default]\ntest-threads = -1\n'), /no slow-timeout/);
  assert.match(boundProblem('[profile.default]\nslow-timeout = "60s"\n'), /no terminate-after/);
  // A terminate-after in the ci profile or an override does not bound the default profile.
  assert.match(boundProblem('[profile.default]\ntest-threads = -1\n[profile.ci]\nslow-timeout = { period = "60s", terminate-after = 15 }\n'), /no slow-timeout/);
});

test('C114 fails a workspace with no nextest config, or an unbounded or over-long default, and tells the next step', async () => {
  const none = await findingsOf('C114', tracked({ 'a/Cargo.toml': WS, 'a/Cargo.lock': '' }));
  assert.deepEqual(none.map((f) => [f.file, f.severity]), [['a', 'error']]);
  assert.match(none[0].fix, /terminate-after = 15/);
  const loose = await findingsOf('C114', tracked({ 'a/Cargo.toml': WS, 'a/Cargo.lock': '', 'a/.config/nextest.toml': '[profile.default]\ntest-threads = -1\n' }));
  assert.deepEqual(loose.map((f) => f.file), ['a/.config/nextest.toml']);
  assert.match(loose[0].fix, /no test and no other profile has a number of its own/);
  const long = await findingsOf('C114', tracked({ 'a/Cargo.toml': WS, 'a/Cargo.lock': '', 'a/.config/nextest.toml': '[profile.default]\nslow-timeout = { period = "30s", terminate-after = 10 }\n' }));
  assert.equal(long.length, 1);
});

test('C114 passes bounded workspaces, a demo that names a shared config, and ignores fuzz, vendor and non-workspace folders', async () => {
  const root = tracked({
    'crates/Cargo.toml': WS, 'crates/Cargo.lock': '', 'crates/.config/nextest.toml': BOUNDED,
    'crates/.config/nextest-demos.toml': BOUNDED,
    'apps/demo/paddock.ci.json': '{"nextestConfig": "crates/.config/nextest-demos.toml"}',
    'apps/demo/src-tauri/Cargo.toml': WS, 'apps/demo/src-tauri/Cargo.lock': '',
    'apps/demo2/paddock.ci.json': '{"nextestConfig": "crates/.config/nextest-demos.toml"}', // two apps name one config
    'apps/demo2/src-tauri/Cargo.toml': WS, 'apps/demo2/src-tauri/Cargo.lock': '',
    'apps/x/fuzz/Cargo.toml': WS, 'apps/x/fuzz/Cargo.lock': '',
    'apps/x/vendor/t/Cargo.toml': WS, 'apps/x/vendor/t/Cargo.lock': '',
    'b/Cargo.toml': '[package]\nname = "b"\n', 'b/Cargo.lock': '',
  });
  assert.deepEqual(await findingsOf('C114', root), []);
});

test('C114 fails a demo whose shared config is unbounded', async () => {
  const root = tracked({
    'crates/.config/nextest-demos.toml': '[profile.default]\ntest-threads = -1\n',
    'apps/demo/paddock.ci.json': '{"nextestConfig": "crates/.config/nextest-demos.toml"}',
    'apps/demo/src-tauri/Cargo.toml': WS, 'apps/demo/src-tauri/Cargo.lock': '',
  });
  assert.deepEqual((await findingsOf('C114', root)).map((f) => f.file), ['crates/.config/nextest-demos.toml']);
});

test('C114 outside a git checkout is "not measured", an error with the next step (ER-33)', async () => {
  const f = await findingsOf('C114', makeApp({ 'a/Cargo.toml': WS, 'a/Cargo.lock': '', 'a/.config/nextest.toml': BOUNDED }));
  assert.equal(f.length, 1);
  assert.equal(f[0].severity, 'error');
  assert.match(f[0].message, /not measured/);
  assert.match(f[0].fix, /git checkout/);
});

test('C114 counts an untracked Cargo.lock beside a workspace manifest', async () => {
  const root = tracked({ 'x.txt': 'x\n' });
  const { mkdirSync, writeFileSync } = await import('node:fs');
  mkdirSync(`${root}/new`);
  writeFileSync(`${root}/new/Cargo.toml`, WS);
  writeFileSync(`${root}/new/Cargo.lock`, '');
  assert.deepEqual((await findingsOf('C114', root)).map((f) => f.file), ['new']);
});

test('C114 refuses a time limit of its own in any profile or override but the bench profile (user decision 693: the same for all tests)', () => {
  assert.deepEqual(ownLimitProblems(`${BOUNDED}\n[[profile.default.overrides]]\nfilter = "all()"\ntest-group = "g"\n`), [], 'an override without a slow-timeout needs nothing');
  const over = `${BOUNDED}\n# waiver: why\n[[profile.default.overrides]]\nfilter = "all()"\nslow-timeout = { period = "60s", terminate-after = 30 }\n`;
  assert.deepEqual(ownLimitProblems(over).map(([l]) => l), [7]);
  assert.match(ownLimitProblems(over)[0][1], /default override sets a slow-timeout of its own/);
  const ci = `${BOUNDED}\n[profile.ci]\nretries = 1\nslow-timeout = { period = "60s", terminate-after = 5 }\n`;
  assert.match(ownLimitProblems(ci)[0][1], /\[profile\.ci\] sets a slow-timeout of its own/);
  const ciOverride = `${BOUNDED}\n[[profile.ci.overrides]]\nfilter = "x"\nslow-timeout = { period = "30s", terminate-after = 2 }\n`;
  assert.match(ownLimitProblems(ciOverride)[0][1], /ci override/);
  const bench = '[profile.bench]\nslow-timeout = { period = "60s", terminate-after = 30 }\n[[profile.bench.overrides]]\nfilter = "all()"\nslow-timeout = { period = "60s", terminate-after = 30 }\n';
  assert.deepEqual(ownLimitProblems(bench), [], 'benchmarks (ignored, `--profile bench`) keep their own bound');
  assert.match(ownLimitProblems(bench.replace(/, terminate-after = 30 /g, ' '))[0][1], /no terminate-after/);
});

test('C114 reports an override\'s own limit through the runner with its line and the next step', async () => {
  const cfg = `${BOUNDED}\n[[profile.ci.overrides]]\nfilter = "all()"\nslow-timeout = { period = "30s", terminate-after = 2 }\n`;
  const f = await findingsOf('C114', tracked({ 'a/Cargo.toml': WS, 'a/Cargo.lock': '', 'a/.config/nextest.toml': cfg }));
  assert.deepEqual(f.map((x) => [x.file, x.line]), [['a/.config/nextest.toml', 6]]);
  assert.match(f[0].fix, /Remove the slow-timeout/);
});

test('C114 reports a config that is in the index but gone from the working tree instead of crashing', async () => {
  const root = tracked({ 'a/Cargo.toml': WS, 'a/Cargo.lock': '', 'a/.config/nextest.toml': BOUNDED });
  const { rmSync } = await import('node:fs');
  rmSync(`${root}/a/.config/nextest.toml`);
  const f = await findingsOf('C114', root);
  assert.deepEqual(f.map((x) => x.file), ['a/.config/nextest.toml']);
  assert.match(f[0].message, /file is gone/);
  assert.match(f[0].fix, /git checkout|git rm/);
});
