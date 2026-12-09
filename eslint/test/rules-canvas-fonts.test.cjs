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
    // Round 10 P2-8: a bare `init` from echarts/core, after the wait in its own function; a draw inside the wait's `.then`.
    "import { init } from 'echarts/core';\nasync function draw(el) { await chartFontReady(el, option); init(el); }",
    "import { init as start } from 'echarts';\nfunction draw(el) { return chartFontReady(el, option).then(() => start(el)); }",
    "function draw(el) { chartFontReady(el).then(() => { const c = echarts.init(el); }); }",
    // An `init` the loader hands back (Debrief's export), after the wait in the same statement.
    'async function png(el) { const [init] = await Promise.all([this.loadECharts(), chartFontReady(el, option)]); init(el, undefined, {}); }',
    // A nested callback inherits its function's earlier wait.
    "async function draw(el) { await chartFontReady(el); requestAnimationFrame(() => el.getContext('2d')); }",
    // An `init` that is not ECharts'.
    "import { init } from './store';\ninit(state);",
  ],
  invalid: [
    { code: "const ctx = canvas.getContext('2d');", errors: [{ messageId: 'draw' }] },
    { code: "const chart = echarts.init(el, 'paddock');", errors: [{ messageId: 'draw' }] },
    { code: 'const chart = lib.init(this.surface, theme);', errors: [{ messageId: 'draw' }] },
    { code: "const c = this.echartsLib.init(el);", errors: [{ messageId: 'draw' }] },
    { code: "// canvas-font:\nconst ctx = canvas.getContext('2d');", errors: [{ messageId: 'reason' }] },
    // Round 10 P2-8: a bare `init` imported from echarts/core or echarts, with no wait.
    { code: "import { init } from 'echarts/core';\nconst chart = init(el);", errors: [{ messageId: 'draw' }] },
    { code: "import { init as start } from 'echarts';\nconst chart = start(el, 'paddock');", errors: [{ messageId: 'draw' }] },
    // Judged per draw, not per file: a wait in another function does not cover this draw.
    { code: "async function ready(el) { await chartFontReady(el); }\nfunction draw(el) { return el.getContext('2d'); }", errors: [{ messageId: 'draw' }] },
    // A wait after the draw does not cover it; nor does a wait that is not awaited.
    { code: 'async function draw(el) { const c = echarts.init(el); await chartFontReady(el); }', errors: [{ messageId: 'draw' }] },
    { code: "function draw(el) { chartFontReady(el); return el.getContext('2d'); }", errors: [{ messageId: 'draw' }] },
    { code: 'async function png(el) { const [init] = await this.loadECharts(); init(el, undefined, {}); }', errors: [{ messageId: 'draw' }] },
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

test('the preset blocks a canvas drawn without the font wait, whatever the report-only switch says (ER-41: first green run recorded)', async () => {
  assert.deepEqual(await lintPlanted('src/app/flame.ts', DRAW, 'warn'), [2]);
  assert.deepEqual(await lintPlanted('src/app/flame.ts', DRAW, undefined), [2]);
});

test('specs and e2e helpers are not chart code', async () => {
  assert.deepEqual(await lintPlanted('src/app/flame.spec.ts', DRAW, 'warn'), []);
  assert.deepEqual(await lintPlanted('e2e/settle.ts', DRAW, 'warn'), []);
});
