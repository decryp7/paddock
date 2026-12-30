// ADR 0085 D7 (WP-4), rule 78: the updater's private key and its password reach a workflow step only on the app's release tag.
// A step that names the secret gates it with `startsWith(github.ref, <the app's release tag prefix>) && secrets.<name> || ''`:
// `format('refs/tags/{0}v', inputs.tag-prefix)` in a shared release workflow, `'refs/tags/<app>-v'` in an app's own. No step names it
// while no app builds installers (roadmap 1706).
// A reusable workflow call's `secrets:` block is not a step (the called workflow gates it where a step uses it). Inside the
// step the key reaches `tauri build` only (updater-key.sh, tested in ci-scripts.test.mjs). The tag's other inputs are fresh:
// no kept npm or Angular cache, no kept node_modules (rule 78; tag-node-caches.sh).
import assert from 'node:assert/strict';
import { existsSync, lstatSync, mkdirSync, readFileSync, symlinkSync, writeFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { parseSteps } from '../src/util/workflows.mjs';
import { workflowFiles } from './lib/workflow.mjs';
import { makeTempDir } from './helpers.mjs';

const WORKFLOWS = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '.gitea', 'workflows');
const SECRET = /secrets\.(?:PADDOCK_)?TAURI_SIGNING_PRIVATE_KEY(?:_PASSWORD)?\b/;
const GATED = /\$\{\{ startsWith\(github\.ref, (?:format\('refs\/tags\/\{0\}v', inputs\.tag-prefix\)|'refs\/tags\/[a-z][a-z0-9-]*-v') *\) && secrets\.(?:PADDOCK_)?TAURI_SIGNING_PRIVATE_KEY(?:_PASSWORD)? \|\| '' \}\}/;

/** The step lines that name the signing secret without the tag gate: [`file:line: text`]. */
export function ungated(file, text) {
  const out = [];
  for (const step of parseSteps(text)) {
    step.text.split('\n').forEach((l, i) => {
      if (SECRET.test(l) && !GATED.test(l)) out.push(`${file}:${step.line + i}: ${l.trim()}`);
    });
  }
  return out;
}

test('every workflow step gets the updater signing key on a tag run only', () => {
  const files = workflowFiles();
  assert.ok(files.length > 10, 'the workflows were found');
  const found = files.flatMap((f) => ungated(f, readFileSync(join(WORKFLOWS, f), 'utf8')));
  assert.deepEqual(found, [], 'gate each with the app\'s release tag prefix (ADR 0085 D7)');
});

test('the gate check sees an ungated step and leaves a reusable call\'s secrets block alone', () => {
  const wf = [
    'jobs:',
    '  release:',
    '    uses: ./.gitea/workflows/x.yml',
    '    secrets:',
    '      TAURI_SIGNING_PRIVATE_KEY: ${{ secrets.PADDOCK_TAURI_SIGNING_PRIVATE_KEY }}',
    '  bundle:',
    '    runs-on: x',
    '    steps:',
    '      - name: build',
    '        env:',
    '          TAURI_SIGNING_PRIVATE_KEY: ${{ secrets.PADDOCK_TAURI_SIGNING_PRIVATE_KEY }}',
    "          TAURI_SIGNING_PRIVATE_KEY_PASSWORD: ${{ startsWith(github.ref, 'refs/tags/demo-v') && secrets.PADDOCK_TAURI_SIGNING_PRIVATE_KEY_PASSWORD || '' }}",
    "          OTHER: ${{ startsWith(github.ref, 'refs/tags/') && secrets.PADDOCK_TAURI_SIGNING_PRIVATE_KEY || '' }}",
    '        run: npx tauri build',
  ].join('\n');
  assert.deepEqual(ungated('x.yml', wf), [
    'x.yml:11: TAURI_SIGNING_PRIVATE_KEY: ${{ secrets.PADDOCK_TAURI_SIGNING_PRIVATE_KEY }}',
    "x.yml:13: OTHER: ${{ startsWith(github.ref, 'refs/tags/') && secrets.PADDOCK_TAURI_SIGNING_PRIVATE_KEY || '' }}",
  ], 'any tag is too wide: the gate names the app\'s release tags');
});

test('tag-node-caches.sh: a new npm cache in the job folder, and a kept Angular cache link removed as a link', { skip: process.platform === 'win32' && 'POSIX links' }, () => {
  const root = makeTempDir('paddock-tag-caches-');
  const kept = join(root, 'kept-angular');
  mkdirSync(join(kept, 'x'), { recursive: true });
  writeFileSync(join(kept, 'x', 'entry'), 'a kept cache entry');
  mkdirSync(join(root, 'ws', 'app', '.angular'), { recursive: true });
  symlinkSync(kept, join(root, 'ws', 'app', '.angular', 'cache'));
  const env = join(root, 'env');
  const script = join(dirname(fileURLToPath(import.meta.url)), '..', 'ci', 'tag-node-caches.sh');
  const r = spawnSync('bash', [script, 'app'], { cwd: join(root, 'ws'), encoding: 'utf8', env: { PATH: '/usr/bin:/bin', RUNNER_TEMP: join(root, 'tmp'), GITHUB_ENV: env, GITHUB_RUN_ID: '42' } });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.equal(readFileSync(env, 'utf8'), `npm_config_cache=${join(root, 'tmp', 'npm-cache-tag-42')}\n`);
  assert.ok(existsSync(join(root, 'tmp', 'npm-cache-tag-42')));
  assert.throws(() => lstatSync(join(root, 'ws', 'app', '.angular', 'cache')), /ENOENT/, 'the link is gone');
  assert.equal(readFileSync(join(kept, 'x', 'entry'), 'utf8'), 'a kept cache entry', 'never deleted through the link');
  const outside = spawnSync('bash', [script], { encoding: 'utf8', env: { PATH: '/usr/bin:/bin' } });
  assert.notEqual(outside.status, 0, 'outside a CI job it refuses');
});
