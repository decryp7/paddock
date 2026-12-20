import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { main } from '../src/cli.mjs';
import { formatMarkdown } from '../src/report.mjs';
import { runChecks } from '../src/runner.mjs';
import { parseJobs, parseSteps } from '../src/util/workflows.mjs';
import { applyWaivers, parseWaivers } from '../src/util/waivers.mjs';
import { parseContract, pathMatches } from '../src/util/fs.mjs';
import { gateWorkflow } from '../ci/request-tag.mjs';
import { contractText } from '../src/derived-lists.mjs';
import { makeApp, STAND_IN } from './helpers.mjs';

const WF = `name: x
on: push
jobs:
  test:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - name: Tests
        env:
          A: "1"
        run: |
          cargo test
          echo done
  bundle:
    needs: [test]
    steps:
      - run: echo b
  release:
    needs:
      - test
      - bundle
    steps:
      - name: Publish
        run: node scripts/release/publish.mjs
`;

test('workflow reader: jobs with needs in all three spellings, steps with env and run blocks', () => {
  const jobs = parseJobs(WF);
  assert.deepEqual(jobs.map((j) => [j.id, j.needs]), [['test', []], ['bundle', ['test']], ['release', ['test', 'bundle']]]);
  const steps = parseSteps(WF);
  assert.equal(steps.length, 4);
  assert.equal(steps[0].uses, 'actions/checkout@v4');
  assert.deepEqual(steps[1].env, { A: '"1"' });
  assert.equal(steps[1].run, 'cargo test\necho done');
  assert.equal(steps[1].line, 8);
});

test('waivers: parse, match by prefix, suppress a finding', () => {
  const { waivers, problems } = parseWaivers('# c\n[[waiver]]\ncheck = "C16"\npath = "app/mock/*"\nreason = "parser registry"\n');
  assert.deepEqual(problems, []);
  const finding = { check: 'C16', severity: 'error', file: 'app/mock/a.ts', message: 'm' };
  const r = applyWaivers({ findings: [finding, { ...finding, file: 'app/other.ts' }], waivers, pathMatches });
  assert.equal(r.waived.length, 1);
  assert.equal(r.waived[0].waiver.reason, 'parser registry');
  assert.equal(r.findings.length, 1);
  assert.equal(pathMatches('a/*', 'a/b/c'), true);
  assert.equal(pathMatches('a/b', 'a/bc'), false);
});

test('waivers: a waiver with a date fails the build and waives nothing (user decision 526); a missing reason fails too', () => {
  const finding = { check: 'C16', severity: 'error', file: 'a.ts', message: 'm' };
  const old = parseWaivers('[[waiver]]\ncheck = "C16"\npath = "a.ts"\nreason = "later"\nexpires = "2099-01-01"\n');
  const r = applyWaivers({ findings: [finding], ...old, pathMatches });
  assert.deepEqual(r.findings.map((f) => f.check).sort(), ['C16', 'W002']);
  assert.equal(r.waived.length, 0);
  const noReason = parseWaivers('[[waiver]]\ncheck = "C16"\npath = "a.ts"\nreason = ""\n');
  assert.deepEqual(applyWaivers({ findings: [finding], ...noReason, pathMatches }).findings.map((f) => f.check).sort(), ['C16', 'W002']);
  const junk = parseWaivers('check = "C16"\n');
  assert.equal(applyWaivers({ findings: [], ...junk, pathMatches }).findings[0].check, 'W002');
});

const app = {
  'app/src-tauri/tauri.conf.json': JSON.stringify({ version: '1.0.0' }),
  'app/src/a.spec.ts': "expect(FLAGGED).toBe('1.0.0');\n",
};
const registry = [STAND_IN];

test('runner: a waiver in the app removes the finding; one that still has a date brings it back with W002', async () => {
  const live = makeApp({ ...app, 'paddock.waivers.toml': '[[waiver]]\ncheck = "C998"\npath = "app/src/*"\nreason = "known"\n' });
  const r = await runChecks({ root: live, app: 'demo', only: ['C998'], registry });
  assert.equal(r.errors, 0);
  assert.equal(r.waived.length, 1);
  const dead = makeApp({ ...app, 'paddock.waivers.toml': '[[waiver]]\ncheck = "C998"\npath = "app/src/*"\nreason = "known"\nexpires = "2099-01-01"\n' });
  const d = await runChecks({ root: dead, app: 'demo', only: ['C998'], registry });
  assert.deepEqual(d.findings.map((f) => f.check).sort(), ['C998', 'W002']);
});

