import { describe, expect, it, vi } from 'vitest';
import { settleStackDrawing, BAR_ROUNDING_PX, BUCKET_BAR_PX, MIN_BAR_PX, maxBucketsForWidth, PATTERN_EDGE_PX, PD_BAR_RADIUS, snapStackBars, stackMinSegmentPx, stackSegmentRects, withPatternEdge, STACK_GAP_MIN_FILL_DEVICE_PX, stackCorners, stackGap, stackGapFits, stackGapPatch, stackTops, withStackGap, type StackGapChart } from './stack';

describe('stack corners', () => {
  it('finds the top segment of each stack, skipping empty series', () => {
    expect(
      stackTops([
        [4, 2, 0, null],
        [1, 0, 0, null],
      ]),
    ).toEqual([1, 0, -1, -1]);
  });

  it('rounds only the top segment, never a join', () => {
    const tops = stackTops([
      [4, 2],
      [1, null],
    ]);
    expect([stackCorners(tops, 0, 0), stackCorners(tops, 1, 0)]).toEqual([0, [PD_BAR_RADIUS, PD_BAR_RADIUS, 0, 0]]);
    expect([stackCorners(tops, 0, 1, 2), stackCorners(tops, 1, 1, 2)]).toEqual([[2, 2, 0, 0], 0]);
  });

  it('handles no series and ragged series', () => {
    expect(stackTops([])).toEqual([]);
    expect(stackTops([[1], [0, 3]])).toEqual([0, 1]);
  });
});

