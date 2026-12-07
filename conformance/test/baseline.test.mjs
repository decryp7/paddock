import assert from 'node:assert/strict';
import { test } from 'node:test';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { openTree } from '../src/util/fs.mjs';
import { baselineGrowth, enforceShrinkOnly, growthDigest, reconcile, REPORT_ONLY_FILE as FILE } from '../src/util/baseline.mjs';
import { runChecks } from '../src/runner.mjs';
import { warn } from '../src/finding.mjs';

const gitWith = (base) => (args) => {
  if (args[0] === 'rev-parse') return args[1] === 'HEAD' ? 'def\n' : 'abc\n';
  if (args[0] === 'merge-base') return 'abc\n';
  if (args[0] === 'show') {
    if (base === null) throw Object.assign(new Error('fatal: path does not exist'), { stderr: 'fatal: path does not exist' });
    return base;
  }
  throw new Error(`unexpected git ${args.join(' ')}`);
};
const opts = (base, current) => ({ root: '.', path: 'b.json', current, keyOf: (k) => k, entriesOf: (j) => j.jobs, git: gitWith(base) });

test('growth: entries the merge base lacks are added; a second copy of a known entry is added; shrinking and equal are fine', () => {
  const base = JSON.stringify({ jobs: ['a', 'b'] });
  assert.deepEqual(baselineGrowth(opts(base, ['a', 'b'])).added, []);
  assert.deepEqual(baselineGrowth(opts(base, ['a'])).added, []);
  assert.deepEqual(baselineGrowth(opts(base, ['a', 'b', 'c'])).added, ['c']);
  assert.deepEqual(baselineGrowth(opts(base, ['a', 'a', 'b'])).added, ['a']);
});

test('growth: a baseline absent at the merge base is an empty base, so every entry is growth (ER-46); no merge base or a broken file is not measured, never a pass', () => {
  assert.deepEqual(baselineGrowth(opts(null, ['x', 'x', 'y'])).added, ['x', 'x', 'y'], 'a new list with entries is growth, however many');
  assert.deepEqual(baselineGrowth(opts(null, [])).added, [], 'a new empty list adds nothing');
  const noGit = baselineGrowth({ ...opts('{}', []), git: () => { throw new Error('not a git repository'); } });
  assert.match(noGit.reason, /no merge base/);
  assert.match(baselineGrowth(opts('not json', [])).reason, /cannot be parsed/);
});

test('enforceShrinkOnly: added entries throw; fixed entries only warn', () => {
  const base = JSON.stringify({ jobs: ['a'] });
  assert.throws(() => enforceShrinkOnly(opts(base, ['a', 'z'])), /grew.*z/);
  assert.doesNotThrow(() => enforceShrinkOnly({ ...opts(base, []), gone: ['a'] }));
  assert.doesNotThrow(() => enforceShrinkOnly({ ...opts(base, ['a']), git: () => { throw new Error('x'); } }));
});

test('reconcile: the exact key first, then the loose key; counts per key', () => {
  const exact = (e) => `${e.f}:${e.h}`;
  const loose = (e) => e.h;
  const a = { f: 'a', h: 1 };
  assert.deepEqual(reconcile([{ f: 'b', h: 1 }], [a], exact, loose), { fresh: [], stale: [], moved: [{ item: { f: 'b', h: 1 }, from: a }] });
  assert.equal(reconcile([{ f: 'b', h: 1 }], [a], exact).fresh.length, 1, 'without a loose key a move is new');
  assert.equal(reconcile([{ f: 'a', h: 1 }, { f: 'b', h: 1 }], [a], exact, loose).fresh.length, 1, 'a copy is new');
});

const gates = (check, by, count, digest) => `version = 1\n[[register_growth]]\ncheck = "${check}"\nby = "${by}"\ndate = "2026-11-27"\ncount = ${count}\ndigest = "${digest}"\n`;

test('growth approval: the digest is the SHA-256 of the sorted keys joined by a newline (the oracle is shasum of "a\\nb")', () => {
  assert.equal(growthDigest(['b', 'a']), '7e18f737311b2dc3b2f269dd78396b0351f14fb66efa879f768cb23181883c78');
});

test('growth approval: the user\'s matching entry drops the additions; any other entry keeps them and prints the line to add', () => {
  const base = JSON.stringify({ jobs: ['a'] });
  const run = (register) => baselineGrowth({ ...opts(base, ['a', 'b', 'c']), check: 'CX', register });
  const keys = ['b', 'c'];
  const right = growthDigest(keys);
  assert.deepEqual(run(gates('CX', 'user', 2, right)).added, [], 'approved');
  for (const [name, register] of [
    ['no register', ''],
    ['other additions', gates('CX', 'user', 2, growthDigest(['b', 'z']))],
    ['wrong count', gates('CX', 'user', 3, right)],
    ['not the user', gates('CX', 'coordinator', 2, right)],
    ['another check', gates('CY', 'user', 2, right)],
  ]) {
    const g = run(register);
    assert.deepEqual(g.added, keys, name);
    assert.match(g.ask, new RegExp(`check = "CX", by = "user", date = "<day>", count = 2, digest = "${right}"`), name);
  }
  // Without a check id nothing is read: the growth is returned as measured.
  assert.deepEqual(baselineGrowth({ ...opts(base, ['a', 'b']), register: gates('CX', 'user', 1, growthDigest(['b'])) }).added, ['b']);
});

