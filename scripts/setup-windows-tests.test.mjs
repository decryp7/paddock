import assert from 'node:assert/strict';
import { createHash, createPublicKey, verify } from 'node:crypto';
import { test } from 'node:test';
import { artifactFrom, buildEnv, cleanScript, comment, installerName, leftBehind, makeKey, refusal, signText } from './setup-windows-tests.mjs';

const lines = (b64) => Buffer.from(b64, 'base64').toString().split('\n');

test('a signature is minisign prehashed: the file signature and the global signature both verify, and the comment is signed', () => {
  const key = makeKey(Buffer.from([1, 2, 3, 4, 5, 6, 7, 8]));
  const data = Buffer.from('an installer');
  const trusted = comment(installerName('PaddockSetupTest', '9.9.9'), '9.9.9');
  const [untrusted, sigLine, trustedLine, globalLine] = lines(signText({ key, data, trustedComment: trusted }));
  assert.equal(untrusted, 'untrusted comment: signature from tauri secret key');
  assert.equal(trustedLine, `trusted comment: ${trusted}`);
  const raw = Buffer.from(sigLine, 'base64');
  assert.equal(raw.subarray(0, 2).toString(), 'ED', 'the prehashed algorithm: the program refuses a legacy signature');
  assert.deepEqual([...raw.subarray(2, 10)], [1, 2, 3, 4, 5, 6, 7, 8]);
  const pub = createPublicKey(key.privateKey);
  const sig = raw.subarray(10);
  assert.ok(verify(null, createHash('blake2b512').update(data).digest(), pub, sig));
  assert.ok(verify(null, Buffer.concat([sig, Buffer.from(trusted)]), pub, Buffer.from(globalLine, 'base64')));
  assert.ok(!verify(null, createHash('blake2b512').update(Buffer.from('other')).digest(), pub, sig), 'other bytes do not verify');
});

test('the public key is Tauri text: base64 of a minisign .pub file holding Ed, the key id and the 32-byte key', () => {
  const key = makeKey(Buffer.from([8, 7, 6, 5, 4, 3, 2, 1]));
  const [untrusted, body] = lines(key.pubText);
  assert.equal(untrusted, 'untrusted comment: minisign public key: 0102030405060708');
  const raw = Buffer.from(body, 'base64');
  assert.equal(raw.length, 42);
  assert.equal(raw.subarray(0, 2).toString(), 'Ed');
  assert.deepEqual([...raw.subarray(2, 10)], [8, 7, 6, 5, 4, 3, 2, 1]);
});

test('the signed file name binds the product and the version the program checks', () => {
  assert.equal(comment(installerName('PaddockSetupTest', '9.9.8'), '9.9.8'), 'timestamp:1\tfile:PaddockSetupTest_9.9.8_x64-setup.exe\tversion:9.9.8');
});

test('a test build bakes the product, identifier, main binary, version and a key without whitespace', () => {
  assert.deepEqual(buildEnv({ key: ' AB\nCD ', version: '0.1.0' }), {
    PADDOCK_SETUP_IDENTIFIER: 'net.decryptology.paddock-setup-test',
    PADDOCK_SETUP_PRODUCT: 'PaddockSetupTest',
    PADDOCK_SETUP_MAIN: 'paddock-setup.exe',
    PADDOCK_SETUP_TEST_VERSION: '0.1.0',
    PADDOCK_SETUP_UPDATE_KEY: 'ABCD',
  });
});

test('only an elevated Windows job of Gitea Actions may run the tests; any other machine is not measured', () => {
  const ok = { platform: 'win32', env: { GITEA_ACTIONS: 'true' }, elevated: true };
  assert.equal(refusal(ok), undefined);
  assert.match(refusal({ ...ok, platform: 'darwin' }), /Windows only/);
  assert.match(refusal({ ...ok, env: {} }), /never on a developer machine/);
  assert.match(refusal({ ...ok, elevated: false }), /not an administrator/);
});

test('the clean-up ends programs by image path under our folders and removes only values and keys of our own names', () => {
  const script = cleanScript({ ProgramFiles: "C:\\Program Files" });
  assert.match(script, /-Filter 'PaddockSetupTest-\*'/);
  assert.match(script, /StartsWith\(\$prefix/);
  assert.match(script, /-like 'PaddockSetupTest\*'/);
  assert.match(script, /Uninstall\\PaddockSetupTest'/);
  assert.doesNotMatch(script, /Stop-Process -Name/, 'never by program name alone');
  assert.deepEqual(leftBehind('x\nleft behind: C:\\Program Files\\PaddockSetupTest-1-a\n'), ['C:\\Program Files\\PaddockSetupTest-1-a']);
});

test('an artifact is found by name and kind in cargo json messages, and a missing one is an error', () => {
  const out = [
    '{"reason":"compiler-artifact","target":{"name":"fake_installer","kind":["example"]},"executable":"C:\\\\t\\\\fake_installer.exe"}',
    '{"reason":"compiler-artifact","target":{"name":"paddock-setup","kind":["bin"]},"executable":"C:\\\\t\\\\paddock-setup.exe"}',
  ].join('\n');
  assert.equal(artifactFrom(out, 'fake_installer', 'example'), 'C:\\t\\fake_installer.exe');
  assert.throws(() => artifactFrom(out, 'nothing', 'bin'), /no bin nothing/);
});
