import { gridLayoutProblems, plotBoxes } from './grid-layout';

const axes = (n: number) => ({
  xAxis: Array.from({ length: n }, (_, i) => ({ type: 'value', gridIndex: i, min: 0, max: 10 })),
  yAxis: Array.from({ length: n }, (_, i) => ({ type: 'value', gridIndex: i, min: 0, max: i === 0 ? 10 : 1_000_000 })),
  series: Array.from({ length: n }, (_, i) => ({ type: 'line', xAxisIndex: i, yAxisIndex: i, data: [[0, 1], [10, 2]] })),
});

describe('gridLayoutProblems', () => {
  it('passes stacked panels with stated insets that share an x axis', () => {
    const option = { ...axes(2), grid: [{ left: 90, right: 10, top: 10, height: 100 }, { left: 90, right: 10, top: 150, height: 100 }], dataZoom: [{ type: 'inside', xAxisIndex: [0, 1] }] };
    expect(gridLayoutProblems(option)).toEqual([]);
  });

  it('finds stated insets too narrow for one panel\'s labels (ECharts 6 then keeps them inside the chart by moving that plot)', () => {
    const option = { ...axes(2), grid: [{ left: 40, right: 10, top: 10, height: 100 }, { left: 40, right: 10, top: 150, height: 100 }], dataZoom: [{ type: 'inside', xAxisIndex: [0, 1] }] };
    expect(gridLayoutProblems(option)).toEqual([expect.stringMatching(/^grids 0 and 1 share an x axis/)]);
  });

  it('finds panels that share an x axis but start at different x (each grid with its own containLabel)', () => {
    const option = { ...axes(2), grid: [{ left: 10, right: 10, top: 10, height: 100, containLabel: true }, { left: 10, right: 10, top: 150, height: 100, containLabel: true }], axisPointer: { link: [{ xAxisIndex: 'all' }] } };
    const problems = gridLayoutProblems(option);
    expect(problems.some((p) => p.startsWith('grids 0 and 1 share an x axis'))).toBe(true);
    expect(problems.filter((p) => p.includes('containLabel'))).toHaveLength(2);
  });

  it('takes panels with the same categories as one axis, even without a link', () => {
    const cat = (gridIndex: number) => ({ type: 'category', gridIndex, data: ['a', 'b', 'c'] });
    const option = { ...axes(2), xAxis: [cat(0), cat(1)], series: [{ type: 'bar', data: [1, 2, 3] }, { type: 'line', xAxisIndex: 1, yAxisIndex: 1, data: [1, 2_000_000, 3] }], grid: [{ left: 40, right: 10, top: 10, height: 100 }, { left: 40, right: 10, top: 150, height: 100 }] };
    expect(gridLayoutProblems(option)).toEqual([expect.stringMatching(/^grids 0 and 1 share an x axis/)]);
  });

  it('finds a plot its labels squeezed to nothing', () => {
    const option = { ...axes(1), grid: [{ left: 790, right: 0, top: 10, bottom: 10, containLabel: true }] };
    expect(plotBoxes(option)[0]!.width).toBeLessThan(1);
    expect(gridLayoutProblems(option)[0]).toMatch(/^grid 0: the plot is -?\d+ x \d+ px$/);
  });
});
