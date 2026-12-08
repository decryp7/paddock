import assert from 'node:assert/strict';
import { test } from 'node:test';
import { MIN_BAR_PX as UI_MIN_BAR_PX, STACK_GAP_PX as UI_STACK_GAP_PX, stackGapFits, stackMinSegmentPx } from '../../paddock-ui/chart/src/stack.ts';
import {
  controlCue,
  EXEMPTIONS,
  gapFits,
  gapFitsTall,
  goldenSlug,
  goldensSkipReason,
  LAYOUT_CONTROLS,
  layoutProblems,
  MIN_BAR_PX,
  STACK_GAP_PX,
  type ChartLayout,
  type LaidBar,
} from './chart-checks.ts';

/**
 * A segment as `chartLayout` reports it, in CSS px: `ring` is a gapped segment drawn with its 1 px surface border (the gap), `edge` a
 * segment drawn with a border of its own colour (no ring). `value` is the stack's top through the axis, set on the top segment.
 */
function bar(o: Partial<LaidBar> & { x: number; y: number; w: number; h: number; ring?: boolean; edge?: number }): LaidBar {
  const ring = o.ring ?? false;
  return {
    series: o.series ?? 0,
    seriesName: o.seriesName ?? `s${o.series ?? 0}`,
    grid: 0,
    stack: o.stack === undefined ? 's' : o.stack,
    index: o.index ?? 0,
    x: o.x,
    y: o.y,
    width: o.w,
    height: o.h,
    border: ring ? STACK_GAP_PX : 0,
    drawnBorder: ring ? STACK_GAP_PX : (o.edge ?? 0),
    valueHeight: o.valueHeight ?? o.h,
    valueY: o.valueY,
    layoutWidth: o.layoutWidth ?? o.w,
    clipped: o.clipped,
  };
}

const chart = (bars: LaidBar[], dpr = 1, extra: Partial<ChartLayout> = {}): ChartLayout => ({ name: 'fixture', dpr, bars, expected: bars.length, barSeries: 1, horizontal: 0, ...extra });
const problems = (c: ChartLayout) => layoutProblems(c).problems;

/** A good gapped stack of two at `dpr`: the lower from 30 to 50, the upper from 20 to 30, its ring above its value (crispStacks' lift). */
const goodStack = (_dpr: number) => [bar({ series: 1, x: 5, y: 30, w: 10, h: 20, ring: true }), bar({ series: 2, x: 5, y: 19, w: 10, h: 11, ring: true, valueY: 20, valueHeight: 10 })];

test("the registered copies agree with paddock-ui (stack-gap-fits in docs/known-copies.toml)", () => {
  for (const dpr of [1, 1.25, 1.5, 2, 3]) for (let w = 0; w <= 8; w += 0.125) assert.equal(gapFits(w, dpr), stackGapFits(w, dpr), `${w} at ${dpr}`);
  for (const lw of [1, 2]) for (const dpr of [1, 1.25, 1.5, 2, 3]) for (let h = 0; h <= 10; h += 0.125) assert.equal(gapFitsTall(h, dpr, lw), h >= stackMinSegmentPx(lw, dpr) - 1e-9, `${h} at ${dpr}, ${lw}`);
  assert.equal(MIN_BAR_PX, UI_MIN_BAR_PX);
  assert.equal(STACK_GAP_PX, UI_STACK_GAP_PX);
});

