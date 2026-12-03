import { legendKeyStyle, seriesMarkStyle } from '@decryp7/paddock-ui/testing';
import type { EChartsCoreOption } from 'echarts/core';
import { MIN_BOX_OUTLINE_PX } from '../timeline/histogram';
import { applyLevelOutlines } from './level-outline';

interface S {
  type: string;
  name: string;
  stack?: string;
  data: unknown[];
  itemStyle?: { borderColor?: string; borderWidth?: number };
  debriefOutline?: string;
  tooltip?: { show: boolean };
  silent?: boolean;
}

const option = (points: number): EChartsCoreOption => ({
  legend: { top: 0 },
  series: [
    { type: 'bar', name: 'Warning', stack: 'events', itemStyle: { color: '#a60' }, data: Array.from({ length: points }, (_, i) => [i * 1000, 2]) },
    { type: 'bar', name: 'Information', stack: 'events', debriefOutline: '#667', itemStyle: { color: '#dde' }, data: Array.from({ length: points }, (_, i) => [i * 1000, i % 4 === 0 ? 0 : 5]) },
  ],
});
const drawn = (o: EChartsCoreOption): S[] => (o as { series: S[] }).series;
const barPx = (plot: number, points: number) => (plot / points) * 0.8;

describe('applyLevelOutlines at real bar widths', () => {
  it('draws no box stroke on 3 px bars (300 points in 1100 px) and a stack-top line instead', () => {
    expect(barPx(1100, 300)).toBeLessThan(MIN_BOX_OUTLINE_PX);
    const series = drawn(applyLevelOutlines(option(300), 1100));
    const info = series.find((s) => s.name === 'Information')!;
    expect(info.itemStyle?.borderWidth, 'a box stroke would cover the fill').toBeUndefined();
    expect(info.debriefOutline, 'the flag never reaches ECharts').toBeUndefined();
    const edge = series.find((s) => s.type === 'line')!;
    expect(edge.name).toBe('Information (top edge)');
    // The line sits on the top of the stack (Warning 2 + Information 5), and has a gap where Information has no segment.
    expect(edge.data.slice(0, 5)).toEqual([[0, null], [1000, 7], [2000, 7], [3000, 7], [4000, null]]);
    expect(edge.silent).toBe(true);
    expect(edge.tooltip).toEqual({ show: false });
  });

  it('draws the 1 px box outline and no line on bars 6 px wide or more', () => {
    expect(barPx(1100, 100)).toBeGreaterThanOrEqual(MIN_BOX_OUTLINE_PX);
    const series = drawn(applyLevelOutlines(option(100), 1100));
    expect(series.find((s) => s.name === 'Information')?.itemStyle).toEqual({ color: '#dde', borderColor: '#667', borderWidth: 1 });
    expect(series.some((s) => s.type === 'line')).toBe(false);
  });

  it('flips at the threshold for the same data', () => {
    const points = 200;
    const wide = drawn(applyLevelOutlines(option(points), (points * MIN_BOX_OUTLINE_PX) / 0.8 + 1));
    const narrow = drawn(applyLevelOutlines(option(points), (points * MIN_BOX_OUTLINE_PX) / 0.8 - 5));
    expect([wide.some((s) => s.type === 'line'), narrow.some((s) => s.type === 'line')]).toEqual([false, true]);
    expect(wide.find((s) => s.name === 'Information')?.itemStyle?.borderWidth).toBe(1);
    expect(narrow.find((s) => s.name === 'Information')?.itemStyle?.borderWidth).toBeUndefined();
  });

  it('keeps the added lines out of the legend, and leaves an option without quiet levels untouched', () => {
    const o = applyLevelOutlines(option(300), 1100) as { legend: { data: { name: string }[] } };
    expect(o.legend.data.map((e) => e.name)).toEqual(['Warning', 'Information']);
    const plain: EChartsCoreOption = { series: [{ type: 'bar', name: 'Error', data: [[0, 1]] }] };
    expect(applyLevelOutlines(plain, 1100)).toBe(plain);
  });

  describe('the legend key repeats the drawn mark (fill and outline)', () => {
    it('on wide bars the swatch is the bar: the same fill and the same box outline', () => {
      const o = applyLevelOutlines(option(100), 1100);
      expect(legendKeyStyle(o, 'Information')).toEqual(seriesMarkStyle(o, 'Information'));
      expect(legendKeyStyle(o, 'Information')).toMatchObject({ borderColor: '#667', borderWidth: 1 });
    });

    it('on thin bars the bar has no border but the swatch keeps the outline the stack-top line draws', () => {
      const o = applyLevelOutlines(option(300), 1100);
      const edge = drawn(o).find((s) => s.type === 'line') as unknown as { lineStyle: { color: string; width: number } };
      const key = legendKeyStyle(o, 'Information');
      expect(key.borderColor, 'the swatch outline is the drawn top line').toBe(edge.lineStyle.color);
      expect(key.borderWidth).toBe(edge.lineStyle.width);
      expect(seriesMarkStyle(o, 'Information').borderColor).toBeUndefined();
      // The fill of the swatch is the bar's fill, and a level without an outline gets no border.
      expect(key.color).toBe(seriesMarkStyle(o, 'Information').color);
      expect(legendKeyStyle(o, 'Warning').borderColor).toBeUndefined();
    });
  });
});
