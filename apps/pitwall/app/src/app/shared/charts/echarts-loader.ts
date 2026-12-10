import { PD_ECHARTS, type PdChartInstance, type PdEchartsLib } from '@decryp7/paddock-ui/chart';

/** What `pd-chart` loads: Pitwall's tree-shaken ECharts (a lazy chunk, so it never weighs on the first paint). */
/* v8 ignore next 4 -- the real library needs a canvas */
export async function loadEcharts(): Promise<PdEchartsLib> {
  const { init, registerTheme } = await import('./echarts-setup');
  // canvas-font: pd-chart calls this init only after its awaited chartFontReady (paddock-ui chart.ts, start())
  return { init: (el, theme, opts) => init(el, theme, { renderer: 'canvas', ...(opts as object) }) as unknown as PdChartInstance, registerTheme };
}

/** Provider for the app's windows: `pd-chart` draws with {@link loadEcharts}. */
export const providePitwallEcharts = () => ({ provide: PD_ECHARTS, useValue: loadEcharts });
