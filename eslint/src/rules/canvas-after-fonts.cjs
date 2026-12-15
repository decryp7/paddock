'use strict';
// A chart canvas drawn without waiting for its fonts (user decision 326; ER-21, second instance of one class: Pitwall's request chart
// measured its labels in the fallback face, then Debrief's flame graph). Every chart canvas draws after `chartFontReady` from
// @decryp7/paddock-ui/chart, the one wait over `document.fonts.ready` and the fonts the chart names. Lexical, judged per draw (round 10
// P2-8: per file, a wait anywhere covered every draw, and a bare `init` imported from echarts/core was not seen): a draw is a 2D context
// (`getContext('2d')`), an ECharts instance on the library (`echarts.init`, `lib.init`, `core.init`), a bare `init` imported from
// `echarts`, `echarts/core` or `@decryp7/...` (any local name), or a bare name destructured from an awaited ECharts loader
// (`const [init] = await ...loadECharts()...`); since round 11 (P2-4, user decision 350) also `init` on a namespace or default import of
// `echarts` or `echarts/core` (any local name), on a `require('echarts')` and on a name bound to an awaited ECharts loader
// (`const charts = await loadEcharts()`), and a `getContext` whose kind is not a literal (it may be '2d'). It is covered when an
// awaited expression calling `chartFontReady` stands before it in a block that holds it (`await chartFontReady(el)`,
// `await Promise.all([lib(), chartFontReady(el, o)])`), not behind an `if`, `?:`, `&&`, loop or `try` of its own, or when it sits in a
// callback passed to `.then` of such a call; and the wait is for the drawn element: its first argument and the draw's element share
// their root (`this`, or one variable: pd-chart waits on `this.host` and draws in `this.surface()`), or it is the whole document
// (`document.documentElement`, `document.body`). Lexical limits: an element passed through another variable (`const b = a`) is another
// root, and a wait in a function the draw's function calls is not seen; both need a `canvas-font:` waiver. A canvas that draws no text,
// or measures text that the DOM shows anyway, says why in a `// canvas-font: <reason>` comment on or directly above the call; a waiver
// without a reason is a finding, and so is a second draw under one waiver (round 12 P3-4: one comment covered two draws on a line).
// Blocks (ER-41) since its first green run on the real tree, recorded 2026-12-09: CI run 9978's ui lint report (0 findings of this rule
// in 982 files) and lint:report of every app with a chart (Debrief, Dyno, Pitcrew, Pitwall, Spotter: 0 findings) on 2076dcaa3, after
// the per-draw judgement of the charts round 11 (review of b738c3d7d, P2-8). Review date: 2027-02-28 (delete it if nothing was caught).

const ECHARTS_HOSTS = /^(echarts|ec|core|lib|echartsLib)$/;

/** Whether `node` is `<x>.getContext(kind, ...)` with kind '2d' or not a literal (it may be '2d'). */
function isContext2d(node) {
  const c = node.callee;
  if (c.type !== 'MemberExpression' || c.computed || c.property.type !== 'Identifier' || c.property.name !== 'getContext') return false;
  const first = node.arguments[0];
  if (!first) return false;
  return first.type === 'Literal' ? first.value === '2d' : !(first.type === 'TemplateLiteral' && first.expressions.length === 0 && first.quasis[0].value.cooked !== '2d');
}

/**
 * Whether `node` is an ECharts `init` on the library object (`echarts.init(el)`, `lib.init(el, theme)`, or on a local name in `hosts`:
 * a namespace or default import, a `require`, an awaited loader), not a store's `init()`.
 */
function isEchartsInit(node, hosts) {
  const c = node.callee;
  if (c.type !== 'MemberExpression' || c.computed || c.property.type !== 'Identifier' || c.property.name !== 'init') return false;
  if (node.arguments.length === 0) return false;
  const o = c.object;
  if (o.type === 'Identifier' && hosts.has(o.name)) return true;
  const name = o.type === 'Identifier' ? o.name : o.type === 'MemberExpression' && !o.computed && o.property.type === 'Identifier' ? o.property.name : '';
  return ECHARTS_HOSTS.test(name) || /echarts/i.test(name);
}

/** The root of an element expression: `this`, a variable's name, or null (a literal, a call on nothing named). */
function rootOf(node) {
  let n = node;
  for (;;) {
    if (!n) return null;
    if (n.type === 'ThisExpression') return 'this';
    if (n.type === 'Identifier') return n.name;
    if (n.type === 'MemberExpression') n = n.object;
    else if (n.type === 'CallExpression') n = n.callee;
    else if (n.type === 'TSNonNullExpression' || n.type === 'TSAsExpression' || n.type === 'ChainExpression') n = n.expression;
    else return null;
  }
}

/** Whether a wait's element is the whole document (`document.documentElement`, `document.body`): every font of the page. */
function isDocumentWide(node) {
  return !!node && node.type === 'MemberExpression' && !node.computed && node.object.type === 'Identifier' && node.object.name === 'document' && ['documentElement', 'body'].includes(node.property.name);
}

/** The element of a draw: the canvas of `getContext`, the first argument of an `init`. */
function drawnElement(node) {
  return node.callee.type === 'MemberExpression' && node.callee.property.name === 'getContext' ? node.callee.object : node.arguments[0];
}

/** The first arguments of the `chartFontReady` calls in `node` (not inside a function). */
function waitedElements(node, out = []) {
  if (!node || typeof node.type !== 'string') return out;
  if (node.type === 'CallExpression' && isFontWait(node)) out.push(node.arguments[0]);
  if (FUNCTIONS.has(node.type)) return out;
  for (const key of Object.keys(node)) {
    if (key === 'parent' || key === 'loc' || key === 'range') continue;
    const v = node[key];
    if (Array.isArray(v)) v.forEach((x) => waitedElements(x, out));
    else if (v && typeof v.type === 'string') waitedElements(v, out);
  }
  return out;
}

