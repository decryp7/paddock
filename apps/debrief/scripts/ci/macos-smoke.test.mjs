// Runs macos-smoke.sh against a stub .app (shell scripts, no window): a well-behaved one passes, one that does not quit
// in time, one that dies at start and an unknown sidecar fail. macOS only (PlistBuddy); skipped elsewhere.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const SCRIPT = fileURLToPath(new URL('./macos-smoke.sh', import.meta.url));
const mac = process.platform === 'darwin';

function stubApp(root, { main, extra = {} }) {
  const app = join(root, 'Debrief.app');
  const macos = join(app, 'Contents', 'MacOS');
  mkdirSync(macos, { recursive: true });
  writeFileSync(
    join(app, 'Contents', 'Info.plist'),
    `<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleExecutable</key><string>debrief-app</string><key>CFBundleIdentifier</key><string>test.debrief.stub</string></dict></plist>`,
  );
  const put = (name, body) => {
    writeFileSync(join(macos, name), `#!/bin/bash\n${body}\n`);
    chmodSync(join(macos, name), 0o755);
  };
  put('debrief-app', main);
  put('debrief-store-worker', 'echo self-test ok');
  put('debrief-plugins', 'echo "[]"');
  for (const [n, b] of Object.entries(extra)) put(n, b);
  return app;
}

// SMOKE_LAUNCH is set per case: the CI job's own SMOKE_LAUNCH=0 (debrief.yml) must not leak in from process.env.
function run(app, env = {}) {
  return spawnSync('bash', [SCRIPT, app], { encoding: 'utf8', env: { ...process.env, SMOKE_LAUNCH: '1', SMOKE_QUIT: 'term', SETTLE: '1', QUIT_LIMIT: '2', ...env } });
}

const withApp = (opts, fn, env = {}) => {
  const root = mkdtempSync(join(tmpdir(), 'debrief-smoke-test-'));
  try {
    fn(run(stubApp(root, opts), env));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

test('an app that stays up and quits on request passes', { skip: !mac }, () => {
  withApp({ main: "trap 'exit 0' TERM; while true; do sleep 0.1; done" }, (r) => {
    assert.equal(r.status, 0, r.stdout + r.stderr);
    assert.match(r.stdout, /quit after \d+s/);
    assert.match(r.stdout, /macOS smoke OK/);
  });
});

test('an app that ignores the quit request fails after the limit', { skip: !mac }, () => {
  withApp({ main: "trap '' TERM; while true; do sleep 0.1; done" }, (r) => {
    assert.equal(r.status, 1);
    assert.match(r.stdout, /still running 2s after the quit request/);
  });
});

test('an app that dies at start fails', { skip: !mac }, () => {
  withApp({ main: 'exit 3' }, (r) => {
    assert.equal(r.status, 1);
    assert.match(r.stdout, /exited by itself/);
  });
});

test('a sidecar without a self-test entry fails', { skip: !mac }, () => {
  withApp({ main: 'sleep 5', extra: { 'debrief-new-thing': 'true' } }, (r) => {
    assert.equal(r.status, 1);
    assert.match(r.stdout, /debrief-new-thing has no self-test/);
  });
});

test('the AI worker is gone: a bundle that still ships one fails (two sidecars, ADR 0070)', { skip: !mac }, () => {
  withApp({ main: 'sleep 5', extra: { 'debrief-ai-worker': 'true' } }, (r) => {
    assert.equal(r.status, 1);
    assert.match(r.stdout, /debrief-ai-worker has no self-test/);
  });
});

test('a failing sidecar fails the smoke', { skip: !mac }, () => {
  withApp({ main: 'sleep 5', extra: { 'debrief-store-worker': 'echo boom; exit 134' } }, (r) => {
    assert.equal(r.status, 1);
    assert.match(r.stdout, /failed with exit code 134/);
  });
});

// The CI Mac runs as a LaunchDaemon with no window server (ADR 0120, user decision 2026-11-25): there the smoke starts the
// sidecars only (SMOKE_LAUNCH=0) and says that the launch was not run, never that it passed.
test('SMOKE_LAUNCH=0 starts the sidecars and does not launch the app', { skip: !mac }, () => {
  withApp({ main: 'exit 3' }, (r) => {
    assert.equal(r.status, 0, r.stdout + r.stderr);
    assert.match(r.stdout, /2 sidecar\(s\) started/);
    assert.match(r.stdout, /launch and quit: not run \(SMOKE_LAUNCH=0/);
    assert.match(r.stdout, /macOS smoke OK \(sidecars only\)/);
    assert.doesNotMatch(r.stdout, /exited by itself/);
  }, { SMOKE_LAUNCH: '0' });
});

test('SMOKE_LAUNCH=0 still fails on a failing sidecar', { skip: !mac }, () => {
  withApp({ main: 'sleep 5', extra: { 'debrief-store-worker': 'echo boom; exit 134' } }, (r) => {
    assert.equal(r.status, 1);
    assert.match(r.stdout, /failed with exit code 134/);
  }, { SMOKE_LAUNCH: '0' });
});