test('runner: a check that throws is an error finding, unknown ids are refused, the app name is required', async () => {
  const boom = { id: 'C00', title: 't', rule: 1, run() { throw new Error('kaput'); } };
  const r = await runChecks({ root: makeApp({ 'a': 'x' }), app: 'demo', registry: [boom] });
  assert.match(r.findings[0].message, /the check crashed: kaput/);
  await assert.rejects(runChecks({ root: makeApp({ a: 'x' }), app: 'demo', only: ['C77'] }), /unknown check: C77 .*\.\/dev conformance --only/);
  await assert.rejects(runChecks({ root: makeApp({ a: 'x' }) }), /app name is needed/);
});

test('runner: a crash or an incomplete result is never waived, even by a path "*" waiver (ER-33, ADR 0089 D8)', async () => {
  const waiver = '[[waiver]]\ncheck = "C00"\npath = "*"\nreason = "plant"\n';
  const root = makeApp({ a: 'x', 'paddock.waivers.toml': waiver });
  const boom = { id: 'C00', title: 't', rule: 1, run() { throw new Error('kaput'); } };
  const half = { id: 'C00', title: 't', rule: 1, run() { return undefined; } };
  for (const [label, check] of [['crash', boom], ['incomplete', half]]) {
    const r = await runChecks({ root, app: 'demo', registry: [check] });
    const hit = r.findings.find((f) => f.check === 'C00');
    assert.ok(hit, `${label}: the finding survives the waiver`);
    assert.equal(hit.unwaivable, true, label);
    assert.equal(r.waived.length, 0, label);
    assert.ok(r.errors >= 1, label);
  }
});

test('report: markdown table with the fix, and the passed form', async () => {
  const r = await runChecks({ root: makeApp(app), app: 'demo', only: ['C998'], registry });
  const md = formatMarkdown(r);
  assert.match(md, /^## Conformance: demo/);
  assert.match(md, /\| error \| C998 \| 1 \| `app\/src\/a\.spec\.ts:1` \|/);
  assert.match(formatMarkdown({ app: 'x', checks: ['C06'], findings: [], waived: [], errors: 0, warnings: 0 }), /All checks passed/);
});

test('cli: exit status, json, out file, job summary file, only, list, usage', async () => {
  const root = makeApp(app);
  const out = join(root, 'conformance.json');
  const summaryEnv = join(root, 'step-summary.md');
  writeFileSync(summaryEnv, '');
  const lines = [];
  const io = { log: (l) => lines.push(l), err: (l) => lines.push(l), env: { GITHUB_STEP_SUMMARY: summaryEnv }, registry };
  assert.equal(await main(['--app', 'demo', '--root', root, '--only', 'c998', '--json', '--out', out], io), 1);
  assert.equal(JSON.parse(readFileSync(out, 'utf8')).errors, 1);
  assert.match(readFileSync(summaryEnv, 'utf8'), /Conformance: demo/);
  assert.equal(JSON.parse(lines[0]).app, 'demo');
  const clean = makeApp({ 'app/src-tauri/tauri.conf.json': JSON.stringify({ version: '1.0.0' }) });
  assert.equal(await main(['--app', 'demo', '--root', clean, '--only', 'C998'], io), 0);
  assert.equal(await main(['list'], io), 0);
  assert.equal(await main([], io), 2);
  assert.equal(await main(['--bogus'], io), 2);
  assert.equal(await main(['--app', 'demo', '--only', 'C77', '--root', clean], io), 2);
  assert.equal(await main(['run', 'echo'], io), 2);
});

// The Rust readers are held to the same file and the same cases: tools/paddock-dev/tests/it/contracts.rs.
test('a contract that holds a key twice is refused with the file, the key and the line, and so do its readers', () => {
  const old = readFileSync(join(import.meta.dirname, 'fixtures/contract-key-twice.json'), 'utf8');
  assert.throws(() => parseContract('apps/dyno/paddock.ci.json', old), /apps\/dyno\/paddock\.ci\.json.*line 40.*"rustChecks".*line 22/);
  assert.throws(() => contractText(old, []), /conformance\/paddock\.ci\.json.*line 40/);
  // A tag request reads the commit to tag, and the commits of 2026-11-09 to 2026-12-20 hold this file: it answers.
  assert.equal(gateWorkflow('dyno', () => old), 'ci.yml');

  const { refused, accepted, invalid } = JSON.parse(readFileSync(join(import.meta.dirname, '../contract-key-cases.json'), 'utf8'));
  for (const [name, list] of Object.entries({ refused, accepted, invalid })) assert.ok(list.length > 0, name);
  for (const { text, key, line, first } of refused) {
    const says = `line ${line}: the key ${key} is already on line ${first} of the same object`;
    assert.throws(() => parseContract('c.json', text), (e) => e.message.startsWith('c.json is refused: ') && e.message.includes(says), text);
  }
  for (const text of accepted) assert.deepEqual(parseContract('c.json', text), JSON.parse(text), text);
  for (const text of invalid) assert.throws(() => parseContract('c.json', text), SyntaxError, text);
});
