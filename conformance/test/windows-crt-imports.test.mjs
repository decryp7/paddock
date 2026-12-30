// The C runtime is linked statically into every Windows program (ADR 0032). What a finished program imports is checked by the bundler of the
// GPUI apps (roadmap 1597).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const REPO = join(dirname(fileURLToPath(import.meta.url)), '../..');

test('the root cargo configuration links the C runtime statically for every Windows MSVC target', () => {
  const config = readFileSync(join(REPO, '.cargo/config.toml'), 'utf8');
  const table = /^\[target\.'cfg\(all\(windows, target_env = "msvc"\)\)'\]\n((?:[^[].*\n?)*)/m.exec(config);
  assert.ok(table, 'a [target.\'cfg(all(windows, target_env = "msvc"))\'] table');
  assert.match(table[1], /^rustflags = \["-C", "target-feature=\+crt-static"\]$/m);
});
