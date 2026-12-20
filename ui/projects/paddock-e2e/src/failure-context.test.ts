import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import FailureContextReporter, { type AttemptLike } from './failure-context-reporter.ts';
import { attemptLog, beginAttempt, BROWSER_LOG, endAttempt, FailureLog, LOG_ENTRIES } from './failure-log.ts';
import { dialogFitProblems } from './dialog-fits.ts';
import { repoRoot } from './env.ts';
import { addressOf, LINE_TEXT, oneLine, withoutQueries, withoutTypedValues } from './log-text.ts';
import { newPinnedContext } from './pinned-clock.ts';
import { expectLoopSettles, expectSizeToContent } from './size-to-content.ts';

const spec = { expectedStatus: 'passed', location: { file: '/x/app/e2e/flows.spec.ts', line: 743 }, titlePath: () => ['', 'webkit', 'flows.spec.ts', 'startup filter', 'hides'], parent: { project: () => ({ name: 'webkit' }) } };
const context = (snapshot: string) => `# Test info\n\n- Name: x\n\n# Page snapshot\n\n\`\`\`yaml\n${snapshot}\n\`\`\`\n\n# Test source\n\n\`\`\`ts\nsource of the spec\n\`\`\``;
const attempt = (status: string, retry: number, attachments: AttemptLike['attachments']): AttemptLike => ({ status, retry, attachments });
const snapshotOf = (text: string) => ({ name: 'error-context', body: Buffer.from(context(text)) });
const logOf = (...entries: string[]) => ({ name: BROWSER_LOG, body: Buffer.from(JSON.stringify({ watched: 1, entries, dropped: 0 })) });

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
  assert.match(out, /page snapshot: not measured \(.*or the page was empty\)/);
  assert.match(out, /browser log: not measured/);
  // Nothing listened (a test with a context of its own): the empty list says nothing about the browser.
  const unwatched = { name: BROWSER_LOG, body: Buffer.from(JSON.stringify(new FailureLog().take())) };
  const alone = printed((r) => r.onTestEnd(spec, attempt('failed', 0, [snapshotOf('- x'), unwatched])));
  assert.match(alone, /browser log: not measured \(the test used no context of the kit/);
  assert.doesNotMatch(alone, /no console error/);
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
  // C1 controls (the one-character escape start), line and paragraph separators, and the marks that reorder what a reader sees.
  const hidden = ['\u0085', '\u009b31m', '\u2028', '\u2029', '\u061c', '\u200e', '\u200f', '\u202a', '\u202e', '\u2066', '\u2069'];
  for (const mark of hidden) {
    assert.equal(oneLine(`a${mark}b`).replace(' ', ''), 'ab', JSON.stringify(mark));
    const both = printed((r) => r.onTestEnd(spec, attempt('failed', 0, [snapshotOf(`- text: a${mark}b`), logOf(`c${mark}d`)])));
    assert.ok(!both.includes(mark), JSON.stringify(mark));
  }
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
  fire('weberror', { error: () => new Error('boom at tauri://localhost/x?key=secret') });
  fire('requestfailed', request);
  fire('response', { status: () => 200, request: () => request });
  fire('response', { status: () => 404, request: () => request });
  assert.deepEqual(log.take(), {
    watched: 1,
    entries: [
      '+12 ms console error: load of http://h/x?(removed) failed',
      '+12 ms page error: boom at tauri://localhost/x?(removed)',
      '+12 ms failed request: (reset) GET http://localhost:1/chunk.js',
      '+12 ms failed request: (HTTP 404) GET http://localhost:1/chunk.js',
    ],
    dropped: 0,
  });
  for (let i = 0; i < LOG_ENTRIES + 5; i++) fire('console', { type: () => 'error', text: () => 'y'.repeat(5000) });
  const full = log.take();
  assert.equal(full.entries.length, LOG_ENTRIES);
  assert.equal(full.dropped, 9);
  // One limit for a line of the log, cut once and marked; the reason stands before the address, so a long address never hides it.
  const long = full.entries.at(-1)!;
  assert.equal(long.length, LINE_TEXT + '… (cut)'.length);
  assert.ok(long.endsWith('y… (cut)'));
  const cut = new FailureLog(() => 0);
  cut.watch({ on: (event: string, fn: (e: never) => void) => handlers.set(event, fn) } as never);
  fire('response', { status: () => 503, request: () => ({ method: () => 'GET', url: () => `http://h/${'p'.repeat(900)}` }) });
  const shown = printed((r) => r.onTestEnd(spec, attempt('failed', 0, [snapshotOf(`- text: ${'z'.repeat(900)}`), logOf(...cut.take().entries)])));
  assert.match(shown, /^ {2}\| \+0 ms failed request: \(HTTP 503\) GET http:\/\/h\/p+… \(cut\)$/m);
  assert.match(shown, /^ {2}\| - text: z+… \(cut\)$/m);
  assert.equal(shown.match(/\(cut\)/g)?.length, 2, 'no line is cut twice');
});

