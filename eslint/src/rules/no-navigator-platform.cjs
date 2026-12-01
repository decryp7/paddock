'use strict';
// A direct read of `navigator.platform`. "Is this a Mac" has one definition: `currentPlatform` / `currentOs` (ui/projects/paddock-ui/shell/platform/src/platform.ts:
// the shell's `data-platform`, else platform plus user agent) in the app, `isMacNavigator` / `pageModKey` (@decryp7/paddock-e2e keyboard.ts) in a spec.
// A platform-only read says Linux in Playwright's WebKit on a Linux runner while the user agent says Macintosh (docs/lessons.md 2026-10-29 run 7134,
// 2026-11-26 run 9103, 2026-11-30 run 9485: 201 failures). The two files above are the only readers (the preset's `ignores`).
// Report-only (ER-41): off unless PADDOCK_BULK_LINT is set, like `paddock/no-backend-call-in-loop`; blocks after its first green run on the real
// tree, recorded here. First run id: pending. Review date: 2027-02-28 (delete it if nothing was caught).

/** Whether `node` is `navigator`, `window.navigator` or `globalThis.navigator` (also optional chains). */
function isNavigator(node) {
  if (node.type === 'ChainExpression') return isNavigator(node.expression);
  if (node.type === 'Identifier') return node.name === 'navigator';
  if (node.type === 'MemberExpression' && !node.computed && node.property.type === 'Identifier') {
    return node.property.name === 'navigator' && node.object.type === 'Identifier' && (node.object.name === 'window' || node.object.name === 'globalThis');
  }
  return false;
}

/** @type {import('eslint').Rule.RuleModule} */
module.exports = {
  meta: {
    type: 'problem',
    docs: { description: 'Read the platform through currentPlatform (app) or isMacNavigator / pageModKey (spec), not navigator.platform.' },
    schema: [],
    messages: { platform: '`navigator.platform` alone misses a Mac user agent (WebKit on Linux). Use `currentPlatform()` from @decryp7/paddock-ui/shell/platform, or `isMacNavigator` / `pageIsMac` from @decryp7/paddock-e2e in a spec.' },
  },
  create(context) {
    return {
      MemberExpression(node) {
        if (!isNavigator(node.object)) return;
        const p = node.property;
        const name = node.computed ? (p.type === 'Literal' ? p.value : null) : p.type === 'Identifier' ? p.name : null;
        if (name === 'platform') context.report({ node, messageId: 'platform' });
      },
      VariableDeclarator(node) {
        if (node.init && isNavigator(node.init) && node.id.type === 'ObjectPattern') {
          for (const prop of node.id.properties) {
            if (prop.type === 'Property' && !prop.computed && prop.key.type === 'Identifier' && prop.key.name === 'platform') context.report({ node: prop, messageId: 'platform' });
          }
        }
      },
    };
  },
};
