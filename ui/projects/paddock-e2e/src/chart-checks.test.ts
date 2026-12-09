import assert from 'node:assert/strict';
import { test } from 'node:test';
import { cutRowRuns, MIN_BAR_PX as UI_MIN_BAR_PX, SHORT_RHYTHM as UI_SHORT_RHYTHM, STACK_GAP_PX as UI_STACK_GAP_PX, stackGapFits, stackMinSegmentPx } from '../../paddock-ui/chart/src/stack.ts';
import { MARK_Z } from '../../paddock-ui/chart/src/marks.ts';
import { judgeGoldenRun } from './golden-run.ts';
import { GENERIC_FONT_FAMILIES as UI_GENERIC_FONT_FAMILIES } from '../../paddock-ui/src/lib/echarts/tokens.ts';
import {
  controlCue,
  pixelCue,
  GENERIC_FONT_FAMILIES,
  SHORT_RHYTHM,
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
    ink: o.ink,
    corners: o.corners,
    inkBelow: o.inkBelow,
    grey: o.grey,
    raised: o.raised,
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
  assert.deepEqual(SHORT_RHYTHM, UI_SHORT_RHYTHM);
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

/** A cut row as crispStacks draws it, `w` CSS px wide at `dpr`, `rows` device rows tall: '#' ink, '.' surface (decision 344). */
function cutRows(w: number, dpr: number, rhythm: { fill: number; cut: number }, rows: number): string[] {
  const runs = cutRowRuns(w * dpr, rhythm.fill * dpr, rhythm.cut * dpr);
  const line = runs.map((r, i) => (i % 2 === 0 ? '#' : '.').repeat(r)).join('');
  return Array.from({ length: rows }, () => line);
}

/** A box `w` by `h` device px with an ink ring `edge` thick and `inside(r, c)` for the rest (true: ink). */
function box(w: number, h: number, edge: number, inside: (r: number, c: number) => boolean): string[] {
  return Array.from({ length: h }, (_, r) => Array.from({ length: w }, (_, c) => (r < edge || c < edge || r >= h - edge || c >= w - edge || inside(r, c) ? '#' : '.')).join(''));
}

const HATCH = (r: number, c: number) => (r + c) % 5 >= 2; // stripes 2 px in every 5, at 45 degrees
const DOTTED = (r: number, c: number) => r % 6 >= 2 || c % 6 >= 2; // dots 2 px in every 6, both ways

test('decision 344: the cue is read from the drawn pixels: every tall and short look, and what a broken one draws', () => {
  for (const dpr of [1, 2]) {
    assert.equal(pixelCue(cutRows(16, dpr, SHORT_RHYTHM.dashes, dpr), dpr), 'dashes', `dashes at ${dpr}`);
    assert.equal(pixelCue(cutRows(16, dpr, SHORT_RHYTHM.dots, dpr), dpr), 'dots', `dots at ${dpr}`);
    assert.equal(pixelCue(cutRows(16, dpr, SHORT_RHYTHM.ticks, dpr), dpr), 'ticks', `ticks at ${dpr}`);
    // A narrow bar: one centred cut, its length names the rhythm.
    assert.equal(pixelCue(cutRows(8, dpr, SHORT_RHYTHM.dots, dpr), dpr), 'dots', `one dot cut at ${dpr}`);
    assert.equal(pixelCue(cutRows(7, dpr, SHORT_RHYTHM.dashes, dpr), dpr), 'dashes', `one dash cut at ${dpr}`);
    assert.equal(pixelCue(box(16 * dpr, 3 * dpr, dpr, () => false), dpr), 'hollow', `hollow at ${dpr}`);
  }
  assert.equal(pixelCue(box(30, 30, 4, HATCH), 2), 'hatch');
  assert.equal(pixelCue(box(30, 30, 4, DOTTED), 2), 'dotted');
  assert.equal(pixelCue(['##########', '##########'], 1), 'solid');
  // Round 10 M8: an Unknown drawn in the surface with no outline draws nothing; it was read as hollow from its option values.
  assert.equal(pixelCue(['..........', '..........', '..........'], 1), 'blank');
  // Round 10 P2-4: a row anchored to the canvas starts or ends in a cut, and breaks its bar's side.
  assert.equal(pixelCue(['..###..###..###', '..###..###..###'], 1), 'ragged sides');
  // A tall pattern with no edge on one side (rule NEW-pattern-has-edge).
  assert.equal(pixelCue(box(30, 30, 4, HATCH).map((r, i) => (i >= 10 && i < 20 ? `.${r.slice(1)}` : r)), 2), 'broken edge');
  assert.equal(pixelCue([], 1), 'blank');
  // The top of a stack has rounded corners: with their radius given they are its silhouette, not a broken edge.
  const rounded = box(30, 30, 4, DOTTED).map((r, y) => (y < 3 ? `${'.'.repeat(3 - y)}${r.slice(3 - y, 30 - (3 - y))}${'.'.repeat(3 - y)}` : r));
  assert.equal(pixelCue(rounded, 2), 'broken edge');
  assert.equal(pixelCue(rounded, 2, [4, 4, 0, 0]), 'dotted');
  // A hollow with rounded top corners: its outline's inner arc lies inside the corners, not in its inside.
  const arc = box(30, 20, 2, (r, c) => r < 4 && (c < 4 || c > 25));
  assert.equal(pixelCue(arc, 2), 'hatch');
  assert.equal(pixelCue(arc, 2, [4, 4, 0, 0]), 'hollow');
  // The gallery's tall Unknown at ratio 2 as drawn (Sat): the outline's inner arc reaches one row past its corner's radius (the stroke
  // sits across the path), so a corner row count alone read it as hatch.
  const drawnHollow = [
    '......##########################################################......',
    '.....############################################################.....',
    '...################################################################...',
    '..##################################################################..',
    '..#######....................................................#######..',
    '.######........................................................######.',
    '######..........................................................######',
    '#####............................................................#####',
    '#####............................................................#####',
    '####..............................................................####',
    '####..............................................................####',
    '####..............................................................####',
    '######################################################################',
    '######################################################################',
    '######################################################################',
    '######################################################################',
  ];
  assert.equal(pixelCue(drawnHollow, 2, [8, 8, 0, 0]), 'hollow');
});

const seg = (o: Partial<LaidBar> & { y: number; h: number; ink?: string[] }) => bar({ x: 5, w: 16, ...o });

test('decision 344: a status segment keeps its drawn cue at any size; a plain, blank or ragged one fails', () => {
  const at = (outcome: string, ink: string[], dpr = 1) => chart([seg({ stack: null, y: 20, h: ink.length / dpr, valueY: 20, outcome, ink })], dpr);
  assert.deepEqual(problems(at('failed', cutRows(16, 1, SHORT_RHYTHM.dashes, 2))), []);
  assert.deepEqual(problems(at('cancelled', cutRows(16, 2, SHORT_RHYTHM.dots, 4), 2)), []);
  assert.deepEqual(problems(at('unknown', box(16, 3, 1, () => false))), []);
  assert.deepEqual(problems(at('unknown', cutRows(16, 1, SHORT_RHYTHM.ticks, 1))), []);
  assert.deepEqual(problems(at('failed', box(32, 30, 4, HATCH), 2)), []);
  assert.deepEqual(problems(at('succeeded', ['#'.repeat(16)])), []);
  // Round 9 P1-1: a short Unknown drawn solid in Succeeded's grey.
  assert.match(problems(at('unknown', ['#'.repeat(16), '#'.repeat(16)])).join('\n'), /a unknown segment is drawn solid, not as hollow or ticks/);
  assert.match(problems(at('unknown', ['.'.repeat(16)])).join('\n'), /drawn blank.*keeps its cue at any size/);
  assert.match(problems(at('failed', ['..###..###..###.'])).join('\n'), /drawn ragged sides.*keeps its cue at any size/);
  // Failed's dashes are not Cancelled's dots: a shape, not a shade.
  assert.match(problems(at('cancelled', cutRows(16, 1, SHORT_RHYTHM.dashes, 1))).join('\n'), /a cancelled segment is drawn dashes/);
  assert.match(problems(chart([seg({ stack: null, y: 20, h: 1, valueY: 20, outcome: 'failed' })])).join('\n'), /no pixels read \(not measured\)/);
  assert.match(problems(at('skipped', ['#'])).join('\n'), /has no cues declared \(not measured\)/);
  // No two statuses share a cue.
  const all = Object.values(STATUS_CUES).flat();
  assert.equal(new Set(all).size, all.length);
});

test('decision 344: two stacked statuses keep a surface row between them and differ in shape or by 3:1 in grey', () => {
  // Round 10 P2-3: a short Cancelled drawn straight on a short Failed at a ratio of 2 (no surface row: 1.09:1 in grey).
  const pair = (below: string, dpr = 2) => [
    seg({ series: 1, y: 30, h: 1.5, outcome: 'failed', ink: cutRows(16, dpr, SHORT_RHYTHM.dashes, 3), grey: 0.1 }),
    seg({ series: 2, y: 28.5, h: 1.5, valueY: 28.5, outcome: 'cancelled', ink: cutRows(16, dpr, SHORT_RHYTHM.dots, 3), inkBelow: below, grey: 0.12 }),
  ];
  assert.match(problems(chart(pair('#'.repeat(32)), 2)).join('\n'), /s2 #0 on s1 #0: no surface row between them/);
  assert.deepEqual(problems(chart(pair('.'.repeat(32)), 2)), []);
  // No row read under the upper one: not measured, never a pass.
  assert.match(problems(chart(pair(undefined as unknown as string), 2)).join('\n'), /no row read between them \(not measured\)/);
  // Two statuses drawn alike (here two Succeeded series) must differ by 3:1 in grey.
  const alike = (g1: number, g2: number) => [
    seg({ series: 1, y: 30, h: 10, outcome: 'succeeded', ink: Array(10).fill('#'.repeat(16)), grey: g1 }),
    seg({ series: 2, y: 19, h: 10, valueY: 19, outcome: 'succeeded', ink: Array(10).fill('#'.repeat(16)), inkBelow: '.'.repeat(16), grey: g2 }),
  ];
  assert.match(problems(chart(alike(0.2, 0.22))).join('\n'), /look alike: both solid, 1\.0\d?:1 in grey/);
  assert.deepEqual(problems(chart(alike(0.05, 0.5))), []);
});

test('decision 344: a short status raised to its least height may lift its stack that much, listed with the decision', () => {
  const stack = (raised: number) => [seg({ series: 1, y: 30, h: 20, outcome: 'succeeded', ink: Array(20).fill('#'.repeat(16)), grey: 0.2 }), seg({ series: 2, y: 28, h: 1, valueY: 30, outcome: 'failed', ink: cutRows(16, 1, SHORT_RHYTHM.dashes, 1), inkBelow: '.'.repeat(16), grey: 0.1, raised })];
  // Drawn 2 px above its value: within the 1 px it was raised plus a device pixel.
  const r = layoutProblems(chart(stack(1)));
  assert.deepEqual(r.problems, []);
  assert.deepEqual(r.exempt.map((e) => e.decision), [344]);
  assert.match(problems(chart(stack(0))).join('\n'), /its drawn top is 2\.0 px from its value/);
});

test('round 10 surviving mutants: a hatch with no room across its width (M6), sides half a device pixel apart (M13)', () => {
  // M6: a tall hatch 30 px high but 4 px wide inside a 2 px edge has no room for its stripes; read by height only it passed. Its
  // pixels are all edge: drawn solid (the room check by geometry is gone, the drawing is read).
  const narrow = chart([bar({ stack: null, x: 5, y: 20, w: 4, h: 30, valueY: 20, edge: 2, outcome: 'failed', ink: box(4, 30, 2, HATCH) })]);
  assert.match(problems(narrow).join('\n'), /a failed segment is drawn solid, not as hatch or dashes/);
  // M13: two segments whose sides differ by half a device pixel at a ratio of 2.
  const sides = [bar({ series: 1, x: 5, y: 30, w: 10, h: 20, ring: true }), bar({ series: 2, x: 5.25, y: 19, w: 10, h: 11, ring: true, valueY: 20, valueHeight: 10 })];
  assert.match(problems(chart(sides, 2)).join('\n'), /sides differ/);
});

test('decision 345: a chart draws only in generic families or ones its app bundles, up to the first generic', () => {
  const lone = [bar({ stack: null, x: 5, y: 20, w: 10, h: 30, valueY: 20 })];
  const drawn = (fonts: string[], bundled: string[] = []) => problems(chart(lone, 1, { fonts, bundledFonts: bundled }));
  assert.deepEqual(drawn(['system-ui', "'JetBrains Mono', ui-monospace"], ['jetbrains mono']), []);
  // Round 10 P1-1: Pitwall named Inter and bundled none: drawn in Inter only where it is installed.
  assert.match(drawn(["Inter, system-ui, -apple-system, 'Segoe UI', sans-serif"]).join('\n'), /draws text in "Inter", neither a generic family nor bundled by the app \(decision 345:/);
  assert.deepEqual(drawn(["Inter, system-ui, -apple-system, 'Segoe UI', sans-serif"], ['inter']), []);
  // A vendor name falls through to an installed font on another OS: not generic.
  assert.match(drawn(['-apple-system, system-ui']).join('\n'), /"-apple-system"/);
  assert.equal(drawn(['system-ui, "Not Reached"']).length, 0);
  assert.deepEqual([...GENERIC_FONT_FAMILIES], [...UI_GENERIC_FONT_FAMILIES]);
});

test('decision 329: a mark beneath the bars with no halo passes; above them, or with a halo, fails', () => {
  const lone = [bar({ stack: null, x: 5, y: 20, w: 10, h: 30, valueY: 20 })];
  const mark = (z: number, halo: number) => chart(lone, 1, { marks: [{ kind: 'markLine', series: 'Error', z, barZ: 2, halo }] });
  assert.deepEqual(problems(mark(MARK_Z, 0)), []);
  assert.match(problems(mark(5, 0)).join('\n'), /markLine of Error draws over the bars/);
  // Round 10 M4: a mark at the bars' own z draws over them (it is added after them).
  assert.match(problems(mark(2, 0)).join('\n'), /markLine of Error draws over the bars/);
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
    ['status cues lost', chart([bar({ stack: null, x: 5, y: 20, w: 10, h: 2, valueY: 20, outcome: 'failed', ink: ['#'.repeat(10), '#'.repeat(10)] })])],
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

test('decision 346: the golden run is red on a failure and NOT MEASURED when it compared no picture (positive control: all skipped)', () => {
  const run = (tests: { status: string; compared?: number }[]) =>
    judgeGoldenRun({
      suites: [{ title: 'chart-marks.spec.ts', specs: tests.map((t, i) => ({ title: `view ${i}: every chart matches its reviewed golden`, tests: [{ status: t.status, results: [{ status: t.status === 'skipped' ? 'skipped' : 'passed', annotations: t.compared === undefined ? [] : [{ type: 'goldens compared', description: String(t.compared) }] }] }] })) }],
    });
  // Round 10 P2-7: every golden test skipped (no Linux set, PADDOCK_CHART_GOLDENS=0): Playwright exits 0, the run is not measured.
  const skipped = run([{ status: 'skipped' }, { status: 'skipped' }]);
  assert.equal(skipped.exit, 6);
  assert.match(skipped.line, /NOT MEASURED: 0 pictures compared/);
  // Passed tests that compared nothing are not a pass either.
  assert.equal(run([{ status: 'expected', compared: 0 }]).exit, 6);
  const ok = run([{ status: 'expected', compared: 9 }, { status: 'expected', compared: 9 }, { status: 'skipped' }]);
  assert.deepEqual([ok.exit, ok.compared, ok.passed, ok.skipped], [0, 18, 2, 1]);
  assert.equal(run([{ status: 'expected', compared: 9 }, { status: 'unexpected' }]).exit, 1);
  assert.equal(judgeGoldenRun({ errors: [{ message: 'config error' }] }).exit, 1);
  assert.equal(judgeGoldenRun({}).exit, 6);
});
