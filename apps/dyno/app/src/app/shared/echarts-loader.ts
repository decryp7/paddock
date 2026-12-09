import { PD_ECHARTS, type PdChartInstance, type PdEchartsLib } from '@decryp7/paddock-ui/chart';

/** Whether `doc` can give a canvas a 2D context, which ECharts' canvas renderer needs. */
function hasCanvas2d(doc: Document): boolean {
  try {
    // canvas-font: only asks whether the webview can draw on a canvas; draws nothing
    return doc.createElement('canvas').getContext('2d') !== null;
  } catch {
    return false;
  }
}

/**
 * What `pd-chart` loads: Dyno's tree-shaken ECharts (a lazy chunk). Without a 2D context (WebKit out of canvas memory, jsdom)
 * ECharts throws in its frame loop and on dispose, so no chart is made and `pd-chart` shows its error with Retry instead.
 */
export async function loadEcharts(): Promise<PdEchartsLib> {
  const { init, registerTheme } = await import('./echarts-setup');
  return {
    init: (el, theme, opts) => {
      if (!hasCanvas2d(el.ownerDocument)) throw new Error('This window cannot draw a canvas.');
      // canvas-font: pd-chart calls this init only after its awaited chartFontReady (paddock-ui chart.ts, start())
      return init(el, theme, { renderer: 'canvas', ...(opts as object) }) as unknown as PdChartInstance;
    },
    registerTheme,
  };
}

/** Provider for the app's windows: `pd-chart` draws with {@link loadEcharts}. */
export const provideDynoEcharts = () => ({ provide: PD_ECHARTS, useValue: loadEcharts });
