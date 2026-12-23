import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { sourceHash, STAMP_FILE, stampBuild } from './source-hash.ts';

const put = (file, text = 'x') => {
  mkdirSync(join(file, '..'), { recursive: true });
  writeFileSync(file, text);
};

/** A throw-away ui folder with one source of each kind. */
function fixture(t) {
  const ui = mkdtempSync(join(tmpdir(), 'source-hash-'));
  t.after(() => rmSync(ui, { recursive: true, force: true }));
  const pkg = join(ui, 'projects', 'paddock-ui');
  put(join(pkg, 'scss', 'a.scss'), 'a');
  put(join(pkg, 'src', 'b.ts'), 'b');
  return { ui, pkg };
}

test('a changed source changes the hash of its kind; a touch does not', (t) => {
  const { ui, pkg } = fixture(t);
  const [dist, css] = [sourceHash(ui, 'dist'), sourceHash(ui, 'css')];
  utimesSync(join(pkg, 'src', 'b.ts'), new Date(0), new Date(0));
  assert.equal(sourceHash(ui, 'dist'), dist);
  put(join(pkg, 'src', 'b.ts'), 'changed');
  assert.notEqual(sourceHash(ui, 'dist'), dist);
  assert.equal(sourceHash(ui, 'css'), css);
  put(join(pkg, 'scss', 'a.scss'), 'changed');
  assert.notEqual(sourceHash(ui, 'css'), css);
});

test('tests, bin, the generated css and dependencies are not sources of the dist', (t) => {
  const { ui, pkg } = fixture(t);
  const dist = sourceHash(ui, 'dist');
  for (const f of ['src/b.spec.ts', 'bin/tool.mjs', 'css/tokens.css', 'node_modules/x/index.js']) put(join(pkg, f));
  assert.equal(sourceHash(ui, 'dist'), dist);
});

test('a stamp is the hash, and an unchanged one is left alone', (t) => {
  const { ui } = fixture(t);
  stampBuild(ui, 'dist');
  const file = join(ui, 'dist', STAMP_FILE);
  assert.equal(readFileSync(file, 'utf8'), sourceHash(ui, 'dist'));
  utimesSync(file, new Date(0), new Date(0));
  stampBuild(ui, 'dist');
  assert.equal(statSync(file).mtimeMs, 0);
});
