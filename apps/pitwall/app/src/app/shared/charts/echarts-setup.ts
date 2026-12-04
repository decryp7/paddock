/* v8 ignore start -- ECharts registration only; it needs a canvas, which jsdom has not. */
import { BarChart, CustomChart, LineChart, ScatterChart } from 'echarts/charts';
import { DataZoomComponent, GridComponent, LegendComponent, TitleComponent, TooltipComponent } from 'echarts/components';
import { init, registerTheme, use } from 'echarts/core';
import { CanvasRenderer } from 'echarts/renderers';

// Tree-shaken: only the charts and components Pitwall draws.
// CustomChart draws a stack's separator gaps (stackSeparatorSeries, user decision 267).
use([LineChart, BarChart, ScatterChart, CustomChart, GridComponent, TooltipComponent, LegendComponent, DataZoomComponent, TitleComponent, CanvasRenderer]);

export { init, registerTheme };
/* v8 ignore stop */
