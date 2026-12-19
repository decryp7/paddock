// The first-paint budgets (Paddock rule 35) have one source: `windowWeight` in apps/debrief/paddock.conformance.json, read by
// `paddock-conformance window-weight`. CI's step and the npm scripts name no number and no window, so a budget cannot differ between
// the file, CI and a developer's run (ER-22, ER-42). The pre-push row (decision 416) reads the same file through the same command.
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { parseJobs, parseSteps } from '../../../../conformance/src/util/workflows.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const debrief = join(here, '..', '..');
const read = (...p) => readFileSync(join(debrief, ...p), 'utf8');

/** The lines of `text` that carry a budget number or a window name to the measuring command, or the retired local script. */
export function budgetLiterals(text) {
  return text.split('\n').filter((l) => /window-weight\.mjs/.test(l) || (/window-weight/.test(l) && /--max\b/.test(l)));
}

/** The commands of the steps (and npm scripts) that run the first-paint measurement. */
const measuring = (texts) => texts.filter((t) => /window-weight/.test(t));

test('the budgets are declared once: main and About have a number, the pop-out window is reported and not budgeted yet', () => {
  const { windowWeight } = JSON.parse(read('paddock.conformance.json'));
  const w = windowWeight.windows;
  for (const kind of ['main', 'about']) assert.ok(Number.isInteger(w[kind]?.maxKb) && w[kind].maxKb > 0, `${kind} has a maxKb`);
  assert.ok('popout' in w, 'the pop-out window is still measured and printed');
  assert.equal(w.popout.maxKb, undefined, 'no number without a measurement recorded in docs/performance.md (ER-12)');
});

test('the frontend job measures through the conformance command and names no number', () => {
  const text = read('..', '..', '.gitea', 'workflows', 'debrief.yml');
  const job = parseJobs(text).find((j) => j.id === 'frontend');
  assert.ok(job, 'the frontend job');
  const runs = measuring(parseSteps(job.text).map((s) => s.run ?? ''));
  assert.equal(runs.length, 1, 'one step measures');
  assert.match(runs[0], /paddock-conformance\.mjs window-weight --app debrief --root \.\./);
  assert.deepEqual(budgetLiterals(text), [], 'debrief.yml carries no --max and no window-weight.mjs');
});

test('the npm scripts measure through the same command and name no number', () => {
  const scripts = JSON.parse(read('app', 'package.json')).scripts;
  for (const name of ['check:window-weight', 'check:dialog-weight']) {
    assert.match(scripts[name], /paddock-conformance\.mjs window-weight --app debrief --root \.\./, name);
    assert.deepEqual(budgetLiterals(scripts[name]), [], name);
  }
  assert.match(scripts['check:dialog-weight'], /window-weight [^&]*about/, 'the dialog script measures the About window');
});

test('the local copy of the measurer is gone: conformance/src/window-weight is the one implementation', () => {
  assert.equal(existsSync(join(here, 'window-weight.mjs')), false);
  assert.ok(existsSync(join(debrief, '..', '..', 'conformance', 'src', 'window-weight', 'measure.mjs')));
});

test('positive control: the detector sees a literal budget and the retired script', () => {
  assert.equal(budgetLiterals('        run: node scripts/window-weight.mjs main --max 1355').length, 1);
  assert.equal(budgetLiterals('node conformance/bin/paddock-conformance.mjs window-weight --app debrief --max 1355').length, 1);
  assert.equal(budgetLiterals('node conformance/bin/paddock-conformance.mjs window-weight --app debrief --root ..').length, 0);
});
