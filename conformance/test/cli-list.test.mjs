import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { resolve } from 'node:path';
import { test } from 'node:test';
import { COMMANDS, listChecks, main } from '../src/cli.mjs';
import { checks } from '../src/checks/index.mjs';
import { makeApp, STAND_IN } from './helpers.mjs';

const SCOPES = ['root', 'apps', 'both'];
const MODES = ['gate', 'report-only'];
const NEEDS = ['all', 'rust', 'ui'];

test('list --json: every check declares where it runs, whether it can fail a run, and what an app needs', () => {
  const list = listChecks();
  assert.equal(list.length, checks.length);
  for (const c of list) {
    assert.ok(SCOPES.includes(c.scope), `${c.id}: scope ${c.scope}`);
    assert.ok(MODES.includes(c.mode), `${c.id}: mode ${c.mode}`);
    assert.ok(NEEDS.includes(c.needs), `${c.id}: needs ${c.needs}`);
    assert.ok(existsSync(resolve(import.meta.dirname, '..', '..', c.file)), `${c.id}: ${c.file} does not exist`);
  }
});

test('list --json bad: a check without scope or mode is listed as undefined, which the consumer rejects', () => {
  const list = listChecks([{ id: 'C99', title: 't', rule: 1 }]);
  assert.equal(list[0].scope, undefined);
  assert.equal(list[0].mode, undefined);
});

// Which checks are report-only is each module's `mode`, read by `./dev gates check` (docs/gates.toml registers each one); no
// copy of that list here (ER-42).

test('main: list --json and commands --json print JSON', async () => {
  const out = [];
  assert.equal(await main(['list', '--json'], { log: (x) => out.push(x), err: () => {} }), 0);
  assert.equal(JSON.parse(out[0])[0].id, checks[0].id);
  const cmds = [];
  assert.equal(await main(['commands', '--json'], { log: (x) => cmds.push(x), err: () => {} }), 0);
  assert.deepEqual(JSON.parse(cmds[0]), COMMANDS);
  assert.ok(COMMANDS.includes('commit-lint'));
  assert.ok(!COMMANDS.includes('copies'), 'copies --check-register is planned (ADR 0034 WP-1), not built');
});

test('sync and commit-lint are named here but run in the Rust host: the command says where, exits 2 and runs nothing', async () => {
  for (const cmd of ['sync', 'commit-lint']) {
    const errs = [];
    const out = [];
    assert.equal(await main([cmd, '--subject', 'feat: x'], { log: (x) => out.push(x), err: (x) => errs.push(x) }), 2, cmd);
    assert.match(errs.join('\n'), new RegExp(`runs in the Rust host\\. Fix: run \`\\./dev conformance ${cmd} \\.\\.\\.\``), cmd);
    assert.deepEqual(out, [], cmd);
  }
});

test('the printed report keeps its documented shape: the outcomes (with their times) decide the exit and are not printed', async () => {
  const root = makeApp({ 'paddock.waivers.toml': '' });
  const lines = [];
  const code = await main(['--app', 'paddock', '--root', root, '--only', 'C998', '--json'], { log: (s) => lines.push(s), err() {}, env: {}, registry: [STAND_IN] });
  assert.equal(code, 0, lines.join('\n'));
  const report = JSON.parse(lines.join('\n'));
  assert.deepEqual(Object.keys(report), ['app', 'checks', 'findings', 'waived', 'errors', 'warnings']);
});
