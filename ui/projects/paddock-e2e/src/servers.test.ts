import assert from 'node:assert/strict';
import { test } from 'node:test';
import { isWebkitRun, ngServeArgs, WEBKIT_SERVE_ARGS } from './servers.ts';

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
