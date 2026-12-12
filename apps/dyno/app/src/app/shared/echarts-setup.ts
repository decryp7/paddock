/**
 * The parts of Apache ECharts Dyno uses, registered once. Imported lazily by `echarts-loader.ts` (`pd-chart`'s loader), so ECharts loads with
 * the first chart instead of in the initial bundle. ECharts needs no `eval`, so the strict CSP holds.
 */
import { BarChart, HeatmapChart, LineChart, PieChart, ScatterChart, TreemapChart } from 'echarts/charts';
import {
  DataZoomComponent,
  GraphicComponent,
  GridComponent,
  LegendComponent,
  MarkAreaComponent,
  MarkLineComponent,
  MarkPointComponent,
  TitleComponent,
  TooltipComponent,
  VisualMapComponent,
} from 'echarts/components';
import { init, registerTheme, use } from 'echarts/core';
import { LegacyGridContainLabel } from 'echarts/features';
import { CanvasRenderer } from 'echarts/renderers';

use([
  LineChart,
  BarChart,
  TreemapChart,
  HeatmapChart,
  PieChart,
  ScatterChart,
  VisualMapComponent,
  GridComponent,
  TooltipComponent,
  LegendComponent,
  DataZoomComponent,
  GraphicComponent,
  MarkPointComponent,
  MarkLineComponent,
  MarkAreaComponent,
  TitleComponent,
  CanvasRenderer,
  LegacyGridContainLabel,
]);

export { init, registerTheme };
