import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';

// makeApp's folders went into the system temp folder and were never removed: 730,000 `x9-fixture-*` folders piled up there,
// and Chrome, which reads through that folder when it quits, then took over 5 s to close (Spotter's close test, CI 8334,
// 8341, 8346). A process that uses makeApp leaves nothing behind in its temp folder.
test('makeApp leaves no folder behind when its process ends', () => {
  const temp = mkdtempSync(join(tmpdir(), 'helpers-cleanup-'));
  try {
    const helpers = pathToFileURL(join(import.meta.dirname, 'helpers.mjs')).href;
    const script = `import { makeApp } from ${JSON.stringify(helpers)};
      console.log(JSON.stringify([makeApp({ 'a.txt': 'a' }), makeApp({ 'b/c.txt': 'c' })]));`;
    const out = execFileSync(process.execPath, ['--input-type=module', '-e', script], {
      env: { ...process.env, TMPDIR: temp, TMP: temp, TEMP: temp },
      encoding: 'utf8',
    });
    const made = JSON.parse(out.trim().split('\n').pop());
    assert.equal(made.length, 2);
    for (const dir of made) assert.ok(dir.startsWith(temp), `${dir} is not below the process's temp folder ${temp}`);
    assert.deepEqual(made.filter((d) => existsSync(d)), [], 'makeApp folders left behind');
    assert.deepEqual(readdirSync(temp), [], 'entries left in the temp folder');
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
});

// full-checkout.test.mjs made a repository per test with a plain mkdtempSync and never removed it: 7,217 `full-checkout-*`
// folders piled up in the machine's test temp folder. Running the file itself, with its own temp folder, shows what it leaves.
test('full-checkout.test.mjs leaves nothing in its temp folder, whether its tests pass or not', () => {
  const temp = mkdtempSync(join(tmpdir(), 'helpers-cleanup-fc-'));
  try {
    execFileSync(process.execPath, ['--test', join(import.meta.dirname, 'full-checkout.test.mjs')], {
      env: { ...process.env, TMPDIR: temp, TMP: temp, TEMP: temp },
      stdio: 'pipe',
    });
    assert.deepEqual(readdirSync(temp), [], 'entries left in the temp folder');
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
});

test('makeTempDir folders are removed when the process ends, also when it fails', () => {
  const temp = mkdtempSync(join(tmpdir(), 'helpers-cleanup-td-'));
  try {
    const helpers = pathToFileURL(join(import.meta.dirname, 'helpers.mjs')).href;
    const script = `import { makeTempDir } from ${JSON.stringify(helpers)};
      console.log(JSON.stringify([makeTempDir('full-checkout-'), makeTempDir('no-repo-')]));
      process.exitCode = 1;`;
    let out = '';
    try {
      execFileSync(process.execPath, ['--input-type=module', '-e', script], { env: { ...process.env, TMPDIR: temp, TMP: temp, TEMP: temp }, encoding: 'utf8', stdio: 'pipe' });
    } catch (e) {
      out = String(e.stdout);
    }
    const made = JSON.parse(out.trim().split('\n').pop());
    assert.equal(made.length, 2);
    assert.ok(made[0].includes('full-checkout-'), 'the name keeps its prefix, so the clean-up tool can tell whose it is');
    assert.deepEqual(readdirSync(temp), [], 'entries left in the temp folder');
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
});

// Keeps the class closed: a test file that makes a folder in the system temp folder with a bare `mkdtempSync(join(tmpdir(), ...))`
// must remove it itself (`rmSync`); otherwise it uses `makeTempDir`, which removes it when the process ends.
const leaks = (text) => /mkdtempSync\(join\(tmpdir\(\)/.test(text) && !/\b(rmSync|rm)\(/.test(text);

test('a test file with a bare mkdtempSync in the temp folder and no removal is found (positive control)', () => {
  assert.equal(leaks("const d = mkdtempSync(join(tmpdir(), 'x-'));\n"), true);
  assert.equal(leaks("const d = mkdtempSync(join(tmpdir(), 'x-'));\nrmSync(d, { recursive: true });\n"), false);
  assert.equal(leaks("const d = makeTempDir('x-');\n"), false);
});

test('no conformance test file makes a temp folder it never removes', () => {
  const offenders = readdirSync(import.meta.dirname)
    .filter((f) => f.endsWith('.mjs') && f !== 'helpers.mjs' && f !== 'helpers-cleanup.test.mjs')
    .filter((f) => leaks(readFileSync(join(import.meta.dirname, f), 'utf8')));
  assert.deepEqual(offenders, [], 'use makeTempDir from ./helpers.mjs instead of a bare mkdtempSync(join(tmpdir(), ...))');
});
