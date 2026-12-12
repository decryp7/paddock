import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { copyFileSync, mkdtempSync, rmSync, symlinkSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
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
  const t = { parent: { project: () => ({ name: 'gallery' }) }, titlePath: () => ['', 'gallery', 'spec.ts', 'v'] };
  r.onTestEnd(t, { status: 'failed', retry: 0, steps: [shot('a.png', 'differ')], error: { message: 'differ\nmore' } });
  // The retry is its own record (decision 365): the first try stays red, never replaced by the try that passed.
  r.onTestEnd(t, { status: 'passed', retry: 1, steps: [shot('a.png')] });
  assert.deepEqual(r.record, {
    updateSnapshots: 'none',
    projects: [{ name: 'gallery', ignoreSnapshots: false }, { name: 'other', ignoreSnapshots: true }],
    tests: [
      {
        title: 'gallery › spec.ts › v',
        project: 'gallery',
        outcome: 'unexpected',
        error: 'differ',
        comparisons: [{ title: 'Expect "soft toHaveScreenshot(a.png)"', error: 'differ' }],
      },
      { title: 'gallery › spec.ts › v [retry 1]', project: 'gallery', outcome: 'expected', comparisons: [{ title: 'Expect "soft toHaveScreenshot(a.png)"' }] },
    ],
    errors: [],
  });
  assert.equal(judgeGoldenRun(r.record).exit, 1, 'a red first try fails the run even when the retry passed');
});

test('round 12 P1-1: each repeat of a golden test is its own record, so a picture that differs on one repeat fails the run', () => {
  const r = new GoldenReporter({});
  r.onBegin({ updateSnapshots: 'none', projects: [{ name: 'gallery', ignoreSnapshots: false }] });
  const t = { parent: { project: () => ({ name: 'gallery' }) }, titlePath: () => ['', 'gallery', 'spec.ts', 'v'], repeatEachIndex: 0 };
  // Decision 365: the first repeat fails and the second passes: the run is red, whatever order they are reported in.
  r.onTestEnd(t, { status: 'failed', retry: 0, steps: [shot('a.png', 'differ')], error: { message: 'differ' } });
  r.onTestEnd({ ...t, repeatEachIndex: 1 }, { status: 'passed', retry: 0, steps: [shot('a.png')] });
  assert.deepEqual(
    r.record.tests.map((x) => [x.title, x.outcome]),
    [
      ['gallery › spec.ts › v', 'unexpected'],
      ['gallery › spec.ts › v [repeat 2]', 'expected'],
    ],
  );
  const v = judgeGoldenRun(r.record);
  assert.equal(v.exit, 1);
  assert.equal(v.compared, 2);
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
  assert.deepEqual(pw, ['playwright', 'test', 'e2e/chart-marks.spec.ts', '--project=gallery', '--update-snapshots=none', '--retries=0', '--repeat-each=2', '--grep', 'matches its reviewed golden', '--reporter=line,/r/golden-reporter.ts']);
});

test('decision 355: the run states its retries (none: a picture that passes only on a retry is not exact) and refuses the caller\'s', () => {
  for (const a of ['--retries=2', '--retries'])
    assert.match(refusedArgument(['e2e/chart-marks.spec.ts', a]) ?? '', new RegExp(`refuses "${a}"`));
  assert.ok(goldenRunArgs([], '/r').includes('--retries=0'));
});

test('round 12 P1-1: every golden is drawn and compared twice in one run (bit-stable on its OS) and the caller cannot change that', () => {
  for (const a of ['--repeat-each=1', '--repeat-each'])
    assert.match(refusedArgument(['e2e/chart-marks.spec.ts', a]) ?? '', new RegExp(`refuses "${a}"`));
  assert.ok(goldenRunArgs([], '/r').includes('--repeat-each=2'));
});

test('round 12 P2-1: the run refuses through a path with a space and through a symlink, never a silent exit 0', () => {
  const src = fileURLToPath(new URL('./golden-run.ts', import.meta.url));
  const dir = mkdtempSync(join(tmpdir(), 'golden run '));
  try {
    const copy = join(dir, 'golden-run.ts');
    copyFileSync(src, copy);
    const link = join(dir, 'link');
    symlinkSync(dirname(src), link, 'dir');
    for (const script of [copy, join(link, 'golden-run.ts')]) {
      const r = spawnSync(process.execPath, ['--disable-warning=MODULE_TYPELESS_PACKAGE_JSON', script, '--ignore-snapshots'], { encoding: 'utf8' });
      assert.equal(r.status, 6, `${script}: exit ${r.status}, ${r.stderr}`);
      assert.match(r.stderr, /golden-run refuses "--ignore-snapshots"/, script);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
