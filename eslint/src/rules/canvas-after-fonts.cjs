'use strict';
// A chart canvas drawn without waiting for its fonts (user decision 326; ER-21, second instance of one class: Pitwall's request chart
// measured its labels in the fallback face, then Debrief's flame graph). Every chart canvas draws after `chartFontReady` from
// @decryp7/paddock-ui/chart, the one wait over `document.fonts.ready` and the fonts the chart names. Lexical, per file: a 2D context
// (`getContext('2d')`) or an ECharts instance (`echarts.init`, `lib.init`, `core.init`) in a file that never calls `chartFontReady` is a
// finding. A canvas that draws no text, or measures text that the DOM shows anyway, says why in a `// canvas-font: <reason>` comment on
// or directly above the call; a waiver without a reason is a finding.
// Report-only (ER-41): the severity comes from PADDOCK_BULK_LINT like `paddock/no-navigator-platform`; it blocks after its first green
// run on the real tree, recorded here. First run id: pending. Review date: 2027-02-28 (delete it if nothing was caught).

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
      draw: 'This canvas is drawn in a file that never waits for its fonts. Await `chartFontReady(el, option)` from @decryp7/paddock-ui/chart before the first draw (decision 326), or say why it needs no wait in a `// canvas-font: <reason>` comment.',
      reason: 'A `canvas-font:` waiver needs its reason after the colon.',
    },
  },
  create(context) {
    const draws = [];
    let waits = false;
    const source = context.sourceCode ?? context.getSourceCode();
    /** The `canvas-font:` comment on the call's line or the line above, if any. */
    const waiver = (node) => {
      const line = node.loc.start.line;
      return source.getAllComments().find((c) => /canvas-font:/.test(c.value) && (c.loc.end.line === line || c.loc.end.line === line - 1));
    };
    return {
      CallExpression(node) {
        if (isFontWait(node)) waits = true;
        else if (isContext2d(node) || isEchartsInit(node)) draws.push(node);
      },
      'Program:exit'() {
        for (const node of draws) {
          const w = waiver(node);
          if (w) {
            if (!/canvas-font:\s*\S/.test(w.value)) context.report({ node, messageId: 'reason' });
            continue;
          }
          if (!waits) context.report({ node, messageId: 'draw' });
        }
      },
    };
  },
};