/** Whether a wait for `waited` covers a draw on `drawn`: the whole document, or the same root. */
function sameElement(waited, drawn) {
  if (waited.some(isDocumentWide)) return true;
  const root = rootOf(drawn);
  return root !== null && waited.some((w) => rootOf(w) === root);
}

/** Nodes between an await and its block that make it conditional: the draw can be reached without the wait. */
const CONDITIONAL = new Set(['IfStatement', 'ConditionalExpression', 'LogicalExpression', 'ForStatement', 'ForInStatement', 'ForOfStatement', 'WhileStatement', 'DoWhileStatement', 'TryStatement', 'SwitchStatement', 'CatchClause']);

/** The block whose statements the await stands in, or null when a conditional lies between them (it covers nothing after it). */
function unconditionalBlock(node) {
  for (let p = node.parent; p; p = p.parent) {
    if (FUNCTIONS.has(p.type)) return p.body.type === 'BlockStatement' ? p.body : p;
    if (p.type === 'BlockStatement' || p.type === 'Program') return p.parent && CONDITIONAL.has(p.parent.type) ? null : p;
    if (CONDITIONAL.has(p.type)) return null;
  }
  return null;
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
      shared: 'One `canvas-font:` waiver covers one draw (round 12 P3-4): give this draw its own waiver on its own line.',
    },
  },
  create(context) {
    const draws = [];
    /** Awaited waits, as [block it stands in unconditionally, end offset, waited elements]. */
    const waits = [];
    /** Local names of an ECharts `init` (imported, or destructured from an awaited loader). */
    const initNames = new Set();
    /** Local names of the ECharts library object (namespace or default import, `require`, an awaited loader's result). */
    const hostNames = new Set();
    const source = context.sourceCode ?? context.getSourceCode();
    const holds = (block, node) => {
      for (let p = node.parent; p; p = p.parent) if (p === block) return true;
      return false;
    };
    /** Whether the draw is covered: an earlier wait for its element in a block that holds it, or a callback of such a wait's `.then`. */
    const covered = (node) => {
      const el = drawnElement(node);
      for (let p = node.parent; p; p = p.parent) {
        if (!FUNCTIONS.has(p.type)) continue;
        const call = p.parent;
        if (call && call.type === 'CallExpression' && call.arguments.includes(p) && call.callee.type === 'MemberExpression' && !call.callee.computed && call.callee.property.name === 'then' && callsFontWait(call.callee.object) && sameElement(waitedElements(call.callee.object), el)) return true;
      }
      return waits.some(([block, end, waited]) => block && end <= node.range[0] && holds(block, node) && sameElement(waited, el));
    };
    /** The `canvas-font:` comment on the call's line or the line above, if any. */
    const waiver = (node) => {
      const line = node.loc.start.line;
      return source.getAllComments().find((c) => /canvas-font:/.test(c.value) && (c.loc.end.line === line || c.loc.end.line === line - 1));
    };
    return {
      ImportDeclaration(node) {
        if (!ECHARTS_MODULES.test(String(node.source.value))) return;
        for (const s of node.specifiers) {
          if (s.type === 'ImportSpecifier' && (s.imported.name ?? s.imported.value) === 'init') initNames.add(s.local.name);
          // `import * as e from 'echarts/core'`, `import E from 'echarts'` (round 11 P2-4).
          if ((s.type === 'ImportNamespaceSpecifier' || s.type === 'ImportDefaultSpecifier') && /^echarts/.test(String(node.source.value))) hostNames.add(s.local.name);
        }
      },
      VariableDeclarator(node) {
        const init = node.init;
        // `const ec = require('echarts')` (round 11 P2-4).
        if (init && init.type === 'CallExpression' && init.callee.type === 'Identifier' && init.callee.name === 'require' && init.arguments[0]?.type === 'Literal' && /^echarts(\/core)?$/.test(String(init.arguments[0].value))) {
          if (node.id.type === 'Identifier') hostNames.add(node.id.name);
          return;
        }
        // `const [init] = await Promise.all([this.loadECharts(), ...])`, `const { init } = await import('echarts/core')`, and the library
        // itself: `const charts = await loadEcharts()` (round 11 P2-4).
        if (!init || init.type !== 'AwaitExpression' || !/echarts/i.test(source.getText(init))) return;
        if (node.id.type === 'Identifier') hostNames.add(node.id.name);
        const names = node.id.type === 'ArrayPattern' ? node.id.elements : node.id.type === 'ObjectPattern' ? node.id.properties.map((p) => p.value) : [];
        for (const n of names) if (n && n.type === 'Identifier' && n.name === 'init') initNames.add(n.name);
      },
      AwaitExpression(node) {
        if (callsFontWait(node.argument)) waits.push([unconditionalBlock(node), node.range[1], waitedElements(node.argument)]);
      },
      CallExpression(node) {
        if (isFontWait(node)) return;
        draws.push(node);
      },
      'Program:exit'() {
        // Judged at the end: a host or `init` name may be bound after the code that uses it is seen.
        const isDraw = (node) => isContext2d(node) || isEchartsInit(node, hostNames) || (node.callee.type === 'Identifier' && initNames.has(node.callee.name));
        const used = new Set();
        for (const node of draws.filter(isDraw)) {
          const w = waiver(node);
          if (w) {
            if (!/canvas-font:\s*\S/.test(w.value)) context.report({ node, messageId: 'reason' });
            else if (used.has(w)) context.report({ node, messageId: 'shared' });
            used.add(w);
            continue;
          }
          if (!covered(node)) context.report({ node, messageId: 'draw' });
        }
      },
    };
  },
};
