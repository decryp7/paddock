import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { chmodSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { checkPin, defaultGrant, defaultSign, executableIn, grantCommand, install, parseArgs, parseRustPin, platformId, signCommand, SIGNING_TOOL, urlFor } from '../ci/install-test-browser.mjs';
import { decide, tagFor } from '../ci/plan.mjs';
import { isTagRun } from '../src/util/is-tag-run.mjs';
import { firstLaunch, releaseNotes } from '../ci/release-notes.mjs';
import { makeApp, makeTempDir, PADDOCK } from './helpers.mjs';

const CI = join(dirname(fileURLToPath(import.meta.url)), '..', 'ci');
const node = (script, args, env = {}, cwd) => spawnSync(process.execPath, [join(CI, script), ...args], { encoding: 'utf8', cwd, env: { PATH: process.env.PATH, ...env } });

// ---- plan -------------------------------------------------------------------------------------------------------------
test('plan: a nightly is skipped only when main is unchanged since a green nightly', () => {
  assert.deepEqual(decide({ event: 'schedule', sha: 'abc', green: 'true' }).run, false);
  assert.match(decide({ event: 'schedule', sha: 'abc', green: 'true' }).reason, /has not changed since the last green run \(abc\)/);
  assert.equal(decide({ event: 'schedule', sha: 'abc', green: 'false' }).run, true);
  assert.equal(decide({ event: 'schedule', sha: 'abc', green: '' }).run, true);
  assert.equal(decide({ event: 'pull_request', sha: 'abc', green: 'true' }).run, true, 'only nightlies consult the marker');
  assert.equal(decide({ event: 'workflow_dispatch', sha: 'abc', green: 'true' }).run, true);
});

test('plan: a push to main with a v* tag on the commit is covered by the tag run; other pushes run', () => {
  const tags = 'aaa111\trefs/tags/v1.0.0\nbbb222\trefs/tags/v1.1.0\nccc333\trefs/tags/v1.2.0^{}\n';
  assert.equal(tagFor('bbb222', tags), 'v1.1.0');
  assert.equal(tagFor('ccc333', tags), 'v1.2.0', 'annotated tags list the peeled commit');
  assert.equal(tagFor('zzz', tags), null);
  assert.equal(tagFor('bbb222', ''), null);
  const push = (sha, ref = 'refs/heads/main') => decide({ event: 'push', ref, sha, tags });
  assert.equal(push('bbb222').run, false);
  assert.match(push('bbb222').reason, /tagged v1\.1\.0/);
  assert.equal(push('ddd444').run, true);
  assert.equal(push('bbb222', 'refs/heads/feature').run, true, 'a branch push is never skipped');
  assert.equal(decide({ event: 'push', ref: 'refs/tags/v1.1.0', sha: 'bbb222', tags }).run, true, 'the tag run itself runs');
});

test('plan CLI: writes run=false to GITHUB_OUTPUT and a notice', () => {
  const dir = makeApp({ 'out.txt': '' });
  const r = node('plan.mjs', [], { EVENT: 'schedule', SHA: 'abc', GREEN: 'true', GITHUB_OUTPUT: join(dir, 'out.txt') });
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /::notice::main has not changed/);
  assert.equal(readFileSync(join(dir, 'out.txt'), 'utf8'), 'run=false\n');
  assert.match(node('plan.mjs', [], { EVENT: 'pull_request', SHA: 'abc' }).stdout, /run=true/);
});

