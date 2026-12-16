'use strict';
const fs = require('node:fs');
const path = require('node:path');
const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const { Linter } = require('eslint');
const tseslint = require('typescript-eslint');
const { ts } = require('./helpers.cjs');
const rules = require('../src/rules/index.cjs');

// A class with a command (it sets `on` and calls the backend) and an effect; `effectBody` is the body of the effect.
const cls = (effectBody, extra = '') => `
class Tail {
  private backend = inject(DebriefBackend);
  private queue = new CommandQueue();
  on = signal(false);
  count = signal(0);
  async set(on: boolean) { await this.backend.setLive(on); this.on.set(on); }
  ${extra}
  constructor() { effect(() => { ${effectBody} }); }
}`;

ts().run('effect-pending-command (decision 430)', rules['effect-pending-command'], {
  valid: [
    // Reads inside the helper: nothing is read while a command is pending.
    cls('this.queue.whenIdle(() => { const n = this.count(); untracked(() => { if (this.on() && n > 0) void this.backend.setLive(true); }); });'),
    cls('const n = this.count(); untracked(() => { void this.queue.run(() => { if (this.on()) return this.backend.setLive(true); }); });'),
    cls('const n = this.count(); const send = this.queue.setter((v: number) => { if (this.on()) return this.backend.setLive(true); }); void send(n);'),
    // No backend call in the effect: it is a mirror, not a command.
    cls('const on = this.on(); document.title = on ? "live" : "";'),
    // The effect reads only what no command sets.
    cls('const n = this.count(); void this.backend.setLive(n > 0);'),
    // The only setter is the effect's own class state that no backend-calling function sets.
    `class A { private backend = inject(DebriefBackend); a = signal(0); b = signal(0); bump() { this.a.set(1); } constructor() { effect(() => { void this.backend.go(this.a()); }); } }`,
    // A constructor sets initial state; it is not a command.
    `class A { private backend = inject(DebriefBackend); a = signal(0); constructor() { this.backend.init(); this.a.set(1); effect(() => { void this.backend.go(this.a()); }); } }`,
    // Not an Angular effect.
    `class A { private backend = inject(DebriefBackend); a = signal(0); async go() { await this.backend.x(); this.a.set(1); } m() { foo.effect(() => { void this.backend.go(this.a()); }); } }`,
    // A call with an argument is not a signal read.
    cls('void this.backend.setLive(pick(1));'),
  ],
  invalid: [
    { code: cls('untracked(() => { if (this.on()) void this.backend.setLive(true); });'), errors: [{ messageId: 'race', data: { names: '`on()`' } }] },
    { code: cls('const n = this.count(); if (this.on() && n) void this.backend.setLive(true);'), errors: [{ messageId: 'race' }] },
    // A queue that wraps only the call leaves the decision outside it.
    { code: cls('if (this.on()) { void this.queue.run(() => this.backend.setLive(true)); }'), errors: [{ messageId: 'race' }] },
    // A `whenIdle` of something that is not a queue made here does not count.
    { code: cls('other.whenIdle(() => { if (this.on()) void this.backend.setLive(true); });'), errors: [{ messageId: 'race' }] },
    // A read of a command's state through a bare local signal.
    { code: 'const on = signal(false); const go = async () => { await backend.x(); on.set(true); }; effect(() => { if (on()) void backend.y(); });', errors: [{ messageId: 'race' }] },
    // The command is a method that sets two signals; the effect reads one of them.
    {
      code: cls('if (this.error()) void this.backend.setLive(false);', 'error = signal<string|null>(null); async other() { try { await this.backend.go(); } catch (e) { this.error.set(String(e)); } }'),
      errors: [{ messageId: 'race' }],
    },
  ],
});

describe('effect-pending-command on the code of the live-tail race', () => {
  const lint = (code, rulesOn) => {
    const linter = new Linter();
    return linter.verify(code, [{ files: ['**/*.ts'], languageOptions: { parser: tseslint.parser }, plugins: { paddock: { rules } }, rules: rulesOn }], 'live-tail.ts');
  };
  const rule = { 'paddock/effect-pending-command': 'error' };
  const read = (f) => fs.readFileSync(path.join(__dirname, 'fixtures', f), 'utf8');

  it('fires on LiveTail as it was before the stopping flag (the code of e855c03689^)', () => {
    const found = lint(read('live-tail-before-e855c03689.ts.txt'), rule);
    assert.equal(found.length, 1, JSON.stringify(found));
    assert.equal(found[0].ruleId, 'paddock/effect-pending-command');
    assert.match(found[0].message, /`enabled\(\)`/);
  });

  it('fires on LiveTail with the stopping flag: a flag the effect reads is not the helper', () => {
    const found = lint(read('live-tail-with-stopping-flag.ts.txt'), rule);
    assert.equal(found.length, 1, JSON.stringify(found));
  });
});