// The cases of the review of 2026-12-20, each with the secret it printed.
test('no query, fragment or user name of an address reaches the log, whatever the address looks like', () => {
  const cases = {
    'open /m?filter=(a)&token=SECRET now': 'open /m?(removed) now',
    'http://h/a(b)?token=SECRET failed': 'http://h/a(b)?(removed) failed',
    'ws://h/s?token=SECRET': 'ws://h/s?(removed)',
    'tauri://localhost/i.html#token=SECRET': 'tauri://localhost/i.html#(removed)',
    'HTTPS://H/x?token=SECRET': 'HTTPS://H/x?(removed)',
    "fetch('index.html?token=SECRET')": "fetch('index.html?(removed)",
    'load "chunk.js?v=SECRET" failed': 'load "chunk.js?(removed)" failed',
    'http://user:SECRET@h/x': 'http://h/x',
    'Really? Yes.': 'Really? Yes.',
  };
  for (const [text, want] of Object.entries(cases)) {
    assert.equal(withoutQueries(text), want);
    const out = printed((r) => r.onTestEnd(spec, attempt('failed', 0, [snapshotOf(`- /url: ${text}`), logOf()])));
    assert.ok(out.includes(`  | - /url: ${want}`), out);
  }
  assert.equal(addressOf('http://user:SECRET@h:1/a(b)?filter=(a)&token=SECRET#SECRET'), 'http://h:1/a(b)');
  assert.equal(addressOf('HTTPS://H/x?SECRET'), 'https://h/x');
  assert.equal(addressOf('ws://h/s?SECRET'), 'ws://h/s');
  assert.equal(addressOf('tauri://localhost/i?SECRET'), 'tauri://localhost/i');
  assert.equal(addressOf('data:text/html,SECRET'), 'data:(removed)');
  assert.equal(addressOf('/m?SECRET'), '(an address that cannot be read)');
});

test('the value of a text field is not printed, whatever its name; everything else of the snapshot is', () => {
  // The forms Playwright 1.64.1 writes (renderAriaTree): a quoted key when the name has a colon, children when there is a placeholder.
  const given = [
    '- textbox "Password": SECRET',
    '- textbox "Password" [active] [ref=e3]: SECRET',
    "- 'textbox \"a: \\\"b\\\"\"': \"SECRET: x\"",
    '- textbox: SECRET',
    '- textbox "Empty"',
    '- searchbox "Find":',
    '  - /placeholder: Search',
    '  - text: SECRET',
    '- spinbutton "Port": "SECRET"',
    '- combobox "Host": SECRET',
    '- combobox "Level":',
    '  - option "Error" [selected]',
    '  - text: SECRET',
    '- textbox "Note":',
    '  - paragraph: SECRET',
    '- checkbox "Hide signed apps" [checked]',
    '- text: shown',
    '- textbox broken "SECRET',
  ];
  assert.deepEqual(withoutTypedValues(given), [
    '- textbox "Password": (value removed)',
    '- textbox "Password" [active] [ref=e3]: (value removed)',
    '- textbox "a: \\"b\\"": (value removed)',
    '- textbox: (value removed)',
    '- textbox "Empty"',
    '- searchbox "Find":',
    '  - /placeholder: Search',
    '  - (value removed)',
    '- spinbutton "Port": (value removed)',
    '- combobox "Host": (value removed)',
    '- combobox "Level":',
    '  - option "Error" [selected]',
    '  - (value removed)',
    '- textbox "Note":',
    '  - (value removed)',
    '- checkbox "Hide signed apps" [checked]',
    '- text: shown',
    '- textbox (value removed)',
  ]);
  assert.doesNotMatch(printed((r) => r.onTestEnd(spec, attempt('failed', 0, [snapshotOf(given.join('\n')), logOf()]))), /SECRET/);
});

