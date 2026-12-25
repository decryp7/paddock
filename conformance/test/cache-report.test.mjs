// conformance/ci/cache-report.sh (ADR 0115): the one reader of an actions/cache step's outputs. Exact, partial and miss are told apart
// (node-caches called a partial restore "miss"), and the `cache-report:` line is the format `ci cache-audit` reads.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync, existsSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { PADDOCK, makeTempDir } from './helpers.mjs';

const SCRIPT = join(PADDOCK, 'conformance', 'ci', 'cache-report.sh');
const sh = (...args) => {
  const r = spawnSync('bash', [SCRIPT, ...args], { env: { PATH: '/usr/bin:/bin' }, encoding: 'utf8' });
  return { status: r.status, text: r.stdout.trim() };
};

test('the outcome comes from cache-hit and the matched key: true is exact, a matched key without true is partial, nothing is a miss', () => {
  assert.equal(sh('outcome', 'true', 'k').text, 'exact');
  assert.equal(sh('outcome', 'false', 'older-k').text, 'partial');
  assert.equal(sh('outcome', 'false', '').text, 'miss');
  assert.equal(sh('outcome', '', '').text, 'miss', 'a step that did not run is not a hit');
});

test('the line names restore and save, and says pending for a post-step save instead of claiming it', () => {
  const partial = sh('line', 'npm', 'npm-k', 'false', 'npm-older', 'pending').text;
  assert.match(partial, /- npm cache `npm-k`: restored: partial hit \(matched `npm-older`\); saved: pending/);
  assert.match(partial, /^cache-report: name=npm outcome=partial saved=pending key=npm-k$/m);
  assert.match(sh('line', 'x', 'k', '', '', 'no').text, /restored: miss; saved: NO/);
  assert.match(sh('line', 'x', 'k', 'true', 'k', 'n/a').text, /restored: exact hit; saved: not by this job/);
});

test('an unknown call is refused with the usage line', () => {
  assert.equal(sh('nope').status, 2);
});

test('a save step is reported from its own outcome: success is saved, anything else is NO with a warning', () => {
  const ok = sh('save', 'bench', 'bench-k', 'success').text;
  assert.match(ok, /^cache-report: name=bench outcome=save saved=yes key=bench-k$/m);
  const bad = sh('save', 'bench', 'bench-k', 'failure').text;
  assert.match(bad, /outcome=save saved=no key=bench-k/);
  assert.match(bad, /::warning::cache-report: the save of cache `bench-k` did not succeed/);
  assert.match(sh('save', 'bench', 'bench-k', '').text, /saved: NO \(the save step ended 'not run'\)/);
});

test("a job that is recorded keeps the line for its record, any other keeps nothing", () => {
  const temp = makeTempDir('cache-report-');
  const kept = join(temp, 'job-record', 'cache-reports.txt');
  const line = (env) => spawnSync('bash', [SCRIPT, 'line', 'npm', 'k', 'true', 'k', 'pending'], { env: { PATH: '/usr/bin:/bin', RUNNER_TEMP: temp, ...env }, encoding: 'utf8' });
  assert.equal(line({}).status, 0);
  assert.equal(existsSync(kept), false);
  assert.equal(line({ DEVKIT_RECORD: '1' }).status, 0);
  assert.equal(line({ DEVKIT_RECORD: '1' }).status, 0);
  assert.equal(readFileSync(kept, 'utf8'), 'cache-report: name=npm outcome=exact saved=pending key=k\n'.repeat(2));
});

test('a cache step that gave no key is said to be skipped, never left out and never a miss', () => {
  const out = spawnSync('bash', [join(PADDOCK, 'conformance/ci/cache-report.sh'), 'line', 'npm', '', '', '', 'pending'], { encoding: 'utf8' });
  assert.equal(out.status, 0, out.stderr);
  assert.match(out.stdout, /cache-report: name=npm outcome=skipped saved=n\/a key=none/);
});
