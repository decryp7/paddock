// ADR 0085 D7 (WP-4), rule 78: the updater's private key and its password reach a workflow step only on the app's release tag.
// A step that names the secret gates it with `startsWith(github.ref, <the app's release tag prefix>) && secrets.<name> || ''`:
// `format('refs/tags/{0}-v', inputs.app)` in the shared release workflow, `'refs/tags/<app>-v'` in an app's own.
// A reusable workflow call's `secrets:` block is not a step (the called workflow gates it where a step uses it).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { parseSteps } from '../src/util/workflows.mjs';
import { workflowFiles } from './lib/workflow.mjs';

const WORKFLOWS = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '.gitea', 'workflows');
const SECRET = /secrets\.(?:PADDOCK_)?TAURI_SIGNING_PRIVATE_KEY(?:_PASSWORD)?\b/;
const GATED = /\$\{\{ startsWith\(github\.ref, (?:format\('refs\/tags\/\{0\}-v', inputs\.app\)|'refs\/tags\/[a-z][a-z0-9-]*-v') *\) && secrets\.(?:PADDOCK_)?TAURI_SIGNING_PRIVATE_KEY(?:_PASSWORD)? \|\| '' \}\}/;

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
    "          SHARED: ${{ startsWith(github.ref, format('refs/tags/{0}-v', inputs.app)) && secrets.PADDOCK_TAURI_SIGNING_PRIVATE_KEY || '' }}",
    "          WIDE: ${{ startsWith(github.ref, format('refs/tags/{0}', inputs.app)) && secrets.PADDOCK_TAURI_SIGNING_PRIVATE_KEY || '' }}",
    '        run: npx tauri build',
  ].join('\n');
  assert.deepEqual(ungated('x.yml', wf), [
    'x.yml:11: TAURI_SIGNING_PRIVATE_KEY: ${{ secrets.PADDOCK_TAURI_SIGNING_PRIVATE_KEY }}',
    "x.yml:13: OTHER: ${{ startsWith(github.ref, 'refs/tags/') && secrets.PADDOCK_TAURI_SIGNING_PRIVATE_KEY || '' }}",
    "x.yml:15: WIDE: ${{ startsWith(github.ref, format('refs/tags/{0}', inputs.app)) && secrets.PADDOCK_TAURI_SIGNING_PRIVATE_KEY || '' }}",
  ], 'any tag is too wide: the gate names the app\'s release tags');
});
