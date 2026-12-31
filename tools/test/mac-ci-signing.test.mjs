// tools/mac-ci-signing.sh (the Mac CI runner's stable signing identity). `check` runs against the real codesign: an Apple-signed
// program with its own leaf certificate is the positive control, an ad-hoc copy the negative one, so the check is shown to see
// the signature TCC stores (ER-33). Creating and signing never touch the machine's keychains: security, openssl and codesign are
// shims there, and the keychain and password paths point into a scratch folder.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { copyFileSync, existsSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { test } from 'node:test';
import { calls, run, scratch, shim, write } from './helpers.mjs';

const skip = process.platform === 'darwin' ? false : 'needs macOS codesign';
const NAME = 'Paddock CI code signing';
const SHA = 'AB'.repeat(20);

/** The SHA-1 of /usr/bin/true's leaf certificate, read with codesign itself. */
function appleLeaf() {
  const dir = scratch('paddock-signing-cert-');
  const r = spawnSync('codesign', ['-d', `--extract-certificates=${join(dir, 'c')}`, '/usr/bin/true'], { encoding: 'utf8' });
  assert.equal(r.status, 0, r.stderr);
  return createHash('sha1').update(readFileSync(join(dir, 'c0'))).digest('hex');
}

const signing = (args, { bin, home, env = {} } = {}) =>
  run('mac-ci-signing.sh', args, {
    bin,
    cwd: home,
    env: {
      PADDOCK_TOOLS_OS: 'Darwin',
      PADDOCK_CI_SIGNING_KEYCHAIN: join(home, 'kc', 'ci.keychain-db'),
      PADDOCK_CI_SIGNING_PASS_FILE: join(home, 'cfg', 'ci.pass'),
      ...env,
    },
  });

/** A scratch Mac whose `security` knows the identity once `imported` exists, and whose codesign accepts what it signed. */
function mac({ identity = true } = {}) {
  const home = scratch('paddock-signing-home-');
  const bin = scratch('paddock-signing-bin-');
  const imported = join(bin, 'imported');
  if (identity) write(home, { 'kc/ci.keychain-db': 'keychain', 'cfg/ci.pass': 'invented-keychain-password' });
  if (identity) write(bin, { imported: '' });
  shim(bin, 'security', `
case "$1" in
  find-certificate) [ -f "${imported}" ] && printf 'SHA-256 hash: 00\\nSHA-1 hash: ${SHA}\\n' ;;
  create-keychain) mkdir -p "$(dirname "$4")" && : > "$4" ;;
  import) : > "${imported}" ;;
  list-keychains) [ "$3" = -s ] || echo '    "/Users/someone/Library/Keychains/login.keychain-db"' ;;
esac
exit 0`);
  shim(bin, 'codesign', `
for a in "$@"; do last="$a"; done
case "$1" in
  --verify) [ -f "$last/.signed" ] || grep -q PADDOCK-SIGNED "$last" 2>/dev/null; exit $? ;;
  -d) echo 'designated => cdhash H"00"' >&2 ;;
  --force) if [ -d "$last" ]; then : > "$last/.signed"; else echo PADDOCK-SIGNED >> "$last"; fi ;;
esac`);
  shim(bin, 'openssl', 'for a in "$@"; do case "$prev" in -out|-keyout) : > "$a" ;; esac; prev="$a"; done');
  return { home, bin };
}

