import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import FailureContextReporter, { type AttemptLike } from './failure-context-reporter.ts';
import { BROWSER_LOG, FailureLog, LOG_ENTRIES, LOG_TEXT } from './failure-log.ts';
import { repoRoot } from './env.ts';

const spec = { expectedStatus: 'passed', location: { file: '/x/app/e2e/flows.spec.ts', line: 743 }, titlePath: () => ['', 'webkit', 'flows.spec.ts', 'startup filter', 'hides'], parent: { project: () => ({ name: 'webkit' }) } };
const context = (snapshot: string) => `# Test info\n\n- Name: x\n\n# Page snapshot\n\n\`\`\`yaml\n${snapshot}\n\`\`\`\n\n# Test source\n\n\`\`\`ts\nsource of the spec\n\`\`\``;
const attempt = (status: string, retry: number, attachments: AttemptLike['attachments']): AttemptLike => ({ status, retry, attachments });
const snapshotOf = (text: string) => ({ name: 'error-context', body: Buffer.from(context(text)) });
const logOf = (...entries: string[]) => ({ name: BROWSER_LOG, body: Buffer.from(JSON.stringify({ entries, dropped: 0 })) });

function printed(run: (r: FailureContextReporter) => void): string {
  const lines: string[] = [];
  run(new FailureContextReporter({ print: (l) => lines.push(l) }));
  return lines.join('\n');
}

test('a failed attempt prints the page snapshot and the browser log, a first try that later passes included', () => {
  const out = printed((r) => {
    r.onTestEnd(spec, attempt('failed', 0, [snapshotOf('- checkbox "Hide signed apps" [checked]'), logOf('+12 ms console error: boom')]));
    r.onTestEnd(spec, attempt('passed', 1, []));
  });
  assert.match(out, /^\[failure context\] \[webkit\] flows\.spec\.ts:743 startup filter > hides \(attempt 1, failed\)$/m);
  assert.match(out, /^ {2}\| - checkbox "Hide signed apps" \[checked\]$/m);
  assert.match(out, /^ {2}\| \+12 ms console error: boom$/m);
  assert.doesNotMatch(out, /source of the spec|attempt 2/);
});

test('nothing is printed for a passed, skipped or expected-to-fail attempt', () => {
  assert.equal(printed((r) => {
    r.onTestEnd(spec, attempt('passed', 0, []));
    r.onTestEnd(spec, attempt('skipped', 0, []));
    r.onTestEnd({ ...spec, expectedStatus: 'failed' }, attempt('failed', 0, [snapshotOf('- x')]));
  }), '');
});

test('what is missing says so, never as an empty page or a quiet browser (ER-33)', () => {
  const out = printed((r) => r.onTestEnd(spec, attempt('timedOut', 0, [])));
  assert.match(out, /page snapshot: not measured/);
  assert.match(out, /browser log: not measured/);
  assert.match(printed((r) => r.onTestEnd(spec, attempt('failed', 0, [{ name: 'error-context', path: '/no/such/file' }, logOf()]))), /page snapshot: not measured[\s\S]*browser log: no console error, page error or failed request/);
});

test('the output is bounded per attempt and per run, and says when it was cut', () => {
  const long = printed((r) => r.onTestEnd(spec, attempt('failed', 0, [snapshotOf(Array.from({ length: 900 }, (_, i) => `- row ${i} ${'x'.repeat(900)}`).join('\n')), logOf()])));
  assert.ok(long.split('\n').length < 320, `${long.split('\n').length} lines`);
  assert.ok(Math.max(...long.split('\n').map((l) => l.length)) < 320);
  assert.match(long, /cut: 600 of 900 snapshot lines not shown/);
  const many = printed((r) => { for (let i = 0; i < 60; i++) r.onTestEnd(spec, attempt('failed', 0, [snapshotOf('- page'), logOf()])); });
  assert.equal(many.match(/- page/g)?.length, 20);
  assert.equal(many.match(/cut: 20 failed attempts were shown in full/g)?.length, 40);
});

test('page text cannot write a workflow command or an escape sequence into the log', () => {
  const out = printed((r) => r.onTestEnd(spec, attempt('failed', 0, [snapshotOf('::error::planted\n\u001b[31mred'), logOf('a\r::set-env::b')])));
  assert.doesNotMatch(out, /^::/m);
  // eslint-disable-next-line no-control-regex -- the escape and the carriage return are what must be gone
  assert.doesNotMatch(out, /[\u001b\r]/);
});

