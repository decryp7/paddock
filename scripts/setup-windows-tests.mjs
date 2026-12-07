#!/usr/bin/env node
// The Windows tests of paddock-setup (crates/paddock-setup/tests/vm/windows.rs) on the Windows CI runner (user decision 301). They are the
// only tests of the elevated updater's refusals (a hard link, a junction, a wrong key, a downgrade, hostile folders), and they were
// written for a Windows VM that no longer exists. They need an administrator, because they make folders under %ProgramFiles% and values
// under HKLM, so this script is the one place that decides whether a machine may run them and what they leave behind (ER-14, ER-51).
//
//   node scripts/setup-windows-tests.mjs prepare   check the machine, sweep what an earlier run left, build and sign the inputs, write
//                                                  the PADDOCK_SETUP_* variables to $GITHUB_ENV
//   node scripts/setup-windows-tests.mjs clean     remove everything the tests make (a job step with `if: always()`: it also runs after a
//                                                  failed or cancelled test step); safe to run twice
//
// Only the CI runner may run them: `prepare` refuses unless it is a Windows job of Gitea Actions (GITEA_ACTIONS=true) and the account is
// an administrator, and says `not measured` (exit 6, ER-33), never a pass, when it is not. The tests themselves also refuse without
// PADDOCK_SETUP_VM=1, which only the workflow step sets.
//
// What the tests touch, all under names of their own (`PaddockSetupTest...`):
//   %ProgramFiles%\PaddockSetupTest-<pid>-<name>                                     a throw-away folder per test, removed by the test
//   HKLM\Software\Microsoft\Windows\CurrentVersion\Run  PaddockSetupTest{Mine,Other}<pid>   removed by the test
//   HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\PaddockSetupTest         removed by the test
//   %ProgramData%\Paddock                                                             made only when it was absent, and removed again
// `clean` removes whatever of these a killed test left, after ending the programs that run from those folders (a program is found by
// its image path under the folder, never by its name alone).
//
// The update signatures are made here with a throw-away key (Node's crypto; minisign's prehashed format, as `tauri signer sign` writes it,
// plus the `version:` field of the trusted comment that crates/paddock-updater/src/signature.rs requires), so no private key is stored.
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash, generateKeyPairSync, randomBytes, sign } from 'node:crypto';
import { appendFileSync, copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { isMain } from '../conformance/src/util/is-main.mjs';

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), '..');

/** The product, identifier and main binary the test builds bake in (`self_test_names_the_baked_values` reads them). */
export const PRODUCT = 'PaddockSetupTest';
export const IDENTIFIER = 'net.decryptology.paddock-setup-test';
export const MAIN = 'paddock-setup.exe';
/** The prefix of every folder, registry value and key the tests make. */
export const PREFIX = 'PaddockSetupTest';
/** The version the test builds report as installed; the update the e2e tests apply is 9.9.9, the older one 9.9.8. */
export const INSTALLED_VERSION = '0.1.0';
export const NEWER_VERSION = '9.9.9';

/** Exit code of "the machine cannot run these" (ER-33: not measured, never a pass). */
export const NOT_MEASURED = 6;

const b64 = (buf) => Buffer.from(buf).toString('base64');

/** Ed25519 raw 32-byte public key of a Node key pair. */
function rawPublic(publicKey) {
  return Buffer.from(publicKey.export({ format: 'jwk' }).x, 'base64url');
}

/** A throw-away minisign key: the id, the pair, and the public key in Tauri's text form (base64 of the `.pub` file). */
export function makeKey(keyId = randomBytes(8)) {
  const { publicKey, privateKey } = generateKeyPairSync('ed25519');
  const raw = Buffer.concat([Buffer.from('Ed'), keyId, rawPublic(publicKey)]);
  const pubFile = `untrusted comment: minisign public key: ${Buffer.from(keyId).reverse().toString('hex').toUpperCase()}\n${b64(raw)}\n`;
  return { keyId, privateKey, pubText: b64(pubFile) };
}

/**
 * The minisign signature file of `data` in the prehashed (`ED`) form, as the signature text the app passes (base64 of the file).
 * `trustedComment` is `timestamp:<unix>\tfile:<name>\tversion:<v>`: the program binds the update to a product through `file:` and
 * to the announced version through `version:`.
 */
export function signText({ key, data, trustedComment }) {
  const digest = createHash('blake2b512').update(data).digest();
  const sig = sign(null, digest, key.privateKey);
  const global = sign(null, Buffer.concat([sig, Buffer.from(trustedComment)]), key.privateKey);
  const file =
    'untrusted comment: signature from tauri secret key\n' +
    `${b64(Buffer.concat([Buffer.from('ED'), key.keyId, sig]))}\n` +
    `trusted comment: ${trustedComment}\n` +
    `${b64(global)}\n`;
  return b64(file);
}

