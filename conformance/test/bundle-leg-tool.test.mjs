// The landing's bundle legs and the prebuilt `./dev` (ADR 0022 amendment "local"; run 11206: five of six legs compiled ./dev from source,
// 86 to 313 s each). Three things are read from the YAML and the scripts as data:
//  1. PADDOCK_DEV_DOWNLOAD of the bundle job is `0` on a tag and `local` on every other event: a tag run builds from source as before,
//     a landing reads the host's cache and asks no store;
//  2. a graded job (one that ends in the job-record action, which always starts `./dev`) has a restore step before its first `./dev`
//     (the dev-tool-cache action, direct or through an action that uses it), so the tool is found by its hash instead of compiled,
//     with a positive control. The producers and the release jobs (dev-tool-prebuild, publish, tag checks) are not graded jobs;
//  3. nothing that makes an installer starts `./dev`: the tool cannot end up inside one.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { expr, loadAction, loadWorkflow, parseYaml, stepsOf } from './lib/workflow.mjs';
import { PADDOCK } from './helpers.mjs';

const ACTIONS = readdirSync(join(PADDOCK, '.gitea', 'actions'), { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => e.name);
const WORKFLOWS = readdirSync(join(PADDOCK, '.gitea', 'workflows')).filter((n) => /\.ya?ml$/.test(n));

/** Evaluates the one expression shape the job env uses: `startsWith(github.ref, 'refs/tags/') && 'A' || 'B'`. */
function envFor(expression, ref) {
  const m = /^startsWith\(github\.ref, 'refs\/tags\/'\) && '([^']*)' \|\| '([^']*)'$/.exec(expr(expression));
  assert.ok(m, `the expression has an unexpected shape: ${expression}`);
  return ref.startsWith('refs/tags/') ? m[1] : m[2];
}

test('the bundle job builds from source on a tag and reads the shared cache on every other event', () => {
  const env = loadWorkflow('ci.yml').jobs.bundle.env.PADDOCK_DEV_DOWNLOAD;
  assert.equal(envFor(env, 'refs/tags/shell-demo-v1.0.0'), '0', 'a tag run');
  assert.equal(envFor(env, 'refs/heads/main'), 'local', 'a push to main');
  assert.equal(envFor(env, 'refs/heads/train/2026-12-20-aa'), 'local', 'a train push');
  assert.equal(envFor(env, 'refs/heads/feature/x'), 'local', 'a workflow_dispatch of a branch');
});

test('no release workflow gets the value `local`: a tag or release build stays source-only', () => {
  for (const f of WORKFLOWS) {
    const text = readFileSync(join(PADDOCK, '.gitea', 'workflows', f), 'utf8');
    if (f === 'ci.yml') continue;
    assert.doesNotMatch(text, /PADDOCK_DEV_DOWNLOAD:[^\n]*local/, `${f} must not use the cache-only mode`);
  }
  for (const a of ACTIONS) {
    const text = readFileSync(join(PADDOCK, '.gitea', 'actions', a, 'action.yml'), 'utf8');
    assert.doesNotMatch(text, /PADDOCK_DEV_DOWNLOAD:[^\n]*local/, `${a} must not use the cache-only mode`);
  }
});

/** The names of the local actions that, directly or through another local action, run the dev-tool-cache restore. */
function restoring() {
  const direct = new Map(ACTIONS.map((a) => [a, stepsOf(loadAction(a)).map((s) => s.uses).filter((u) => typeof u === 'string' && u.startsWith('./.gitea/actions/')).map((u) => u.slice('./.gitea/actions/'.length))]));
  const set = new Set(['dev-tool-cache']);
  for (let changed = true; changed;) {
    changed = false;
    for (const [a, uses] of direct) if (!set.has(a) && uses.some((u) => set.has(u))) { set.add(a); changed = true; }
  }
  return set;
}

const DEV_RUN = /(?:^|[\s("'`])(?:\.\/dev|"?\$\{PADDOCK_WORKSPACE:-\$GITHUB_WORKSPACE\}\/dev"?|"\$root\/dev")(?=[\s"')]|$)/;
const localAction = (s) => (typeof s.uses === 'string' && s.uses.startsWith('./.gitea/actions/') ? s.uses.slice('./.gitea/actions/'.length) : null);
const noComment = (run) => String(run).split('\n').filter((l) => !l.trim().startsWith('#')).join('\n');

/** The graded jobs of a workflow (they use job-record) with no restore step before their first `./dev` start (a run step or job-record). */
export function jobsWithoutRestore(wf, restores) {
  const out = [];
  for (const [id, job] of Object.entries(wf.jobs ?? {})) {
    const steps = stepsOf(job);
    if (!steps.some((s) => localAction(s) === 'job-record')) continue;
    const first = steps.findIndex((s) => (typeof s.run === 'string' && DEV_RUN.test(noComment(s.run))) || localAction(s) === 'job-record');
    if (!steps.slice(0, first + 1).some((s) => restores.has(localAction(s)))) out.push(id);
  }
  return out;
}

test('every graded job has a restore step before its first ./dev, so the tool is found by its hash', () => {
  const restores = restoring();
  for (const a of ['build-jobs', 'setup-rust', 'node-caches', 'plan']) assert.ok(restores.has(a), `${a} restores the tool`);
  const found = WORKFLOWS.flatMap((f) => jobsWithoutRestore(loadWorkflow(f), restores).map((id) => `${f}: ${id}`));
  assert.deepEqual(found, [], 'add the dev-tool-cache action (or build-jobs, which uses it) before the first ./dev of the job');
});

test('positive control: a job that starts ./dev with no restore step first is found', () => {
  const wf = parseYaml(`
jobs:
  bad:
    runs-on: ubuntu-latest
    steps:
      - run: ./dev ci build-jobs
      - uses: ./.gitea/actions/build-jobs
      - uses: ./.gitea/actions/job-record
  late-record:
    runs-on: ubuntu-latest
    steps:
      - uses: ./.gitea/actions/job-record
      - uses: ./.gitea/actions/dev-tool-cache
  good:
    runs-on: ubuntu-latest
    steps:
      - uses: ./.gitea/actions/build-jobs
      - run: ./dev ci build-jobs
      - uses: ./.gitea/actions/job-record
  not-graded:
    runs-on: ubuntu-latest
    steps:
      - run: ./dev ci build-jobs
`);
  assert.deepEqual(jobsWithoutRestore(wf, restoring()), ['bad', 'late-record']);
});

test('nothing that makes an installer starts ./dev: the prebuilt tool cannot end up in one', () => {
  const files = [join(PADDOCK, 'scripts', 'demo', 'bundle.sh'), join(PADDOCK, 'scripts', 'demo', 'verify-macos.sh')];
  for (const f of files) assert.doesNotMatch(noComment(readFileSync(f, 'utf8')), DEV_RUN, `${f} starts ./dev`);
  const action = loadAction('bundle-app');
  for (const s of stepsOf(action)) {
    if (typeof s.run === 'string') assert.doesNotMatch(noComment(s.run), DEV_RUN, `bundle-app step ${s.name ?? ''} starts ./dev`);
  }
  const sidecar = loadAction('sidecar-self-test');
  for (const s of stepsOf(sidecar)) {
    if (typeof s.run === 'string') assert.doesNotMatch(noComment(s.run), DEV_RUN, `sidecar-self-test step ${s.name ?? ''} starts ./dev`);
  }
});
