'use strict';
// A chart canvas drawn without waiting for its fonts (user decision 326; ER-21, second instance of one class: Pitwall's request chart
// measured its labels in the fallback face, then Debrief's flame graph). Every chart canvas draws after `chartFontReady` from
// @decryp7/paddock-ui/chart, the one wait over `document.fonts.ready` and the fonts the chart names. Lexical, judged per draw (round 10
// P2-8: per file, a wait anywhere covered every draw, and a bare `init` imported from echarts/core was not seen): a draw is a 2D context
// (`getContext('2d')`), an ECharts instance on the library (`echarts.init`, `lib.init`, `core.init`), a bare `init` imported from
// `echarts`, `echarts/core` or `@decryp7/...` (any local name), or a bare name destructured from an awaited ECharts loader
// (`const [init] = await ...loadECharts()...`). It is covered when a function around it awaited an expression calling `chartFontReady`
// before it (`await chartFontReady(el)`, `await Promise.all([lib(), chartFontReady(el, o)])`), or when it sits in a callback passed to
// `.then` of such a call. A canvas that draws no text, or measures text that the DOM shows anyway, says why in a
// `// canvas-font: <reason>` comment on or directly above the call; a waiver without a reason is a finding.
// Blocks (ER-41) since its first green run on the real tree, recorded 2026-12-09: CI run 9978's ui lint report (0 findings of this rule
// in 982 files) and lint:report of every app with a chart (Debrief, Dyno, Pitcrew, Pitwall, Spotter: 0 findings) on 2076dcaa3, after
// the per-draw judgement of the charts round 11 (review of b738c3d7d, P2-8). Review date: 2027-02-28 (delete it if nothing was caught).

const ECHARTS_HOSTS = /^(echarts|ec|core|lib|echartsLib)$/;

/** Whether `node` is `<x>.getContext('2d', ...)`. */
function isContext2d(node) {
  const c = node.callee;
  if (c.type !== 'MemberExpression' || c.computed || c.property.type !== 'Identifier' || c.property.name !== 'getContext') return false;
  const first = node.arguments[0];
  return !!first && first.type === 'Literal' && first.value === '2d';
}

/** Whether `node` is an ECharts `init` on the library object (`echarts.init(el)`, `lib.init(el, theme)`), not a store's `init()`. */
function isEchartsInit(node) {
  const c = node.callee;
  if (c.type !== 'MemberExpression' || c.computed || c.property.type !== 'Identifier' || c.property.name !== 'init') return false;
  if (node.arguments.length === 0) return false;
  const o = c.object;
  const name = o.type === 'Identifier' ? o.name : o.type === 'MemberExpression' && !o.computed && o.property.type === 'Identifier' ? o.property.name : '';
  return ECHARTS_HOSTS.test(name) || /echarts/i.test(name);
}

const ECHARTS_MODULES = /^(echarts(\/core)?|@decryp7\/.*)$/;
const FUNCTIONS = new Set(['FunctionDeclaration', 'FunctionExpression', 'ArrowFunctionExpression']);

/** Whether `node` contains a call to `chartFontReady` (it, or anywhere in its arguments, such as `Promise.all([...])`). */
function callsFontWait(node) {
  if (!node || typeof node.type !== 'string') return false;
  if (node.type === 'CallExpression' && isFontWait(node)) return true;
  if (FUNCTIONS.has(node.type)) return false;
  for (const key of Object.keys(node)) {
    if (key === 'parent' || key === 'loc' || key === 'range') continue;
    const v = node[key];
    if (Array.isArray(v) ? v.some(callsFontWait) : v && typeof v.type === 'string' && callsFontWait(v)) return true;
  }
  return false;
}

/** Whether `node` calls `chartFontReady` (directly or as a member, `chart.chartFontReady`). */
function isFontWait(node) {
  const c = node.callee;
  if (c.type === 'Identifier') return c.name === 'chartFontReady';
  return c.type === 'MemberExpression' && !c.computed && c.property.type === 'Identifier' && c.property.name === 'chartFontReady';
}

/** @type {import('eslint').Rule.RuleModule} */
module.exports = {
  meta: {
    type: 'problem',
    docs: { description: 'Draw a chart canvas only after chartFontReady (@decryp7/paddock-ui/chart): ECharts and a 2D context keep the widths they measured.' },
    schema: [],
    messages: {
      draw: 'This canvas is drawn before its fonts are waited for. Await `chartFontReady(el, option)` from @decryp7/paddock-ui/chart before the first draw (decision 326), or say why it needs no wait in a `// canvas-font: <reason>` comment.',
      reason: 'A `canvas-font:` waiver needs its reason after the colon.',
    },
  },
  create(context) {
    const draws = [];
    /** Awaited waits, as [function node, end offset]. */
    const waits = [];
    /** Local names of an ECharts `init` (imported, or destructured from an awaited loader). */
    const initNames = new Set();
    const source = context.sourceCode ?? context.getSourceCode();
    const enclosing = (node) => {
      for (let p = node.parent; p; p = p.parent) if (FUNCTIONS.has(p.type)) return p;
      return null;
    };
    /** Whether the draw is covered: an earlier awaited wait in a function around it, or a callback of a wait's `.then`. */
    const covered = (node) => {
      for (let p = node.parent; p; p = p.parent) {
        if (!FUNCTIONS.has(p.type)) continue;
        const call = p.parent;
        if (call && call.type === 'CallExpression' && call.arguments.includes(p) && call.callee.type === 'MemberExpression' && !call.callee.computed && call.callee.property.name === 'then' && callsFontWait(call.callee.object)) return true;
        if (waits.some(([fn, end]) => fn === p && end <= node.range[0])) return true;
      }
      return waits.some(([fn, end]) => fn === null && end <= node.range[0]);
    };
    /** The `canvas-font:` comment on the call's line or the line above, if any. */
    const waiver = (node) => {
      const line = node.loc.start.line;
      return source.getAllComments().find((c) => /canvas-font:/.test(c.value) && (c.loc.end.line === line || c.loc.end.line === line - 1));
    };
    return {
      ImportDeclaration(node) {
        if (!ECHARTS_MODULES.test(String(node.source.value))) return;
        for (const s of node.specifiers) if (s.type === 'ImportSpecifier' && (s.imported.name ?? s.imported.value) === 'init') initNames.add(s.local.name);
      },
      VariableDeclarator(node) {
        // `const [init] = await Promise.all([this.loadECharts(), ...])`, `const { init } = await import('echarts/core')`.
        const init = node.init;
        if (!init || init.type !== 'AwaitExpression' || !/echarts/i.test(source.getText(init))) return;
        const names = node.id.type === 'ArrayPattern' ? node.id.elements : node.id.type === 'ObjectPattern' ? node.id.properties.map((p) => p.value) : [];
        for (const n of names) if (n && n.type === 'Identifier' && n.name === 'init') initNames.add(n.name);
      },
      AwaitExpression(node) {
        if (callsFontWait(node.argument)) waits.push([enclosing(node), node.range[1]]);
      },
      CallExpression(node) {
        if (isFontWait(node)) return;
        const bareInit = node.callee.type === 'Identifier' && initNames.has(node.callee.name);
        if (isContext2d(node) || isEchartsInit(node) || bareInit) draws.push(node);
      },
      'Program:exit'() {
        for (const node of draws) {
          const w = waiver(node);
          if (w) {
            if (!/canvas-font:\s*\S/.test(w.value)) context.report({ node, messageId: 'reason' });
            continue;
          }
          if (!covered(node)) context.report({ node, messageId: 'draw' });
        }
      },
    };
  },
};