/** The trusted comment of a Tauri signature for an installer file name and a version. */
export const comment = (file, version) => `timestamp:1\tfile:${file}\tversion:${version}`;

/** The installer name Tauri's NSIS bundle gives: `<product>_<version>_x64-setup.exe`. */
export const installerName = (product, version) => `${product}_${version}_x64-setup.exe`;

/** The `PADDOCK_SETUP_*` build environment of one test build (`crates/paddock-setup/build.rs` and `src/lib.rs` read them). */
export function buildEnv({ key, version }) {
  return {
    PADDOCK_SETUP_IDENTIFIER: IDENTIFIER,
    PADDOCK_SETUP_PRODUCT: PRODUCT,
    PADDOCK_SETUP_MAIN: MAIN,
    PADDOCK_SETUP_TEST_VERSION: version,
    PADDOCK_SETUP_UPDATE_KEY: key.replace(/\s+/g, ''),
  };
}

/** The path of an artifact in cargo's `--message-format=json` output. */
export function artifactFrom(output, name, kind) {
  let found;
  for (const line of output.split('\n')) {
    let m;
    try {
      m = JSON.parse(line);
    } catch {
      continue;
    }
    if (m.reason === 'compiler-artifact' && m.target?.name === name && m.target.kind?.includes(kind) && m.executable) found = m.executable;
  }
  if (!found) throw new Error(`cargo reported no ${kind} ${name}`);
  return found;
}

/** Whether the process runs as an administrator (the token holds the Administrators group, as SYSTEM's does). */
export function isElevated(run = spawnSync) {
  const r = run(
    'powershell',
    ['-NoProfile', '-Command', '([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)'],
    { encoding: 'utf8' },
  );
  return r.status === 0 && String(r.stdout).trim() === 'True';
}

/**
 * Why this machine must not run the tests, or `undefined` when it may: only a Windows job of Gitea Actions (the CI runner, a service
 * outside any login session, ER-60), and only as an administrator. A developer's PC is neither.
 */
export function refusal({ platform, env, elevated }) {
  if (platform !== 'win32') return 'these tests run on Windows only';
  if (env.GITEA_ACTIONS !== 'true') return 'these tests create folders under Program Files and values under HKLM: they run only in a CI job, never on a developer machine (ER-14)';
  if (!elevated) return 'the runner account is not an administrator, so the tests cannot make folders under Program Files';
  return undefined;
}

const ps = (script) => execFileSync('powershell', ['-NoProfile', '-Command', script], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] });

/** A PowerShell single-quoted literal. */
const q = (s) => `'${String(s).replace(/'/g, "''")}'`;

/**
 * Ends the programs whose image lies under one of our folders, then removes the folders, the registry values and the keys the tests
 * make. Each program is found by its full image path under `%ProgramFiles%\PaddockSetupTest-*`, a folder only these tests make.
 */
export function cleanScript(env) {
  const pf = env.ProgramFiles ?? 'C:\\Program Files';
  return [
    '$ErrorActionPreference = "Continue"',
    `$root = ${q(pf)}`,
    `$dirs = @(Get-ChildItem -LiteralPath $root -Directory -Filter ${q(`${PREFIX}-*`)} -ErrorAction SilentlyContinue)`,
    // Programs that run from our folders (the stop-all and hold-installing tests start some).
    'foreach ($d in $dirs) {',
    '  $prefix = $d.FullName.TrimEnd("\\") + "\\"',
    '  Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase) } | ForEach-Object { Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue }',
    '}',
    'foreach ($d in $dirs) { for ($i = 0; $i -lt 20 -and (Test-Path -LiteralPath $d.FullName); $i++) { cmd /c rmdir /s /q ("`"" + $d.FullName + "`"") 2>$null; if (Test-Path -LiteralPath $d.FullName) { Start-Sleep -Milliseconds 500 } } }',
    '$run = "HKLM:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run"',
    `Get-Item -LiteralPath $run -ErrorAction SilentlyContinue | ForEach-Object { $_.GetValueNames() } | Where-Object { $_ -like ${q(`${PREFIX}*`)} } | ForEach-Object { Remove-ItemProperty -LiteralPath $run -Name $_ -ErrorAction SilentlyContinue }`,
    `Remove-Item -LiteralPath ${q(`HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\${PREFIX}`)} -Recurse -Force -ErrorAction SilentlyContinue`,
    'Get-ChildItem -LiteralPath $root -Directory -Filter ' + q(`${PREFIX}-*`) + ' -ErrorAction SilentlyContinue | ForEach-Object { Write-Output ("left behind: " + $_.FullName) }',
  ].join('\n');
}

/** The folders of ours still there after `clean`. */
export function leftBehind(output) {
  return output
    .split(/\r?\n/)
    .filter((l) => l.startsWith('left behind: '))
    .map((l) => l.slice('left behind: '.length));
}

