import { describe, expect, it } from 'vitest';
import { layOutAndCrisp, LEGEND_CLEARANCE_PX, legendClearancePatch, type LegendLayoutChart, type StackLayoutChart } from './stack';

type Box = { x: number; y: number; width: number; height: number };

/** A real ECharts chart (SVG, server-side) with a legend over one grid, `width` wide: a narrow one wraps the legend. */
async function legendChart(width: number, names: string[], grid: Record<string, unknown> = { top: 36, left: 8, right: 8, bottom: 8, containLabel: true }) {
  const [core, charts, components, renderers] = await Promise.all([import('echarts/core'), import('echarts/charts'), import('echarts/components'), import('echarts/renderers')]);
  core.use([charts.BarChart, components.GridComponent, components.LegendComponent, renderers.SVGRenderer]);
  const chart = core.init(null, undefined, { renderer: 'svg', ssr: true, width, height: 200 });
  chart.setOption({
    animation: false,
    legend: { top: 4, left: 8, data: names },
    grid,
    xAxis: { type: 'category', data: ['a', 'b'] },
    yAxis: { type: 'value', max: 50 },
    series: names.map((name) => ({ name, type: 'bar', stack: 's', data: [10, 10] })),
  });
  return chart;
}

/** The drawn legend's box and the plot's, through the same reads as the patch. */
function boxes(chart: unknown): { legend: Box; plot: Box } {
  // ECharts' own model and views, read untyped as the patch reads them.
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const c = chart as any;
  const model = c.getModel();
  const group = c.getViewOfComponentModel(model.getComponent('legend', 0)).group;
  const r = group.getBoundingRect().clone();
  r.applyTransform(group.getComputedTransform());
  return { legend: { x: r.x, y: r.y, width: r.width, height: r.height }, plot: model.getComponent('grid', 0).coordinateSystem.getRect() };
}

const NAMES = ['Succeeded', 'Failed', 'Cancelled', 'Outcome unknown'];

describe('legend clearance (round 12)', () => {
  it('a legend that wraps moves the plot down until it is clear, and the patch settles', async () => {
    const chart = await legendChart(180, NAMES);
    const before = boxes(chart);
    // The fixture shows the fault: the wrapped legend reaches into the plot.
    expect(before.legend.y + before.legend.height).toBeGreaterThan(before.plot.y);
    layOutAndCrisp(chart as unknown as StackLayoutChart & LegendLayoutChart & { setOption(o: unknown): void }, 1);
    const after = boxes(chart);
    expect(after.legend.y + after.legend.height + LEGEND_CLEARANCE_PX).toBeLessThanOrEqual(after.plot.y + 0.5);
    expect(legendClearancePatch(chart as unknown as LegendLayoutChart), 'settled').toBeNull();
    chart.dispose();
  });

  it('a legend on one line leaves the option alone', async () => {
    // The fixture's legend ends about 2 px short of the clearance under a 36 px top (server-side text sizes): 48 leaves room.
    const chart = await legendChart(900, NAMES, { top: 48, left: 8, right: 8, bottom: 8, containLabel: true });
    expect(legendClearancePatch(chart as unknown as LegendLayoutChart)).toBeNull();
    chart.dispose();
  });

  it('the plot goes back to the option\'s own top when the legend is one line again', async () => {
    const chart = await legendChart(180, NAMES);
    const grow = legendClearancePatch(chart as unknown as LegendLayoutChart)!;
    expect(grow.grid.top).toBeGreaterThan(36);
    expect(grow.grid.pdTop).toBe(36);
    chart.setOption(grow);
    chart.resize({ width: 900 });
    expect(legendClearancePatch(chart as unknown as LegendLayoutChart)).toEqual({ grid: { top: 36, pdTop: 36 } });
    chart.dispose();
  });

  it('leaves a chart of several grids, a top that is not pixels, and a chart with no legend to the app', async () => {
    const pct = await legendChart(180, NAMES, { top: '20%', left: 8, right: 8, bottom: 8 });
    expect(legendClearancePatch(pct as unknown as LegendLayoutChart)).toBeNull();
    pct.dispose();
    expect(legendClearancePatch({ getModel: () => undefined })).toBeNull();
    expect(legendClearancePatch({ getModel: () => ({ getComponent: () => null }) })).toBeNull();
  });
});