test("a typed value is cut from the names Playwright builds from its field; one under 4 characters stays", () => {
  const given = [
    '- row "Token SECRET-1 Copy":',
    '  - cell "Token SECRET-1":',
    '    - textbox "Token": SECRET-1',
    "- 'checkbox \"Use: it''s \\\"SECRET\\\" 2\" [checked]'",
    '- textbox "Second": "it\'s \\"SECRET\\" 2"',
    '- option "SECRET wide"',
    '- button "Send SECRET wide"',
    '- searchbox "Find":',
    '  - /placeholder: Search',
    '  - text: SECRET  wide',
    '- row "Port 80 of 8080"',
    '- spinbutton "Port": "80"',
    '- text: Token row',
  ];
  assert.deepEqual(withoutTypedValues(given), [
    '- row "Token (value removed) Copy":',
    '  - cell "Token (value removed)":',
    '    - textbox "Token": (value removed)',
    "- 'checkbox \"Use: (value removed)\" [checked]'",
    '- textbox "Second": (value removed)',
    '- option "(value removed)"',
    '- button "Send (value removed)"',
    '- searchbox "Find":',
    '  - /placeholder: Search',
    '  - (value removed)',
    '- row "Port 80 of 8080"',
    '- spinbutton "Port": (value removed)',
    '- text: Token row',
  ]);
});

test('entries that came after the limit are counted in the output', () => {
  const body = Buffer.from(JSON.stringify({ watched: 1, entries: ['+1 ms page error: boom'], dropped: 7 }));
  const lines = printed((r) => r.onTestEnd(spec, attempt('failed', 0, [snapshotOf('- x'), { name: BROWSER_LOG, body }]))).split('\n');
  assert.deepEqual(lines.slice(-2), ['  | +1 ms page error: boom', '  cut: 7 later entries not kept']);
  assert.doesNotMatch(printed((r) => r.onTestEnd(spec, attempt('failed', 0, [snapshotOf('- x'), logOf('a')]))), /later entries/);
});

test('every context the kit makes is listened to, its own helpers included', async () => {
  const made: string[][] = [];
  const browser = {
    newContext: async () => {
      const events: string[] = [];
      made.push(events);
      return { on: (event: string) => void events.push(event), clock: { install: async () => {} }, addInitScript: async () => {}, close: async () => {}, newPage: () => Promise.reject(new Error('no page here')) };
    },
  } as never;
  const contract = { kind: 'form', width: 400 } as never;
  const makers: Record<string, () => Promise<unknown>> = {
    'newPinnedContext': () => newPinnedContext(browser),
    'newPinnedContext without the pin': () => newPinnedContext(browser, { pin: false }),
    'dialogFitProblems': () => dialogFitProblems(browser, 'x', contract, { baseURL: 'http://x', scales: [1], workAreas: [{ width: 800, height: 600 }] }),
    'expectSizeToContent': () => expectSizeToContent(browser, 'http://x', { id: 'x', contract }, 1),
    'expectLoopSettles': () => expectLoopSettles(browser, 'http://x', 'x', contract, 1),
  };
  for (const [name, make] of Object.entries(makers)) {
    const log = beginAttempt();
    await make().catch((e: Error) => assert.equal(e.message, 'no page here', name));
    assert.equal(log.take().watched, 1, name);
    assert.deepEqual(made.pop(), ['console', 'weberror', 'requestfailed', 'response'], name);
    endAttempt();
  }
  assert.equal(attemptLog(), undefined);
  await newPinnedContext(browser);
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
import { newPinnedContext, pinnedClockTest } from ${quoted('pinned-clock.ts')};
const test = pinnedClockTest(base.extend({ context: async ({}, use, info) => { const c = new EventEmitter(); c.clock = { install: async () => {} }; c.addInitScript = async () => {}; await use(c); console.log('log attached when the context closes: ' + info.attachments.some((a) => a.name === 'paddock-browser-log')); } }));
test('planted', async ({ context }, info) => { context.emit('console', { type: () => 'error', text: () => 'planted ' + info.retry }); expect(info.retry).toBe(1); });
test('own', async ({}, info) => { const c = new EventEmitter(); await newPinnedContext({ newContext: async () => c }, { pin: false }); c.emit('console', { type: () => 'error', text: () => 'own ' + info.retry }); expect(info.retry).toBe(1); });`);
    const cli = join(dirname(join(repoRoot(src), 'node_modules/@playwright/test/package.json')), 'cli.js');
    const run = spawnSync(process.execPath, [cli, 'test'], { cwd: dir, encoding: 'utf8', env: { ...process.env, RUNNER_TEMP: '', FORCE_COLOR: '0' } });
    const out = `${run.stdout}${run.stderr}`;
    assert.match(out, /2 flaky/, out);
    assert.match(out, /\[failure context\] planted\.spec\.ts:\d+ planted \(attempt 1, failed\)/, out);
    assert.match(out, / {2}\| \+\d+ ms console error: planted 0/, out);
    // Before the context closes: a browser that hangs while it closes must not take the log with it.
    assert.match(out, /log attached when the context closes: true/, out);
    // A test with no fixture context: the log is attached in the teardown of the attempt.
    assert.match(out, / {2}\| \+\d+ ms console error: own 0/, out);
    assert.doesNotMatch(out, /planted 1|own 1/, 'the attempt that passed prints nothing');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
