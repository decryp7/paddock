// Mutation testing runs once a night, not after each landing (user decision 432, 2026-12-16, the foundation phase).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { loadWorkflow } from './lib/workflow.mjs';

const on = (wf) => wf.on ?? wf.true;

test('mutants.yml has a nightly schedule after the nightly window and no push trigger, and still yields to trains', () => {
  const wf = loadWorkflow('mutants.yml');
  assert.equal(on(wf).push, undefined, 'no run per landing');
  assert.ok(on(wf).workflow_dispatch, 'a manual run stays');
  const crons = (on(wf).schedule ?? []).map((s) => s.cron);
  assert.equal(crons.length, 1);
  // 22:33 UTC is 06:33 UTC+8: after the quiet window of the nightly (04:30 to 06:30 local).
  const [minute, hour] = crons[0].split(' ').map(Number);
  assert.ok(hour * 60 + minute > 22 * 60 + 30 || hour < 22, `${crons[0]} starts after 06:30 UTC+8 (22:30 UTC)`);
  const text = JSON.stringify(wf);
  assert.match(text, /schedule-skip --any-event --workflow mutants\.yml/, 'the yield-to-trains guard stays');
});
