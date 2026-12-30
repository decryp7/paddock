// The C runtime is linked statically into every Windows program (ADR 0032). What a finished program imports is checked by the bundler of the
// GPUI apps (roadmap 1597).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const REPO = join(dirname(fileURLToPath(import.meta.url)), '../..');

test('the root cargo configuration links the C runtime statically for every Windows MSVC target', () => {
  const config = readFileSync(join(REPO, '.cargo/config.toml'), 'utf8');
  const table = /^\[target\.'cfg\(all\(windows, target_env = "msvc"\)\)'\]\n((?:[^[].*\n?)*)/m.exec(config);
  assert.ok(table, 'a [target.\'cfg(all(windows, target_env = "msvc"))\'] table');
  assert.match(table[1], /^rustflags = \["-C", "target-feature=\+crt-static"\]$/m);
});

// Tauri's own staticVCRuntime (default true) puts static_vcruntime's link arguments on the app binary: they exclude
// libucrt.lib, the static UCRT that +crt-static links, and the app fails to link (seen with cargo-xwin, 2026-10-30).
test('every app turns Tauri\'s partial static VC runtime off, so +crt-static alone decides', () => {
  const apps = readdirSync(join(REPO, 'apps'));
  const folders = apps.flatMap((a) => ['app/src-tauri', 'src-tauri'].map((d) => join('apps', a, d)));
  const confs = folders.map((d) => join(d, 'tauri.conf.json')).filter((p) => existsSync(join(REPO, p)));
  // The other reading: an app that depends on Tauri has a configuration, and no other app has one. The test goes with the last of them.
  const users = folders.filter((d) => existsSync(join(REPO, d, 'Cargo.toml')) && /^tauri = /m.test(readFileSync(join(REPO, d, 'Cargo.toml'), 'utf8')));
  assert.ok(users.length > 0, 'no app depends on Tauri: either the folders moved, or this test goes');
  assert.deepEqual(confs.map((p) => dirname(p)), users);
  for (const p of confs) {
    const conf = JSON.parse(readFileSync(join(REPO, p), 'utf8'));
    assert.equal(conf.build?.windows?.staticVCRuntime, false, `${p}: build.windows.staticVCRuntime must be false (ADR 0032)`);
  }
});
