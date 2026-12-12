import assert from 'node:assert/strict';
import { test } from 'node:test';
import { ngServeArgs, paddockServers, SERVE_ARGS } from './servers.ts';
import type { ServerSpec } from './server-ready.ts';

const spec = (name: string): ServerSpec => ({ name, command: `serve ${name}`, url: `http://localhost/${name}`, timeoutMs: 1, reuseExisting: false });
const started = (env: string | undefined) => {
  const before = process.env['PADDOCK_E2E_SERVERS'];
  if (env === undefined) delete process.env['PADDOCK_E2E_SERVERS'];
  else process.env['PADDOCK_E2E_SERVERS'] = env;
  try {
    return ((paddockServers([spec('gallery'), spec('shell-demo'), spec('workbench-demo')]).metadata as { paddockServers: ServerSpec[] }).paddockServers).map((s) => s.name);
  } finally {
    if (before === undefined) delete process.env['PADDOCK_E2E_SERVERS'];
    else process.env['PADDOCK_E2E_SERVERS'] = before;
  }
};

test('round 10 P2-14: PADDOCK_E2E_SERVERS starts only the servers it names; unset, all of them', () => {
  assert.deepEqual(started(undefined), ['gallery', 'shell-demo', 'workbench-demo']);
  assert.deepEqual(started('gallery'), ['gallery']);
  assert.deepEqual(started(' gallery , workbench-demo '), ['gallery', 'workbench-demo']);
  // A name no server has is a typo: it fails at once with the names there are, never a run with no server.
  assert.throws(() => started('galery'), /PADDOCK_E2E_SERVERS names "galery", which is not one of gallery, shell-demo, workbench-demo/);
});

test('every run, Chromium or WebKit, serves the production build without hot reload or live reload (user decision 389)', () => {
  // The same arguments whatever the command line names: no project (every project runs), Chromium, WebKit, or both.
  for (const argv of [
    ['node', 'playwright', 'test'],
    ['node', 'playwright', 'test', '--project=chromium'],
    ['node', 'playwright', 'test', '--project', 'webkit'],
    ['node', 'playwright', 'test', '--project=gallery', '--project=gallery-webkit'],
    ['node', 'playwright', 'test', 'e2e/data.spec.ts'],
  ]) {
    assert.equal(ngServeArgs(argv), ` ${SERVE_ARGS}`, argv.join(' '));
  }
  assert.match(SERVE_ARGS, /--configuration production/);
  assert.match(SERVE_ARGS, /--no-hmr/);
  assert.match(SERVE_ARGS, /--no-live-reload/);
});