for (const dpr of [1, 2]) {
  test(`a good gapped stack passes, every bar read (ratio ${dpr})`, () => {
    const r = layoutProblems(chart(goodStack(dpr), dpr));
    assert.deepEqual(r.problems, []);
    assert.equal(r.measured, 2);
    assert.equal(r.gapJoins, 1);
  });

  test(`a join with no ring and no space fails; a ring on either side, or 1 px between two edged segments, passes (ratio ${dpr})`, () => {
    const touching = [bar({ series: 1, x: 5, y: 30, w: 10, h: 20 }), bar({ series: 2, x: 5, y: 20, w: 10, h: 10, valueY: 20 })];
    assert.match(problems(chart(touching, dpr)).join('\n'), /s2 #0 on s1 #0: they touch with no gap drawn/);
    const ringBelow = [bar({ series: 1, x: 5, y: 30, w: 10, h: 20, ring: true }), bar({ series: 2, x: 5, y: 20, w: 10, h: 10, valueY: 20 })];
    assert.deepEqual(problems(chart(ringBelow, dpr)).filter((p) => /touch/.test(p)), []); // message-filter: this check's own fixture
    const edgedApart = [bar({ series: 1, x: 5, y: 30, w: 10, h: 20, edge: 1 }), bar({ series: 2, x: 5, y: 20, w: 10, h: 9, edge: 1, valueY: 20 })];
    assert.deepEqual(problems(chart(edgedApart, dpr)), []);
    const edgedTouching = [bar({ series: 1, x: 5, y: 30, w: 10, h: 20, edge: 1 }), bar({ series: 2, x: 5, y: 20, w: 10, h: 10, edge: 1, valueY: 20 })];
    assert.match(problems(chart(edgedTouching, dpr)).join('\n'), /touch with no gap drawn/);
  });

  test(`a join of a short segment or a thin stack is left out with its decision, never a pass (ratio ${dpr})`, () => {
    const short = [bar({ series: 1, x: 5, y: 30, w: 10, h: 20 }), bar({ series: 2, x: 5, y: 28, w: 10, h: 2, valueY: 28 })];
    const r = layoutProblems(chart(short, dpr));
    assert.deepEqual(r.problems, []);
    assert.deepEqual(r.exempt.map((e) => e.decision), [276]);
    assert.equal(r.gapJoins, 0);
    const thin = [bar({ series: 1, x: 5, y: 30, w: 4, h: 20 }), bar({ series: 2, x: 5, y: 20, w: 4, h: 10, valueY: 20 })];
    // 4 px keeps the gap at a ratio of 2 (3 device px of fill), not at 1.
    assert.deepEqual(layoutProblems(chart(thin, dpr)).exempt.map((e) => e.decision), dpr === 1 ? [269] : []);
    for (const e of [...r.exempt]) assert.ok(EXEMPTIONS[e.decision], `decision ${e.decision} is a known exemption`);
  });

  test(`rule NEW-stack-top-true: a top drawn from its value passes; a fill a border below it, or raised above it, fails (ratio ${dpr})`, () => {
    // The fill a border low: the ring inside the top (no lift), 1 CSS px = `dpr` device px under the value.
    const low = [bar({ series: 1, x: 5, y: 30, w: 10, h: 20, ring: true }), bar({ series: 2, x: 5, y: 20, w: 10, h: 10, ring: true, valueY: 20 })];
    const lowProblems = problems(chart(low, dpr)).join('\n');
    if (dpr === 2) assert.match(lowProblems, /s2 #0: its drawn top is 1\.0 px from its value/);
    else assert.doesNotMatch(lowProblems, /drawn top/); // 1 device px is within the rule at a ratio of 1
    const inflated = [bar({ series: 1, x: 5, y: 30, w: 10, h: 20, ring: true }), bar({ series: 2, x: 5, y: 24, w: 10, h: 6, ring: true, valueY: 29, valueHeight: 1 })];
    assert.match(problems(chart(inflated, dpr)).join('\n'), /s2 #0: its drawn top is 4\.0 px from its value/);
  });

  test(`a value with no position on the axis fails as not measured (fail closed, decision 318) (ratio ${dpr})`, () => {
    const lost = [bar({ series: 1, x: 5, y: 30, w: 10, h: 20, ring: true }), bar({ series: 2, x: 5, y: 19, w: 10, h: 11, ring: true })];
    assert.match(problems(chart(lost, dpr)).join('\n'), /s2 #0: its value has no position on the axis \(not measured\)/);
    assert.match(problems(chart([], dpr, { expected: 3 })).join('\n'), /no bar could be read \(not measured\)/);
    assert.match(problems(chart(goodStack(dpr), dpr, { expected: 3 })).join('\n'), /1 of the 3 bars the data holds were not laid out/);
  });

  test(`rule NEW-check-tests-promises: a bar laid out 3 px wide fails (MIN_BAR_PX), 4 px passes (ratio ${dpr})`, () => {
    const lone = (w: number) => chart([bar({ stack: null, x: 5, y: 20, w, h: 30, valueY: 20 })], dpr);
    assert.match(problems(lone(3)).join('\n'), /it is 3\.0 px wide \(at least 4\)/);
    assert.deepEqual(problems(lone(4)), []);
  });

  test(`decision 294: a segment shown wider than the others of its stack fails (ratio ${dpr})`, () => {
    // The gapped lower segment shows 6 to 14 inside its ring; an edged top drawn the full 5 to 15 is a cap 1 px wider each side.
    const cap = [bar({ series: 1, x: 5, y: 30, w: 10, h: 20, ring: true }), bar({ series: 2, x: 5, y: 20, w: 10, h: 9, edge: 2, valueY: 20 })];
    assert.match(problems(chart(cap, dpr)).join('\n'), /sides differ \(s1 6\.00-14\.00, s2 5\.00-15\.00\)/);
    const inset = [bar({ series: 1, x: 5, y: 30, w: 10, h: 20, ring: true }), bar({ series: 2, x: 6, y: 20, w: 8, h: 9, edge: 2, valueY: 20 })];
    assert.deepEqual(problems(chart(inset, dpr)), []);
  });

  test(`a stack edge between device pixels fails; the plot's cut does not (ratio ${dpr})`, () => {
    const off = [bar({ series: 1, x: 5.3, y: 30, w: 10, h: 20, ring: true }), bar({ series: 2, x: 5.3, y: 19, w: 10, h: 11, ring: true, valueY: 20, valueHeight: 10 })];
    assert.match(problems(chart(off, dpr)).join('\n'), /an edge is off the device pixel grid/);
    const cut = off.map((b) => ({ ...b, clipped: true }));
    assert.doesNotMatch(problems(chart(cut, dpr)).join('\n'), /off the device pixel grid/);
  });
}

test('a horizontal bar series is listed with decision 280, never measured as a pass', () => {
  const r = layoutProblems(chart([bar({ stack: null, x: 5, y: 20, w: 10, h: 30, valueY: 20 })], 1, { horizontal: 1 }));
  assert.deepEqual(r.exempt.map((e) => e.decision), [280]);
});

test('every layout control has its cue, and the controls are the layout ones (decision 318)', () => {
  assert.deepEqual([...LAYOUT_CONTROLS], ['no gap', '3 px bars', 'inflated tops']);
  assert.match('x: they touch with no gap drawn (0.00 px apart, no surface ring)', controlCue('no gap'));
  assert.match('x: it is 3.0 px wide (at least 4)', controlCue('3 px bars'));
  assert.match('x: its drawn top is 4.0 px from its value', controlCue('inflated tops'));
});

test('goldens: names are file-safe and stable; they are compared on a Mac outside CI, or when forced', () => {
  assert.equal(goldenSlug('Requests per 2 min by app'), 'requests-per-2-min-by-app');
  assert.equal(goldenSlug('acme/api: 412 succeeded and 17 failed jobs in 30 days, one bar per 3 days'), 'acme-api-412-succeeded-and-17-failed-jobs-in-30-days-one-bar');
  assert.equal(goldenSlug('---'), 'chart');
  const saved = { ...process.env };
  try {
    process.env['PADDOCK_CHART_GOLDENS'] = '1';
    assert.equal(goldensSkipReason(), null);
    process.env['PADDOCK_CHART_GOLDENS'] = '0';
    assert.match(goldensSkipReason() ?? '', /PADDOCK_CHART_GOLDENS=0/);
    delete process.env['PADDOCK_CHART_GOLDENS'];
    process.env['CI'] = 'true';
    assert.notEqual(goldensSkipReason(), null);
  } finally {
    for (const k of ['PADDOCK_CHART_GOLDENS', 'CI']) {
      if (saved[k] === undefined) delete process.env[k];
      else process.env[k] = saved[k];
    }
  }
});
