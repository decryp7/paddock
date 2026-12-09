import assert from 'node:assert/strict';
import { test } from 'node:test';
import { MIN_BAR_PX as UI_MIN_BAR_PX, PATTERN_EDGE_PX, shortCueStyle, type PdShortShape, STACK_GAP_PX as UI_STACK_GAP_PX, stackGapFits, stackMinSegmentPx } from '../../paddock-ui/chart/src/stack.ts';
import { MARK_Z } from '../../paddock-ui/chart/src/marks.ts';
import {
  controlCue,
  drawnCue,
  OPT_IN_CONTROLS,
  STATUS_CUES,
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
    outcome: o.outcome,
    cue: o.cue,
  };
}

const chart = (bars: LaidBar[], dpr = 1, extra: Partial<ChartLayout> = {}): ChartLayout => ({ name: 'fixture', dpr, bars, expected: bars.length, barSeries: 1, horizontal: 0, ...extra });
const COLOURS = { neutralBar: '#7a8391', neutralBarAlt: '#5a6270', danger: '#c62828', surface1: '#ffffff' };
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
    // Just inside the old blind spot (round 9, the surviving mutants M9 and M10): half a device pixel off fails at every ratio; a whole
    // device pixel step (half a CSS pixel at a ratio of 2) passes.
    const half = (x: number) => [bar({ series: 1, x, y: 30, w: 10, h: 20, ring: true }), bar({ series: 2, x, y: 19, w: 10, h: 11, ring: true, valueY: 20, valueHeight: 10 })];
    assert.match(problems(chart(half(5 + 0.5 / dpr), dpr)).join('\n'), /off the device pixel grid/);
    if (dpr === 2) assert.deepEqual(problems(chart(half(5.5), dpr)), []);
  });
}

/**
 * Each outcome as `outcomeItemStyle` (@decryp7/paddock-ui/chart) draws it, tall: its fill, edge and decal (the node test cannot import
 * outcome.ts, which imports extensionless; outcome.spec.ts holds these values against it), and its short shape for `shortCueStyle`.
 */
const OUTCOMES: Record<string, { tall: Parameters<typeof drawnCue>[0]; short?: PdShortShape }> = {
  succeeded: { tall: { fill: COLOURS.neutralBar, surface: COLOURS.surface1 } },
  failed: {
    tall: { fill: COLOURS.danger, stroke: COLOURS.danger, lineWidth: PATTERN_EDGE_PX, surface: COLOURS.surface1, decal: { symbol: 'rect', dashArrayX: [1, 0], dashArrayY: [2, 3], rotation: Math.PI / 4, color: COLOURS.surface1 } },
    short: { cue: 'dashes', fill: COLOURS.danger, surface: COLOURS.surface1, fits: 10 },
  },
  cancelled: {
    tall: { fill: COLOURS.neutralBarAlt, stroke: COLOURS.neutralBarAlt, lineWidth: PATTERN_EDGE_PX, surface: COLOURS.surface1, decal: { symbol: 'rect', dashArrayX: [2, 4], dashArrayY: [2, 4], rotation: 0, color: COLOURS.surface1 } },
    short: { cue: 'dots', fill: COLOURS.neutralBarAlt, surface: COLOURS.surface1, fits: 11 },
  },
  unknown: { tall: { fill: COLOURS.surface1, stroke: COLOURS.neutralBar, lineWidth: 2, surface: COLOURS.surface1 }, short: { cue: 'hollow', fill: COLOURS.neutralBar, surface: COLOURS.surface1, fits: 6 } },
};