/** Runs the sweep; returns the folders that could not be removed. */
export function clean(env = process.env, run = ps) {
  const left = leftBehind(run(cleanScript(env)));
  for (const f of left) console.log(`::warning::the test folder ${f} could not be removed (a program inside it is still running?)`);
  return left;
}

/** Builds one test variant of the program and copies it to `dest`. */
function build({ cargoEnv, dest, env, run }) {
  const out = run('cargo', ['build', '-p', 'paddock-setup', '--bin', 'paddock-setup', '--message-format=json-render-diagnostics'], { cwd: join(REPO, 'crates'), env: { ...env, ...cargoEnv, CARGO_INCREMENTAL: '0' } });
  copyFileSync(artifactFrom(out, 'paddock-setup', 'bin'), dest);
}

const cargo = (cmd, args, opts) => execFileSync(cmd, args, { ...opts, encoding: 'utf8', maxBuffer: 256 << 20, stdio: ['ignore', 'pipe', 'inherit'] });

/** Builds the three programs and the fake installer, signs the installer, and returns the environment the tests read. */
export function prepare({ env = process.env, out, run = cargo } = {}) {
  mkdirSync(out, { recursive: true });
  const fixtureKey = readFileSync(join(REPO, 'crates/paddock-updater/tests/fixtures/key.pub'), 'utf8');
  const key = makeKey();
  const exes = {
    PADDOCK_SETUP_EXE: { file: 'setup.exe', key: fixtureKey, version: INSTALLED_VERSION },
    PADDOCK_SETUP_EXE_E2E: { file: 'setup-e2e.exe', key: key.pubText, version: INSTALLED_VERSION },
    PADDOCK_SETUP_EXE_E2E_NEWER: { file: 'setup-e2e-newer.exe', key: key.pubText, version: NEWER_VERSION },
  };
  const result = {};
  for (const [name, v] of Object.entries(exes)) {
    console.log(`::group::paddock-setup for ${name}`);
    build({ cargoEnv: buildEnv({ key: v.key, version: v.version }), dest: join(out, v.file), env, run });
    console.log('::endgroup::');
    result[name] = join(out, v.file);
  }
  // The stopper is in every build now (paddock_proc::installed is in the tree), so the stop-all test runs on the first program.
  result.PADDOCK_SETUP_EXE_STOP = result.PADDOCK_SETUP_EXE;
  console.log('::group::the fake installer');
  const examples = run('cargo', ['build', '-p', 'paddock-setup', '--example', 'fake_installer', '--message-format=json-render-diagnostics'], { cwd: join(REPO, 'crates'), env: { ...env, CARGO_INCREMENTAL: '0' } });
  console.log('::endgroup::');
  const installer = join(out, installerName(PRODUCT, NEWER_VERSION));
  copyFileSync(artifactFrom(examples, 'fake_installer', 'example'), installer);
  const data = readFileSync(installer);
  const signed = (file, version) => {
    const path = join(out, `${file}.sig`);
    writeFileSync(path, signText({ key, data, trustedComment: comment(file, version) }));
    return path;
  };
  result.PADDOCK_SETUP_E2E_INSTALLER = installer;
  result.PADDOCK_SETUP_E2E_SIGNATURE = signed(installerName(PRODUCT, '9.9.9'), '9.9.9');
  result.PADDOCK_SETUP_E2E_SIGNATURE_9_9_8 = signed(installerName(PRODUCT, '9.9.8'), '9.9.8');
  result.PADDOCK_SETUP_E2E_SIGNATURE_OTHER = signed(installerName('OtherApp', '9.9.9'), '9.9.9');
  return result;
}

function main(argv, env) {
  const [command] = argv;
  if (command !== 'prepare' && command !== 'clean') throw new Error('usage: setup-windows-tests.mjs prepare|clean');
  const why = refusal({ platform: process.platform, env, elevated: process.platform === 'win32' && isElevated() });
  if (why) {
    console.log(`::error::not measured: ${why}. Next step: run the tests on the Windows CI runner (.gitea/workflows/setup-windows-tests.yml).`);
    return NOT_MEASURED;
  }
  if (command === 'clean') return clean(env).length === 0 ? 0 : 1;
  // A killed run of an earlier job may have left its folders: sweep first, so a test never finds another run's state.
  clean(env);
  const out = join(env.RUNNER_TEMP ?? process.env.TEMP, `paddock-setup-tests-${process.pid}`);
  const vars = prepare({ env, out });
  vars.PADDOCK_SETUP_VM = '1';
  const lines = Object.entries(vars).map(([k, v]) => `${k}=${v}`);
  for (const l of lines) console.log(l.replace(/=.*/, '=<set>'));
  if (env.GITHUB_ENV) appendFileSync(env.GITHUB_ENV, `${lines.join('\n')}\n`);
  return 0;
}

if (isMain(import.meta.url)) {
  try {
    process.exit(main(process.argv.slice(2), process.env));
  } catch (e) {
    console.error(`::error::${e.message}`);
    process.exit(1);
  }
}
