import { describe, expect, it, vi } from 'vitest';
import { MIN_BAR_PX, maxBucketsForWidth, PATTERN_EDGE_PX, PD_BAR_RADIUS, snapStackBars, stackMinSegmentPx, stackSegmentRects, withPatternEdge, STACK_GAP_MIN_FILL_DEVICE_PX, stackCorners, stackGap, stackGapFits, stackGapPatch, stackTops, withStackGap, type StackGapChart } from './stack';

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

  it('fits a bar that keeps 3 device pixels of fill inside it, at each device pixel ratio', () => {
    expect(STACK_GAP_MIN_FILL_DEVICE_PX).toBe(3);
    expect([stackGapFits(3.9, 1), stackGapFits(4, 1)]).toEqual([false, true]);
    expect([stackGapFits(2.4, 2), stackGapFits(2.5, 2)]).toEqual([false, true]);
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

  it('stackSegmentRects keeps a stack on whole pixels and gives a small segment its minimum, taken from the segment above', () => {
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
    expect(rects).toEqual([
      { x: 10, y: 60, width: 16, height: 40 },
      { x: 10, y: 55, width: 16, height: 5 },
      { x: 10, y: 39, width: 16, height: 16 },
    ]);
    // The top segment squeezed under its minimum makes the bar grow, by no more than that minimum.
    const grown = stackSegmentRects([{ x: 0, y: 50, width: 8, height: -0.2, lineWidth: 1 }, { x: 0, y: 49.8, width: 8, height: -1, lineWidth: 1 }], 1);
    expect(grown.map((r) => [r.y, r.height])).toEqual([[45, 5], [40, 5]]);
    // Two edged segments (Failed on Cancelled) get a 1 px gap between them; an edged one on a gapped one needs none.
    const edged = stackSegmentRects([{ x: 0, y: 100, width: 8, height: -20, lineWidth: 1, edged: true }, { x: 0, y: 80, width: 8, height: -20, lineWidth: 1, edged: true }, { x: 0, y: 60, width: 8, height: -20, lineWidth: 1 }], 1);
    expect(edged.map((r) => [r.y, r.height])).toEqual([[80, 20], [60, 19], [40, 20]]);
  });

  it('snapStackBars sets each segment to its rectangle less its border, once', () => {
    type Shape = { x: number; y: number; width: number; height: number };
    type El = { shape: Shape; style: { lineWidth: number; stroke: string }; setShape: (s: Shape) => void };
    const el = (): El => {
      const e: El = { shape: { x: 0, y: 0, width: 0, height: 0 }, style: { lineWidth: 1, stroke: '#fff' }, setShape: vi.fn((s: Shape) => void (e.shape = s)) };
      return e;
    };
    const [a, b, c] = [el(), el(), el()];
    const layouts = [{ x: 10.3, y: 100, width: 15.4, height: -40 }, { x: 10.3, y: 60, width: 15.4, height: -0.4 }, { x: 10.3, y: 50, width: 15.4, height: -10 }];
    const els = [a, b, c];
    const chart: StackGapChart = {
      getModel: () => ({
        eachSeries: (cb) =>
          [0, 1, 2].forEach((i) =>
            cb({ subType: 'bar', get: (p) => (p === 'stack' ? (i < 2 ? 's' : undefined) : p === 'pdStackGap'), getData: () => ({ count: () => 1, getItemLayout: () => layouts[i]!, getItemGraphicEl: () => els[i]! }) }, i),
          ),
      }),
    };
    expect(snapStackBars(chart, 1)).toBe(2);
    expect([a.shape, b.shape]).toEqual([
      { x: 10.5, y: 60.5, width: 15, height: 39 },
      { x: 10.5, y: 55.5, width: 15, height: 4 },
    ]);
    expect(c.setShape, 'a bar outside a stack is left alone').not.toHaveBeenCalled();
    // A short top with rounded corners is drawn square: the arc would cover all of its fill.
    const round = el();
    round.shape = { x: 0, y: 0, width: 0, height: 0, r: [2, 2, 0, 0] } as typeof round.shape;
    const rounded: StackGapChart = { getModel: () => ({ eachSeries: (cb) => cb({ subType: 'bar', get: (p) => (p === 'stack' ? 's' : true), getData: () => ({ count: () => 1, getItemLayout: () => ({ x: 1, y: 50, width: 6, height: -2 }), getItemGraphicEl: () => round }) }, 0) }) };
    expect(snapStackBars(rounded, 1)).toBe(1);
    expect((round.shape as { r?: unknown }).r).toBe(0);
    expect(snapStackBars(rounded, 1)).toBe(0);
    // A zero value (height 0) is left out of the drawing: its border would draw a line over its neighbour.
    const empty = { ...el(), ignore: false, markRedraw: vi.fn() };
    const one: StackGapChart = { getModel: () => ({ eachSeries: (cb) => cb({ subType: 'bar', get: (p) => (p === 'stack' ? 's' : true), getData: () => ({ count: () => 1, getItemLayout: () => ({ x: 1, y: 50, width: 4, height: 0 }), getItemGraphicEl: () => empty }) }, 0) }) };
    expect(snapStackBars(one, 1)).toBe(1);
    expect(empty.ignore).toBe(true);
    expect(snapStackBars(one, 1)).toBe(0);
    expect(snapStackBars(chart, 1), 'settled').toBe(0);
  });

  it('maxBucketsForWidth keeps every bar at least 4 px wide (decision 272)', () => {
    expect(MIN_BAR_PX).toBe(4);
    // A bar is laid out at least 5 px wide, so it is at least 4 px once its edges are on whole pixels.
    expect([maxBucketsForWidth(1000), maxBucketsForWidth(137), maxBucketsForWidth(0), maxBucketsForWidth(1000, 1)]).toEqual([160, 21, 1, 200]);
    for (const w of [137, 480, 1100]) expect((w / maxBucketsForWidth(w)) * 0.8).toBeGreaterThanOrEqual(MIN_BAR_PX + 1);
  });

  it('withPatternEdge edges a patterned style in its own colour, and leaves others alone (rule NEW-pattern-has-edge)', () => {
    expect(withPatternEdge({ color: '#c00', decal: { symbol: 'rect' } })).toEqual({ color: '#c00', decal: { symbol: 'rect' }, borderColor: '#c00', borderWidth: PATTERN_EDGE_PX });
    expect(PATTERN_EDGE_PX).toBe(2);
    expect(withPatternEdge({ color: '#c00' })).toEqual({ color: '#c00' });
    expect(withPatternEdge({ color: '#fff', decal: {}, borderColor: '#888', borderWidth: 2 })).toEqual({ color: '#fff', decal: {}, borderColor: '#888', borderWidth: 2 });
  });

  it('drops the border of a series whose narrowest drawn bar is too thin, and puts it back when it is wide enough', () => {
    expect(stackGapPatch(chart([{ gap: true, border: 1, widths: [10, 3] }, { gap: false, border: 1, widths: [3] }]), 1)).toEqual({ series: [{ itemStyle: { borderWidth: 0 } }, {}] });
    expect(stackGapPatch(chart([{ gap: true, border: 0, widths: [10, 3] }]), 2)).toEqual({ series: [{ itemStyle: { borderWidth: 1 } }] });
    expect(stackGapPatch(chart([{ gap: true, border: 1, widths: [10, 8] }]), 1)).toBeNull();
  });
});
