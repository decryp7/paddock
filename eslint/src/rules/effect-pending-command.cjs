'use strict';
// User decision 430 (ER-21 class "an effect reacts to state while a command it sent is still waiting for its answer"): an `effect()`
// that calls the backend and reads a signal that a command of its own class sets is a race, because the signal changes only when
// the command is answered, and the effect runs in between. Instance: Debrief's `LiveTail.set(false)` awaited `set_live(false)` while
// `enabled()` was still true; the effect that keeps new files watched read `enabled()` in that window and sent `set_live(true)`
// after the off (docs/lessons.md, 2026-12-16; the live-tail WebKit flake family before it, 2026-11-18).
//
// What it flags, per class (or, outside a class, per file): an `effect(() => ...)` that
//   1. calls the backend (receiver known by name, src/backend-receiver.cjs; `invoke(...)`), and
//   2. reads a signal `X` (`this.X()` or `X()` with no argument) that some other function of the class sets (`X.set(` / `X.update(`)
//      and that also calls the backend: the commands, as far as a linter can see them, and
//   3. does that read outside a callback of a `CommandQueue` (`@decryp7/paddock-ui`): `queue.whenIdle(() => ...)`, `queue.run(() => ...)`
//      or `queue.setter((v) => ...)`. A queue is a variable or field made by `new CommandQueue(...)` in the same file.
// The fix: send the commands through the class's queue, keep the state a command changes inside the command, and wrap the effect's
// body in `queue.whenIdle(...)`: the effect then reads nothing while a command is pending and runs again after the answer.
//
// Not seen (the Angular rule 28 comment and review cover them): a signal read through a `computed` or another service, a command
// sent from a helper that is not in the class, a queue that is passed in or injected, a read in a function the effect calls. A
// constructor is not a command (it sets the initial state). There is no opt-out comment: a site that cannot be migrated yet is an
// entry of the project's `eslint-suppressions.json`, a list that only shrinks (conformance C139, ER-46).
const { rememberInjected, isReceiver, memberName } = require('../backend-receiver.cjs');

const QUEUE_CLASS = 'CommandQueue';
const QUEUE_METHODS = new Set(['run', 'setter', 'whenIdle']);
const FUNCTIONS = new Set(['ArrowFunctionExpression', 'FunctionExpression', 'FunctionDeclaration']);