test('check: a program signed by the leaf passes (positive control)', { skip }, () => {
  const home = scratch('paddock-signing-home-');
  const r = signing(['check', '--identifier', 'com.apple.true', '--leaf-sha1', appleLeaf(), '/usr/bin/true'], { home });
  assert.equal(r.status, 0, r.out);
  assert.match(r.out, /ok {4}\/usr\/bin\/true: identifier "com\.apple\.true" and certificate leaf = H"/);
});

test('check: an ad-hoc copy and a wrong leaf fail with 5 and name the signature they have', { skip }, () => {
  const home = scratch('paddock-signing-home-');
  const copy = join(home, 'true');
  copyFileSync('/usr/bin/true', copy);
  assert.equal(spawnSync('codesign', ['--force', '--sign', '-', copy]).status, 0);
  const adhoc = signing(['check', '--identifier', 'com.apple.true', '--leaf-sha1', appleLeaf(), copy], { home });
  assert.equal(adhoc.status, 5, adhoc.out);
  assert.match(adhoc.out, /has: cdhash H"/);
  const wrong = signing(['check', '--identifier', 'com.apple.true', '--leaf-sha1', '0'.repeat(40), '/usr/bin/true'], { home });
  assert.equal(wrong.status, 5, wrong.out);
});

test('check without an identity is not measured (6), never a pass (ER-33)', { skip }, () => {
  const home = scratch('paddock-signing-home-');
  const r = signing(['check', '--identifier', 'x', '/usr/bin/true'], { home });
  assert.equal(r.status, 6, r.out);
  assert.match(r.out, /not measured/);
});

test('sign --if-configured without an identity leaves the program and exits 0 with a notice', { skip }, () => {
  const m = mac({ identity: false });
  write(m.home, { prog: '#!/bin/bash\n' });
  const r = signing(['sign', '--if-configured', '--identifier', 'x', join(m.home, 'prog')], m);
  assert.equal(r.status, 0, r.out);
  assert.match(r.out, /::notice::mac-ci-signing: no identity/);
  assert.equal(readFileSync(join(m.home, 'prog'), 'utf8'), '#!/bin/bash\n');
  assert.ok(!calls(m.bin).some((c) => c.startsWith('codesign --force')));
});

test('sign without an identity fails with the create command', { skip }, () => {
  const m = mac({ identity: false });
  write(m.home, { prog: '#!/bin/bash\n' });
  const r = signing(['sign', '--identifier', 'x', join(m.home, 'prog')], m);
  assert.equal(r.status, 1, r.out);
  assert.match(r.out, /next: run: bash .*mac-ci-signing\.sh create/);
});

test('sign: a plain program is signed as a copy renamed over it, with the identifier, then checked; again is a no-op', { skip }, () => {
  const m = mac();
  const prog = join(m.home, 'gitea-runner');
  write(m.home, { 'gitea-runner': '#!/bin/bash\n' });
  const inode = statSync(prog).ino;
  const r = signing(['sign', '--identifier', 'net.decryptology.gitea-runner', prog], m);
  assert.equal(r.status, 0, r.out);
  const sign = calls(m.bin).find((c) => c.startsWith('codesign --force'));
  assert.match(sign, new RegExp(`--identifier net\\.decryptology\\.gitea-runner --sign ${SHA} --keychain .*ci\\.keychain-db .*gitea-runner\\.paddock-signing\\.\\d+$`));
  assert.notEqual(statSync(prog).ino, inode, 'renamed over, so a running copy keeps its pages');
  assert.ok(calls(m.bin).some((c) => c.startsWith('security unlock-keychain')));
  assert.ok(!r.out.includes('invented-keychain-password'), 'the password is never printed');
  const again = signing(['sign', '--identifier', 'net.decryptology.gitea-runner', prog], m);
  assert.equal(again.status, 0, again.out);
  assert.match(again.out, /already signed/);
  assert.equal(calls(m.bin).filter((c) => c.startsWith('codesign --force')).length, 1);
});

test('create makes the keychain and identity once, never prints a password, and a second run does nothing', { skip }, () => {
  const m = mac({ identity: false });
  const r = signing(['create'], m);
  assert.equal(r.status, 0, r.out);
  const pass = readFileSync(join(m.home, 'cfg', 'ci.pass'), 'utf8');
  assert.match(pass, /^[A-Za-z0-9]{40}$/);
  assert.equal(statSync(join(m.home, 'cfg', 'ci.pass')).mode & 0o777, 0o600);
  assert.ok(!r.out.includes(pass), 'the keychain password is masked');
  assert.ok(!calls(m.bin).join('\n').includes('pass:') || r.out.includes('pass:***'));
  for (const s of ['security create-keychain', 'security import', 'security set-key-partition-list -S apple-tool:,apple:,codesign:', 'security list-keychains -d user -s'])
    assert.ok(calls(m.bin).some((c) => c.startsWith(s)), `missing: ${s}`);
  assert.ok(calls(m.bin).some((c) => c.startsWith('security import') && c.includes('-T /usr/bin/codesign')));
  assert.match(r.out, new RegExp(`ok: identity '${NAME}', SHA-1 ${SHA}`));
  const again = signing(['create'], m);
  assert.equal(again.status, 0, again.out);
  assert.match(again.out, /exists .*nothing to do/);
  assert.ok(existsSync(join(m.home, 'kc', 'ci.keychain-db')));
});

test('create --dry-run writes nothing', { skip }, () => {
  const m = mac({ identity: false });
  const r = signing(['create', '--dry-run'], m);
  assert.equal(r.status, 0, r.out);
  assert.match(r.out, /Dry run: nothing was changed/);
  assert.ok(!existsSync(join(m.home, 'cfg', 'ci.pass')));
  assert.ok(!calls(m.bin).some((c) => /^security (create-keychain|import)/.test(c)));
});

// --ci-hook: the one rule for the CI hooks (install-test-browser.mjs). It signs only in a CI
// job (GITEA_ACTIONS or GITHUB_ACTIONS, which the runner sets in every job) and only with the identity's keychain at its default path (the variable only
// overrides it); a developer's Mac never signs, even with the identity in place (ER-14).
const hook = (m, args, env) =>
  run('mac-ci-signing.sh', args, { bin: m.bin, cwd: m.home, env: { PADDOCK_TOOLS_OS: 'Darwin', ...env } });
const defaultKeychainMac = () => {
  const m = mac({ identity: false });
  write(m.home, { 'Library/Keychains/paddock-ci-signing.keychain-db': 'keychain', '.config/paddock/ci-signing.pass': 'invented-keychain-password' });
  write(m.bin, { imported: '' });
  write(m.home, { prog: '#!/bin/bash\n' });
  return m;
};

test('--ci-hook off a CI runner signs nothing and says nothing, even with the identity in place', { skip }, () => {
  const m = defaultKeychainMac();
  for (const env of [{}, { CI: 'true' }, { GITEA_ACTIONS: 'false' }]) {
    const r = hook(m, ['sign', '--ci-hook', '--identifier', 'x', join(m.home, 'prog')], env);
    assert.equal(r.status, 0, r.out);
    assert.equal(r.out, '', `${JSON.stringify(env)} is not a CI job on the runner`);
  }
  assert.ok(!calls(m.bin).some((c) => /^(security|codesign)/.test(c)), 'not even a keychain lookup');
});

test('--ci-hook in a CI job signs with the identity from the default keychain, no configuration', { skip }, () => {
  for (const marker of [{ GITEA_ACTIONS: 'true' }, { GITHUB_ACTIONS: 'true' }]) {
    const m = defaultKeychainMac();
    const r = hook(m, ['sign', '--ci-hook', '--identifier', 'x', join(m.home, 'prog')], marker);
    assert.equal(r.status, 0, r.out);
    const sign = calls(m.bin).find((c) => c.startsWith('codesign --force'));
    assert.ok(sign, `${JSON.stringify(marker)}: signed\n${r.out}`);
    assert.ok(sign.includes(`--keychain ${join(m.home, 'Library/Keychains/paddock-ci-signing.keychain-db')}`), sign);
  }
});

test('--ci-hook in a CI job without the identity is a notice and signs nothing', { skip }, () => {
  const m = mac({ identity: false });
  write(m.home, { prog: '#!/bin/bash\n' });
  const r = hook(m, ['sign', '--ci-hook', '--identifier', 'x', join(m.home, 'prog')], { GITEA_ACTIONS: 'true' });
  assert.equal(r.status, 0, r.out);
  assert.match(r.out, /::notice::mac-ci-signing: no identity .* in .*Library\/Keychains\/paddock-ci-signing\.keychain-db/);
  assert.ok(!calls(m.bin).some((c) => c.startsWith('codesign --force')));
});

test('unlock names the certificate and the keychain to the later steps, never the password, and only in a CI job', { skip }, () => {
  const m = mac();
  const later = join(m.home, 'later-steps');
  const job = { GITEA_ACTIONS: 'true', GITHUB_ENV: later };
  const r = signing(['unlock'], { ...m, env: job });
  assert.equal(r.status, 0, r.out);
  assert.equal(readFileSync(later, 'utf8'), `PADDOCK_SEAL_CERTIFICATE=${SHA}\nPADDOCK_SEAL_KEYCHAIN=${join(m.home, 'kc', 'ci.keychain-db')}\n`);
  assert.ok(calls(m.bin).some((c) => c.startsWith('security unlock-keychain')));
  assert.ok(!r.out.includes('invented-keychain-password'));

  const outside = mac();
  const o = signing(['unlock'], { ...outside, env: { GITEA_ACTIONS: '', GITHUB_ACTIONS: '', GITHUB_ENV: join(outside.home, 'later-steps') } });
  assert.equal(o.status, 2, o.out);
  assert.ok(!calls(outside.bin).some((c) => c.startsWith('security')), 'no keychain is looked at outside a job');

  const none = mac({ identity: false });
  const n = signing(['unlock'], { ...none, env: { ...job, GITHUB_ENV: join(none.home, 'later-steps') } });
  assert.equal(n.status, 1, n.out);
  assert.match(n.out, /no identity .*mac-ci-signing\.sh create/s);
  assert.ok(!existsSync(join(none.home, 'later-steps')), 'a release without the identity never gets as far as sealing');
});

test('lock locks the keychain of the identity and no other, only in a CI job, and says when it could not', { skip }, () => {
  const m = mac();
  const r = signing(['lock'], { ...m, env: { GITEA_ACTIONS: 'true' } });
  assert.equal(r.status, 0, r.out);
  assert.deepEqual(calls(m.bin).filter((c) => c.startsWith('security')), [`security lock-keychain ${join(m.home, 'kc', 'ci.keychain-db')}`]);

  const outside = mac();
  const o = signing(['lock'], { ...outside, env: { GITEA_ACTIONS: '', GITHUB_ACTIONS: '' } });
  assert.equal(o.status, 2, o.out);
  assert.ok(!calls(outside.bin).some((c) => c.startsWith('security')));

  const stuck = mac();
  shim(stuck.bin, 'security', 'exit 1');
  const s = signing(['lock'], { ...stuck, env: { GITEA_ACTIONS: 'true' } });
  assert.equal(s.status, 1, s.out);
  assert.match(s.out, /still unlocked[^]*security lock-keychain/);
});
