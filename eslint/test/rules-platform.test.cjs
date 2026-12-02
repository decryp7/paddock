'use strict';
// `paddock/no-navigator-platform` (ER-21, third instance of one class: Debrief's isMac, the e2e's own isMac, workbench-demo's onMac each
// decided "is this a Mac" from `navigator.platform` alone while the shell and `isMacNavigator` also read the user agent). Report-only (ER-41).
const assert = require('node:assert/strict');
const { mkdtempSync, rmSync, writeFileSync, mkdirSync } = require('node:fs');
const { tmpdir } = require('node:os');
const { dirname, join } = require('node:path');
const { test, after } = require('node:test');
const { ESLint } = require('eslint');
const { defineConfig } = require('eslint/config');
const { ts } = require('./helpers.cjs');
const rules = require('../src/rules/index.cjs');
const { preset } = require('../src/index.cjs');

ts().run('no-navigator-platform', rules['no-navigator-platform'], {
  valid: [
    'const p = currentPlatform();',
    'const mac = isMacNavigator(nav);',
    "const p = nav.platform; const q = { platform: 'x' }.platform;",
    "const ua = navigator.userAgent; const l = navigator.language;",
    "const s = 'navigator.platform';",
  ],
  invalid: [
    { code: "const m = /Mac/.test(navigator.platform);", errors: [{ messageId: 'platform' }] },
    { code: 'const p = window.navigator.platform;', errors: [{ messageId: 'platform' }] },
    { code: 'const p = globalThis.navigator?.platform;', errors: [{ messageId: 'platform' }] },
    { code: "const p = navigator['platform'];", errors: [{ messageId: 'platform' }] },
    { code: 'const { platform } = navigator;', errors: [{ messageId: 'platform' }] },
    { code: 'await page.evaluate(() => ({ platform: navigator.platform }));', errors: [{ messageId: 'platform' }] },
  ],
});

const dir = mkdtempSync(join(tmpdir(), 'paddock-eslint-platform-'));
after(() => rmSync(dir, { recursive: true, force: true }));

async function lintPlanted(file, text, env) {
  const was = process.env.PADDOCK_BULK_LINT;
  if (env) process.env.PADDOCK_BULK_LINT = env;
  else delete process.env.PADDOCK_BULK_LINT;
  try {
    mkdirSync(dirname(join(dir, file)), { recursive: true });
    writeFileSync(join(dir, file), text);
    const eslint = new ESLint({ cwd: dir, overrideConfigFile: true, overrideConfig: defineConfig(...preset({ prefix: 'pc' })) });
    const results = await eslint.lintFiles([file]);
    return results.flatMap((r) => r.messages.filter((m) => m.ruleId === 'paddock/no-navigator-platform').map((m) => m.severity));
  } finally {
    if (was === undefined) delete process.env.PADDOCK_BULK_LINT;
    else process.env.PADDOCK_BULK_LINT = was;
  }
}

const READ = 'export const mac = /Mac/.test(navigator.platform);\n';

test('the preset reports a direct navigator.platform read only when the report-only switch is on (positive control, ER-33)', async () => {
  assert.deepEqual(await lintPlanted('src/app/mac.ts', READ, 'warn'), [1]);
  assert.deepEqual(await lintPlanted('src/app/mac.ts', READ, undefined), []);
});

test('the two shared files that decide the platform may read it', async () => {
  assert.deepEqual(await lintPlanted('projects/paddock-ui/shell/platform/src/platform.ts', READ, 'warn'), []);
  assert.deepEqual(await lintPlanted('projects/paddock-e2e/src/keyboard.ts', READ, 'warn'), []);
  assert.deepEqual(await lintPlanted('projects/paddock-e2e/src/shell.ts', READ, 'warn'), [1]);
});
