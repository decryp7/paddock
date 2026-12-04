import { PD_BAR_RADIUS, stackCorners, stackTops } from './stack';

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
