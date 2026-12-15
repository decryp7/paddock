import { type PdEchartsLib, PD_ECHARTS } from '@decryp7/paddock-ui/chart';

let loading: Promise<PdEchartsLib> | null = null;

/**
 * ECharts with the chart types Debrief uses, loaded by a dynamic import the first time it is asked for, so a window that draws no
 * chart (the main window's first paint, a dialog) never loads ECharts or zrender (decision 416, part 2; `npm run check:window-weight`
 * refuses them in the closure). A failed load is asked for again by the next call (a chart's Retry).
 */
export function loadDebriefEcharts(): Promise<PdEchartsLib> {
  loading ??= import('./echarts-init')
    .then((m) => m.loadEcharts())
    .catch((e: unknown) => {
      loading = null;
      throw e;
    });
  return loading;
}

/**
 * Provider for the app: `pd-chart` draws with {@link loadDebriefEcharts}. Specs provide `FakeECharts` through `PD_ECHARTS` instead of
 * `vi.mock('echarts/core')`, which is unreliable when spec files share one module graph (Vitest `isolate: false`).
 */
export const provideDebriefEcharts = () => ({ provide: PD_ECHARTS, useValue: loadDebriefEcharts });
