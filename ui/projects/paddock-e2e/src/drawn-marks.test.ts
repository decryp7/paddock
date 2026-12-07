import assert from 'node:assert/strict';
import { test } from 'node:test';
import { contrast, deltaE2000, simulate } from '../../paddock-ui/shell/src/theme/color.ts';
import { MIN_BAR_PX as UI_MIN_BAR_PX, stackGapFits, stackMinSegmentPx } from '../../paddock-ui/chart/src/stack.ts';
import { drawnContrast, drawnDeltaE, gapFits, gapFitsTall, MIN_BAR_PX, greyAt, layoutProblems, parseColour, seenBy, type ChartLayout, type LaidBar, type Pixels } from './drawn-marks.ts';

type Rgb = [number, number, number];
const WHITE: Rgb = [255, 255, 255];
const DARK_SURFACE: Rgb = [30, 30, 34];
const GOOD: Rgb = [80, 90, 110]; // 5.5:1 on white
const RED: Rgb = [200, 60, 60];
const PALE: Rgb = [228, 228, 228]; // 1.25:1 on white
const MID: Rgb = [170, 170, 170]; // 2.3:1 on white
const GREY2: Rgb = [175, 175, 175]; // 2.1:1 on white
const A: Rgb = [90, 100, 120];
const B: Rgb = [110, 116, 134]; // merges with A in every vision

interface Seg {
  x: number;
  y: number;
  w: number;
  h: number;
  c: Rgb;
  /** A 1 CSS px border in the surface colour (the stack gap), inside the rectangle, as ECharts draws a bar's border. */
  gap?: boolean;
  stack?: string;
  index?: number;
  series?: number;
}

/**
 * A chart's pixels and its layout from the same rectangles (CSS px, whole pixels times `dpr`): the drawn check's fixtures. The layout
 * says where each bar is; the pixels are what the chart drew there, which a fixture can contradict to model a wrong drawing.
 */
function chart(segs: Seg[], o: { dpr?: number; ground?: Rgb; expected?: number } = {}): { layout: ChartLayout; px: Pixels } {
  const dpr = o.dpr ?? 1;
  const [W, H] = [80 * dpr, 60 * dpr];
  const ground = o.ground ?? WHITE;
  const data = new Array<number>(W * H * 4).fill(255);
  const paint = (x: number, y: number, c: Rgb) => {
    const i = (y * W + x) * 4;
    [data[i], data[i + 1], data[i + 2]] = c;
  };
  for (let y = 0; y < H; y += 1) for (let x = 0; x < W; x += 1) paint(x, y, ground);
  for (const s of segs) {
    const [x0, x1, y0, y1] = [s.x * dpr, (s.x + s.w) * dpr, s.y * dpr, (s.y + s.h) * dpr];
    const b = s.gap ? dpr : 0;
    for (let y = y0; y < y1; y += 1)
      for (let x = x0; x < x1; x += 1) paint(x, y, y < y0 + b || y >= y1 - b || x < x0 + b || x >= x1 - b ? ground : s.c);
  }
  const bars: LaidBar[] = segs.map((s, i) => ({
    series: s.series ?? i,
    seriesName: `s${s.series ?? i}`,
    grid: 0,
    stack: s.stack ?? null,
    index: s.index ?? 0,
    x: s.x,
    y: s.y,
    width: s.w,
    height: s.h,
    border: s.gap ? 1 : 0,
  }));
  return { layout: { name: 'fixture', dpr, bars, expected: o.expected ?? segs.length, barSeries: 1, horizontal: 0 }, px: { width: W, height: H, data } };
}

const check = (c: { layout: ChartLayout; px: Pixels }) => layoutProblems(c.layout, c.px);
const stack = (gap: boolean, dpr = 1) =>
  chart([{ x: 30, y: 30, w: 10, h: 20, c: GOOD, gap, stack: 's', series: 1 }, { x: 30, y: 15, w: 10, h: 15, c: RED, gap, stack: 's', series: 2 }], { dpr });

