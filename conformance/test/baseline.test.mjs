import assert from 'node:assert/strict';
import { test } from 'node:test';
import { execFileSync } from 'node:child_process';
import { mkdirSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { main } from '../src/cli.mjs';
import { leftOut, openTree } from '../src/util/fs.mjs';
import { baselineGrowth, enforceShrinkOnly, growthDigest, reconcile, unmeasuredFinding } from '../src/util/baseline.mjs';
import { makeTempDir } from './helpers.mjs';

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

test('the tree lists what git tracks; an ignored and an untracked file come only by filesOnDisk (decision 196)', async () => {
  const root = makeTempDir('open-tree-');
  try {
    put(root, { '.gitignore': '/ignored/\n', 't/a.txt': 'x', 'ignored/b.txt': 'x', 'u/c.txt': 'x' });
    gitIn(root, 'init', '-q');
    gitIn(root, 'add', '.gitignore', 't/a.txt');
    const tree = openTree(root);
    assert.deepEqual(tree.files(), ['.gitignore', 't/a.txt']);
    assert.deepEqual(tree.filesOnDisk(), ['.gitignore', 'ignored/b.txt', 't/a.txt', 'u/c.txt']);
    // A run says which new file it left out (roadmap 1892), never the ignored one, and nothing once git knows the file.
    assert.match(leftOut(root), /^::warning::1 new file\(s\) not checked, .*: u\/c\.txt\. Next: `git -C .* add -N -- <file>`/);
    const said = [];
    await main(['--app', 'x', '--root', root], { log() {}, err: (l) => said.push(l), env: {}, registry: [] });
    assert.deepEqual(said, [leftOut(root)]);
    gitIn(root, 'add', '-N', 'u/c.txt');
    assert.equal(leftOut(root), null);
    assert.deepEqual(tree.files(), ['.gitignore', 't/a.txt'], 'the control: read before');
    assert.deepEqual(openTree(root).files(), ['.gitignore', 't/a.txt', 'u/c.txt']);
    put(root, { '-n.txt': 'x', "it's, too.txt": 'x' });
    // Windows asks for a right to make a link.
    const link = process.platform !== 'win32';
    if (link) symlinkSync('t/a.txt', join(root, 'link.txt'));
    assert.ok(leftOut(root).includes(`: -n.txt, "it's, too.txt"${link ? ', link.txt' : ''}. Next: `), leftOut(root));
    assert.equal(leftOut(root).split('\n').length, 1);
    writeFileSync(join(root, '.git', 'index'), 'broken');
    assert.match(leftOut(root), /^::warning::not known which new files/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('a folder that is not a work tree lists what is on disk', () => {
  const root = makeTempDir('open-tree-');
  try {
    put(root, { 'a.txt': 'x', 'sub/b.txt': 'x' });
    const tree = openTree(root);
    assert.deepEqual(tree.files(), ['a.txt', 'sub/b.txt']);
    assert.deepEqual(tree.filesOnDisk(), tree.files());
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('a baseline that cannot be read is a not-measured error in CI, a warning outside it, never a pass (a blob:none clone without the old file versions)', () => {
  const g = { kind: 'unreadable', reason: 'the baseline at abc cannot be read' };
  const args = { id: 'CX', rule: 21, file: 'f.json', g };
  const ci = unmeasuredFinding({ options: { ci: true } }, args);
  assert.equal(ci.severity, 'error');
  assert.match(ci.message, /^not measured: the baseline's shrink-only rule cannot be checked, the baseline at the merge base cannot be read/);
  assert.match(ci.fix, /old-versions/);
  assert.equal(unmeasuredFinding({ options: { ci: false } }, args).severity, 'warn');
  // The rest of the kinds are as before: an older format stays a warning in CI.
  assert.equal(unmeasuredFinding({ options: { ci: true } }, { ...args, g: { kind: 'unparsed', reason: 'x' } }).severity, 'warn');
});
