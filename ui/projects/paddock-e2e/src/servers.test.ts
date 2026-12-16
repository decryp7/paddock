import assert from 'node:assert/strict';
import { test } from 'node:test';
import { ngServeArgs, SERVE_ARGS } from './servers.ts';

test('every run, Chromium or WebKit, serves the production build without hot reload or live reload (user decision 389)', () => {
  assert.equal(ngServeArgs(), ` ${SERVE_ARGS}`);
  assert.match(SERVE_ARGS, /--configuration production/);
  assert.match(SERVE_ARGS, /--no-hmr/);
  assert.match(SERVE_ARGS, /--no-live-reload/);
});
