'use strict';
// What "a call on the backend" means for the rules that look for one (no-backend-call-in-loop, effect-pending-command): the receiver
// is known by name, as in this repo's code: `backend`, `*Backend`, `port`, `*Port`, `ipc`, and any variable or field made by
// `inject(<token>)` whose token's name ends in Backend / BACKEND / Port / PORT. One definition (ER-22).

/** A receiver name that is a backend, port or IPC object (`viewport`, `report`, `support` are not). */
const NAME = /^(backend|port|ipc)$|Backend$|Port$/;
/** A DI token whose instance is a backend or port. */
const TOKEN = /(Backend|BACKEND|Port|PORT)$/;

/** The name a member's key spells, or null. */
function memberName(node) {
  if (node.type !== 'MemberExpression') return null;
  if (node.computed) return node.property.type === 'Literal' ? String(node.property.value) : null;
  return node.property.type === 'Identifier' || node.property.type === 'PrivateIdentifier' ? node.property.name : null;
}

/** The token name of `inject(X)` or `inject(X, opts)`, or null. */
function injectedToken(node) {
  if (!node || node.type !== 'CallExpression' || node.callee.type !== 'Identifier' || node.callee.name !== 'inject') return null;
  const arg = node.arguments[0];
  if (!arg) return null;
  if (arg.type === 'Identifier') return arg.name;
  if (arg.type === 'MemberExpression') return memberName(arg);
  return null;
}

/** True when `expr` (a callee's object) is a backend, port or IPC receiver; `injected` holds the names bound to `inject(<backend token>)`. */
function isReceiver(expr, injected) {
  if (expr.type === 'Identifier') return NAME.test(expr.name) || injected.has(expr.name);
  if (expr.type === 'MemberExpression' && expr.object.type === 'ThisExpression') {
    const name = memberName(expr);
    return name !== null && (NAME.test(name) || injected.has(name));
  }
  if (expr.type === 'CallExpression') {
    const token = injectedToken(expr);
    return token !== null && TOKEN.test(token);
  }
  if (expr.type === 'ChainExpression') return isReceiver(expr.expression, injected);
  return false;
}

/** Adds `id` to `injected` when `init` is `inject(<backend token>)`. */
function rememberInjected(injected, id, init) {
  const token = injectedToken(init);
  if (token && TOKEN.test(token) && id) injected.add(id);
}

module.exports = { NAME, TOKEN, memberName, injectedToken, isReceiver, rememberInjected };