describe('the stack gap (user decisions 267 and 269)', () => {
  it('is a 1 px border in the background colour', () => {
    expect(stackGap('#fff')).toEqual({ borderColor: '#fff', borderWidth: 1 });
  });

  it('goes on every stacked bar series under its own item style, and nowhere else', () => {
    const [stacked, hollow, alone, line] = withStackGap(
      [
        { type: 'bar', stack: 's', itemStyle: { color: '#123' } },
        { type: 'bar', stack: 's', itemStyle: { color: '#fff', borderColor: '#888', borderWidth: 2 } },
        { type: 'bar', itemStyle: { color: '#123' } },
        { type: 'line', stack: 's' },
      ],
      '#fff',
    ) as Record<string, unknown>[];
    expect(stacked).toEqual({ type: 'bar', stack: 's', pdStackGap: true, itemStyle: { color: '#123', borderColor: '#fff', borderWidth: 1 } });
    // A series with its own edge keeps it: ECharts draws borders inside the bar, so its neighbours' gaps still show at its joins.
    expect(hollow).toEqual({ type: 'bar', stack: 's', itemStyle: { color: '#fff', borderColor: '#888', borderWidth: 2 } });
    expect(alone).toEqual({ type: 'bar', itemStyle: { color: '#123' } });
    expect(line).toEqual({ type: 'line', stack: 's' });
    // A patterned series without an edge gets one in its own colour, not the gap.
    const [hatched] = withStackGap([{ type: 'bar', stack: 's', itemStyle: { color: '#c00', decal: { symbol: 'rect' } } }], '#fff') as Record<string, unknown>[];
    expect(hatched!['itemStyle']).toEqual({ color: '#c00', decal: { symbol: 'rect' }, borderColor: '#c00', borderWidth: 2 });
  });

  it('fits a bar that keeps 3 device pixels of fill inside its gap on both sides, at each device pixel ratio', () => {
    // The fill is the width less the gap on both sides (review 2026-12-05: the rule took the gap off once).
    expect(STACK_GAP_MIN_FILL_DEVICE_PX).toBe(3);
    expect([stackGapFits(4.9, 1), stackGapFits(5, 1)]).toEqual([false, true]);
    expect([stackGapFits(3.4, 2), stackGapFits(3.5, 2)]).toEqual([false, true]);
  });

  const chart = (series: { gap: boolean; border: number; widths: number[] }[]): StackGapChart => ({
    getModel: () => ({
      eachSeries: (cb) =>
        series.forEach((s, i) =>
          cb(
            {
              subType: 'bar',
              get: (path) => (path === 'pdStackGap' ? s.gap : s.border),
              getData: () => ({ count: () => s.widths.length, getItemLayout: (k) => ({ width: s.widths[k] }) }),
            },
            i,
          ),
        ),
    }),
  });

  it('stackSegmentRects draws every segment at its true height on whole pixels, never inflating a small one (rule NEW-stack-top-true)', () => {
    expect([stackMinSegmentPx(1, 1), stackMinSegmentPx(1, 2), stackMinSegmentPx(0, 1)]).toEqual([5, 4, 3]);
    // Bottom to top: 40 px, a 0.4 px value, 20.3 px. ECharts lays bars out top-down, going up from the base (negative height).
    const rects = stackSegmentRects(
      [
        { x: 10.3, y: 100, width: 15.4, height: -40, lineWidth: 1 },
        { x: 10.3, y: 60, width: 15.4, height: -0.4, lineWidth: 1 },
        { x: 10.3, y: 59.6, width: 15.4, height: -20.3, lineWidth: 1 },
      ],
      1,
    );
    // Edges inside the layout (ceil and floor): 1 px or more always stays between two categories.
    expect(rects).toEqual([
      { x: 11, y: 60, width: 14, height: 40, short: false },
      { x: 11, y: 60, width: 14, height: 0, short: true },
      { x: 11, y: 39, width: 14, height: 21, short: false },
    ]);
    // The top is within half a pixel of the value's top (39.3).
    expect(Math.abs(rects[2]!.y - 39.3)).toBeLessThanOrEqual(0.5);
    // Two edged segments keep 1 px between them, taken from the upper one: the top does not move. An edged segment is as wide as a
    // plain one's fill (1 px in on each side), so the stack's outline is straight.
    const edged = stackSegmentRects([{ x: 0, y: 100, width: 8, height: -20, lineWidth: 2, edged: true }, { x: 0, y: 80, width: 8, height: -20, lineWidth: 2, edged: true }, { x: 0, y: 60, width: 8, height: -20, lineWidth: 1 }], 1);
    expect(edged.map((r) => [r.x, r.width, r.y, r.height])).toEqual([[1, 6, 80, 20], [1, 6, 60, 19], [0, 8, 40, 20]]);
  });

  it('stackSegmentRects keeps an all-small stack at its true height: every segment short, the top within a pixel of the value', () => {
    const small = stackSegmentRects([0, 1, 2].map((i) => ({ x: 0, y: 100 - i * 1.2, width: 8, height: -1.2, lineWidth: 1 })), 1);
    expect(small.every((r) => r.short)).toBe(true);
    expect(Math.abs(small[2]!.y - (100 - 3.6))).toBeLessThanOrEqual(0.5);
    expect(small.reduce((a, r) => a + r.height, 0)).toBe(4);
  });

  it('snapStackBars draws each segment at its rectangle, a short one without its gap border, once', () => {
    type Shape = { x: number; y: number; width: number; height: number };
    type El = { shape: Shape; style: { lineWidth: number; stroke: string }; setShape: (s: Shape) => void; setStyle: (s: { lineWidth: number }) => void };
    const el = (): El => {
      const e: El = {
        shape: { x: 0, y: 0, width: 0, height: 0 },
        style: { lineWidth: 1, stroke: '#fff' },
        setShape: vi.fn((s: Shape) => void (e.shape = s)),
        setStyle: vi.fn((s: { lineWidth: number }) => void (e.style.lineWidth = s.lineWidth)),
      };
      return e;
    };
    const [a, b, c] = [el(), el(), el()];
    const layouts = [{ x: 10.3, y: 100, width: 15.4, height: -40 }, { x: 10.3, y: 60, width: 15.4, height: -2.4 }, { x: 10.3, y: 50, width: 15.4, height: -10 }];
    const els = [a, b, c];
    const series = (i: number) => ({
      subType: 'bar',
      get: (p: string | string[]) => (p === 'stack' ? (i < 2 ? 's' : undefined) : p === 'pdStackGap'),
      getData: () => ({ count: () => 1, getItemLayout: () => layouts[i]!, getItemGraphicEl: () => els[i]!, getItemVisual: () => ({ lineWidth: 1, stroke: '#fff' }) }),
    });
    const chart: StackGapChart = { getModel: () => ({ eachSeries: (cb) => [0, 1, 2].forEach((i) => cb(series(i), i)) }) };
    expect(snapStackBars(chart, 1)).toBe(2);
    // The 2.4 px value is drawn 2 px tall, its true height, without the border that would leave it no fill.
    expect([a.shape, b.shape, b.style.lineWidth]).toEqual([{ x: 11.5, y: 60.5, width: 13, height: 39 }, { x: 11, y: 58, width: 14, height: 2 }, 0]);
    expect(c.setShape, 'a bar outside a stack is left alone').not.toHaveBeenCalled();
    expect(snapStackBars(chart, 1), 'settled').toBe(0);
    // Grown tall enough again, it gets its border back.
    layouts[1] = { x: 10.3, y: 60, width: 15.4, height: -20 };
    snapStackBars(chart, 1);
    expect(b.style.lineWidth).toBe(1);
    // A short top with rounded corners is drawn square: the arc would cover all of its fill.
    const round = el();
    round.shape = { x: 0, y: 0, width: 0, height: 0, r: [2, 2, 0, 0] } as typeof round.shape;
    const rounded: StackGapChart = { getModel: () => ({ eachSeries: (cb) => cb({ subType: 'bar', get: (p) => (p === 'stack' ? 's' : true), getData: () => ({ count: () => 1, getItemLayout: () => ({ x: 1, y: 50, width: 6, height: -2 }), getItemGraphicEl: () => round, getItemVisual: () => ({ lineWidth: 1, stroke: '#fff' }) }) }, 0) }) };
    snapStackBars(rounded, 1);
    expect((round.shape as { r?: unknown }).r).toBe(0);
    expect(snapStackBars(rounded, 1)).toBe(0);
    // A zero value (height 0) is left out of the drawing: its border would draw a line over its neighbour.
    const empty = { ...el(), ignore: false, markRedraw: vi.fn() };
    const one: StackGapChart = { getModel: () => ({ eachSeries: (cb) => cb({ subType: 'bar', get: (p) => (p === 'stack' ? 's' : true), getData: () => ({ count: () => 1, getItemLayout: () => ({ x: 1, y: 50, width: 4, height: 0 }), getItemGraphicEl: () => empty, getItemVisual: () => ({ lineWidth: 1, stroke: '#fff' }) }) }, 0) }) };
    expect(snapStackBars(one, 1)).toBe(1);
    expect(empty.ignore).toBe(true);
    expect(snapStackBars(one, 1)).toBe(0);
  });

  it('settleStackDrawing runs the post-draw pass to the end for an off-screen export', () => {
    type Shape = { x: number; y: number; width: number; height: number };
    const el = { shape: { x: 0, y: 0, width: 0, height: 0 } as Shape, style: { lineWidth: 1, stroke: '#fff' }, setShape: vi.fn((s: Shape) => void (el.shape = s)), setStyle: vi.fn() };
    let border = 1;
    const chart = {
      setOption: vi.fn((o: { series: { itemStyle?: { borderWidth: number } }[] }) => void (border = o.series[0]?.itemStyle?.borderWidth ?? border)),
      getModel: () => ({
        eachSeries: (cb: Parameters<ReturnType<StackGapChart['getModel']>['eachSeries']>[0]) =>
          cb({ subType: 'bar', get: (p) => (p === 'stack' ? 's' : p === 'pdStackGap' ? true : border), getData: () => ({ count: () => 1, getItemLayout: () => ({ x: 0.3, y: 50, width: 3, height: -20 }), getItemGraphicEl: () => el, getItemVisual: () => ({ lineWidth: border, stroke: '#fff' }) }) }, 0),
      }),
    };
    settleStackDrawing(chart, 1);
    expect(chart.setOption).toHaveBeenCalledWith({ series: [{ itemStyle: { borderWidth: 0 } }] });
    expect(el.shape).toEqual({ x: 1, y: 30, width: 2, height: 20 });
  });

  it('maxBucketsForWidth lays bars out 7 px wide: 5 px drawn (3 px of fill inside the gap) after whole pixels take up to 2 px', () => {
    expect([MIN_BAR_PX, BUCKET_BAR_PX]).toEqual([4, 7]);
    expect([maxBucketsForWidth(1000), maxBucketsForWidth(137), maxBucketsForWidth(0), maxBucketsForWidth(1000, 1)]).toEqual([114, 15, 1, 142]);
    for (const w of [137, 480, 1100]) expect(stackGapFits((w / maxBucketsForWidth(w)) * 0.8 - BAR_ROUNDING_PX, 1)).toBe(true);
  });

  it('withPatternEdge edges a patterned style in its own colour, and leaves others alone (rule NEW-pattern-has-edge)', () => {
    expect(withPatternEdge({ color: '#c00', decal: { symbol: 'rect' } })).toEqual({ color: '#c00', decal: { symbol: 'rect' }, borderColor: '#c00', borderWidth: PATTERN_EDGE_PX });
    expect(PATTERN_EDGE_PX).toBe(2);
    expect(withPatternEdge({ color: '#c00' })).toEqual({ color: '#c00' });
    expect(withPatternEdge({ color: '#fff', decal: {}, borderColor: '#888', borderWidth: 2 })).toEqual({ color: '#fff', decal: {}, borderColor: '#888', borderWidth: 2 });
  });

  it('drops the border of a series whose narrowest drawn bar is too thin, and puts it back when it is wide enough', () => {
    expect(stackGapPatch(chart([{ gap: true, border: 1, widths: [10, 3] }, { gap: false, border: 1, widths: [3] }]), 1)).toEqual({ series: [{ itemStyle: { borderWidth: 0 } }, {}] });
    expect(stackGapPatch(chart([{ gap: true, border: 0, widths: [10, 4] }]), 2)).toEqual({ series: [{ itemStyle: { borderWidth: 1 } }] });
    expect(stackGapPatch(chart([{ gap: true, border: 1, widths: [10, 8] }]), 1)).toBeNull();
  });
});
