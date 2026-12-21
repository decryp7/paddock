import assert from 'node:assert/strict';
import { test } from 'node:test';
import { e2ePort, e2ePortOrCiDefault, PORT_BLOCKS, PORT_RANGE_START, repoRoot, resultsReporters, worktreePort } from './env.ts';

test('the port comes from the environment, else the local default', () => {
  assert.equal(e2ePort('PW_PORT', 4300, { PW_PORT: '4601' }), 4601);
  assert.equal(e2ePort('PW_PORT', 4300, {}, '/wt/a'), worktreePort(4300, '/wt/a'));
  assert.equal(e2ePort('PW_PORT', 4300, { PW_PORT: '' }, '/wt/a'), worktreePort(4300, '/wt/a'));
});

test('CI must name its port, and a port must be one', () => {
  assert.throws(() => e2ePort('PW_PORT', 4300, { CI: 'true' }), /CI: set PW_PORT/);
  assert.equal(e2ePort('PW_PORT', 4300, { CI: 'true', PW_PORT: '4700' }), 4700);
  for (const bad of ['x', '0', '70000', '43.5']) assert.throws(() => e2ePort('PW_PORT', 4300, { PW_PORT: bad }), /is not a port/);
});

test('the local default derives from the worktree: stable, in range, disjoint blocks, one offset per config', () => {
  const a = worktreePort(4300, '/wt/a');
  assert.equal(a, worktreePort(4300, '/wt/a'));
  assert.equal(worktreePort(4352, '/wt/a'), a + 52);
  assert.ok(a >= PORT_RANGE_START && a + 99 < PORT_RANGE_START + PORT_BLOCKS * 100 && PORT_RANGE_START + PORT_BLOCKS * 100 <= 49_152);
  // Two different roots share no port unless their hashes collide: the blocks are 100 wide and the offsets below 100.
  const roots = Array.from({ length: 40 }, (_, i) => `/wt/${i}`);
  const blocks = new Set(roots.map((r) => Math.floor(worktreePort(4300, r) / 100)));
  assert.ok(blocks.size > 25);
  for (const r of roots) assert.equal(Math.floor(worktreePort(4390, r) / 100), Math.floor(worktreePort(4300, r) / 100));
});

test('the apps variant keeps the fixed default on CI instead of failing', () => {
  assert.equal(e2ePortOrCiDefault('PW_PORT', 4352, { CI: 'true' }), 4352);
  assert.equal(e2ePortOrCiDefault('PW_PORT', 4352, { CI: 'true', PW_PORT: '4400' }), 4400);
  assert.equal(e2ePortOrCiDefault('PW_PORT', 4352, {}, '/wt/a'), worktreePort(4352, '/wt/a'));
  assert.throws(() => e2ePortOrCiDefault('PW_PORT', 4352, { PW_PORT: 'x' }), /is not a port/);
});

test('the root of the derivation is the git top level, from any folder below it', () => {
  const top = repoRoot(import.meta.dirname);
  assert.equal(repoRoot(`${import.meta.dirname}/..`), top);
  assert.equal(worktreePort(4300, top), worktreePort(4300, repoRoot(`${import.meta.dirname}/../..`)));
  assert.equal(repoRoot('/'), '/');
});

test('the failure context reporter is always on; the JSON results reporter writes into the runner temp folder in CI and is off locally (user decision 398)', () => {
  const local = resultsReporters({});
  assert.equal(local.length, 1, 'no runner temp folder: no results file');
  assert.match(local[0]![0], /failure-context-reporter\.ts$/);
  const [context, results] = resultsReporters({ RUNNER_TEMP: '/job/tmp' });
  assert.deepEqual(context, local[0]);
  assert.equal(results![0], 'json');
  assert.match(results![1]!.outputFile, /^\/job\/tmp\/test-results\/playwright-\d+\.json$/, 'the folder and name the job-record action collects');
});

test('a repeat run (`./dev ci run-test --app`) gets the reporter that counts its repeats; any other run does not', () => {
  assert.match(resultsReporters({ PW_REPEATS: '100' })[1]![0], /repeat-reporter\.ts$/);
  assert.equal(resultsReporters({ PW_REPEATS: '' }).length, 1);
});