test('the browser log keeps errors only, without the query of an address, and is bounded', () => {
  const handlers = new Map<string, (e: never) => void>();
  let now = 1000;
  const log = new FailureLog(() => now);
  log.watch({ on: (event: string, fn: (e: never) => void) => handlers.set(event, fn) } as never);
  const fire = (event: string, e: unknown) => handlers.get(event)!(e as never);
  const request = { method: () => 'GET', url: () => 'http://user:pw@localhost:1/chunk.js?token=abc#frag', failure: () => ({ errorText: 'reset' }) };
  now = 1012;
  fire('console', { type: () => 'log', text: () => 'quiet' });
  fire('console', { type: () => 'error', text: () => 'load of http://h/x?key=secret failed' });
  fire('weberror', { error: () => new Error('boom') });
  fire('requestfailed', request);
  fire('response', { status: () => 200, request: () => request });
  fire('response', { status: () => 404, request: () => request });
  assert.deepEqual(log.take(), {
    entries: [
      '+12 ms console error: load of http://h/x?(query removed) failed',
      '+12 ms page error: boom',
      '+12 ms failed request: GET http://localhost:1/chunk.js?(query removed) (reset)',
      '+12 ms failed request: GET http://localhost:1/chunk.js?(query removed) (HTTP 404)',
    ],
    dropped: 0,
  });
  for (let i = 0; i < LOG_ENTRIES + 5; i++) fire('console', { type: () => 'error', text: () => 'y'.repeat(5000) });
  const full = log.take();
  assert.equal(full.entries.length, LOG_ENTRIES);
  assert.equal(full.dropped, 9);
  assert.ok(full.entries.every((e) => e.length < LOG_TEXT + 60));
});

// The real runner, the reporter as every config gets it (`resultsReporters`) and the fixture as every app gets it (`pinnedClockTest`), over a
// context that is no browser: so it runs on a machine without one. The real page and its snapshot are selftest/failure-context.spec.ts.
test('a first try that fails and passes on the retry leaves its browser log in the output of a real Playwright run', () => {
  const src = import.meta.dirname;
  const dir = mkdtempSync(join(tmpdir(), 'paddock-e2e-context-'));
  try {
    symlinkSync(join(repoRoot(src), 'node_modules'), join(dir, 'node_modules'), 'junction');
    mkdirSync(join(dir, 'e2e'));
    const quoted = (file: string) => JSON.stringify(join(src, file));
    writeFileSync(join(dir, 'playwright.config.ts'), `import { resultsReporters } from ${quoted('env.ts')};
export default { testDir: './e2e', outputDir: './out', retries: 1, workers: 1, reporter: [['list'], ...resultsReporters({})] };`);
    writeFileSync(join(dir, 'e2e', 'planted.spec.ts'), `import { EventEmitter } from 'node:events';
import { test as base, expect } from '@playwright/test';
import { pinnedClockTest } from ${quoted('pinned-clock.ts')};
const test = pinnedClockTest(base.extend({ context: async ({}, use) => { const c = new EventEmitter(); c.clock = { install: async () => {} }; c.addInitScript = async () => {}; await use(c); } }));
test('planted', async ({ context }, info) => { context.emit('console', { type: () => 'error', text: () => 'planted ' + info.retry }); expect(info.retry).toBe(1); });`);
    const cli = join(dirname(join(repoRoot(src), 'node_modules/@playwright/test/package.json')), 'cli.js');
    const run = spawnSync(process.execPath, [cli, 'test'], { cwd: dir, encoding: 'utf8', env: { ...process.env, RUNNER_TEMP: '', FORCE_COLOR: '0' } });
    const out = `${run.stdout}${run.stderr}`;
    assert.match(out, /1 flaky/, out);
    assert.match(out, /\[failure context\] planted\.spec\.ts:\d+ planted \(attempt 1, failed\)/, out);
    assert.match(out, / {2}\| \+\d+ ms console error: planted 0/, out);
    assert.doesNotMatch(out, /planted 1/, 'the attempt that passed prints nothing');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
