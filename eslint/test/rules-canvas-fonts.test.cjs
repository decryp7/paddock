'use strict';
// `paddock/canvas-after-fonts` (user decision 326; ER-21, second instance of canvas text measured before its font). Report-only (ER-41).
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

ts().run('canvas-after-fonts', rules['canvas-after-fonts'], {
  valid: [
    "async function draw(el) { await chartFontReady(el); const ctx = el.getContext('2d'); }",
    "async function start(el) { await Promise.all([lib(), chartFontReady(el, option)]); const c = lib.init(el, 'theme'); }",
    'void this.store.init(); methods.init();',
    "const gl = canvas.getContext('webgl');",
    "// canvas-font: measures text the DOM shows itself, again on every resize\nconst ctx = document.createElement('canvas').getContext('2d');",
    "const ctx = canvas.getContext('2d'); // canvas-font: draws an image, no text",
  ],
  invalid: [
    { code: "const ctx = canvas.getContext('2d');", errors: [{ messageId: 'draw' }] },
    { code: "const chart = echarts.init(el, 'paddock');", errors: [{ messageId: 'draw' }] },
    { code: 'const chart = lib.init(this.surface, theme);', errors: [{ messageId: 'draw' }] },
    { code: "const c = this.echartsLib.init(el);", errors: [{ messageId: 'draw' }] },
    { code: "// canvas-font:\nconst ctx = canvas.getContext('2d');", errors: [{ messageId: 'reason' }] },
  ],
});

const dir = mkdtempSync(join(tmpdir(), 'paddock-eslint-canvas-'));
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
    return results.flatMap((r) => r.messages.filter((m) => m.ruleId === 'paddock/canvas-after-fonts').map((m) => m.severity));
  } finally {
    if (was === undefined) delete process.env.PADDOCK_BULK_LINT;
    else process.env.PADDOCK_BULK_LINT = was;
  }
}

const DRAW = "export function draw(c: HTMLCanvasElement) { return c.getContext('2d'); }\n";

test('the preset reports a canvas drawn without the font wait only when the report-only switch is on (positive control, ER-33)', async () => {
  assert.deepEqual(await lintPlanted('src/app/flame.ts', DRAW, 'warn'), [1]);
  assert.deepEqual(await lintPlanted('src/app/flame.ts', DRAW, undefined), []);
});

test('specs and e2e helpers are not chart code', async () => {
  assert.deepEqual(await lintPlanted('src/app/flame.spec.ts', DRAW, 'warn'), []);
  assert.deepEqual(await lintPlanted('e2e/settle.ts', DRAW, 'warn'), []);
});
