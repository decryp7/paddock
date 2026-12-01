import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { openTree } from '../src/util/fs.mjs';

const git = (root, ...args) => execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.invalid', ...args], { cwd: root, encoding: 'utf8' });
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
    git(root, 'init', '-q');
    git(root, 'add', '.gitignore', 't/a.txt');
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
