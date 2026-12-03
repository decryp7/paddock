import { type PdChartInstance, type PdEchartsLib, PD_ECHARTS } from '@decryp7/paddock-ui/chart';
import { BarChart, CustomChart, LineChart, ScatterChart } from 'echarts/charts';
import { BrushComponent, DataZoomComponent, GraphicComponent, GridComponent, LegendComponent, MarkAreaComponent, MarkLineComponent, ToolboxComponent, TooltipComponent } from 'echarts/components';
import { init, registerTheme, use } from 'echarts/core';
import { CanvasRenderer } from 'echarts/renderers';

// Brushing always adds a toolbox to the option (ECharts' brush preprocessor), so it must be registered; charts hide it.
// CustomChart draws the pixel-snapped outlines of the quiet levels and of Other (level-outline.ts).
use([LineChart, BarChart, ScatterChart, CustomChart, GridComponent, TooltipComponent, LegendComponent, DataZoomComponent, GraphicComponent, MarkLineComponent, MarkAreaComponent, BrushComponent, ToolboxComponent, CanvasRenderer]);

/** What `pd-chart` draws with: ECharts with the chart types Debrief uses registered (the off-screen export imports this module too). */
export function loadEcharts(): Promise<PdEchartsLib> {
  return Promise.resolve({ init: (el, theme, opts) => init(el, theme, { renderer: 'canvas', ...(opts as object) }) as unknown as PdChartInstance, registerTheme });
}

/** Provider for the app: `pd-chart` draws with {@link loadEcharts}. Specs provide `FakeECharts` through `PD_ECHARTS` instead of `vi.mock('echarts/core')`, which is unreliable when spec files share one module graph (Vitest `isolate: false`). */
export const provideDebriefEcharts = () => ({ provide: PD_ECHARTS, useValue: loadEcharts });
