import assert from 'node:assert/strict';
import { test } from 'node:test';
import GoldenReporter, { screenshotSteps, type GoldenRecord, type RecordedTest, type StepLike } from './golden-reporter.ts';
import { goldenRunArgs, judgeGoldenRun, refusedArgument } from './golden-run.ts';

const step = (title: string, error?: string, steps: StepLike[] = [], category = 'expect'): StepLike => ({ category, title, steps, ...(error ? { error: { message: error } } : {}) });
const shot = (name: string, error?: string) => step(`Expect "soft toHaveScreenshot(${name})"`, error);
const passed = (n: number, project = 'gallery'): RecordedTest => ({
  title: `view ${n}: every chart matches its reviewed golden`,
  project,
  outcome: 'expected',
  comparisons: Array.from({ length: n }, (_, i) => ({ title: `Expect "soft toHaveScreenshot(c-${i}.png)"` })),
});
const record = (tests: RecordedTest[], o: Partial<GoldenRecord> = {}): GoldenRecord => ({ updateSnapshots: 'none', projects: [{ name: 'gallery', ignoreSnapshots: false }], tests, errors: [], ...o });

test('decision 350: the reporter reads every toHaveScreenshot step Playwright ran, at any depth, and nothing else', () => {
  const steps = [
    step('Before Hooks', undefined, [], 'hook'),
    shot('a.png'),
    step('open the view', undefined, [shot('b.png', 'Screenshot comparison failed:\n  12 pixels differ')], 'test.step'),
    step('Expect "toHaveScreenshot(c.png)"'),
    step('Expect "toBe"'),
    // A step of another category with the same title is not a comparison.
    step('Expect "toHaveScreenshot(d.png)"', undefined, [], 'test.step'),
  ];
  assert.deepEqual(screenshotSteps(steps), [
    { title: 'Expect "soft toHaveScreenshot(a.png)"' },
    { title: 'Expect "soft toHaveScreenshot(b.png)"', error: 'Screenshot comparison failed:' },
    { title: 'Expect "toHaveScreenshot(c.png)"' },
  ]);
  const r = new GoldenReporter({});
  r.onBegin({ updateSnapshots: 'none', projects: [{ name: 'gallery', ignoreSnapshots: false }, { name: 'other', ignoreSnapshots: true }] });
  const t = { parent: { project: () => ({ name: 'gallery' }) }, titlePath: () => ['', 'gallery', 'spec.ts', 'v'], outcome: () => 'unexpected' };
  r.onTestEnd(t, { steps: [shot('a.png', 'differ')], error: { message: 'differ\nmore' } });
  // The retry replaces the first try.
  r.onTestEnd({ ...t, outcome: () => 'flaky' }, { steps: [shot('a.png')] });
  assert.deepEqual(r.record, {
    updateSnapshots: 'none',
    projects: [{ name: 'gallery', ignoreSnapshots: false }, { name: 'other', ignoreSnapshots: true }],
    tests: [{ title: 'gallery › spec.ts › v', project: 'gallery', outcome: 'flaky', comparisons: [{ title: 'Expect "soft toHaveScreenshot(a.png)"' }] }],
    errors: [],
  });
});

test('decision 350: the golden run passes only on comparisons Playwright ran, with snapshots neither updated nor ignored', () => {
  const ok = judgeGoldenRun(record([passed(9), passed(9), { title: 'x', project: 'gallery', outcome: 'skipped', comparisons: [] }]));
  assert.deepEqual([ok.exit, ok.compared, ok.passed, ok.skipped], [0, 18, 2, 1]);
  assert.match(ok.line, /18 pictures compared/);
  const red = judgeGoldenRun(record([passed(3), { ...passed(2), outcome: 'unexpected', error: 'Screenshot comparison failed', comparisons: [{ title: 'Expect "toHaveScreenshot(a.png)"', error: 'differ' }, { title: 'Expect "toHaveScreenshot(b.png)"' }] }]));
  assert.deepEqual([red.exit, red.compared, red.failed], [1, 5, 1]);
  assert.match(red.failures.join('\n'), /Screenshot comparison failed/);
});

/**
 * The hand mutants of the golden run (decision 350): each is a way a run that compared no picture was reported green (round 11 P2-3,
 * round 10 P2-7), or a way to make it so. Every one must be red: exit 1 or 6, never 0.
 */
