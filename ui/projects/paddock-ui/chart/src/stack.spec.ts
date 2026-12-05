import { describe, expect, it, vi } from 'vitest';
import { PD_BAR_RADIUS, snappedBar, snapStackBars, STACK_GAP_MIN_FILL_DEVICE_PX, stackCorners, stackGap, stackGapFits, stackGapPatch, stackTops, withStackGap, type StackGapChart } from './stack';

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

  it('snappedBar puts the outer edges of a bordered bar on whole pixels, a bar drawn up from its base too', () => {
    // A 1 px border drawn inside: the shape is the layout inset by 0.5, so its outer edges are 0.5 outside it.
    expect(snappedBar({ x: 10.3, y: 20.8, width: 15.4, height: 30.3 }, 1)).toEqual({ x: 10.5, y: 20.5, width: 15, height: 31 });
    // Negative height (ECharts' layout of a bar going up): the same rectangle, normalised.
    expect(snappedBar({ x: 10.3, y: 51.1, width: 15.4, height: -30.3 }, 1)).toEqual({ x: 10.5, y: 20.5, width: 15, height: 31 });
    // No border: the edges themselves go on whole pixels.
    expect(snappedBar({ x: 10.3, y: 20.6, width: 4.4, height: 3.1 }, 0)).toEqual({ x: 10, y: 21, width: 5, height: 3 });
  });

  it('snaps every drawn segment of a stack once, and leaves bars outside a stack alone', () => {
    type Shape = { x: number; y: number; width: number; height: number };
    type El = { shape: Shape; style: { lineWidth: number; stroke: string }; setShape: (s: Shape) => void };
    const el = (y: number): El => {
      const e: El = { shape: { x: 10.3, y, width: 15.4, height: 30.3 }, style: { lineWidth: 1, stroke: '#fff' }, setShape: vi.fn((s: Shape) => void (e.shape = s)) };
      return e;
    };
    const els: (El | null)[][] = [[el(20.8), null], [el(20.8)]];
    const chart: StackGapChart = {
      getModel: () => ({
        eachSeries: (cb) =>
          [{ stack: 's', els: els[0]! }, { stack: undefined, els: els[1]! }].forEach((s, i) =>
            cb({ subType: 'bar', get: (p) => (p === 'stack' ? s.stack : undefined), getData: () => ({ count: () => s.els.length, getItemLayout: () => null, getItemGraphicEl: (k) => s.els[k] }) }, i),
          ),
      }),
    };
    expect(snapStackBars(chart)).toBe(1);
    expect(els[0]![0]!.shape).toEqual({ x: 10.5, y: 20.5, width: 15, height: 31 });
    expect(els[1]![0]!.setShape).not.toHaveBeenCalled();
    expect(snapStackBars(chart), 'a second call after the redraw changes nothing').toBe(0);
  });

  it('draws a gap-bordered segment too short for 3 device pixels of fill without its border, over its whole rectangle', () => {
    type Shape = { x: number; y: number; width: number; height: number };
    const style = { lineWidth: 1, stroke: '#fff' };
    const el = { shape: { x: 10.5, y: 20.5, width: 15, height: 2 } as Shape, style, setShape: vi.fn((s: Shape) => void (el.shape = s)), setStyle: vi.fn((s: { lineWidth: number }) => void (style.lineWidth = s.lineWidth)) };
    const chart: StackGapChart = {
      getModel: () => ({
        eachSeries: (cb) => cb({ subType: 'bar', get: (p) => (p === 'stack' ? 's' : p === 'pdStackGap'), getData: () => ({ count: () => 1, getItemLayout: () => null, getItemGraphicEl: () => el }) }, 0),
      }),
    };
    // 3 px outer, 2 px inside the border: under 3 device pixels at a ratio of 1.
    expect(snapStackBars(chart, 1)).toBe(1);
    expect([el.shape, style.lineWidth]).toEqual([{ x: 10, y: 20, width: 16, height: 3 }, 0]);
    expect(snapStackBars(chart, 1), 'settled').toBe(0);
  });

  it('drops the border of a series whose narrowest drawn bar is too thin, and puts it back when it is wide enough', () => {
    expect(stackGapPatch(chart([{ gap: true, border: 1, widths: [10, 3] }, { gap: false, border: 1, widths: [3] }]), 1)).toEqual({ series: [{ itemStyle: { borderWidth: 0 } }, {}] });
    expect(stackGapPatch(chart([{ gap: true, border: 0, widths: [10, 3] }]), 2)).toEqual({ series: [{ itemStyle: { borderWidth: 1 } }] });
    expect(stackGapPatch(chart([{ gap: true, border: 1, widths: [10, 8] }]), 1)).toBeNull();
  });
});
