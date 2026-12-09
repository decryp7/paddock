import { describe, expect, it } from 'vitest';
import { MARK_Z, marksBeneath } from './marks';

describe('marksBeneath (user decision 329)', () => {
  it('draws every reference line and band beneath the data, with no halo on the mark or its items', () => {
    const option = {
      series: [
        { type: 'bar', data: [1, 2] },
        {
          type: 'line',
          markLine: { silent: true, lineStyle: { color: '#888', shadowColor: '#fff', shadowBlur: 4 }, data: [{ xAxis: 3, lineStyle: { color: '#c00', shadowColor: '#fff', shadowBlur: 4 } }] },
          markArea: { itemStyle: { color: '#eee' }, data: [[{ xAxis: 1 }, { xAxis: 2 }]] },
          markPoint: { data: [{ coord: [1, 1] }] },
        },
      ],
    };
    const out = marksBeneath(option);
    const s = out.series[1] as unknown as Record<string, Record<string, unknown>>;
    expect(s['markLine']!['z']).toBe(MARK_Z);
    expect(s['markLine']!['lineStyle']).toEqual({ color: '#888' });
    expect((s['markLine']!['data'] as Record<string, unknown>[])[0]).toEqual({ xAxis: 3, lineStyle: { color: '#c00' } });
    expect(s['markArea']!['z']).toBe(MARK_Z);
    expect(s['markArea']!['data']).toEqual([[{ xAxis: 1 }, { xAxis: 2 }]]);
    // A point on a line is not a reference line: left as it is.
    expect(s['markPoint']).toEqual({ data: [{ coord: [1, 1] }] });
    // The series without marks and the input are untouched.
    expect(out.series[0]).toBe(option.series[0]);
    expect((option.series[1]!.markLine as Record<string, unknown>)['z']).toBeUndefined();
  });

  it('overrides a mark set above the data (a z of its own): beneath is the family rule, not a default to opt out of', () => {
    const out = marksBeneath({ series: [{ type: 'bar', markLine: { z: 10, data: [] } }] });
    expect((out.series[0]!.markLine as { z: number }).z).toBe(MARK_Z);
  });

  it('returns an option with no marks as it is, and copes with odd input', () => {
    const plain = { series: [{ type: 'bar', data: [1] }] };
    expect(marksBeneath(plain)).toBe(plain);
    expect(marksBeneath({})).toEqual({});
    expect(marksBeneath({ series: null })).toEqual({ series: null });
    const single = marksBeneath({ series: { type: 'line', markLine: { data: [] } } }) as unknown as { series: { markLine: { z: number } } };
    expect(single.series.markLine.z).toBe(MARK_Z);
  });

  it('draws beneath bars in real ECharts: the mark line comes before the bars in paint order', async () => {
    const [core, charts, components, renderers] = await Promise.all([import('echarts/core'), import('echarts/charts'), import('echarts/components'), import('echarts/renderers')]);
    core.use([charts.BarChart, components.GridComponent, components.MarkLineComponent, renderers.SVGRenderer]);
    const chart = core.init(null, undefined, { renderer: 'svg', ssr: true, width: 200, height: 120 });
    chart.setOption(
      marksBeneath({
        animation: false,
        xAxis: { type: 'category', data: ['a', 'b'] },
        yAxis: { type: 'value', max: 10 },
        series: [{ type: 'bar', data: [8, 8], itemStyle: { color: '#123456' }, markLine: { symbol: 'none', silent: true, lineStyle: { color: '#abcdef', shadowBlur: 4, shadowColor: '#ffffff' }, data: [{ yAxis: 5 }] } }],
      }),
    );
    const svg = chart.renderToSVGString();
    chart.dispose();
    const [line, bar] = [svg.indexOf('#abcdef'), svg.indexOf('#123456')];
    expect(line).toBeGreaterThan(-1);
    expect(bar).toBeGreaterThan(-1);
    expect(line, 'the mark line is painted first, under the bars').toBeLessThan(bar);
    expect(svg).not.toMatch(/filter|shadow/i);
  });
});
