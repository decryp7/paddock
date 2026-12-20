import assert from 'node:assert/strict';
import { test } from 'node:test';
import RepeatReporter, { type RepeatedTest, type RepeatOptions, type RepeatResult } from './repeat-reporter.ts';

const at = (repeat: number, title = 'hides'): RepeatedTest => ({
  expectedStatus: 'passed',
  repeatEachIndex: repeat - 1,
  location: { line: 743 },
  parent: { project: () => ({ name: 'webkit', use: { defaultBrowserType: 'webkit' } }) },
  titlePath: () => ['', 'webkit', 'flows.spec.ts', 'startup filter', title],
});
const passed: RepeatResult = { status: 'passed', duration: 2341 };

/** A run of `tests` with their results; a test without one never ended. */
async function run(repeats: number, tests: readonly (readonly [RepeatedTest, RepeatResult?])[], options: RepeatOptions = {}) {
  const lines: string[] = [];
  const r = new RepeatReporter({ repeats, print: (l) => lines.push(l), ...options });
  r.onBegin({}, { allTests: () => tests.map(([t]) => t) });
  for (const [t, result] of tests) if (result) r.onTestEnd(t, result);
  const end = await r.onEnd({ status: 'passed', duration: 5000 });
  return { text: lines.join('\n'), status: end?.status };
}

// The forms below are what tools/paddock-dev/src/ci_runs/run_test/tests.rs feeds to the reader (BROWSER_RED, BROWSER_SHORT).
test('each repeat prints its result and the run the count of the repeats', async () => {
  const { text, status } = await run(3, [
    [at(1), passed],
    [at(2), { status: 'failed', duration: 7012, error: { message: 'Error: \u001b[2mexpect(\u001b[22mlocator).toBeVisible() failed\n\nLocator: x\n::error::planted /m?token=SECRET' } }],
    [at(3), { status: 'timedOut', duration: 60000 }],
  ]);
  assert.equal(text, [
    '        PASS [   2.341s] [1/3] (1/1) webkit flows.spec.ts > startup filter > hides (line 743)',
    '        FAIL [   7.012s] [2/3] (1/1) webkit flows.spec.ts > startup filter > hides (line 743)',
    '    repeat error: Error: expect(locator).toBeVisible() failed Locator: x ::error::planted /m?(removed)',
    '     TIMEOUT [  60.000s] [3/3] (1/1) webkit flows.spec.ts > startup filter > hides (line 743)',
    '    repeat error: the attempt ended timedOut with no error',
    '     Summary [   5.000s] 3/3 stress run iterations: 1 passed, 2 failed',
  ].join('\n'));
  assert.equal(status, undefined, "Playwright's own status stands: it is failed already");
});

test('a run in which every asked repeat passed stays as Playwright ended it', async () => {
  const { text, status } = await run(2, [[at(1), passed], [at(2), passed]]);
  assert.match(text, /Summary \[.*\] 2\/2 stress run iterations: 2 passed$/);
  assert.equal(status, undefined);
});

test("a test that is expected to fail (`test.fail()`) passes by failing, and fails by passing, as in Playwright's own report", async () => {
  const expected = (repeat: number): RepeatedTest => ({ ...at(repeat), expectedStatus: 'failed' });
  const { text } = await run(2, [
    [expected(1), { status: 'failed', duration: 10, error: { message: 'the known fault' } }],
    [expected(2), passed],
  ]);
  assert.match(text, /^ +PASS \[.*\] \[1\/2\]/m);
  assert.doesNotMatch(text, /the known fault/, 'an expected failure is no error of the repeat');
  assert.match(text, /^ +FAIL \[.*\] \[2\/2\]/m);
  assert.match(text, /Summary \[.*\] 2\/2 stress run iterations: 1 passed, 1 failed$/m);
});

test('a repeat that did not run, was skipped or was stopped makes the run failed and not measured (ER-33)', async () => {
  const { text, status } = await run(5, [[at(1), passed], [at(2), { status: 'skipped', duration: 0 }], [at(3), { status: 'interrupted', duration: 9 }], [at(4)], [at(5), passed]]);
  assert.match(text, /Summary \[.*\] 2\/5 stress run iterations: 2 passed$/m);
  assert.match(text, /::error::repeat run: 2 of 5 repeats ran, so it is not measured; not run: 2-4\./);
  assert.equal(status, 'failed');
  assert.equal((await run(3, [])).status, 'failed', 'no test at all');
  assert.equal((await run(3, [[at(1), passed]])).status, 'failed', 'Playwright was given fewer repeats than asked');
});

test('a repeat of several tests counts once, and only when all of them ran', async () => {
  const two = await run(2, [[at(1, 'a'), passed], [at(1, 'b'), passed], [at(2, 'a'), passed], [at(2, 'b')]]);
  assert.match(two.text, /\[1\/2\] \(2\/2\)/);
  assert.match(two.text, /1\/2 stress run iterations: 1 passed$/m);
  assert.equal(two.status, 'failed');
});

test('under --list the browser of the project is started, and one that does not start fails with its reason', async () => {
  const started: string[] = [];
  const ok = await run(3, [[at(1)]], { _mode: 'list', launch: async (use) => void started.push(String(use.defaultBrowserType)) });
  assert.deepEqual([ok.status, started], [undefined, ['webkit']]);
  assert.doesNotMatch(ok.text, /Summary/);
  const missing = await run(3, [[at(1)]], { _mode: 'list', launch: () => Promise.reject(new Error("Executable doesn't exist at /ms-playwright/webkit-1\nrun npx playwright install")) });
  assert.equal(missing.status, 'failed');
  assert.match(missing.text, /^::error::repeat run: the browser of project webkit \(webkit\) does not start, so no repeat ran: Executable doesn't exist at \/ms-playwright\/webkit-1 run npx playwright install\./m);
});
