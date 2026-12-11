import assert from 'node:assert/strict';
import { test } from 'node:test';
import { paddockConfig } from './config.ts';
import { paddockTrace, TRACE_WITHOUT_SCREENSHOTS } from './trace.ts';

test('WebKit on every OS keeps failure traces without screenshots', () => {
  // No platform argument: the same value on macOS (WindowServer), Linux (the page's apply of a click came 5 to 7 s late) and Windows.
  assert.deepEqual(paddockTrace('webkit'), { mode: 'retain-on-failure', screenshots: false, snapshots: true });
});

test('every other engine keeps the plain failure trace', () => {
  for (const browser of ['chromium', 'firefox']) {
    assert.equal(paddockTrace(browser), 'retain-on-failure', browser);
  }
});

test('the preset gives the webkit project the helper and chromium the plain trace', () => {
  const c = paddockConfig({ app: 'demo', defaultPort: 4390, env: { PW_PORT: '4391' } });
  const trace = (name: string) => c.projects?.find((p) => p.name === name)?.use?.trace;
  assert.deepEqual(trace('webkit'), paddockTrace('webkit'));
  assert.equal(trace('chromium'), undefined, 'chromium inherits use.trace');
  assert.equal(c.use?.trace, 'retain-on-failure');
});

// A trace screencast takes the page's size, and a window that is not sized yet (shell-demo.spec.ts, viewport 1 px wide) gives it width 0
// (WebKit on Linux, nightly failure at shell-demo.spec.ts:593; the cause is the strongest candidate, proven by CI runs with it on, off, on).
test('a spec that runs a 1 px page turns trace screenshots off with the same value macOS WebKit uses', () => {
  assert.deepEqual(TRACE_WITHOUT_SCREENSHOTS, { mode: 'retain-on-failure', screenshots: false, snapshots: true });
  assert.deepEqual(paddockTrace('webkit'), TRACE_WITHOUT_SCREENSHOTS);
});
