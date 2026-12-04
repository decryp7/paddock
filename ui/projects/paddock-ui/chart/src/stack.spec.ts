import { PD_BAR_RADIUS, SEPARATOR_MIN_PX, separatorDrawn, separatorShape, stackCorners, stackSeparatorSeries, stackTops, type SeparatorApi } from './stack';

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

describe('stack separators (user decision 267)', () => {
  /** A fake custom-series api: x maps to x * 10 + 0.4 px, a value to 100.6 - value * 2 px (both off the pixel grid). */
  const api = (row: number[]): SeparatorApi => ({
    value: (dim) => row[dim] ?? NaN,
    coord: ([x, y]) => [x * 10 + 0.4, 100.6 - y * 2],
    size: ([dx = 0, dy = 0]) => [dx * 10, dy * 2],
  });

  it('draws one row in the background colour at each join, on the pixel grid, across the slot', () => {
    const gap = separatorShape(api([3, 5, 5, 4]), 1, '#fff')!;
    expect(gap.style.fill).toBe('#fff');
    // The join line is at 100.6 - 10 = 90.6: the gap is row 90, so the segment above keeps rows to 89 and the one below rows from 91.
    expect(gap.shape).toEqual({ x: 25, y: 90, width: 11, height: 1 });
  });

  it('leaves out the gap where a segment is under SEPARATOR_MIN_PX tall: one row of gap would leave it under 2 px of fill', () => {
    expect(SEPARATOR_MIN_PX).toBe(3);
    expect([separatorDrawn(3, 3), separatorDrawn(2.9, 10), separatorDrawn(10, 2)]).toEqual([true, false, false]);
    expect(separatorShape(api([3, 5, 5, 1]), 1, '#fff'), 'a value of 1 is 2 px tall').toBeNull();
  });

  it('lists every join of every stack, and nothing for a lone series or an unstacked one', () => {
    const series = [
      { type: 'bar', stack: 's', data: [2, 0, 3] },
      { type: 'bar', stack: 's', data: [1, 4, null] },
      { type: 'bar', stack: 's', data: [{ value: 5 }, 1, 2] },
      { type: 'bar', data: [9, 9, 9] },
      { type: 'line', stack: 's', data: [1, 1, 1] },
    ];
    const [sep, more] = stackSeparatorSeries(series, '#fff') as { type: string; silent: boolean; tooltip: { show: boolean }; data: number[][] }[];
    expect(more).toBeUndefined();
    expect([sep!.type, sep!.silent, sep!.tooltip.show]).toEqual(['custom', true, false]);
    // [x, join, segment below, segment above]: category 0 has 2 | 1 | 5, category 1 has 4 | 1 (the 0 is no segment), category 2 has 3 | 2.
    expect(sep!.data).toEqual([[0, 2, 2, 1], [0, 3, 1, 5], [1, 4, 4, 1], [2, 3, 3, 2]]);
    expect(stackSeparatorSeries([{ type: 'bar', stack: 's', data: [1] }], '#fff')).toEqual([]);
  });

  it('reads time stacks ([x, value] pairs) and takes the slot from the smallest step', () => {
    const t = (vs: number[]) => vs.map((v, i) => [1000 + i * 60_000, v]);
    const [sep] = stackSeparatorSeries([{ type: 'bar', stack: 'a', data: t([1, 1]) }, { type: 'bar', stack: 'a', data: t([2, 2]) }], '#000') as { data: number[][]; renderItem: (p: unknown, a: SeparatorApi) => unknown }[];
    expect(sep!.data).toEqual([[1000, 1, 1, 2], [61_000, 1, 1, 2]]);
    const shape = sep!.renderItem(null, { value: (d) => [1000, 1, 1, 2][d] ?? NaN, coord: () => [50, 40.5], size: ([dx = 0, dy = 0]) => [dx / 6000, dy * 4] }) as { shape: { width: number } };
    expect(shape.shape.width).toBe(10);
  });
});
