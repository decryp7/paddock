import { describe, expect, it } from 'vitest';
import { legendKeyStyle, seriesMarkStyle } from './legend-key';

const option = {
  legend: { data: ['A', { name: 'B', itemStyle: { borderColor: '#000', borderWidth: 1 } }] },
  series: [
    { name: 'A', itemStyle: { color: '#eee', decal: { symbol: 'rect' } } },
    { name: 'B', itemStyle: { color: '#ddd' } },
  ],
};

describe('legendKeyStyle', () => {
  it('is the series style when the legend entry says nothing (ECharts inherits it)', () => {
    expect(legendKeyStyle(option, 'A')).toEqual(seriesMarkStyle(option, 'A'));
    expect(legendKeyStyle(option, 'A')).toEqual({ color: '#eee', decal: { symbol: 'rect' } });
  });

  it('takes the legend entry’s own border over the bar’s, so a spec can see a swatch that differs from its mark', () => {
    expect(legendKeyStyle(option, 'B')).toEqual({ color: '#ddd', borderColor: '#000', borderWidth: 1 });
    expect(legendKeyStyle(option, 'B')).not.toEqual(seriesMarkStyle(option, 'B'));
  });

  it('refuses a name no series has', () => {
    expect(() => legendKeyStyle(option, 'C')).toThrow('no series named C');
  });
});