/** @type {import('eslint').Rule.RuleModule} */
module.exports = {
  meta: {
    type: 'problem',
    docs: { description: 'Decision 430: an effect that calls the backend does not read a signal that a pending backend command changes, outside a CommandQueue.' },
    schema: [],
    messages: {
      race: 'This effect calls the backend and reads {{names}}, which a command sent to the backend sets: while that command is pending the effect sees the state half-way (decision 430). Send the command through a `CommandQueue` and read inside `queue.whenIdle(() => ...)`.',
    },
  },
  create(context) {
    const sc = context.sourceCode;
    const keys = sc.visitorKeys;
    const injected = new Set();
    const queues = new Set();
    const effects = [];

    /** The children of `node` that are nodes (by the parser's visitor keys). */
    function children(node) {
      const out = [];
      for (const key of keys[node.type] ?? []) {
        const c = node[key];
        if (Array.isArray(c)) {
          for (const x of c) if (x && typeof x.type === 'string') out.push(x);
        } else if (c && typeof c.type === 'string') out.push(c);
      }
      return out;
    }

    const isEffectCall = (n) => n.type === 'CallExpression' && n.callee.type === 'Identifier' && n.callee.name === 'effect' && n.arguments[0] && FUNCTIONS.has(n.arguments[0].type);

    /** The name of `X` in `X` or `this.X`, or null. */
    function signalName(expr) {
      if (expr.type === 'Identifier') return expr.name;
      if (expr.type === 'MemberExpression' && expr.object.type === 'ThisExpression') return memberName(expr);
      return null;
    }

    function callsBackend(call) {
      const c = call.callee.type === 'ChainExpression' ? call.callee.expression : call.callee;
      if (c.type === 'Identifier') return c.name === 'invoke';
      if (c.type !== 'MemberExpression') return false;
      return memberName(c) === 'invoke' || isReceiver(c.object, injected);
    }

    /** True when `call` is `<queue>.run|setter|whenIdle(...)` on a queue made in this file. */
    function isQueueCall(call) {
      const c = call.callee;
      if (c.type !== 'MemberExpression' || !QUEUE_METHODS.has(memberName(c) ?? '')) return false;
      const name = signalName(c.object);
      return name !== null && queues.has(name);
    }

    /** Visits `node` and its descendants; `covered` is true inside a callback of a queue call. Skips the subtrees `skip(n)` names. */
    function visit(node, covered, fn, skip) {
      if (skip?.(node)) return;
      fn(node, covered);
      const queueCall = node.type === 'CallExpression' && isQueueCall(node);
      for (const child of children(node)) {
        visit(child, covered || (queueCall && FUNCTIONS.has(child.type)), fn, skip);
      }
    }

    /** Names of the signals that a function which also calls the backend sets: the commands' state. Effects and constructors are not commands. */
    function commandState(scope) {
      const names = new Set();
      const consider = (fnNode) => {
        let backend = false;
        const sets = [];
        visit(fnNode, false, (n) => {
          if (n.type !== 'CallExpression') return;
          if (callsBackend(n)) backend = true;
          const c = n.callee;
          if (c.type === 'MemberExpression' && (memberName(c) === 'set' || memberName(c) === 'update')) {
            const name = signalName(c.object);
            if (name) sets.push(name);
          }
        }, isEffectCall);
        if (backend) for (const s of sets) names.add(s);
      };
      const find = (n) => {
        if (n.type === 'MethodDefinition' && n.kind === 'constructor') return;
        if (isEffectCall(n)) return;
        if (FUNCTIONS.has(n.type)) {
          consider(n);
          return; // nested functions belong to this command
        }
        for (const c of children(n)) find(c);
      };
      find(scope);
      return names;
    }

    return {
      VariableDeclarator(node) {
        if (node.id.type !== 'Identifier') return;
        rememberInjected(injected, node.id.name, node.init);
        if (node.init?.type === 'NewExpression' && node.init.callee.type === 'Identifier' && node.init.callee.name === QUEUE_CLASS) queues.add(node.id.name);
      },
      PropertyDefinition(node) {
        const key = node.key.type === 'Identifier' || node.key.type === 'PrivateIdentifier' ? node.key.name : null;
        rememberInjected(injected, key, node.value);
        if (key && node.value?.type === 'NewExpression' && node.value.callee.type === 'Identifier' && node.value.callee.name === QUEUE_CLASS) queues.add(key);
      },
      CallExpression(node) {
        if (isEffectCall(node)) effects.push(node);
      },
      'Program:exit'() {
        const state = new Map();
        for (const effectCall of effects) {
          let scope = effectCall.parent;
          while (scope && scope.type !== 'ClassBody' && scope.type !== 'Program') scope = scope.parent;
          if (!scope) continue;
          if (!state.has(scope)) state.set(scope, commandState(scope));
          const commands = state.get(scope);
          if (commands.size === 0) continue;
          let backend = false;
          const reads = new Set();
          visit(effectCall.arguments[0], false, (n, covered) => {
            if (n.type !== 'CallExpression') return;
            if (callsBackend(n)) backend = true;
            if (!covered && n.arguments.length === 0) {
              const name = signalName(n.callee);
              if (name && commands.has(name)) reads.add(name);
            }
          });
          if (backend && reads.size > 0) {
            context.report({ node: effectCall, messageId: 'race', data: { names: [...reads].map((r) => `\`${r}()\``).join(', ') } });
          }
        }
      },
    };
  },
};
