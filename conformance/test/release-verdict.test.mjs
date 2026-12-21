// Rule 54, "green that proves something": a release run that built no installers says so, and a nightly, manual or tag run that was
// meant to build them and did not fails. The nightly builds the installers of the apps in release preparation only (user decisions 731
// and 736), with the same inputs as the app's own release workflow.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { failedJobNames, verdict } from '../ci/release-verdict.mjs';
import { makeTempDir, PADDOCK } from './helpers.mjs';
import { conjuncts, expr, job, loadAction, loadWorkflow, needsOf, stepsOf, stepsUsing, withs } from './lib/workflow.mjs';

const read = (...p) => readFileSync(join(PADDOCK, ...p), 'utf8');
const APPS = ['dyno', 'spotter', 'pitcrew', 'pitwall'];
// The demos' installers are built by the nightly too (user decision 797), from their own release workflows (workflow_call), never on a landing.
const DEMOS = ['shell-demo', 'workbench-demo'];

test('built installers are a notice; a failed build fails; a cancelled run is not blamed', () => {
  assert.deepEqual(verdict({ app: 'dyno', event: 'workflow_dispatch', planRun: 'true', releaseResult: 'success' }).ok, true);
  assert.match(verdict({ app: 'dyno', event: 'push', releaseResult: 'success' }).line, /^installers: built \(dyno/);
  const failed = verdict({ app: 'dyno', event: 'push', releaseResult: 'failure' });
  assert.equal(failed.ok, false);
  assert.match(failed.line, /build FAILED/);
  assert.equal(verdict({ app: 'dyno', event: 'push', releaseResult: 'cancelled' }).ok, true);
});

test('a push the change does not reach may build nothing and says "installers: not built"', () => {
  const v = verdict({ app: 'spotter', event: 'push', ref: 'refs/heads/main', planRun: 'false', releaseResult: 'skipped' });
  assert.equal(v.ok, true);
  assert.equal(v.level, 'notice');
  assert.match(v.line, /^installers: not built \(spotter\): the change does not reach spotter/);
});

test('a nightly, a manual run and a tag that built nothing fail, whatever the plan said', () => {
  for (const [event, ref, why] of [['schedule', 'refs/heads/main', /nightly run builds them/], ['workflow_dispatch', 'refs/heads/x', /manual run builds them/], ['push', 'refs/tags/dyno-v1.0.0', /tag builds them/]]) {
    for (const planRun of event === 'schedule' ? ['true', ''] : ['true', 'false', '']) {
      const v = verdict({ app: 'dyno', event, ref, planRun, releaseResult: 'skipped' });
      assert.equal(v.ok, false, `${event} plan=${planRun}`);
      assert.match(v.line, /^installers: not built \(dyno\) although/);
      assert.match(v.line, why);
    }
  }
  assert.equal(verdict({ app: 'dyno', event: 'schedule', releaseResult: '' }).ok, false, 'a missing job is not a pass');
});

test('a nightly the change gate skipped (main and the image unchanged) says so and passes', () => {
  const v = verdict({ app: 'dyno', event: 'schedule', ref: 'refs/heads/main', planRun: 'false', releaseResult: 'skipped' });
  assert.deepEqual([v.ok, v.level], [true, 'notice']);
  assert.match(v.line, /^installers: not built \(dyno\): main and the toolchain image are unchanged/);
});

test('a tag whose gates failed names the failed gates and says the tag was not released', async () => {
  const v = verdict({ app: 'dyno', event: 'push', ref: 'refs/tags/dyno-v1.0.0', planRun: 'true', releaseResult: 'skipped', gatesResult: 'failure', failedGates: ['app dyno (windows-latest)', 'app dyno (ubuntu-latest, e2e-1)'] });
  assert.equal(v.ok, false);
  assert.equal(v.line, 'installers: not built (dyno): the gates were failure: app dyno (windows-latest), app dyno (ubuntu-latest, e2e-1), so the tag was not released');
  assert.match(verdict({ app: 'dyno', event: 'push', ref: 'refs/tags/dyno-v1', releaseResult: 'skipped', gatesResult: 'failure' }).line, /the gates were failure, so the tag/);
  const jobs = { jobs: [{ name: 'plan', conclusion: 'success' }, { name: 'app dyno (windows-latest)', conclusion: 'failure' }, { name: 'installers verdict', conclusion: null }, { name: 'bundle (macos-latest)', conclusion: 'success' }] };
  assert.deepEqual(await failedJobNames({ SERVER_URL: 'https://x', REPOSITORY: 'a/b', RUN_ID: '1', TOKEN: 't' }, async () => ({ ok: true, json: async () => jobs })), ['app dyno (windows-latest)']);
  assert.deepEqual(await failedJobNames({}, async () => { throw new Error('down'); }), [], 'an unreachable API still gives a verdict');
});

test('the verdict of every release workflow also gets the gates result, and none of them runs on a push to main', () => {
  for (const app of APPS) {
    const wf = loadWorkflow(`${app}-release.yml`);
    const verdictJob = job(wf, 'verdict');
    assert.deepEqual([...needsOf(verdictJob)].sort(), ['gates', 'installers', 'plan', 'release'], app);
    assert.equal(expr(verdictJob.if), 'always()', app);
    const [call, ...more] = stepsUsing(verdictJob, './.gitea/actions/release-verdict');
    assert.equal(more.length, 0, `${app}: one verdict step`);
    assert.equal(call.with.app, app);
    assert.equal(expr(call.with['plan-run']), 'needs.plan.outputs.run', app);
    assert.equal(expr(call.with['skip-reason']), "needs.plan.outputs.inactive == 'true' && 'inactive' || ''", `${app}: an inactive app is said`);
    assert.equal(expr(call.with['release-result']), "needs.release.result != 'skipped' && needs.release.result || needs.installers.result", app);
    assert.equal(expr(call.with['gates-result']), 'needs.gates.result', app);
    // A tag push only: the nightly builds the installers, and a scheduled run here skipped them.
    assert.ok(wf.on.push?.tags?.length > 0 && wf.on.push.branches === undefined, `${app}: a tag push only`);
    assert.equal(wf.on.schedule, undefined, `${app}: the nightly installers are nightly.yml's (a scheduled run here skipped them)`);
  }
});

test('a push the plan said to build, with no installers, is a warning that says the run proves nothing', () => {
  const v = verdict({ app: 'dyno', event: 'push', ref: 'refs/heads/main', planRun: 'true', releaseResult: 'skipped' });
  assert.deepEqual([v.ok, v.level], [true, 'warning']);
  assert.match(v.line, /proves nothing about the release path/);
});

/** Runs a workflow's shell snippet with bash and only `env` (and PATH); what it wrote to $GITHUB_OUTPUT (a file in a temporary folder of
 *  its own, removed after: in the CI container of run 10806 the same writes to /dev/stdout came back empty). */
function runSnippet(snippet, env) {
  const dir = makeTempDir('release-verdict-');
  try {
    const out = join(dir, 'output');
    const r = spawnSync('bash', ['-c', snippet], { encoding: 'utf8', env: { PATH: process.env.PATH, ...env, GITHUB_OUTPUT: out } });
    assert.equal(r.status, 0, r.stderr);
    return readFileSync(out, 'utf8').trim();
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const GATE_IF = "needs.installers-gate.outputs.run == 'true'";
const listed = (app) => `contains(fromJSON(needs.installers-gate.outputs.apps), '${app}')`;

/** Whether a nightly installer job's `if` runs it, given the gate's outputs: only the two conjuncts this file declares, anything else fails. */
function installerRuns(cond, { run, apps }) {
  return conjuncts(cond).every((c) => {
    if (c === GATE_IF) return run === 'true';
    const m = /^contains\(fromJSON\(needs\.installers-gate\.outputs\.apps\), '([a-z0-9-]+)'\)$/.exec(c);
    if (m) return JSON.parse(apps).includes(m[1]);
    throw new Error(`an installer job's condition this test does not model: ${c}`);
  });
}

/** The installers-gate's decision step, run with bash: its outputs for the gate job's list, the cache hit and the train skip. */
function gateDecides({ apps, hit = '', trainSkip = '' }) {
  const step = stepsOf(job(loadWorkflow('nightly.yml'), 'installers-gate')).find((st) => st.id === 'decide');
  const out = runSnippet(`${step.run}`, { APPS: apps, HIT: hit, TRAIN_SKIP: trainSkip });
  return Object.fromEntries(out.split('\n').filter((l) => /^(run|apps)=/.test(l)).map((l) => [l.slice(0, l.indexOf('=')), l.slice(l.indexOf('=') + 1)]));
}

test('the nightly builds the listed apps\' installers with the app\'s own release inputs and secrets, and its verdict needs them all', () => {
  const nightly = loadWorkflow('nightly.yml');
  for (const app of APPS) {
    const own = job(loadWorkflow(`${app}-release.yml`), 'installers');
    const mine = job(nightly, `installers-${app}`);
    assert.deepEqual(mine.with, own.with, `${app}: the nightly's inputs equal ${app}-release.yml's`);
    assert.deepEqual(mine.secrets, own.secrets, `${app}: the same secrets`);
    assert.deepEqual(needsOf(mine), ['installers-gate'], `${app}: only the gate, a job that always runs`);
    assert.deepEqual(conjuncts(mine.if), [GATE_IF, listed(app)], `${app}: skipped with the gate, and unless ${app} is in release preparation`);
  }
  const verdictJob = job(nightly, 'installers-verdict');
  for (const app of APPS) assert.ok(needsOf(verdictJob).includes(`installers-${app}`), `${app}: in the verdict's needs`);
  assert.equal(expr(verdictJob.if), 'always()');
  const calls = stepsUsing(verdictJob, './.gitea/actions/release-verdict');
  for (const app of APPS) {
    const call = calls.find((c) => c.with.app === app);
    assert.ok(call, `${app}: has a verdict step`);
    assert.equal(expr(call.with['plan-run']), 'needs.installers-gate.outputs.run', `${app}: the verdict knows the gate's answer`);
  }
  const gate = job(nightly, 'installers-gate');
  const key = JSON.stringify(gate);
  assert.ok(key.includes("nightly-installers-${{ github.sha }}-${{ hashFiles('ci-image/**', 'rust-toolchain*', '.nvmrc') }}-${{ needs.gate.outputs.installers_key }}"), 'the gate keys on the commit, the toolchain image, the pinned Rust and Node, and the list');
  const mark = job(nightly, 'installers-mark');
  assert.deepEqual([...needsOf(mark)].sort(), ['gate', 'installers-dyno', 'installers-gate', 'installers-pitcrew', 'installers-pitwall', 'installers-shell-demo', 'installers-spotter', 'installers-workbench-demo'], 'the marker is saved only after every build');
  assert.ok(JSON.stringify(mark).includes('needs.gate.outputs.installers_key'), 'the marker is keyed on the list too');
  const markIf = conjuncts(mark.if);
  for (const c of ["github.event_name == 'schedule'", '!cancelled()', "needs.installers-gate.result == 'success'", GATE_IF]) assert.ok(markIf.includes(c), `the mark needs ${c}`);
  assert.ok(!markIf.includes('success()'), 'success() is false with a skipped installer job of an app outside the list');
  for (const app of [...APPS, ...DEMOS]) assert.ok(markIf.includes(`(needs.installers-${app}.result == 'success' || !${listed(app)})`), `${app}: built, or not asked for`);
});

test('the nightly builds the demos\' bundles by calling their release workflows without the gates, and its verdict needs them', () => {
  const nightly = loadWorkflow('nightly.yml');
  const verdictJob = job(nightly, 'installers-verdict');
  const calls = stepsUsing(verdictJob, './.gitea/actions/release-verdict');
  for (const app of DEMOS) {
    const mine = job(nightly, `installers-${app}`);
    assert.equal(mine.uses, `./.gitea/workflows/${app}-release.yml`, app);
    assert.equal(mine.with.gates, 'false', `${app}: ci.yml's nightly run tests the demo; the call builds the bundles only`);
    assert.deepEqual(needsOf(mine), ['installers-gate'], app);
    // C100 cannot decide the gate's outputs in this job's own condition (a workflow only the nightly calls would be conditional): the call ends itself.
    assert.equal(expr(mine.if), "github.event_name == 'schedule' || github.event_name == 'workflow_dispatch'", app);
    assert.equal(expr(mine.with.skip), `needs.installers-gate.outputs.run != 'true' || !${listed(app)}`, `${app}: the call builds nothing unless the gate says run and the app is listed`);
    assert.ok(needsOf(verdictJob).includes(`installers-${app}`), `${app}: in the verdict's needs`);
    assert.ok(calls.find((c) => c.with.app === app), `${app}: has a verdict step`);
    // A call told to build nothing is a success (its keychain job passes), so the verdict reads the bundle jobs' own result, never the call's.
    const verdictCall = calls.find((c) => c.with.app === app);
    assert.equal(expr(verdictCall.with['release-result']), `needs.installers-${app}.outputs.built`, `${app}: the verdict reads the bundle result`);
    const callee0 = loadWorkflow(`${app}-release.yml`);
    // The keychain job also carries the result (one job, not two: the file names the registry's image once, C186), after the bundles.
    assert.equal(expr(callee0.on.workflow_call.outputs.built.value), 'jobs.keychain.outputs.result', app);
    assert.equal(expr(job(callee0, 'keychain').outputs.result), 'needs.bundle.result', app);
    assert.deepEqual(needsOf(job(callee0, 'keychain')), ['bundle'], `${app}: the result is read after the bundles`);
    assert.equal(expr(job(callee0, 'keychain').if), 'always()', `${app}: it runs for a skipped call too, to say so`);
    for (const st of stepsOf(job(callee0, 'keychain')).filter((st) => st.uses)) {
      assert.equal(expr(st.if), "inputs.skip != 'true'", `${app}: a call that builds nothing runs no keychain step (${st.uses})`);
    }
    const callee = loadWorkflow(`${app}-release.yml`);
    assert.ok(callee.on.workflow_call, `${app}: callable`);
    assert.ok(!JSON.stringify(callee.concurrency).includes('github.workflow'), `${app}: a named concurrency group, never the caller's`);
  }
});

test('the gate job reads the list through ./dev ci installers-plan, the register\'s one reader', () => {
  const gate = job(loadWorkflow('nightly.yml'), 'gate');
  assert.equal(expr(gate.outputs.installers_apps), 'steps.installers.outputs.apps');
  assert.equal(expr(gate.outputs.installers_key), 'steps.installers.outputs.key');
  const steps = stepsOf(gate);
  const at = steps.findIndex((st) => st.id === 'installers');
  assert.ok(at > steps.findIndex((st) => st.id === 'plan'), 'after the plan action, which makes ./dev ready');
  assert.match(steps[at].run, /apps=\$\(\.\/dev ci installers-plan --ref "\$GITHUB_REF"\)/);
  const keyOf = (apps) => runSnippet(`${steps[at].run.replace(/^apps=\$\(.*\)$/m, `apps='${apps}'`)}`, {}).split('\n').find((l) => l.startsWith('key='));
  assert.equal(keyOf('[]'), 'key=none');
  assert.equal(keyOf('["dyno","pitwall"]'), 'key=dyno+pitwall');
});

test('an empty release preparation list plans no installer job in the nightly and marks nothing', () => {
  const nightly = loadWorkflow('nightly.yml');
  for (const apps of ['[]', '']) {
    const out = gateDecides({ apps });
    assert.deepEqual(out, { apps: '[]', run: 'false' }, `APPS=${JSON.stringify(apps)}`);
    for (const app of APPS) assert.equal(installerRuns(job(nightly, `installers-${app}`).if, out), false, app);
    assert.ok(conjuncts(job(nightly, 'installers-mark').if).includes(GATE_IF), 'the mark needs run == true, which an empty list never gives');
  }
});

test('one app in release preparation plans only its installer job; a positive control for the empty list', () => {
  const nightly = loadWorkflow('nightly.yml');
  const out = gateDecides({ apps: '["pitwall"]' });
  assert.deepEqual(out, { apps: '["pitwall"]', run: 'true' });
  assert.deepEqual(APPS.filter((app) => installerRuns(job(nightly, `installers-${app}`).if, out)), ['pitwall']);
  // The marker and a train still skip the night for the listed app.
  assert.equal(gateDecides({ apps: '["pitwall"]', hit: 'true' }).run, 'false');
  assert.equal(gateDecides({ apps: '["pitwall"]', trainSkip: 'true' }).run, 'false');
});

test('an app outside release preparation reads "not built: not in release preparation", a notice; a tag is never excused', () => {
  const v = verdict({ app: 'dyno', event: 'schedule', ref: 'refs/heads/main', planRun: 'true', skipReason: 'not-preparing', releaseResult: 'skipped' });
  assert.deepEqual([v.ok, v.level, v.notMeasured], [true, 'notice', undefined]);
  assert.match(v.line, /^installers: not built \(dyno\): not in release preparation \(docs\/ci-rule54\.toml, user decision 731\)/);
  assert.equal(verdict({ app: 'dyno', event: 'schedule', planRun: 'false', skipReason: 'not-preparing', releaseResult: 'skipped' }).ok, true, 'an empty list');
  assert.equal(verdict({ app: 'dyno', event: 'push', ref: 'refs/tags/dyno-v1.2.0', planRun: 'true', skipReason: 'not-preparing', releaseResult: 'skipped' }).ok, false);
  // Positive control: the same night without the reason fails as "not built".
  assert.equal(verdict({ app: 'dyno', event: 'schedule', planRun: 'true', releaseResult: 'skipped' }).ok, false);
  const nightly = loadWorkflow('nightly.yml');
  for (const app of APPS) {
    const call = stepsUsing(job(nightly, 'installers-verdict'), './.gitea/actions/release-verdict').find((c) => c.with.app === app);
    assert.equal(expr(call.with['skip-reason']), `needs.installers-gate.result == 'success' && !contains(fromJSON(needs.installers-gate.outputs.apps || '[]'), '${app}') && 'not-preparing' || needs.gate.outputs.train_skip == 'true' && 'train' || ''`, app);
  }
});

test('debrief.yml builds its installers only on its tag, a bundles run or while Debrief is in release preparation', () => {
  const wf = loadWorkflow('debrief.yml');
  const plan = job(wf, 'plan');
  assert.equal(expr(plan.outputs.installers), 'steps.installers.outputs.build');
  const step = stepsOf(plan).find((st) => st.id === 'installers');
  assert.match(step.run, /apps=\$\(\.\/dev ci installers-plan --ref "\$GITHUB_REF"\)/);
  const build = (apps, bundles) => runSnippet(`${step.run.replace(/^apps=\$\(.*\)$/m, `apps='${apps}'`)}`, { BUNDLES: bundles }).split('\n').find((l) => l.startsWith('build='));
  assert.equal(build('[]', 'false'), 'build=false', 'not preparing: no installers on main or at night');
  assert.equal(build('["pitwall"]', 'false'), 'build=false', 'another app preparing');
  assert.equal(build('["debrief"]', 'false'), 'build=true', 'preparing, or its tag (installers-plan names it)');
  assert.equal(build('[]', 'true'), 'build=true', 'a manual run that asks');
  assert.ok(conjuncts(job(wf, 'bundle').if).includes("needs.plan.outputs.installers == 'true'"));
  const mark = conjuncts(job(wf, 'nightly-mark').if);
  assert.ok(!mark.includes('success()') && mark.includes('!cancelled()'), 'a skipped bundle job does not stop the green mark');
  assert.ok(mark.includes("(needs.bundle.result == 'success' || needs.plan.outputs.installers != 'true')"));
  for (const need of needsOf(job(wf, 'nightly-mark')).filter((n) => n !== 'bundle')) assert.ok(mark.includes(`needs.${need}.result == 'success'`), need);
});

test('a night ended early for a train in CI warns that it measured nothing, and the nightly passes that reason', () => {
  const v = verdict({ app: 'dyno', event: 'schedule', planRun: 'false', skipReason: 'train', releaseResult: 'skipped' });
  assert.equal(v.ok, true);
  assert.equal(v.level, 'warning');
  assert.match(v.line, /a train was in CI.*not measured, not green/);
  assert.match(verdict({ app: 'dyno', event: 'schedule', planRun: 'false', releaseResult: 'skipped' }).line, /unchanged since the last nightly/);
  const reasons = withs(loadWorkflow('nightly.yml')).filter((w) => w.with['skip-reason'] !== undefined);
  assert.equal(reasons.length, 6);
  for (const r of reasons) assert.ok(expr(r.with['skip-reason']).endsWith("|| needs.gate.outputs.train_skip == 'true' && 'train' || ''"), r.where);
});

test('an inactive app: a manual run is NOT MEASURED and fails as such (ER-33), a push only says so, a tag is never excused', () => {
  for (const event of ['workflow_dispatch', 'schedule']) {
    const v = verdict({ app: 'dyno', event, ref: 'refs/heads/main', planRun: 'false', skipReason: 'inactive', releaseResult: 'skipped' });
    assert.deepEqual([v.ok, v.level, v.notMeasured], [false, 'error', true], event);
    assert.match(v.line, /^installers: NOT MEASURED \(dyno\): dyno is inactive \(docs\/ci-active-apps\.toml/, event);
    assert.match(v.line, /no app job ran/, event);
  }
  const push = verdict({ app: 'dyno', event: 'push', ref: 'refs/heads/main', planRun: 'false', skipReason: 'inactive', releaseResult: 'skipped' });
  assert.deepEqual([push.ok, push.level], [true, 'notice']);
  assert.match(push.line, /dyno is inactive \(docs\/ci-active-apps\.toml/);
  // Positive controls: a measured run is not flagged, a manual run without the reason fails as "not built", a tag with it is not excused.
  assert.equal(verdict({ app: 'dyno', event: 'workflow_dispatch', planRun: 'true', releaseResult: 'success' }).notMeasured, undefined);
  const plain = verdict({ app: 'dyno', event: 'workflow_dispatch', planRun: 'false', releaseResult: 'skipped' });
  assert.equal(plain.ok, false);
  assert.equal(plain.notMeasured, undefined);
  assert.equal(verdict({ app: 'dyno', event: 'push', ref: 'refs/tags/dyno-v1.2.0', planRun: 'false', skipReason: 'inactive', releaseResult: 'skipped' }).ok, false);
});

test('release-verdict.mjs exits 6, the not-measured code, for an inactive app on a manual run and prints NOT MEASURED', () => {
  const r = spawnSync(process.execPath, [join(PADDOCK, 'conformance', 'ci', 'release-verdict.mjs')], {
    env: { PATH: process.env.PATH, APP: 'dyno', EVENT: 'workflow_dispatch', REF: 'refs/heads/x', PLAN_RUN: 'false', SKIP_REASON: 'inactive', RELEASE_RESULT: 'skipped' },
    encoding: 'utf8',
  });
  assert.equal(r.status, 6, r.stderr);
  assert.match(r.stdout, /::error::installers: NOT MEASURED \(dyno\)/);
});

test('the release-verdict action is documented and runs the script', () => {
  assert.ok(stepsOf(loadAction('release-verdict').runs).some((st) => /conformance\/ci\/release-verdict\.mjs/.test(st.run ?? '')));
  assert.match(read('.gitea', 'actions', 'README.md'), /\| `release-verdict` \|/);
});

test('a call that built nothing (the bundle jobs skipped) is never "built", whatever the call itself came to', () => {
  const skipped = verdict({ app: 'shell-demo', event: 'schedule', ref: 'refs/heads/main', planRun: 'false', releaseResult: 'skipped' });
  assert.doesNotMatch(skipped.line, /installers: built/);
  assert.equal(skipped.ok, true);
  const notListed = verdict({ app: 'shell-demo', event: 'schedule', ref: 'refs/heads/main', planRun: 'true', skipReason: 'not-preparing', releaseResult: 'skipped' });
  assert.match(notListed.line, /not in release preparation/);
  // Control: the call's own success is what the old wiring read, and it said built.
  assert.match(verdict({ app: 'shell-demo', event: 'schedule', releaseResult: 'success' }).line, /^installers: built/);
});
