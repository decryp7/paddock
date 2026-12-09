import { PD_ECHARTS, type PdChartInstance, type PdEchartsLib } from '@decryp7/paddock-ui/chart';

/** What `pd-chart` loads: Pitcrew's tree-shaken ECharts (a lazy chunk), drawing as SVG (a sparkline per table row stays light and crisp). */
async function loadEcharts(): Promise<PdEchartsLib> {
  const { init, registerTheme } = await import('./echarts-setup');
  // canvas-font: pd-chart calls this init only after its awaited chartFontReady (paddock-ui chart.ts, start())
  return { init: (el, theme, opts) => init(el, theme, { renderer: 'svg', ...(opts as object) }) as unknown as PdChartInstance, registerTheme };
}

/** Provider for the app: `pd-chart` draws with {@link loadEcharts}. */
export const providePitcrewEcharts = () => ({ provide: PD_ECHARTS, useValue: loadEcharts });