test('decision 328: every status segment keeps its cue at any size; a plain Unknown, Failed or Cancelled fails', () => {
  const at = (outcome: string, style: Parameters<typeof drawnCue>[0]) => bar({ stack: null, x: 5, y: 20, w: 10, h: 30, valueY: 20, outcome, cue: drawnCue(style) });
  // Tall and short, every status drawn as the shared styles draw it passes.
  for (const [o, { tall, short }] of Object.entries(OUTCOMES)) {
    assert.deepEqual(problems(chart([at(o, tall)])), [], `${o} tall`);
    if (!short) continue;
    for (const [h, dpr] of [[1, 1], [2.4, 2], [4, 1], [8, 2]] as const) {
      const sh = shortCueStyle(short, h, dpr) as { color: string; borderColor?: string; borderWidth: number; decal: never };
      assert.deepEqual(problems(chart([at(o, { fill: sh.color, stroke: sh.borderColor, lineWidth: sh.borderWidth, surface: COLOURS.surface1, decal: sh.decal })])), [], `${o} short ${h} at ${dpr}`);
    }
  }
  // Round 9, P1-1: a short Unknown drawn solid in Succeeded's grey, and a short Failed or Cancelled drawn plain, fail.
  const plain = (fill: string) => ({ fill, surface: COLOURS.surface1, decal: { symbol: 'rect', color: fill } });
  assert.match(problems(chart([at('unknown', plain(COLOURS.neutralBar))])).join('\n'), /a unknown segment is drawn solid, not as hollow or ticks/);
  assert.match(problems(chart([at('failed', plain(COLOURS.danger))])).join('\n'), /keeps its cue at any size/);
  assert.match(problems(chart([at('cancelled', plain(COLOURS.neutralBarAlt))])).join('\n'), /keeps its cue at any size/);
  // Round 10 (seen in the regenerated Pitcrew golden): a hollow 4 px tall inside a 2 px edge has no surface left and is drawn solid; a
  // hatch with no room inside its edge likewise. 5 px keeps a pixel of surface.
  const tallSeg = (h: number, outcome: string, style: Parameters<typeof drawnCue>[0]) => bar({ stack: null, x: 5, y: 20, w: 10, h, valueY: 20, valueHeight: h, edge: 2, outcome, cue: drawnCue(style) });
  assert.match(problems(chart([tallSeg(4, 'unknown', OUTCOMES['unknown']!.tall)], 2)).join('\n'), /no room inside its 2 px edge/);
  assert.match(problems(chart([tallSeg(4, 'failed', OUTCOMES['failed']!.tall)], 2)).join('\n'), /no room inside its 2 px edge/);
  assert.deepEqual(problems(chart([tallSeg(5, 'unknown', OUTCOMES['unknown']!.tall)], 2)), []);
  // A status with no cues declared is not measured, never a pass.
  assert.match(problems(chart([at('skipped', plain('#000'))])).join('\n'), /has no cues declared \(not measured\)/);
  // No two statuses share a cue (a shape, not a shade).
  const all = Object.values(STATUS_CUES).flat();
  assert.equal(new Set(all).size, all.length);
});

test('decision 329: a mark beneath the bars with no halo passes; above them, or with a halo, fails', () => {
  const lone = [bar({ stack: null, x: 5, y: 20, w: 10, h: 30, valueY: 20 })];
  const mark = (z: number, halo: number) => chart(lone, 1, { marks: [{ kind: 'markLine', series: 'Error', z, barZ: 2, halo }] });
  assert.deepEqual(problems(mark(MARK_Z, 0)), []);
  assert.match(problems(mark(5, 0)).join('\n'), /markLine of Error draws over the bars/);
  assert.match(problems(mark(MARK_Z, 4)).join('\n'), /casts a halo/);
  assert.equal(layoutProblems(mark(MARK_Z, 0)).marks, 1);
});

test('a horizontal bar series is listed with decision 280, never measured as a pass', () => {
  const r = layoutProblems(chart([bar({ stack: null, x: 5, y: 20, w: 10, h: 30, valueY: 20 })], 1, { horizontal: 1 }));
  assert.deepEqual(r.exempt.map((e) => e.decision), [280]);
});