const gitIn = (root, ...args) => execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.invalid', ...args], { cwd: root, encoding: 'utf8' });
const put = (root, files) => {
  for (const [rel, text] of Object.entries(files)) {
    mkdirSync(dirname(join(root, rel)), { recursive: true });
    writeFileSync(join(root, rel), text);
  }
};

test('the tree lists what git tracks; an ignored and an untracked file come only by filesOnDisk (decision 196)', () => {
  const root = mkdtempSync(join(tmpdir(), 'open-tree-'));
  try {
    put(root, { '.gitignore': '/ignored/\n', 't/a.txt': 'x', 'ignored/b.txt': 'x', 'u/c.txt': 'x' });
    gitIn(root, 'init', '-q');
    gitIn(root, 'add', '.gitignore', 't/a.txt');
    const tree = openTree(root);
    assert.deepEqual(tree.files(), ['.gitignore', 't/a.txt']);
    assert.deepEqual(tree.filesOnDisk(), ['.gitignore', 'ignored/b.txt', 't/a.txt', 'u/c.txt']);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('a folder that is not a work tree lists what is on disk', () => {
  const root = mkdtempSync(join(tmpdir(), 'open-tree-'));
  try {
    put(root, { 'a.txt': 'x', 'sub/b.txt': 'x' });
    const tree = openTree(root);
    assert.deepEqual(tree.files(), ['a.txt', 'sub/b.txt']);
    assert.deepEqual(tree.filesOnDisk(), tree.files());
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

// A report-only check's warnings may not grow on a branch (user decision 302). The Rust host's twin is
// tools/paddock-dev/tests/it/check_report_only_growth.rs: the same cases, the same wording.

const roListOf = (messages) => JSON.stringify({ warnings: messages.map((message) => ({ check: 'CX1', file: 'warnings.txt', message })) });

/** git over a merge base `abc` of a work tree whose list at the base is `list` (null: absent; 'unreadable': any other failure). */
const roGitWith = (list, { noBase = false, subfolder = false } = {}) => (args) => {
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

const roProbe = (messages, mode = 'report-only') => ({
  id: 'CX1', rule: 83, title: 'a stand-in', scope: 'both', mode, needs: 'all',
  run: () => messages.map((m, i) => warn('CX1', 83, 'warnings.txt', i + 1, m, 'Fix it.')),
});

async function roRun(messages, { git, ci = false, mode } = {}) {
  const root = mkdtempSync(join(tmpdir(), 'ro-growth-'));
  try {
    return (await runChecks({ root, app: 'fixture', registry: [roProbe(messages, mode)], options: { git, ci, baseRef: 'main' } })).findings;
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}
const roErrors = (f) => f.filter((x) => x.severity === 'error');

test('a branch that adds one warning to a report-only check blocks, names it and says the way out', async () => {
  const f = await roRun(['old one', 'brand new'], { git: roGitWith(roListOf(['old one'])) });
  const e = roErrors(f);
  assert.equal(e.length, 1, JSON.stringify(f));
  assert.match(e[0].message, /new report-only warning of CX1.*brand new.*warnings\.txt:2/);
  assert.equal(e[0].unwaivable, true);
  assert.match(e[0].fix, /waive/);
  assert.ok(f.some((x) => x.severity === 'warn' && x.message === 'old one'), 'the existing warning keeps warning');
});

test('an unchanged count passes and keeps warning; a shrinking count passes; a warning that moved line is not new', async () => {
  const git = roGitWith(roListOf(['a', 'b']));
  const same = await roRun(['a', 'b'], { git });
  assert.deepEqual(roErrors(same), []);
  assert.equal(same.filter((x) => x.severity === 'warn').length, 2);
  assert.deepEqual(roErrors(await roRun(['a'], { git })), []);
  assert.deepEqual(roErrors(await roRun(['b', 'a'], { git })), []);
});

test('a gate check is not counted: only report-only checks are held to the list', async () => {
  assert.deepEqual(roErrors(await roRun(['a', 'brand new'], { git: roGitWith(roListOf(['a'])), mode: 'gate' })), []);
});

test('a missing base is not measured, never a pass: a warning locally, an unwaivable error in CI', async () => {
  const git = roGitWith(roListOf(['a']), { noBase: true });
  const local = await roRun(['a', 'brand new'], { git });
  assert.deepEqual(roErrors(local), []);
  assert.equal(local.filter((x) => /not enforced here/.test(x.message)).length, 1, JSON.stringify(local));
  const ci = roErrors(await roRun(['a', 'brand new'], { git, ci: true }));
  assert.equal(ci.length, 1);
  assert.equal(ci[0].unwaivable, true);
  assert.match(ci[0].message, /not measured/);
});

test('a list that is not on the target branch yet is said so and never silent', async () => {
  const f = await roRun(['a', 'brand new'], { git: roGitWith(null) });
  assert.deepEqual(roErrors(f), []);
  assert.equal(f.filter((x) => /not on the target branch/.test(x.message)).length, 1, JSON.stringify(f));
});

test('a run without warnings reads no base', async () => {
  assert.deepEqual(await roRun([], { git: roGitWith(roListOf([]), { noBase: true }), ci: true }), []);
});

test('a run rooted in a sub-folder of the repository compares nothing: the list holds repository-root paths', async () => {
  assert.deepEqual(roErrors(await roRun(['a', 'brand new'], { git: roGitWith(roListOf(['a']), { subfolder: true }), ci: true })), []);
});