const RUN_MUTANTS: { name: string; record: GoldenRecord; exit: 1 | 6; why: RegExp }[] = [
  { name: 'every golden test skipped (round 10 P2-7)', record: record([{ title: 'v', project: 'gallery', outcome: 'skipped', comparisons: [] }]), exit: 6, why: /NOT MEASURED: 0 pictures compared/ },
  { name: 'tests passed but ran no toHaveScreenshot (a self-reported count, round 11 P2-3)', record: record([{ title: 'v', project: 'gallery', outcome: 'expected', comparisons: [] }]), exit: 6, why: /NOT MEASURED: 0 pictures compared/ },
  { name: 'ignoreSnapshots in the config: every comparison is a no-op that passes', record: record([passed(9)], { projects: [{ name: 'gallery', ignoreSnapshots: true }] }), exit: 6, why: /ignoreSnapshots.*gallery/ },
  { name: '--update-snapshots / updateSnapshots: all rewrites the goldens', record: record([passed(9)], { updateSnapshots: 'all' }), exit: 6, why: /updateSnapshots is "all"/ },
  { name: 'updateSnapshots: changed', record: record([passed(9)], { updateSnapshots: 'changed' }), exit: 6, why: /updateSnapshots is "changed"/ },
  { name: 'updateSnapshots: missing writes a golden that is not there', record: record([passed(9)], { updateSnapshots: 'missing' }), exit: 6, why: /updateSnapshots is "missing"/ },
  { name: 'the reporter never began (no settings read)', record: record([passed(9)], { updateSnapshots: 'unknown' }), exit: 6, why: /updateSnapshots is "unknown"/ },
  { name: 'a config error outside every test', record: record([passed(9)], { errors: ['Error: no config'] }), exit: 1, why: /run: Error: no config/ },
  { name: 'a comparison failed but the test was marked flaky', record: record([{ ...passed(1), outcome: 'flaky', comparisons: [{ title: 'Expect "toHaveScreenshot(a.png)"', error: 'differ' }] }]), exit: 1, why: /a\.png.*differ/ },
];

for (const m of RUN_MUTANTS)
  test(`decision 350 hand mutant, the run is red: ${m.name}`, () => {
    const v = judgeGoldenRun(m.record);
    assert.equal(v.exit, m.exit, v.line);
    assert.match(`${v.line}\n${v.failures.join('\n')}`, m.why);
  });

/** The command lines that bypass the comparison (round 11 P2-3): refused before Playwright starts. */
const ARG_MUTANTS: string[][] = [
  ['e2e/chart-marks.spec.ts', '--update-snapshots'],
  ['e2e/chart-marks.spec.ts', '--update-snapshots=all'],
  ['e2e/chart-marks.spec.ts', '--update-snapshots', 'changed'],
  ['e2e/chart-marks.spec.ts', '-u'],
  ['--ignore-snapshots', 'e2e/chart-marks.spec.ts'],
  // A reporter of the caller's replaces the one the run reads.
  ['e2e/chart-marks.spec.ts', '--reporter=dot'],
  ['e2e/chart-marks.spec.ts', '--reporter', 'dot'],
  // A grep of the caller's replaces the one that picks the golden tests.
  ['e2e/chart-marks.spec.ts', '--grep', 'layout'],
  ['e2e/chart-marks.spec.ts', '-g', 'layout'],
  ['e2e/chart-marks.spec.ts', '--list'],
];

for (const args of ARG_MUTANTS)
  test(`decision 350 hand mutant, refused: golden-run ${args.join(' ')}`, () => {
    assert.match(refusedArgument(args) ?? '', /golden-run refuses/);
  });

test('decision 350: the run forces comparison on and its own reporter, after the caller\'s arguments', () => {
  assert.equal(refusedArgument(['--', 'e2e/chart-marks.spec.ts', '--project=gallery', '--workers=2']), null);
  const pw = goldenRunArgs(['--', 'e2e/chart-marks.spec.ts', '--project=gallery'], '/r/golden-reporter.ts');
  assert.deepEqual(pw, ['playwright', 'test', 'e2e/chart-marks.spec.ts', '--project=gallery', '--update-snapshots=none', '--grep', 'matches its reviewed golden', '--reporter=line,/r/golden-reporter.ts']);
});
