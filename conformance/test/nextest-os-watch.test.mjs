// The `os_watch_` cost class of the crates workspace (ADR NEW-watcher-tests, WP-3): paddock-watch's real-OS smoke tests take turns
// (one thread, the `os-watch` nextest group) and are selected by the test function's name. Read through the register parser, not a
// regex over the text (ER-42); the control feeds it the same file without the class and the check goes red (ER-33).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { parseToml } from '../src/checks/lib/mini-toml.mjs';
import { PADDOCK } from './helpers.mjs';

const NEXTEST = join(PADDOCK, 'crates', '.config', 'nextest.toml');

/** What is wrong with the class in a nextest.toml's text: an empty list when the group and its override are in place. */
function classProblems(text) {
  // The parser's `problems` are not read: it does not know the single-quoted strings of the other overrides of this file, and a
  // line it cannot read leaves its key out, which is what the checks below would then report.
  const { tables } = parseToml(text);
  const out = [];
  if (tables['test-groups']?.['os-watch']?.['max-threads'] !== 1) out.push('the os-watch group does not run one test at a time');
  const rows = tables['profile.default.overrides'] ?? [];
  if (!rows.some((r) => r['test-group'] === 'os-watch' && r.filter === 'test(/(^|::)os_watch_[^:]*$/)')) {
    out.push('no default-profile override puts the `os_watch_` tests in the os-watch group');
  }
  return out;
}

test('the os_watch_ tests of the crates workspace run one at a time in the os-watch group', () => {
  assert.deepEqual(classProblems(readFileSync(NEXTEST, 'utf8')), []);
});

test('positive control: the check goes red without the group, without its override or with a second thread', () => {
  const text = readFileSync(NEXTEST, 'utf8');
  assert.match(classProblems(text.replace('os-watch = { max-threads = 1 }', '')).join('\n'), /one test at a time/);
  assert.match(classProblems(text.replace('test-group = "os-watch"', 'test-group = "other"')).join('\n'), /no default-profile override/);
  assert.match(classProblems(text.replace('os-watch = { max-threads = 1 }', 'os-watch = { max-threads = 2 }')).join('\n'), /one test at a time/);
});
