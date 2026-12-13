import assert from 'node:assert/strict';
import { test } from 'node:test';
import { isWebkitRun, ngServeArgs, paddockServers, WEBKIT_SERVE_ARGS } from './servers.ts';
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

test('a run whose every selected project is a WebKit one is a WebKit run', () => {
  assert.equal(isWebkitRun(['node', 'playwright', 'test', '--project=gallery-webkit', '--project=shell-demo-webkit']), true);
  assert.equal(isWebkitRun(['node', 'playwright', 'test', '--project', 'webkit']), true);
  assert.equal(isWebkitRun(['node', 'playwright', 'test', '-p', 'webkit']), true);
});

test('a run with a Chromium project, or with no project named, keeps the dev server', () => {
  assert.equal(isWebkitRun(['node', 'playwright', 'test']), false, 'no --project: every project runs');
  assert.equal(isWebkitRun(['node', 'playwright', 'test', '--project=gallery']), false);
  assert.equal(isWebkitRun(['node', 'playwright', 'test', '--project=gallery', '--project=gallery-webkit']), false);
  assert.equal(isWebkitRun(['node', 'playwright', 'test', 'e2e/data.spec.ts']), false);
});

test('a WebKit run serves the production build without hot reload, any other run adds nothing', () => {
  assert.equal(ngServeArgs(['node', 'playwright', 'test', '--project=webkit']), ` ${WEBKIT_SERVE_ARGS}`);
  assert.match(WEBKIT_SERVE_ARGS, /--configuration production/);
  assert.match(WEBKIT_SERVE_ARGS, /--no-hmr/);
  assert.match(WEBKIT_SERVE_ARGS, /--no-live-reload/);
  assert.equal(ngServeArgs(['node', 'playwright', 'test', '--project=chromium']), '');
});
