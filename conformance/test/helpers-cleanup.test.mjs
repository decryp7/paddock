import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { makeTempDir } from './helpers.mjs';

test('git starts no background maintenance in a test file that imports the helpers', () => {
  const get = (key) => spawnSync('git', ['config', '--get', key], { encoding: 'utf8' }).stdout.trim();
  assert.deepEqual([get('maintenance.auto'), get('gc.auto')], ['false', '0']);
});

// makeApp's folders went into the system temp folder and were never removed: 730,000 `x9-fixture-*` folders piled up there,
// and Chrome, which reads through that folder when it quits, then took over 5 s to close (Spotter's close test, CI 8334,
// 8341, 8346). A process that uses makeApp leaves nothing behind in its temp folder.
test('makeApp leaves no folder behind when its process ends', () => {
  const temp = makeTempDir('helpers-cleanup-');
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
// folders piled up in the machine's test temp folder. A test file is run for real, in its own process with its own temp folder, and
// what it leaves there is counted. `node --test` inside a test run skips the file unless NODE_TEST_CONTEXT is removed from the child's
// environment (the first version of this test passed on the leaking file), so the output must also show that tests ran and passed.
function leftBy(file) {
  const temp = makeTempDir('helpers-cleanup-run-');
  try {
    const env = { ...process.env, TMPDIR: temp, TMP: temp, TEMP: temp };
    delete env.NODE_TEST_CONTEXT;
    const r = spawnSync(process.execPath, ['--test', join(import.meta.dirname, file)], { env, encoding: 'utf8' });
    const passed = Number(/^\u2139 pass (\d+)/m.exec(r.stdout)?.[1] ?? /^# pass (\d+)/m.exec(r.stdout)?.[1] ?? 0);
    return { passed, status: r.status, left: readdirSync(temp), out: r.stdout + r.stderr };
  } finally {
    rmSync(temp, { recursive: true, force: true, maxRetries: 3 });
  }
}

test('full-checkout.test.mjs runs here, passes, and leaves nothing in its temp folder', () => {
  const r = leftBy('full-checkout.test.mjs');
  assert.ok(r.passed >= 1, `the file's tests ran (a skipped file reports no passed test): ${r.out.slice(-400)}`);
  assert.equal(r.status, 0, r.out.slice(-600));
  assert.deepEqual(r.left, [], 'entries left in the temp folder');
});

test('makeTempDir folders are removed when the process ends, also when it fails', () => {
  const temp = makeTempDir('helpers-cleanup-td-');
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
    assert.ok(made[0].includes('full-checkout-'), 'the name keeps its prefix, which names the folder in a failure message');
    assert.deepEqual(readdirSync(temp), [], 'entries left in the temp folder');
  } finally {
    rmSync(temp, { recursive: true, force: true, maxRetries: 3 });
  }
});

// Keeps the class closed: no conformance test makes its own folder in the system temp folder. `makeTempDir` removes the folders of a
// process when it ends (also on failure); a test that truly needs a folder of its own says why on the line before or on the line
// itself: `// own-temp: <reason>`.
const BARE = /(?<![\w-])(?:tmpdir|mkdtemp\w*)(?![\w-])/g;
const bareTempFolders = (text) => {
  const lines = text.split('\n');
  const found = [];
  for (const m of text.matchAll(BARE)) {
    const line = text.slice(0, m.index).split('\n').length - 1;
    const reason = /own-temp: \S/;
    if (!reason.test(lines[line]) && !(line > 0 && reason.test(lines[line - 1])) && !found.includes(line + 1)) found.push(line + 1);
  }
  return found;
};

test('the guard finds a bare mkdtemp however it is written, and honours a reason (positive control)', () => {
  assert.deepEqual(bareTempFolders("const d = mkdtempSync(join(tmpdir(), 'x-'));\n"), [1]);
  assert.deepEqual(bareTempFolders("const d = fs.mkdtempSync(\n  path.join(os.tmpdir(), 'x-'));\n"), [1, 2]);
  assert.deepEqual(bareTempFolders("const d = await mkdtemp (join(os.tmpdir(), 'x-'));\n"), [1]);
  assert.deepEqual(bareTempFolders("import { mkdtempSync as m } from 'node:fs';\n"), [1], 'an aliased import');
  assert.deepEqual(bareTempFolders("mkdirSync(join(tmpdir(), 'x'));\n"), [1], 'a plain mkdir in the system temp folder');
  assert.deepEqual(bareTempFolders("const d = mkdtempDisposableSync(join(os.tmpdir(), 'x-'));\n"), [1], 'the disposable form');
  assert.deepEqual(bareTempFolders("const d = makeTempDir('x-');\n"), []);
  assert.deepEqual(bareTempFolders("spawn('bash', ['job-tmpdir.sh']);\n"), [], 'a script name is not the folder');
  assert.deepEqual(bareTempFolders("// own-temp: the test sets TMPDIR to it\nconst d = mkdtempSync(join(tmpdir(), 'x-'));\n"), []);
  assert.deepEqual(bareTempFolders("const d = mkdtempSync(join(tmpdir(), 'x-')); // own-temp: reason\n"), []);
  assert.deepEqual(bareTempFolders("// own-temp:\nconst d = mkdtempSync(join(tmpdir(), 'x-'));\n"), [2], 'a reason is text, not an empty tag');
});

function testFiles(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
    e.isDirectory() ? testFiles(join(dir, e.name)) : e.name.endsWith('.mjs') ? [join(dir, e.name)] : [],
  );
}

test('no conformance test file makes its own folder in the system temp folder (use makeTempDir)', () => {
  const offenders = testFiles(import.meta.dirname)
    .filter((f) => !f.endsWith(`${'/'}helpers.mjs`) && !f.endsWith('helpers-cleanup.test.mjs'))
    .flatMap((f) => bareTempFolders(readFileSync(f, 'utf8')).map((n) => `${f.slice(import.meta.dirname.length + 1)}:${n}`));
  assert.deepEqual(offenders, [], 'use makeTempDir from ./helpers.mjs instead of tmpdir or mkdtemp (or say why: // own-temp: <reason>)');
});