test('every check has a control and every control its cue, matched against the problem the check writes (round 9, P1-4)', () => {
  assert.deepEqual([...LAYOUT_CONTROLS], ['no gap', '3 px bars', 'inflated tops', 'sides off the grid', 'one segment narrower', 'one bar hidden']);
  assert.deepEqual([...OPT_IN_CONTROLS], ['marks above', 'status cues lost']);
  const touching = [bar({ series: 1, x: 5, y: 30, w: 10, h: 20 }), bar({ series: 2, x: 5, y: 20, w: 10, h: 10, valueY: 20 })];
  const off = [bar({ series: 1, x: 5.5, y: 30, w: 10, h: 20, ring: true }), bar({ series: 2, x: 5.5, y: 19, w: 10, h: 11, ring: true, valueY: 20, valueHeight: 10 })];
  const narrow = [bar({ series: 1, x: 5, y: 30, w: 10, h: 20, ring: true }), bar({ series: 2, x: 5, y: 19, w: 9, h: 11, ring: true, valueY: 20, valueHeight: 10 })];
  const each: [Parameters<typeof controlCue>[0], ChartLayout][] = [
    ['no gap', chart(touching)],
    ['3 px bars', chart([bar({ stack: null, x: 5, y: 20, w: 3, h: 30, valueY: 20 })])],
    ['inflated tops', chart([bar({ stack: null, x: 5, y: 10, w: 10, h: 40, valueY: 20 })])],
    ['sides off the grid', chart(off)],
    ['one segment narrower', chart(narrow)],
    ['one bar hidden', chart(goodStack(1), 1, { expected: 3 })],
    ['marks above', chart(goodStack(1), 1, { marks: [{ kind: 'markLine', series: 'x', z: 10, barZ: 2, halo: 4 }] })],
    ['status cues lost', chart([bar({ stack: null, x: 5, y: 20, w: 10, h: 30, valueY: 20, outcome: 'failed', cue: 'solid' })])],
  ];
  for (const [control, c] of each) assert.ok(problems(c).some((p) => controlCue(control).test(p)), `${control}: ${problems(c).join(' | ')}`); // message-filter: each control's cue against its own fixture
});

test('goldens: names are file-safe and stable; one set per OS: Linux in CI, macOS outside it, Chromium only (decision 327)', () => {
  assert.equal(goldenSlug('Requests per 2 min by app'), 'requests-per-2-min-by-app');
  assert.equal(goldenSlug('acme/api: 412 succeeded and 17 failed jobs in 30 days, one bar per 3 days'), 'acme-api-412-succeeded-and-17-failed-jobs-in-30-days-one-bar');
  assert.equal(goldenSlug('---'), 'chart');
  assert.equal(goldensSkipReason('chromium', 'linux', { CI: 'true' }), null);
  assert.match(goldensSkipReason('chromium', 'linux', {}) ?? '', /compared in CI/);
  assert.equal(goldensSkipReason('chromium', 'darwin', {}), null);
  assert.match(goldensSkipReason('chromium', 'darwin', { CI: 'true' }) ?? '', /CI compares the Linux set/);
  assert.match(goldensSkipReason('webkit', 'darwin', {}) ?? '', /Chromium pictures/);
  assert.match(goldensSkipReason('chromium', 'win32', {}) ?? '', /no chart goldens are kept for win32/);
  assert.equal(goldensSkipReason('webkit', 'win32', { PADDOCK_CHART_GOLDENS: '1' }), null);
  assert.match(goldensSkipReason('chromium', 'darwin', { PADDOCK_CHART_GOLDENS: '0' }) ?? '', /PADDOCK_CHART_GOLDENS=0/);
  // A suite with no reviewed Linux set yet skips there with the reason, never compares against nothing (decision 327).
  assert.match(goldensSkipReason('chromium', 'linux', { CI: 'true' }, ['darwin']) ?? '', /no reviewed linux set/);
  assert.equal(goldensSkipReason('chromium', 'darwin', {}, ['darwin']), null);
});
