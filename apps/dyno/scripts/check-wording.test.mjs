import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { ALLOW, FORBIDDEN, findOffences, visibleLines } from './check-wording.mjs';

test('Dyno promises no change to the computer anywhere people read it', () => {
  const offences = findOffences(new URL('..', import.meta.url).pathname);
  assert.deepEqual(offences, [], offences.map((o) => `${o.file}:${o.line} "${o.word}": ${o.text}`).join('\n'));
});

test('the check itself finds change vocabulary in each kind of file and honours the allow-list', () => {
  const root = mkdtempSync(join(tmpdir(), 'dyno-wording-'));
  mkdirSync(join(root, 'crates/dyno-core/src'), { recursive: true });
  mkdirSync(join(root, 'app/src-tauri/src'), { recursive: true });
  writeFileSync(join(root, 'crates/dyno-core/src/a.rs'), 'const T: &str = "You can undo this";\n// undo in a comment is fine\n#[cfg(test)]\nmod t { const X: &str = "undo"; }\n');
  writeFileSync(join(root, 'app/src-tauri/src/tray_menu.rs'), 'const T: &str = "Tunes your PC";\n');
  writeFileSync(join(root, 'Cargo.toml'), 'description = "applies fixes"\n');
  writeFileSync(join(root, 'app/src-tauri/bundle.toml'), 'name = "Paddock Dyno"\n');
  const hits = findOffences(root, []).map((o) => `${o.file}:${o.word.toLowerCase()}`).sort();
  assert.deepEqual(hits, ['Cargo.toml:applies', 'app/src-tauri/bundle.toml:paddock dyno', 'app/src-tauri/src/tray_menu.rs:tunes', 'crates/dyno-core/src/a.rs:undo']);
  const allowed = findOffences(root, [{ file: 'a.rs', text: 'You can undo this', reason: 'test' }]).map((o) => o.file);
  assert.ok(!allowed.includes('crates/dyno-core/src/a.rs'));
});

test('every allow-list entry names a reason, and the vocabulary covers the words the review named', () => {
  assert.ok(ALLOW.every((a) => a.reason && a.reason.length > 10));
  for (const w of ['tune', 'tunes', 'undo', 'undoable', 'apply', 'applied', 'quarantine', 'enable a rule', 'end process', 'change your PC', 'fix it']) {
    assert.ok(FORBIDDEN.some((re) => re.test(w)), w);
  }
  assert.deepEqual(visibleLines('x.md', 'undo'), []);
});
