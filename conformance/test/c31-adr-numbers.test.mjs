import assert from 'node:assert/strict';
import { test } from 'node:test';
import { findingsOf, makeApp, messages } from './helpers.mjs';

const adrs = (...names) => Object.fromEntries(names.map((n) => [`docs/adr/${n}`, '# ADR\n']));

test('C31 good: unique numbers, README and other folders are ignored', async () => {
  assert.deepEqual(await findingsOf('C31', makeApp({ ...adrs('0001-a.md', '0002-b.md', 'README.md'), 'docs/other/0001-x.md': 'x', 'docs/adr/0001-notes/y.txt': 'y' })), []);
  assert.deepEqual(await findingsOf('C31', makeApp({ 'README.md': 'x' })), []);
});

test('C31 bad: a shared number is reported on every file that has it', async () => {
  const f = await findingsOf('C31', makeApp(adrs('0007-queue.md', '0007-notifier.md', '0008-ok.md')));
  assert.deepEqual(f.map((x) => x.file), ['docs/adr/0007-notifier.md', 'docs/adr/0007-queue.md']);
  assert.ok(f.every((x) => x.severity === 'error'));
  assert.match(messages(f), /ADR number 0007 is used by 2 files/);
});

test('C31 bad: 7 and 0007 are the same number, and a short number is reported', async () => {
  const f = await findingsOf('C31', makeApp(adrs('0007-a.md', '7-b.md')));
  assert.equal(f.filter((x) => /not four digits/.test(x.message)).length, 1);
  assert.equal(f.filter((x) => /used by 2 files/.test(x.message)).length, 2);
});

const rulesFile = (...ls) => ({ 'docs/rules.md': `# Rules\n\n${ls.join('\n')}\n` });
const rules = (...ls) => makeApp(rulesFile(...ls));

test('C31 rules good: unique numbers pass', async () => {
  assert.deepEqual(await findingsOf('C31', rules('1. **A.** x', '2. **B.** y')), []);
});

test('C31 rules bad: two rules with one number are an error', async () => {
  const f = await findingsOf('C31', rules('90. **A.** x', '91. **B.** y', '90. **C.** z'));
  assert.equal(f.length, 1);
  assert.equal(f[0].severity, 'error');
  assert.match(messages(f), /rule number 90 is used 2 times/);
});

test('C31 rules: a NEW- placeholder is a warning, not an error', async () => {
  const f = await findingsOf('C31', rules('1. **A.** x', 'NEW-test-hooks. **B.** y'));
  assert.deepEqual(f.map((x) => x.severity), ['warn']);
});

test('C31 rules: a citation of a NEW- rule that is still a placeholder is fine, a hand-numbered one is an error (positive control)', async () => {
  const cited = { 'AGENTS.md': 'See rule NEW-test-hooks.\n', 'crates/x/src/lib.rs': '//! rule NEW-test-hooks\n' };
  const good = await findingsOf('C31', makeApp({ ...rulesFile('1. **A.** x', 'NEW-test-hooks. **B.** y'), ...cited }));
  assert.deepEqual(good.map((x) => x.severity), ['warn'], 'only the placeholder warning');
  // The placeholder was numbered by hand and the citations were not followed.
  const hand = await findingsOf('C31', makeApp({ ...rulesFile('1. **A.** x', '2. **B.** y'), ...cited }));
  assert.deepEqual(hand.map((x) => [x.severity, x.file]), [['error', 'AGENTS.md'], ['error', 'crates/x/src/lib.rs']]);
  assert.match(messages(hand), /rule NEW-test-hooks.*numbered by hand/);
  // An ADR citation, a test folder and a `<slug>` description are not rule citations.
  const other = { 'AGENTS.md': 'ADR NEW-owned-records and rule NEW-<slug>.\n', 'conformance/test/x.test.mjs': 'rule NEW-gone\n' };
  assert.deepEqual(await findingsOf('C31', makeApp({ ...rulesFile('1. **A.** x'), ...other })), []);
});
