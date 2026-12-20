// A host job (Windows, macOS) works in two clones of one commit: the sparse bootstrap checkout that actions/checkout made, and the
// slot's kept clone that kept-clone or stable-workspace brought to the same commit and named in PADDOCK_WORKSPACE. A step with no
// working-directory starts in the first; a step that calls `dev` by the second's path would run one tree's script in the other's
// folder, which `./dev` refuses (exit 2: its script must be the current folder's own). So a step that reads the tree names the
// folder it works in, as most steps already do: `working-directory: ${{ env.PADDOCK_WORKSPACE || github.workspace }}`.
//
// Two rules, read from the YAML as data (lib/workflow.mjs):
//  1. a step of a composite action that calls `dev` by a PADDOCK_WORKSPACE path (or `$root/dev`) has a working-directory that names
//     PADDOCK_WORKSPACE: the action cannot know the job it runs in;
//  2. in a job that uses kept-clone or stable-workspace, every step after it that calls `dev` or the tree's package tool
//     (`./dev`, a PADDOCK_WORKSPACE path to dev, `npm`) has a working-directory that names PADDOCK_WORKSPACE, from the step or the
//     job's defaults. A Linux container job uses neither action: its work folder is the tree, and a step that runs only on Linux
//     (`if: runner.os == 'Linux'`) is left alone.
// There is no exception list: a new check starts with zero findings (ER-41).
import assert from 'node:assert/strict';
import { readdirSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { conjuncts, parseYaml, loadYaml, stepsOf } from './lib/workflow.mjs';
import { PADDOCK } from './helpers.mjs';

const HOST_CLONE = new Set(['./.gitea/actions/kept-clone', './.gitea/actions/stable-workspace']);
const WORKSPACE_DEV = /\$\{PADDOCK_WORKSPACE:-\$GITHUB_WORKSPACE\}\/dev(?=[\s"')]|$)|"\$root\/dev"/;
const TREE_TOOL = /(?:^|[\s("'`])(?:\.\/dev|npm)(?=[\s"')]|$)/;
const NAMES_WORKSPACE = /PADDOCK_WORKSPACE/;

const code = (run) => String(run ?? '').split('\n').filter((l) => !l.trim().startsWith('#')).join('\n');
const label = (file, step) => `${file} :: ${step.name ?? code(step.run).trim().split('\n')[0].slice(0, 60)}`;

/** The findings of a composite action's YAML (rule 1). */
export function actionFindings(file, action) {
  const out = [];
  for (const s of stepsOf(action)) {
    if (typeof s.run !== 'string' || !WORKSPACE_DEV.test(code(s.run))) continue;
    if (!NAMES_WORKSPACE.test(String(s['working-directory'] ?? ''))) out.push(label(file, s));
  }
  return out;
}

/** The findings of a workflow's YAML (rule 2). */
export function workflowFindings(file, wf) {
  const out = [];
  for (const [id, job] of Object.entries(wf.jobs ?? {})) {
    const steps = stepsOf(job);
    const at = steps.findIndex((s) => HOST_CLONE.has(s.uses));
    if (at < 0) continue;
    const dflt = String(job.defaults?.run?.['working-directory'] ?? '');
    for (const s of steps.slice(at + 1)) {
      if (typeof s.run !== 'string') continue;
      // Only on Linux: the container's work folder is the tree (a job that mixes both OSes names its Linux steps so).
      if (s.if !== undefined && conjuncts(String(s.if)).includes("runner.os == 'Linux'")) continue;
      const text = code(s.run);
      if (!WORKSPACE_DEV.test(text) && !TREE_TOOL.test(text)) continue;
      if (NAMES_WORKSPACE.test(String(s['working-directory'] ?? dflt))) continue;
      out.push(`${label(file, s)} (job ${id})`);
    }
  }
  return out;
}

const files = (dir) => readdirSync(join(PADDOCK, dir), { withFileTypes: true });
const ACTIONS = files('.gitea/actions').filter((e) => e.isDirectory()).map((e) => `.gitea/actions/${e.name}/action.yml`);
const WORKFLOWS = files('.gitea/workflows').filter((e) => /\.ya?ml$/.test(e.name)).map((e) => `.gitea/workflows/${e.name}`);

test('a step that reads the tree names the folder it works in (PADDOCK_WORKSPACE), where a host job has two clones', () => {
  const found = [];
  for (const f of ACTIONS) found.push(...actionFindings(f, loadYaml(...f.split('/'))));
  for (const f of WORKFLOWS) found.push(...workflowFindings(f, loadYaml(...f.split('/'))));
  assert.deepEqual(found, [], 'add `working-directory: ${{ env.PADDOCK_WORKSPACE || github.workspace }}` to the step');
});

test('positive control: the finder sees a step that runs dev by the workspace path with no working-directory', () => {
  const action = parseYaml(`
runs:
  using: composite
  steps:
    - name: Bad
      shell: bash
      run: |
        "\${PADDOCK_WORKSPACE:-$GITHUB_WORKSPACE}/dev" ci job-record write
    - name: Good
      shell: bash
      working-directory: \${{ env.PADDOCK_WORKSPACE || github.workspace }}
      run: |
        "\${PADDOCK_WORKSPACE:-$GITHUB_WORKSPACE}/dev" ci job-record write
    - name: A comment only
      shell: bash
      run: |
        # "\${PADDOCK_WORKSPACE:-$GITHUB_WORKSPACE}/dev" is named here
        echo ok
`);
  assert.deepEqual(actionFindings('a.yml', action), ['a.yml :: Bad']);
  const wf = parseYaml(`
jobs:
  host:
    runs-on: windows-latest
    steps:
      - name: before is fine
        run: npm ci
      - uses: ./.gitea/actions/kept-clone
      - name: Linux only is fine
        if: runner.os == 'Linux'
        run: npm ci
      - name: Bare
        run: ./dev ci thing
      - name: Install
        run: env -u ACTIONS_RUNTIME_TOKEN npm ci
      - name: Named
        working-directory: \${{ env.PADDOCK_WORKSPACE || github.workspace }}
        run: ./dev ci thing
      - name: Not the workspace
        working-directory: apps/x
        run: npm ci
  linux:
    runs-on: ubuntu-latest
    steps:
      - run: ./dev ci thing
  defaults-name-it:
    runs-on: macos-latest
    defaults:
      run:
        working-directory: \${{ env.PADDOCK_WORKSPACE || github.workspace }}/apps/x
    steps:
      - uses: ./.gitea/actions/stable-workspace
      - run: npm ci
`);
  assert.deepEqual(workflowFindings('w.yml', wf), [
    'w.yml :: Bare (job host)',
    'w.yml :: Install (job host)',
    'w.yml :: Not the workspace (job host)',
  ]);
});