for (const dpr of [1, 2]) {
  test(`good bars and a gapped stack pass, every bar measured (ratio ${dpr})`, () => {
    const r = check(chart([{ x: 5, y: 10, w: 10, h: 40, c: GOOD }, { x: 30, y: 30, w: 10, h: 20, c: GOOD, gap: true, stack: 's', series: 1 }, { x: 30, y: 15, w: 10, h: 15, c: RED, gap: true, stack: 's', series: 2 }], { dpr }));
    assert.deepEqual(r, { measured: 3, expected: 3, problems: [], slivers: [], gapJoins: 1 });
  });

  test(`control: a stack wide enough for the gap that draws none fails at its join, whatever border it claims (ratio ${dpr})`, () => {
    assert.match(check(stack(false, dpr)).problems.join('\n'), /s1 #0 \(grid 0\) and s2 #0 \(grid 0\) touch with no gap drawn/);
    const claimed = stack(false, dpr);
    for (const b of claimed.layout.bars) b.border = 1;
    assert.match(check(claimed).problems.join('\n'), /touch with no gap drawn/);
    assert.deepEqual(check(stack(true, dpr)).problems, []);
  });

  test(`a stack too dense for the gap is judged by its colours: apart passes, merging fails (ratio ${dpr})`, () => {
    // 4 px wide (MIN_BAR_PX): too dense for the gap at a ratio of 1; at 2 a 3.5 px bar keeps it, so 4 px is the densest it has.
    const w = dpr === 1 ? 4 : 3.4;
    const thin = (c: Rgb) => chart([{ x: 30, y: 30, w, h: 20, c: GOOD, stack: 's', series: 1 }, { x: 30, y: 15, w, h: 15, c, stack: 's', series: 2 }], { dpr });
    // The 3.4 px bar at a ratio of 2 is under MIN_BAR_PX: that problem is its own assertion, left out here.
    const rest = (r: { problems: string[] }) => r.problems.filter((p) => !/px wide \(at least/.test(p)); // message-filter: the width rule is tested apart
    assert.deepEqual(rest(check(thin(RED))), []);
    assert.match(rest(check(thin([95, 104, 124]))).join('\n'), /touch without a gap and merge for normal/);
  });

  test(`control: a 1.25:1 bar and a 2:1 bar fail their top edge, a good bar passes (ratio ${dpr})`, () => {
    const r = check(chart([{ x: 5, y: 10, w: 10, h: 40, c: PALE }, { x: 30, y: 10, w: 10, h: 40, c: GREY2 }, { x: 55, y: 10, w: 10, h: 40, c: GOOD }], { dpr }));
    assert.equal(r.problems.length, 2, r.problems.join('\n'));
    assert.match(r.problems[0]!, /s0 #0.*top edge is 1\.2\d:1/);
    assert.match(r.problems[1]!, /s1 #0.*top edge is 2\.\d\d:1/);
  });
}

// The review's attack cases (2026-12-05, rev-chart/probe/attack.ts and contig.ts) as fixtures that must stay red: each beat the
// pixel-guessing check this replaces.
test('attack A: one 1.25:1 bar beside a good one is reported (the median across bars hid it)', () => {
  assert.equal(check(chart([{ x: 5, y: 10, w: 8, h: 29, c: GOOD }, { x: 30, y: 10, w: 8, h: 29, c: PALE }])).problems.length, 1);
});
test('attack A2: a chart of only pale bars is measured and reported, not passed as "no bars"', () => {
  const r = check(chart([{ x: 5, y: 10, w: 8, h: 29, c: PALE }, { x: 30, y: 10, w: 8, h: 29, c: PALE }]));
  assert.equal(r.measured, 2);
  assert.equal(r.problems.length, 2);
});
test("attack B: a 1.35:1 top segment over a dark one is its stack's top edge, not a band", () => {
  const r = check(chart([{ x: 5, y: 20, w: 8, h: 19, c: GOOD, gap: true, stack: 's', series: 1 }, { x: 5, y: 5, w: 8, h: 15, c: [220, 220, 220], gap: true, stack: 's', series: 2 }]));
  assert.match(r.problems.join('\n'), /s2 #0 \(grid 0\): its top edge is 1\.\d\d:1/);
});
test('attack C and C2: a 2.3:1 top segment fails at 5 px (the stack minimum) and at 10 px; at 3 px it is listed, read from the tooltip', () => {
  for (const h of [5, 10]) {
    const r = check(chart([{ x: 5, y: 20, w: 8, h: 19, c: GOOD, gap: true, stack: 's', series: 1 }, { x: 5, y: 20 - h, w: 8, h, c: MID, gap: true, stack: 's', series: 2 }]));
    assert.match(r.problems.join('\n'), /s2 #0.*top edge is 2\.\d\d:1/, `height ${h}`);
  }
  const small = check(chart([{ x: 5, y: 20, w: 8, h: 19, c: GOOD, gap: true, stack: 's', series: 1 }, { x: 5, y: 17, w: 8, h: 3, c: MID, gap: true, stack: 's', series: 2 }]));
  assert.match(small.slivers.join('\n'), /s2 #0.*below the stack minimum/);
});
test('attack D: a gap at one join does not excuse a missing gap at the next', () => {
  const fx = chart([
    { x: 5, y: 26, w: 8, h: 23, c: B, gap: true, stack: 's', series: 1 },
    { x: 5, y: 16, w: 8, h: 10, c: A, gap: true, stack: 's', series: 2 },
    { x: 5, y: 5, w: 8, h: 11, c: [40, 45, 55], gap: true, stack: 's', series: 3 },
  ]);
  const d = fx.px.data as number[];
  for (let x = 6; x < 12; x += 1)
    for (const [y, c] of [[25, A], [26, B]] as const) {
      const i = (y * fx.px.width + x) * 4;
      [d[i], d[i + 1], d[i + 2]] = c;
    }
  const r = check(fx);
  assert.equal(r.problems.length, 1, r.problems.join('\n'));
  assert.match(r.problems[0]!, /s1 #0 \(grid 0\) and s2 #0 \(grid 0\) touch with no gap/);
});
test('attack E: A, B, A in one gap-less stack is two merging joins, not a pattern', () => {
  const r = check(chart([{ x: 5, y: 25, w: 8, h: 24, c: A, stack: 's', series: 1 }, { x: 5, y: 15, w: 8, h: 10, c: B, stack: 's', series: 2 }, { x: 5, y: 5, w: 8, h: 10, c: A, stack: 's', series: 3 }]));
  assert.equal(r.problems.filter((p) => /touch with no gap drawn/.test(p)).length, 2);
});
test('attack F: a 2 px segment on top is counted and listed, read from the tooltip (rule NEW-stack-top-true, decision 276)', () => {
  const r = check(chart([{ x: 5, y: 25, w: 8, h: 24, c: B, stack: 's', series: 1 }, { x: 5, y: 23, w: 8, h: 2, c: A, stack: 's', series: 2 }]));
  assert.equal(r.measured, 2);
  assert.match(r.slivers.join('\n'), /s2 #0.*below the stack minimum/);
  // A 5 px one (the minimum) is judged: these two merge where they touch without a gap.
  const judged = check(chart([{ x: 5, y: 25, w: 8, h: 24, c: B, stack: 's', series: 1 }, { x: 5, y: 20, w: 8, h: 5, c: A, stack: 's', series: 2 }]));
  assert.ok(judged.problems.some((p) => /touch with no gap drawn/.test(p)), judged.problems.join('\n'));
});
test('attack G: a 2 px wide 2.3:1 bar fails', () => {
  assert.match(check(chart([{ x: 5, y: 10, w: 2, h: 29, c: MID }])).problems.join('\n'), /top edge is 2\.\d\d:1/);
});
test('attack H: bars with no axis line are measured', () => {
  assert.deepEqual(check(chart([{ x: 5, y: 10, w: 8, h: 50, c: GOOD }, { x: 30, y: 20, w: 8, h: 40, c: GOOD }])), { measured: 2, expected: 2, problems: [], slivers: [], gapJoins: 0 });
});
test('attack K: a 1.25:1 bar on a dark surface fails', () => {
  const r = check(chart([{ x: 5, y: 10, w: 8, h: 29, c: [200, 200, 210] }, { x: 30, y: 10, w: 8, h: 29, c: [48, 48, 54] }], { ground: DARK_SURFACE }));
  assert.equal(r.problems.length, 1, r.problems.join('\n'));
  assert.match(r.problems[0]!, /s1 #0/);
});
test('attack contig: ten touching 3 px bars, four of them 2.1:1, fail four times (each bar judged alone)', () => {
  const segs = Array.from({ length: 10 }, (_, i) => ({ x: 5 + i * 3, y: 10 + (i % 3), w: 3, h: 39 - (i % 3), c: i % 5 < 2 ? GREY2 : GOOD, index: i, series: 0 }));
  assert.equal(check(chart(segs)).problems.filter((p) => /top edge is 2\./.test(p)).length, 4);
});
test('attack dl: an upper grid counts (each grid measured, bars counted against the data)', () => {
  const fx = chart([{ x: 5, y: 5, w: 8, h: 15, c: PALE }, { x: 5, y: 35, w: 8, h: 20, c: GOOD }]);
  fx.layout.bars[0]!.grid = 0;
  fx.layout.bars[1]!.grid = 1;
  assert.match(check(fx).problems.join('\n'), /s0 #0 \(grid 0\): its top edge is 1\.2/);
});

test('a chart that names its surface (a flame graph: frames on frames, 1 px apart) is judged against it, not against the frame above', () => {
  // Two rows of frames: a dark parent under a pale child 1 px above it. Sampled above, the parent would be judged on the child.
  const fx = chart([{ x: 5, y: 30, w: 30, h: 15, c: GOOD }, { x: 5, y: 14, w: 30, h: 15, c: [215, 215, 215] }]);
  fx.layout.ground = 'rgb(255, 255, 255)';
  const r = check(fx);
  assert.equal(r.problems.length, 1, r.problems.join('\n'));
  assert.match(r.problems[0]!, /s1 #0.*top edge is 1\.\d\d:1 against #ffffff/);
  assert.deepEqual([parseColour('#fff'), parseColour('#0a0b0c'), parseColour('rgba(1, 2, 3, 0.5)'), parseColour('red')], [[255, 255, 255], [10, 11, 12], [1, 2, 3], null]);
  fx.layout.ground = 'red';
  assert.match(check(fx).problems.join('\n'), /cannot be read \(not measured\)/);
});

test('greyAt: the control colours sit at the ratio asked, on light and dark grounds', () => {
  for (const ground of [WHITE, DARK_SURFACE, [245, 246, 248] as Rgb])
    for (const ratio of [1.25, 2]) assert.ok(Math.abs(drawnContrast(greyAt(ratio, ground), ground) - ratio) < 0.05, `${ground} ${ratio}`);
});

for (const dpr of [1, 2])
  test(`rule NEW-pattern-has-edge: a decal without an edge in its own colour goes red, with the edge it is whole (ratio ${dpr})`, () => {
    const hatched = (edge: boolean) => {
      const fx = chart([{ x: 5, y: 10, w: 20, h: 30, c: RED }], { dpr });
      const d = fx.px.data as number[];
      // Diagonal stripes 2 in 5 pixels in the surface colour, all over the bar; an edge repaints its outermost row in the fill.
      for (let y = 10 * dpr; y < 40 * dpr; y += 1)
        for (let x = 5 * dpr; x < 25 * dpr; x += 1) {
          const onEdge = edge && (y < 10 * dpr + dpr || x < 5 * dpr + dpr || x >= 25 * dpr - dpr);
          if (!onEdge && (x + y) % 5 < 2) [d[(y * fx.px.width + x) * 4], d[(y * fx.px.width + x) * 4 + 1], d[(y * fx.px.width + x) * 4 + 2]] = WHITE;
        }
      // The layout puts a 1 px edge on the bar centred on its outline, as ECharts strokes it: the drawn edge here covers its inner half
      // at ratio 1 too (a whole pixel), which is what pixel snapping draws.
      if (edge) fx.layout.bars[0]!.edge = 1;
      return check(fx);
    };
    assert.match(hatched(false).problems.join('\n'), /top edge is/);
    assert.deepEqual(hatched(true).problems, []);
  });

for (const dpr of [1, 2])
  test(`rounded top corners are left out of the top edge, never a reason to fail or to pass (ratio ${dpr})`, () => {
    const rounded = (c: Rgb) => {
      const fx = chart([{ x: 5, y: 10, w: 12, h: 30, c }], { dpr });
      const d = fx.px.data as number[];
      // Corners of radius 4 cut from the top: the surface shows through in the first rows near each side.
      for (let y = 10 * dpr; y < 14 * dpr; y += 1)
        for (let x = 5 * dpr; x < 17 * dpr; x += 1) {
          const [dx, dy] = [Math.min(x - 5 * dpr, 17 * dpr - 1 - x), y - 10 * dpr];
          if (dx < 4 * dpr && (4 * dpr - dx) ** 2 + (4 * dpr - dy) ** 2 > (4 * dpr) ** 2) [d[(y * fx.px.width + x) * 4], d[(y * fx.px.width + x) * 4 + 1], d[(y * fx.px.width + x) * 4 + 2]] = WHITE;
        }
      fx.layout.bars[0]!.radius = 4;
      return check(fx);
    };
    assert.deepEqual(rounded(GOOD).problems, []);
    assert.match(rounded(MID).problems.join('\n'), /top edge is 2\.\d\d:1/);
  });

for (const dpr of [1, 2]) {
  test(`a dotted top edge: dots 1 in 6 pass, 1 in 4 fail (just inside the 20% the check allows) (ratio ${dpr})`, () => {
    const dotted = (every: number) => {
      const fx = chart([{ x: 5, y: 10, w: 24, h: 30, c: GOOD }], { dpr });
      const d = fx.px.data as number[];
      for (let y = 10 * dpr; y < 40 * dpr; y += 1)
        for (let x = 5 * dpr; x < 29 * dpr; x += 1)
          if ((x - 5 * dpr) % every === 0 && (y - 10 * dpr) % every === 0) [d[(y * fx.px.width + x) * 4], d[(y * fx.px.width + x) * 4 + 1], d[(y * fx.px.width + x) * 4 + 2]] = WHITE;
      return check(fx).problems;
    };
    // The worst case: a row of dots is the bar's first row. 1 in 6 columns (Cancelled's pattern) is under the 20% allowed; 1 in 4 is over.
    assert.deepEqual(dotted(6), []);
    assert.match(dotted(4).join('\n'), /top edge is 1\.00:1/);
  });

  test(`a sliver under one device pixel is counted and listed apart, judged by nothing (ratio ${dpr})`, () => {
    const fx = chart([{ x: 5, y: 20, w: 8, h: 20, c: GOOD, stack: 's', series: 1 }, { x: 5, y: 19, w: 8, h: 1, c: RED, stack: 's', series: 2 }], { dpr });
    fx.layout.bars[1]!.height = 0.3 / dpr;
    const res = check(fx);
    assert.match(res.slivers.join('\n'), /s2 #0 \(grid 0\) \(8\.0 x 0\.\d px\)/);
    assert.equal(res.measured, 2, 'counted as measured');
  });

  test(`a thin edged bar (4 px, its own 1 px edge) is judged on its edge, not as too small (ratio ${dpr})`, () => {
    const fx = chart([{ x: 5, y: 10, w: 4, h: 30, c: RED }], { dpr });
    fx.layout.bars[0]!.edge = 1;
    assert.deepEqual(check(fx).problems, []);
  });
}

for (const dpr of [1, 2])
  test(`a narrow rounded bar: its antialiased first row is read with the next, a pale fill still fails (ratio ${dpr})`, () => {
    const narrow = (c: Rgb) => {
      const fx = chart([{ x: 5, y: 10, w: 4, h: 30, c }], { dpr });
      const d = fx.px.data as number[];
      // The first row of the arc: a 75% blend of the fill over the surface in every column.
      const mix = c.map((v) => Math.round(v * 0.75 + 255 * 0.25)) as Rgb;
      for (let x = 5 * dpr; x < 9 * dpr; x += 1) [d[(10 * dpr * fx.px.width + x) * 4], d[(10 * dpr * fx.px.width + x) * 4 + 1], d[(10 * dpr * fx.px.width + x) * 4 + 2]] = mix;
      fx.layout.bars[0]!.radius = 2;
      return check(fx).problems;
    };
    assert.deepEqual(narrow([122, 131, 145]), []);
    assert.match(narrow(GREY2).join('\n'), /top edge is 2\.\d\d:1/);
  });

for (const dpr of [1, 2])
  test(`two edged segments 1 px apart show their gap; touching, they fail (ratio ${dpr})`, () => {
    // Quiet levels edged in a grey: pd-chart leaves 1 px between two edged segments (stackSegmentRects).
    const pair = (apart: number) => {
      const fx = chart([{ x: 5, y: 30, w: 10, h: 20, c: [216, 220, 227], stack: 's', series: 1 }, { x: 5, y: 15 - apart, w: 10, h: 15, c: [216, 220, 227], stack: 's', series: 2 }], { dpr });
      const d = fx.px.data as number[];
      // Each edged in [137, 142, 152], inside its own rectangle.
      for (const b of fx.layout.bars) {
        b.edge = 1;
        for (let y = b.y * dpr; y < (b.y + b.height) * dpr; y += 1)
          for (let x = b.x * dpr; x < (b.x + b.width) * dpr; x += 1)
            if (y < (b.y + 1) * dpr || y >= (b.y + b.height - 1) * dpr || x < (b.x + 1) * dpr || x >= (b.x + b.width - 1) * dpr) [d[(y * fx.px.width + x) * 4], d[(y * fx.px.width + x) * 4 + 1], d[(y * fx.px.width + x) * 4 + 2]] = [137, 142, 152];
      }
      return check(fx).problems.filter((p) => /join/.test(p));
    };
    assert.deepEqual(pair(1), []);
    assert.match(pair(0).join('\n'), /touch with no gap drawn/);
  });

for (const dpr of [1, 2])
  test(`a line drawn over the bars (a marker and its halo) takes its columns out of them; a bar wholly under it is listed (ratio ${dpr})`, () => {
    const marked = (overlay: boolean, w: number) => {
      const fx = chart([{ x: 5, y: 10, w, h: 30, c: GOOD }], { dpr });
      const d = fx.px.data as number[];
      // A marker at x 7 with a 2 px halo washing the bar out to near the surface.
      for (let y = 0; y < 40 * dpr; y += 1) for (let x = 5 * dpr; x < 10 * dpr; x += 1) [d[(y * fx.px.width + x) * 4], d[(y * fx.px.width + x) * 4 + 1], d[(y * fx.px.width + x) * 4 + 2]] = [240, 240, 240];
      if (overlay) fx.layout.overlays = [{ x: 7.5, half: 2.5 }];
      return check(fx);
    };
    assert.match(marked(false, 16).problems.join('\n'), /top edge is 1\.\d\d:1/);
    assert.deepEqual(marked(true, 16).problems, []);
    const covered = marked(true, 5);
    assert.deepEqual(covered.problems, []);
    // On a dark surface, a stack whose top is wholly under the line still finds its ground for its joins.
    // The line covers the gapped top's inner columns (6 to 8) but not the edged segments' outer ones (5 and 9).
    const dark = chart(
      [
        { x: 5, y: 40, w: 5, h: 10, c: [98, 103, 113], stack: 's', series: 1 },
        { x: 5, y: 24, w: 5, h: 15, c: [107, 112, 121], stack: 's', series: 2 },
        { x: 5, y: 10, w: 5, h: 14, c: [200, 80, 80], gap: true, stack: 's', series: 3 },
      ],
      { dpr, ground: DARK_SURFACE },
    );
    dark.layout.bars[0]!.edge = 1;
    dark.layout.bars[1]!.edge = 1;
    dark.layout.overlays = [{ x: 7.5, half: 1 }];
    assert.deepEqual(check(dark).problems.filter((p) => /join/.test(p)), []);
    assert.match(covered.slivers.join('\n'), /under a line drawn over it/);
  });

test('a count that differs from the data, or nothing measured, fails', () => {
  assert.match(check(chart([{ x: 5, y: 10, w: 8, h: 29, c: GOOD }], { expected: 2 })).problems.join('\n'), /1 bars measured, the data holds 2/);
  assert.match(check(chart([], { expected: 0 })).problems.join('\n'), /no bar was measured/);
});

test("the colour maths agree with paddock-ui's (the registered copy)", () => {
  const samples: Rgb[] = [[90, 54, 0], [200, 0, 0], [12, 109, 190], [255, 216, 74], [128, 0, 76], [255, 255, 255]];
  const rgba = ([r, g, b]: Rgb) => ({ r, g, b, a: 1 });
  for (const x of samples)
    for (const y of samples) {
      assert.ok(Math.abs(drawnContrast(x, y) - contrast(rgba(x), rgba(y))) < 1e-9);
      assert.ok(Math.abs(drawnDeltaE(x, y) - deltaE2000(rgba(x), rgba(y))) < 1e-9);
    }
  for (const k of ['protanopia', 'deuteranopia', 'tritanopia'] as const)
    for (const x of samples) {
      const [a, b] = [seenBy(x, k), simulate(rgba(x), k)];
      assert.ok(Math.abs(a[0] - b.r) < 1e-9 && Math.abs(a[1] - b.g) < 1e-9 && Math.abs(a[2] - b.b) < 1e-9);
    }
});

test("gapFits agrees with paddock-ui's stackGapFits (the registered copy)", () => {
  for (const dpr of [1, 1.25, 1.5, 2, 3]) for (let w = 0; w <= 8; w += 0.125) assert.equal(gapFits(w, dpr), stackGapFits(w, dpr), `${w} at ${dpr}`);
});

test("gapFitsTall and MIN_BAR_PX agree with paddock-ui's stackMinSegmentPx and MIN_BAR_PX (the registered copies)", () => {
  for (const lw of [1, 2]) for (const dpr of [1, 1.25, 1.5, 2, 3]) for (let h = 0; h <= 10; h += 0.125) assert.equal(gapFitsTall(h, dpr, lw), h >= stackMinSegmentPx(lw, dpr) - 1e-9, `${h} at ${dpr}, ${lw}`);
  assert.equal(MIN_BAR_PX, UI_MIN_BAR_PX);
});

for (const dpr of [1, 2]) {
  test(`rule NEW-stack-top-true: a stack drawn taller than its value fails; drawn at its value it passes (ratio ${dpr})`, () => {
    // Today's inflation (decision 272): a 1 px value drawn 5 px tall pushed the top 4 px above the value.
    const inflated = chart([{ x: 5, y: 30, w: 10, h: 20, c: GOOD, gap: true, stack: 's', series: 1 }, { x: 5, y: 25, w: 10, h: 5, c: RED, gap: true, stack: 's', series: 2 }], { dpr });
    inflated.layout.bars[1]!.valueY = 29;
    inflated.layout.bars[1]!.valueHeight = 1;
    // Read from the pixels: walking up from inside the fill, its first row is 3 px above the value (the border is the ground).
    assert.match(check(inflated).problems.join('\n'), /s2 #0 \(grid 0\): its drawn top is 3\.0 px from its value/);
    // Another of the stack's series drawn over the value (barMinHeight overlapping, the inflated-tops control): still the stack's top.
    const over = chart([{ x: 5, y: 30, w: 10, h: 20, c: GOOD, stack: 's', series: 1 }, { x: 5, y: 24, w: 10, h: 6, c: RED, stack: 's', series: 2 }], { dpr });
    over.layout.bars[1]!.valueY = 29;
    over.layout.bars[1]!.valueHeight = 1;
    for (let y = 24 * dpr; y < 28 * dpr; y += 1) for (let x = 5 * dpr; x < 15 * dpr; x += 1) for (const k of [0, 1, 2]) over.px.data[(y * over.px.width + x) * 4 + k] = GOOD[k]!;
    assert.match(check(over).problems.join('\n'), /s2 #0 \(grid 0\): its drawn top is/);
    // A line drawn 3 px above a bar's value (Dyno's 90 line, under the bars) is not its top: the top is read from inside the fill.
    const lined = chart([{ x: 5, y: 20, w: 10, h: 30, c: GOOD, gap: true, stack: 's', series: 1 }], { dpr });
    lined.layout.bars[0]!.valueY = 20 + 1;
    lined.layout.bars[0]!.valueHeight = 29;
    for (let x = 0; x < lined.px.width; x += 1) for (const c of [0, 1, 2]) lined.px.data[((18 * dpr) * lined.px.width + x) * 4 + c] = 90;
    assert.ok(!check(lined).problems.some((p) => /drawn top/.test(p)), check(lined).problems.join('\n')); // message-filter: this rule's own fixture
    // A grey line touching a plain bar's top (Dyno's 90 line, no ground between them): the walk stops at the bar's own colour.
    const touching = chart([{ x: 5, y: 20, w: 10, h: 30, c: GOOD, stack: 's', series: 1 }], { dpr });
    touching.layout.bars[0]!.valueY = 20;
    touching.layout.bars[0]!.valueHeight = 30;
    for (let y = 19 * dpr; y < 20 * dpr; y += 1) for (let x = 0; x < touching.px.width; x += 1) for (const k of [0, 1, 2]) touching.px.data[(y * touching.px.width + x) * 4 + k] = 120;
    assert.ok(!check(touching).problems.some((p) => /drawn top/.test(p)), check(touching).problems.join('\n')); // message-filter: this rule's own fixture
    // A hatched top (Pitcrew's Failed: stripes of two colours to its top row) reads its top at the value.
    const hatched = chart([{ x: 5, y: 20, w: 10, h: 30, c: RED, stack: 's', series: 1 }], { dpr });
    hatched.layout.bars[0]!.valueY = 20;
    hatched.layout.bars[0]!.valueHeight = 30;
    for (let y = 20 * dpr; y < 50 * dpr; y += 1)
      for (let x = 5 * dpr; x < 15 * dpr; x += 1) if ((x + y) % 4 < 2) for (const k of [0, 1, 2]) hatched.px.data[(y * hatched.px.width + x) * 4 + k] = [240, 170, 170][k]!;
    assert.ok(!check(hatched).problems.some((p) => /drawn top/.test(p)), check(hatched).problems.join('\n')); // message-filter: this rule's own fixture
    // A thin edged top (Debrief's "ThreadId thin": 3 px, its edges and corners leave no inner column): read at its centre column.
    const thin = chart([{ x: 5, y: 20, w: 3, h: 30, c: GOOD, stack: 's', series: 1 }], { dpr });
    Object.assign(thin.layout.bars[0]!, { valueY: 20, valueHeight: 30, edge: 1, radius: 2 });
    assert.ok(!check(thin).problems.some((p) => /drawn top/.test(p)), check(thin).problems.join('\n')); // message-filter: this rule's own fixture
    // A bar wholly under a marker line (decision 280 leaves those columns out): listed as not measured, never a pass or a finding.
    const marked = chart([{ x: 5, y: 20, w: 10, h: 30, c: GOOD, stack: 's', series: 1 }], { dpr });
    Object.assign(marked.layout.bars[0]!, { valueY: 25, valueHeight: 25 });
    marked.layout.overlays = [{ x: 10, half: 6.5 }];
    const mr = check(marked);
    assert.ok(!mr.problems.some((p) => /drawn top/.test(p)), mr.problems.join('\n')); // message-filter: this rule's own fixture
    assert.ok(mr.slivers.some((p) => /drawn top not measured/.test(p)), mr.slivers.join('\n')); // message-filter: this rule's own fixture
    // A dashed line just above a bar, its dash off in the gap column next to the bar (Debrief's Warning #4): still a line, not the top.
    const dash = chart([{ x: 5, y: 20, w: 10, h: 30, c: GOOD, stack: 's', series: 1 }], { dpr });
    Object.assign(dash.layout.bars[0]!, { valueY: 20, valueHeight: 30 });
    for (let y = 19 * dpr; y < 20 * dpr; y += 1)
      for (let x = 0; x < dash.px.width; x += 1) if (Math.floor(x / (2 * dpr)) % 3 !== 2) for (const k of [0, 1, 2]) dash.px.data[(y * dash.px.width + x) * 4 + k] = 140;
    assert.ok(!check(dash).problems.some((p) => /drawn top/.test(p)), check(dash).problems.join('\n')); // message-filter: this rule's own fixture
    // A bar at the very top of a dark image (a sparkline at full height): no row above it, so its ground is read beside it, not white.
    const full = chart([{ x: 5, y: 1, w: 10, h: 49, c: [107, 116, 130], stack: 's', series: 1 }], { dpr, ground: [27, 28, 33] });
    Object.assign(full.layout.bars[0]!, { valueY: 1, valueHeight: 49 });
    assert.ok(!check(full).problems.some((p) => /drawn top/.test(p)), check(full).problems.join('\n')); // message-filter: this rule's own fixture
    // A faint split line across the plot that the bar is drawn over (Debrief's console theme: eef1f6 on white, under a quiet fill)
    // is not a line row: the bar's own colour shows in its columns there.
    const split = chart([{ x: 5, y: 20, w: 10, h: 30, c: [224, 229, 242], stack: 's', series: 1 }], { dpr });
    Object.assign(split.layout.bars[0]!, { valueY: 20, valueHeight: 30 });
    for (let y = 21 * dpr; y < 22 * dpr; y += 1)
      for (let x = 0; x < split.px.width; x += 1) if (x < 5 * dpr || x >= 15 * dpr) for (const k of [0, 1, 2]) split.px.data[(y * split.px.width + x) * 4 + k] = [238, 241, 246][k]!;
    assert.ok(!check(split).problems.some((p) => /drawn top/.test(p)), check(split).problems.join('\n')); // message-filter: this rule's own fixture
    // A quiet fill close to the ground (Debrief's calm Information) has its top read from its own pixels: at its value, no finding.
    const quiet = chart([{ x: 5, y: 20, w: 10, h: 30, c: [238, 241, 247], gap: true, stack: 's', series: 1 }], { dpr });
    quiet.layout.bars[0]!.valueY = 21;
    quiet.layout.bars[0]!.valueHeight = 29;
    assert.ok(!check(quiet).problems.some((p) => /drawn top/.test(p)), check(quiet).problems.join('\n')); // message-filter: this rule's own fixture
    // A fill that starts 2 device pixels below its value (its surface border inside it, decision 294 review): red.
    const low = chart([{ x: 5, y: 30, w: 10, h: 20, c: GOOD, gap: true, stack: 's', series: 1 }, { x: 5, y: 20 + 2 / dpr, w: 10, h: 10 - 2 / dpr, c: RED, stack: 's', series: 2 }], { dpr });
    low.layout.bars[1]!.valueY = 20;
    low.layout.bars[1]!.valueHeight = 10;
    assert.match(check(low).problems.join('\n'), /s2 #0 \(grid 0\): its drawn top is 1\.0 px from its value|s2 #0 \(grid 0\): its drawn top is 2\.0 px/);
    const truth = chart([{ x: 5, y: 30, w: 10, h: 20, c: GOOD, gap: true, stack: 's', series: 1 }, { x: 5, y: 29, w: 10, h: 1, c: RED, stack: 's', series: 2 }], { dpr });
    truth.layout.bars[1]!.valueY = 29.2;
    assert.ok(!check(truth).problems.some((p) => /drawn top/.test(p)), check(truth).problems.join('\n'));
  });

  test(`a value drawn at 0 px is counted and listed; a short top segment is judged (ratio ${dpr})`, () => {
    const zero = chart([{ x: 5, y: 30, w: 10, h: 20, c: GOOD, stack: 's', series: 1 }, { x: 5, y: 30, w: 10, h: 0, c: GOOD, stack: 's', series: 2 }], { dpr, expected: 2 });
    zero.layout.bars[1]!.valueHeight = 0.3;
    const r = check(zero);
    assert.equal(r.measured, 2, r.problems.join('\n'));
    assert.match(r.slivers.join('\n'), /s2 #0.*drawn at 0 px/);
    const pale = check(chart([{ x: 5, y: 30, w: 10, h: 20, c: GOOD, stack: 's', series: 1 }, { x: 5, y: 28, w: 10, h: 2, c: PALE, stack: 's', series: 2 }], { dpr }));
    assert.match(pale.problems.join('\n'), /s2 #0 \(grid 0\): its top edge is 1\./);
  });

  test(`an edged segment drawn 1 px in on a 6 px bar is judged by the bar's width: its join must show the gap (ratio ${dpr})`, () => {
    // A plain 6 px bar (gap fits: 4 px of fill) under an edged segment drawn 4 px wide, no gap painted between them: red for the gap,
    // never excused as a thin bar by the edged segment's inset width.
    const pair = chart([{ x: 5, y: 30, w: 6, h: 20, c: GOOD, stack: 's', series: 1 }, { x: 6, y: 20, w: 4, h: 10, c: RED, stack: 's', series: 2 }], { dpr });
    pair.layout.bars[1]!.edge = 1;
    assert.match(check(pair).problems.join('\n'), /touch with no gap drawn/);
  });

  test(`rule NEW-check-tests-promises: a bar laid out 3 px wide fails (MIN_BAR_PX), 4 px passes (ratio ${dpr})`, () => {
    for (const [w, bad] of [[3, true], [4, false]] as const) {
      const r = check(chart([{ x: 5, y: 10, w, h: 30, c: GOOD }], { dpr }));
      assert.equal(r.problems.some((p) => /px wide \(at least 4\)/.test(p)), bad, `${w} px: ${r.problems.join('\n')}`); // message-filter: the width rule's own fixture
    }
  });

  test(`rule NEW-check-tests-promises: every segment's fill is judged against the gap, not only the top one (ratio ${dpr})`, () => {
    const pale = check(chart([{ x: 5, y: 30, w: 10, h: 20, c: PALE, gap: true, stack: 's', series: 1 }, { x: 5, y: 15, w: 10, h: 15, c: GOOD, gap: true, stack: 's', series: 2 }], { dpr }));
    assert.match(pale.problems.join('\n'), /s1 #0 \(grid 0\): its fill is 1\.\d\d:1 against the gap/);
    const good = check(chart([{ x: 5, y: 30, w: 10, h: 20, c: RED, gap: true, stack: 's', series: 1 }, { x: 5, y: 15, w: 10, h: 15, c: GOOD, gap: true, stack: 's', series: 2 }], { dpr }));
    assert.deepEqual(good.problems, []);
    // An edged segment (a pale fill inside a 3:1 edge, Debrief's quiet levels) is read by its edge, not its fill.
    const edged = chart([{ x: 5, y: 30, w: 10, h: 20, c: PALE, stack: 's', series: 1 }, { x: 5, y: 15, w: 10, h: 15, c: GOOD, gap: true, stack: 's', series: 2 }], { dpr });
    for (let y = 30 * dpr; y < 31 * dpr; y += 1) for (let x = 5 * dpr; x < 15 * dpr; x += 1) (edged.px.data as number[]).splice((y * 80 * dpr + x) * 4, 3, ...GOOD);
    edged.layout.bars[0]!.edge = 1;
    assert.ok(!check(edged).problems.some((p) => /its fill is/.test(p)), check(edged).problems.join('\n')); // message-filter: this rule's own fixture
  });

  test(`a segment laid out under the minimum but crisped to it is still short, as pd-chart judged it (ratio ${dpr})`, () => {
    // Laid out 3.4 px (pd-chart drew it without its gap, decision 276), crisped to 4 px: its join is not judged (decision 276).
    const fx = chart([{ x: 5, y: 30, w: 10, h: 20, c: GOOD, gap: true, stack: 's', series: 1 }, { x: 5, y: 26, w: 10, h: 4, c: RED, stack: 's', series: 2 }], { dpr });
    fx.layout.bars[1]!.border = 1;
    fx.layout.bars[1]!.drawnBorder = 0;
    fx.layout.bars[1]!.valueHeight = dpr === 1 ? 4.6 : 3.4;
    assert.ok(!check(fx).problems.some((p) => /touch with no gap/.test(p)), check(fx).problems.join('\n')); // message-filter: this rule's own fixture
  });

  test(`a stack's sides are straight: an edged cap wider than the gapped bar under it fails (ratio ${dpr})`, () => {
    // The gapped segment shows its fill 1 px in (its border is the ground); an edged one drawn full width is 1 px wider on each side.
    const cap = (inset: number) => {
      const fx = chart([{ x: 5, y: 30, w: 10, h: 20, c: GOOD, gap: true, stack: 's', series: 1 }, { x: 5 + inset, y: 20, w: 10 - 2 * inset, h: 10, c: RED, stack: 's', series: 2 }], { dpr });
      fx.layout.bars[1]!.x = 5;
      fx.layout.bars[1]!.width = 10;
      fx.layout.bars[1]!.edge = 1;
      return check(fx).problems;
    };
    assert.match(cap(0).join('\n'), /sides differ/);
    // A fractional x: each segment's outer column is 10% covered and blends differently with each colour; the sides agree.
    const aa = chart([{ x: 6, y: 30, w: 9, h: 20, c: GOOD, stack: 's', series: 1 }, { x: 6, y: 19, w: 9, h: 10, c: [200, 120, 20], stack: 's', series: 2 }], { dpr });
    for (const [y0, y1, c] of [[30, 50, GOOD], [19, 29, [200, 120, 20]]] as const)
      for (let y = y0 * dpr; y < y1 * dpr; y += 1)
        for (const k of [0, 1, 2]) aa.px.data[(y * aa.px.width + 6 * dpr - 1) * 4 + k] = Math.round(255 + 0.1 * (c[k]! - 255));
    assert.ok(!check(aa).problems.some((p) => /sides differ/.test(p)), check(aa).problems.join('\n')); // message-filter: this rule's own fixture
    // A dashed line across the plot through a segment's middle row (Pitwall's average) is not its side: the median over its rows.
    const dashed = chart([{ x: 5, y: 30, w: 10, h: 20, c: GOOD, gap: true, stack: 's', series: 1 }, { x: 5, y: 20, w: 10, h: 10, c: RED, gap: true, stack: 's', series: 2 }], { dpr });
    for (let x = 0; x < dashed.px.width; x += 1) if (x % 4 < 2) for (const k of [0, 1, 2]) dashed.px.data[((40 * dpr) * dashed.px.width + x) * 4 + k] = 150;
    assert.ok(!check(dashed).problems.some((p) => /sides differ/.test(p)), check(dashed).problems.join('\n')); // message-filter: this rule's own fixture
    assert.ok(!cap(1).some((p) => /sides differ/.test(p)), cap(1).join('\n')); // message-filter: this rule's own fixture
  });

  test(`two stacks that touch fail; 1 px apart they pass (ratio ${dpr})`, () => {
    const pair = (gap: number) => chart([0, 1].map((i) => ({ x: 5 + i * (10 + gap), y: 20, w: 10, h: 30, c: GOOD, stack: 's', series: 0, index: i })), { dpr, expected: 2 });
    assert.match(check(pair(0)).problems.join('\n'), /s0 #1 \(grid 0\): 0\.0 px from the category before it/);
    assert.ok(!check(pair(1)).problems.some((p) => /category before/.test(p)), check(pair(1)).problems.join('\n'));
  });

  test(`an all-small stack is counted, listed and kept at its true height (ratio ${dpr})`, () => {
    const small = chart([0, 1, 2].map((i) => ({ x: 5, y: 47 - i, w: 10, h: 1, c: ([MID, RED, GOOD] as Rgb[])[i]!, stack: 's', series: i })), { dpr, expected: 3 });
    small.layout.bars.forEach((b, i) => (b.valueY = 47 - i - 0.2));
    const r = check(small);
    assert.equal(r.measured, 3);
    assert.equal(r.slivers.length, 3);
    assert.deepEqual(r.problems, []);
  });
}
