import { PD_ECHARTS, type PdEchartsLib } from '@decryp7/paddock-ui/chart';

/**
 * ECharts with only the parts Spotter's charts use (bar and line, the custom chart a stack's separators are drawn with, grid,
 * tooltip, legend, and the aria component the failed bars' decal needs), loaded when the first chart is shown. It is `pd-chart`'s loader extension point, so the bundle stays small.
 */
async function loadEcharts(): Promise<PdEchartsLib> {
  const [core, charts, components, renderers] = await Promise.all([
    import('echarts/core'),
    import('echarts/charts'),
    import('echarts/components'),
    import('echarts/renderers'),
  ]);
  core.use([charts.BarChart, charts.LineChart, charts.CustomChart, components.GridComponent, components.TooltipComponent, components.LegendComponent, components.AriaComponent, renderers.CanvasRenderer]);
  return core as unknown as PdEchartsLib;
}

/** Provider for the app: `pd-chart` loads ECharts through {@link loadEcharts}. */
export const provideSpotterEcharts = () => ({ provide: PD_ECHARTS, useValue: loadEcharts });
