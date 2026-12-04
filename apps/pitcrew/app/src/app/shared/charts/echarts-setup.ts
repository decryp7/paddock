/**
 * The tree-shaken ECharts build: only the chart types, components and the SVG renderer Pitcrew uses. Loaded lazily by
 * `echarts-loader.ts`, so ECharts stays out of the initial bundle. Nothing here needs `eval` (the CSP has no `unsafe-eval`).
 */
import { BarChart, CustomChart, LineChart, ScatterChart } from 'echarts/charts';
import { AriaComponent, DataZoomComponent, GridComponent, LegendComponent, MarkLineComponent, TooltipComponent } from 'echarts/components';
import { init, registerTheme, use } from 'echarts/core';
import { SVGRenderer } from 'echarts/renderers';

// CustomChart draws a stack's separator gaps (stackSeparatorSeries, user decision 267).
use([BarChart, LineChart, ScatterChart, CustomChart, AriaComponent, GridComponent, TooltipComponent, LegendComponent, DataZoomComponent, MarkLineComponent, SVGRenderer]);

export { init, registerTheme };