// ---- release notes ----------------------------------------------------------------------------------------------------
test('release notes: the changelog, then the First launch block with the product name', () => {
  const notes = releaseNotes({ appName: 'Pitwall', changelog: '### Fixes\n\n- one\n\n\n' });
  assert.match(notes, /^### Fixes\n\n- one\n\n### First launch\n\nPitwall is not code-signed yet/);
  assert.match(notes, /Open Anyway\*\* ?\n?/);
  assert.match(notes, /Windows protected your PC/);
  assert.ok(notes.endsWith('\n') && !notes.endsWith('\n\n'));
  assert.equal(releaseNotes({ appName: 'X', changelog: 'a\n', withFirstLaunch: false }), 'a\n');
  const extra = releaseNotes({ appName: 'Pitcrew', changelog: '- one\n', extra: '  **Existing installs:** reinstall once.\n' });
  assert.match(extra, /Open Anyway[^\n]*\n[^\n]*SmartScreen[^\n]*\n\n\*\*Existing installs:\*\* reinstall once\.\n$/, 'an app\'s own paragraph follows the block');
  assert.equal(releaseNotes({ appName: 'X', changelog: 'a\n', withFirstLaunch: false, extra: '   ' }), 'a\n', 'a blank extra adds nothing');
  assert.throws(() => firstLaunch('bad\nname'), /not a product name/);
  assert.throws(() => firstLaunch('X', '/nonexistent/file.md'));
});

test('release notes CLI', () => {
  const dir = makeApp({ 'c.md': '- fix\n' });
  const out = join(dir, 'RELEASE_NOTES.md');
  assert.equal(node('release-notes.mjs', ['--app', 'Dyno', '--changelog', join(dir, 'c.md'), '--out', out]).status, 0);
  assert.match(readFileSync(out, 'utf8'), /Dyno is not code-signed yet/);
  const withExtra = join(dir, 'EXTRA.md');
  assert.equal(node('release-notes.mjs', ['--app', 'Dyno', '--changelog', join(dir, 'c.md'), '--out', withExtra, '--extra', 'Reinstall once.']).status, 0);
  assert.match(readFileSync(withExtra, 'utf8'), /\n\nReinstall once\.\n$/);
  assert.equal(node('release-notes.mjs', ['--app', 'Dyno']).status, 2);
  assert.equal(node('release-notes.mjs', ['--wat']).status, 2);
});

// ---- test browser -----------------------------------------------------------------------------------------------------
const sha = (b) => createHash('sha256').update(b).digest('hex');
const RUST = `const PINNED_VERSION: &str = "140.0.1";\nconst BASE: &str = "https://storage.example.test/cft";\nconst SUMS: [(&str, &str); 2] = [("linux64", "${'a'.repeat(64)}"), ("mac-arm64", "${'b'.repeat(64)}")];\n`;

test('install-test-browser: pins from JSON or Rust source are validated; ids, urls and executables per platform', () => {
  const pin = parseRustPin(RUST);
  assert.deepEqual(pin, { version: '140.0.1', base: 'https://storage.example.test/cft', sums: { linux64: 'a'.repeat(64), 'mac-arm64': 'b'.repeat(64) } });
  assert.throws(() => parseRustPin('fn main() {}'), /could not read the Chromium pin/);
  assert.equal(checkPin(pin), pin);
  assert.throws(() => checkPin({ version: '1', base: 'http://insecure', sums: {} }), /https base/);
  assert.throws(() => checkPin({ version: '1', base: 'https://x', sums: { linux64: 'zz' } }), /not a SHA-256/);
  assert.equal(platformId('darwin', 'arm64'), 'mac-arm64');
  assert.equal(platformId('win32', 'x64'), 'win64');
  assert.throws(() => platformId('linux', 'arm64'), /no pinned Chromium for linux\/arm64/);
  assert.equal(urlFor(pin, 'linux64'), 'https://storage.example.test/cft/140.0.1/linux64/chrome-linux64.zip');
  assert.match(executableIn('/d', 'mac-arm64'), /Google Chrome for Testing\.app\/Contents\/MacOS\/Google Chrome for Testing$/);
  assert.equal(executableIn('/d', 'win64'), join('/d', 'chrome-win64', 'chrome.exe'));
  assert.deepEqual(parseArgs(['--pin', 'p.json', '--env-prefix', 'DEBRIEF']), { pin: 'p.json', 'env-prefix': 'DEBRIEF' });
  assert.throws(() => parseArgs([]), /exactly one of/);
  assert.throws(() => parseArgs(['--pin', 'a', '--rust-source', 'b']), /exactly one of/);
  assert.throws(() => parseArgs(['--pin', 'a', '--env-prefix', 'lower']), /upper-case/);
  assert.throws(() => parseArgs(['--pin']), /needs a value/);
});

test('install-test-browser: downloads once, verifies the checksum before extracting, and reuses the pinned version', async () => {
  const bytes = Buffer.from('fake zip');
  const pin = { version: '9.9.9', base: 'https://storage.example.test/cft', sums: { linux64: sha(bytes) } };
  const dir = join(makeApp({ 'a.txt': '' }), 'browser');
  const fetched = [];
  const extract = (zip, to) => {
    assert.equal(readFileSync(zip).toString(), 'fake zip');
    mkdirSync(join(to, 'chrome-linux64'), { recursive: true });
    writeFileSync(join(to, 'chrome-linux64', 'chrome'), '#!/bin/sh\n');
    chmodSync(join(to, 'chrome-linux64', 'chrome'), 0o755);
  };
  const fetchBytes = async (url) => { fetched.push(url); return bytes; };
  const granted = [];
  const grant = (d) => granted.push(d);
  const exe = await install({ pin, dir, id: 'linux64', fetchBytes, extract, grant });
  assert.equal(exe, join(dir, 'chrome-linux64', 'chrome'));
  assert.equal(await install({ pin, dir, id: 'linux64', fetchBytes, extract, grant }), exe);
  assert.equal(fetched.length, 1, 'the second call found the pinned version');
  assert.deepEqual(granted, [dir, dir], 'app containers get access on a fresh install and on a reused one');
  await install({ pin: { ...pin, version: '10.0.0' }, dir, id: 'linux64', fetchBytes, extract, grant });
  assert.equal(fetched.length, 2, 'a new pin downloads again');
});

test('install-test-browser: on Windows, app containers may read and run the browser (Chrome checks it before a sandboxed helper starts)', () => {
  assert.equal(grantCommand('/d', 'linux'), null);
  assert.equal(grantCommand('/d', 'darwin'), null);
  const [cmd, args] = grantCommand('C:\\ci\\browser', 'win32', { SystemRoot: 'C:\\Windows' });
  assert.equal(cmd, 'C:\\Windows\\System32\\icacls.exe');
  assert.deepEqual(args, ['C:\\ci\\browser', '/grant', '*S-1-15-2-1:(OI)(CI)(RX)', '/grant', '*S-1-15-2-2:(OI)(CI)(RX)', '/Q']);
});

test('install-test-browser: on macOS the browser bundle goes to the Mac CI signer as a CI hook (its one rule decides)', () => {
  const exe = executableIn('/ci/browser', 'mac-arm64');
  const [cmd, args] = signCommand(exe, 'darwin');
  assert.equal(cmd, 'bash');
  // --ci-hook: only in a CI job, only with the identity's default keychain; a developer's Mac never signs (tools/mac-ci-signing.sh).
  assert.deepEqual(args, [SIGNING_TOOL, 'sign', '--ci-hook', '/ci/browser/chrome-mac-arm64/Google Chrome for Testing.app']);
  assert.ok(existsSync(SIGNING_TOOL), 'the signer the command names exists');
  assert.equal(signCommand(exe, 'linux'), null);
  assert.equal(signCommand(executableIn('/ci/browser', 'linux64'), 'darwin'), null, 'another platform\'s build is not signed');
});

test('install-test-browser: a failed signature is an error naming the next step; no command runs nothing', () => {
  const ran = [];
  defaultSign('/b/x.app/Contents/MacOS/x', { command: ['bash', ['s']], run: (c, a) => ran.push([c, a]) });
  assert.deepEqual(ran, [['bash', ['s']]]);
  assert.throws(
    () => defaultSign('/b/x.app/Contents/MacOS/x', { command: ['bash', ['s']], run: () => { throw new Error('exit 1'); } }),
    /could not sign \/b\/x\.app\/Contents\/MacOS\/x with the Mac CI identity \(exit 1\); next: bash .*mac-ci-signing\.sh identity/,
  );
  defaultSign('/d', { command: null, run: () => assert.fail('nothing to run') });
});

test('install-test-browser on a developer Mac signs nothing: the real hook ends before any keychain', { skip: process.platform !== 'darwin' && 'macOS' }, () => {
  const home = makeTempDir('paddock-dev-mac-');
  try {
    const exe = executableIn(home, 'mac-arm64');
    const [cmd, args] = signCommand(exe, 'darwin');
    const r = spawnSync(cmd, args, { encoding: 'utf8', env: { PATH: '/usr/bin:/bin', HOME: home } });
    assert.equal(r.status, 0, r.stderr);
    assert.equal(`${r.stdout}${r.stderr}`, '');
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test('install-test-browser: a fresh and a reused install both sign the browser', async () => {
  const dir = makeTempDir('paddock-cft-sign-');
  try {
    const bytes = Buffer.from('zip');
    const pin = { version: '1.0.0', base: 'https://example.test', sums: { 'mac-arm64': createHash('sha256').update(bytes).digest('hex') } };
    const signed = [];
    const extract = (_zip, d) => {
      const exe = executableIn(d, 'mac-arm64');
      mkdirSync(dirname(exe), { recursive: true });
      writeFileSync(exe, '');
    };
    const opts = { pin, dir, id: 'mac-arm64', fetchBytes: async () => bytes, extract, grant: () => {}, sign: (e) => signed.push(e) };
    const exe = await install(opts);
    await install(opts);
    assert.deepEqual(signed, [exe, exe]);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('install-test-browser: a failed grant warns and the install carries on; no command runs nothing', () => {
  const ran = [];
  const warned = [];
  const warn = (m) => warned.push(m);
  defaultGrant('C:\\ci\\browser', { command: ['icacls.exe', ['x']], run: (c, a) => ran.push([c, a]), warn });
  assert.deepEqual(ran, [['icacls.exe', ['x']]]);
  assert.deepEqual(warned, []);
  assert.doesNotThrow(() =>
    defaultGrant('C:\\ci\\browser', { command: ['icacls.exe', ['x']], run: () => { throw new Error('Access is denied.'); }, warn }),
  );
  assert.equal(warned.length, 1);
  assert.match(warned[0], /warning: could not let app containers read C:\\ci\\browser \(Access is denied\.\)/);
  defaultGrant('/d', { command: null, run: () => assert.fail('nothing to run'), warn });
  assert.equal(warned.length, 1);
});

test('install-test-browser: a wrong checksum extracts nothing; a missing platform and a short archive are errors', async () => {
  const pin = { version: '1', base: 'https://x.test', sums: { linux64: 'c'.repeat(64) } };
  const dir = join(makeApp({ 'a.txt': '' }), 'browser');
  let extracted = false;
  await assert.rejects(install({ pin, dir, id: 'linux64', fetchBytes: async () => Buffer.from('tampered'), extract: () => { extracted = true; }, grant: () => assert.fail('nothing to grant') }), /checksum mismatch/);
  assert.equal(extracted, false);
  assert.equal(existsSync(dir), false);
  await assert.rejects(install({ pin, dir, id: 'win64', fetchBytes: async () => Buffer.alloc(0) }), /no checksum for win64/);
  const bytes = Buffer.from('z');
  await assert.rejects(install({ pin: { ...pin, sums: { linux64: sha(bytes) } }, dir, id: 'linux64', fetchBytes: async () => bytes, extract: () => {}, grant: () => assert.fail('nothing to grant') }), /did not contain/);
});

// ---- is-tag-run ----
test('is-tag-run: the ref, or either ref type on its own; both ref types set is not "tagtag"; the CLI says 0 for a tag and 3 for none', () => {
  assert.equal(isTagRun({ GITHUB_REF: 'refs/tags/dyno-v1.0.0' }), true);
  assert.equal(isTagRun({ GITEA_REF: 'refs/tags/dyno-v1.0.0' }), true);
  assert.equal(isTagRun({ GITHUB_REF_TYPE: 'tag' }), true);
  assert.equal(isTagRun({ GITEA_REF_TYPE: 'tag' }), true);
  assert.equal(isTagRun({ GITHUB_REF_TYPE: 'tag', GITEA_REF_TYPE: 'tag' }), true, 'both set: each is checked, not their join "tagtag"');
  assert.equal(isTagRun({ GITHUB_REF_TYPE: 'branch', GITEA_REF_TYPE: 'tag' }), true);
  assert.equal(isTagRun({ GITHUB_REF_TYPE: 'branch', GITEA_REF_TYPE: 'branch', GITHUB_REF: 'refs/heads/main' }), false);
  assert.equal(isTagRun({}), false);
  const cli = (env) => spawnSync(process.execPath, [join(CI, '..', 'src', 'util', 'is-tag-run.mjs')], { env, encoding: 'utf8' }).status;
  assert.equal(cli({ GITHUB_REF: 'refs/tags/x-v1' }), 0);
  assert.equal(cli({ GITHUB_REF: 'refs/heads/main' }), 3);
});

test('the shared sources the scripts read exist in this checkout', () => {
  assert.ok(existsSync(join(PADDOCK, 'docs/blocks/first-launch.md')));
});

test('the CI shell scripts have no awk bracket expression that holds a closing bracket', () => {
  const dirs = ['conformance/ci', 'scripts'];
  const bad = [];
  const walk = (rel) => {
    for (const e of readdirSync(join(PADDOCK, rel), { withFileTypes: true })) {
      const p = join(rel, e.name);
      if (e.isDirectory()) walk(p);
      else if (e.name.endsWith('.sh')) {
        readFileSync(join(PADDOCK, p), 'utf8').split('\n').forEach((line, i) => {
          if (/\[\^\]/.test(line)) bad.push(`${p}:${i + 1}`);
        });
      }
    }
  };
  dirs.forEach(walk);
  assert.deepEqual(bad, []);
});
