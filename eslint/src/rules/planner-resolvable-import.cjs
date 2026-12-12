'use strict';
// `paddock/planner-resolvable-import` (user decision 365, ER-21): an `import()` or `require()` whose specifier the repository planner
// cannot read fails the file, with the planner's own reason. The planner (`./dev plan`, tools/paddock-dev/src/repo_model/ts.rs,
// `specifiers`) cannot resolve such an import, so it fails closed and plans everything the file's project reaches: a test that loaded
// Playwright's comparator through `require(join(pw, 'lib/coreBundle.js'))` marked ui for every change in the repository, and four of
// paddock-dev's graph tests went red on a train (charts round 12).
//
// A copy of the planner's rule (docs/known-copies.toml, `computed-specifier`): what counts as built from literals is its `fold` for
// `import()` (a string, a template without expressions, `'a' + 'b'`, `['a', 'b'].join(sep)`, in parentheses) and, for `require()` with
// one argument, a string or a template without expressions only. Both sides run the one case list
// tools/paddock-dev/src/repo_model/ts/computed-specifier-cases.json, so they cannot drift. The fix is a literal specifier (a package's
// exported subpath, a relative path); a file that must load a path it computes says why with
// `// planner-import: <reason>` on the line before (the planner still plans its project whole).

/** The planner's reason for a file, word for word (ts.rs, `dynamic import(s) with a computed specifier`). */
const REASON = 'dynamic import(s) with a computed specifier';

/** The value of an `import()` specifier built from literals only, as the planner's `fold`; undefined when it is computed. */
function fold(node) {
  if (!node) return undefined;
  switch (node.type) {
    case 'Literal':
      return typeof node.value === 'string' ? node.value : undefined;
    case 'TemplateLiteral':
      return node.expressions.length === 0 && node.quasis.length === 1 ? (node.quasis[0].value.cooked ?? undefined) : undefined;
    case 'BinaryExpression': {
      if (node.operator !== '+') return undefined;
      const l = fold(node.left);
      const r = fold(node.right);
      return l === undefined || r === undefined ? undefined : l + r;
    }
    case 'CallExpression': {
      const c = node.callee;
      if (c.type !== 'MemberExpression' || c.computed || c.property.type !== 'Identifier' || c.property.name !== 'join') return undefined;
      if (c.object.type !== 'ArrayExpression' || node.arguments.length > 1) return undefined;
      let sep = ',';
      if (node.arguments.length === 1) {
        const a = node.arguments[0];
        if (a.type !== 'Literal' || typeof a.value !== 'string') return undefined;
        sep = a.value;
      }
      const parts = c.object.elements.map((e) => (e && e.type === 'Literal' && typeof e.value === 'string' ? e.value : undefined));
      return parts.some((p) => p === undefined) ? undefined : parts.join(sep);
    }
    default:
      return undefined;
  }
}

/** A `require()` argument as the planner reads it: a string or a template without expressions, nothing folded. */
function requireLiteral(node) {
  if (node.type === 'Literal') return typeof node.value === 'string';
  return node.type === 'TemplateLiteral' && node.expressions.length === 0 && node.quasis.length === 1 && node.quasis[0].value.cooked != null;
}

module.exports = {
  meta: {
    type: 'problem',
    docs: { description: 'An import() or require() specifier the repository planner can read (user decision 365).' },
    schema: [],
    messages: {
      computed:
        `The repository planner cannot read this specifier ("${REASON}"), so it plans everything this file's project reaches. ` +
        'Write it as a literal (a package\'s exported subpath, a relative path), or put `// planner-import: <reason>` on the line before.',
    },
  },
  create(context) {
    const source = context.sourceCode;
    // A waiver is a `// planner-import: <reason>` comment that ends on the line before the call.
    const waived = (node) => source.getAllComments().some((c) => c.loc.end.line === node.loc.start.line - 1 && /^\s*planner-import:\s*\S/.test(c.value));
    const report = (node) => {
      if (!waived(node)) context.report({ node, messageId: 'computed' });
    };
    return {
      ImportExpression(node) {
        // The planner's `fold` unwraps parentheses; ESTree has none to unwrap.
        if (fold(node.source) === undefined) report(node);
      },
      CallExpression(node) {
        if (node.callee.type === 'Identifier' && node.callee.name === 'require' && node.arguments.length === 1 && !requireLiteral(node.arguments[0])) report(node);
      },
    };
  },
};
