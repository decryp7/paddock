// A report-only check's warnings may not grow on a branch (user decision 302). The Rust host's twin is
// tools/paddock-dev/tests/it/check_report_only_growth.rs: the same cases, the same wording.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { runChecks } from '../src/runner.mjs';
import { warn } from '../src/finding.mjs';
import { FILE } from '../src/util/report-only.mjs';

const listOf = (messages) => JSON.stringify({ warnings: messages.map((message) => ({ check: 'CX1', file: 'warnings.txt', message })) });

/** git over a merge base `abc` of a work tree whose list at the base is `list` (null: absent; 'unreadable': any other failure). */
const gitWith = (list, { noBase = false, subfolder = false } = {}) => (args) => {
  if (args[0] === 'rev-parse' && args[1] === '--is-inside-work-tree') return 'true\n';
  if (args[0] === 'rev-parse' && args[1] === '--show-prefix') return subfolder ? 'apps/x/\n' : '\n';
  if (noBase && ['rev-parse', 'merge-base'].includes(args[0])) throw new Error('fatal: Not a valid object name origin/gone');
  if (args[0] === 'rev-parse') return args[1] === 'HEAD' ? 'def\n' : 'abc\n';
  if (args[0] === 'merge-base') return 'abc\n';
  if (args[0] === 'show') {
    if (list === null) throw Object.assign(new Error('fatal: path does not exist'), { stderr: `fatal: path '${FILE}' does not exist in 'abc'` });
    return list;
  }
  throw new Error(`unexpected git ${args.join(' ')}`);
};

const probe = (messages, mode = 'report-only') => ({
  id: 'CX1', rule: 83, title: 'a stand-in', scope: 'both', mode, needs: 'all',
  run: () => messages.map((m, i) => warn('CX1', 83, 'warnings.txt', i + 1, m, 'Fix it.')),
});

async function run(messages, { git, ci = false, mode } = {}) {
  const root = mkdtempSync(join(tmpdir(), 'ro-growth-'));
  try {
    return (await runChecks({ root, app: 'fixture', registry: [probe(messages, mode)], options: { git, ci, baseRef: 'main' } })).findings;
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}
const errors = (f) => f.filter((x) => x.severity === 'error');

test('a branch that adds one warning to a report-only check blocks, names it and says the way out', async () => {
  const f = await run(['old one', 'brand new'], { git: gitWith(listOf(['old one'])) });
  const e = errors(f);
  assert.equal(e.length, 1, JSON.stringify(f));
  assert.match(e[0].message, /new report-only warning of CX1.*brand new.*warnings\.txt:2/);
  assert.equal(e[0].unwaivable, true);
  assert.match(e[0].fix, /waive/);
  assert.ok(f.some((x) => x.severity === 'warn' && x.message === 'old one'), 'the existing warning keeps warning');
});

test('an unchanged count passes and keeps warning; a shrinking count passes; a warning that moved line is not new', async () => {
  const git = gitWith(listOf(['a', 'b']));
  const same = await run(['a', 'b'], { git });
  assert.deepEqual(errors(same), []);
  assert.equal(same.filter((x) => x.severity === 'warn').length, 2);
  assert.deepEqual(errors(await run(['a'], { git })), []);
  assert.deepEqual(errors(await run(['b', 'a'], { git })), []);
});

test('a gate check is not counted: only report-only checks are held to the list', async () => {
  assert.deepEqual(errors(await run(['a', 'brand new'], { git: gitWith(listOf(['a'])), mode: 'gate' })), []);
});

test('a missing base is not measured, never a pass: a warning locally, an unwaivable error in CI', async () => {
  const git = gitWith(listOf(['a']), { noBase: true });
  const local = await run(['a', 'brand new'], { git });
  assert.deepEqual(errors(local), []);
  assert.equal(local.filter((x) => /not enforced here/.test(x.message)).length, 1, JSON.stringify(local));
  const ci = errors(await run(['a', 'brand new'], { git, ci: true }));
  assert.equal(ci.length, 1);
  assert.equal(ci[0].unwaivable, true);
  assert.match(ci[0].message, /not measured/);
});

test('a list that is not on the target branch yet is said so and never silent', async () => {
  const f = await run(['a', 'brand new'], { git: gitWith(null) });
  assert.deepEqual(errors(f), []);
  assert.equal(f.filter((x) => /not on the target branch/.test(x.message)).length, 1, JSON.stringify(f));
});

test('a run without warnings reads no base', async () => {
  assert.deepEqual(await run([], { git: gitWith(listOf([]), { noBase: true }), ci: true }), []);
});

test('a run rooted in a sub-folder of the repository compares nothing: the list holds repository-root paths', async () => {
  assert.deepEqual(errors(await run(['a', 'brand new'], { git: gitWith(listOf(['a']), { subfolder: true }), ci: true })), []);
});
