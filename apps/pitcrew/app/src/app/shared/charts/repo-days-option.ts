import { outcomeCount, outcomeItemStyle } from '@decryp7/paddock-ui/chart';
import { outcomeColors } from './chart-options';
import type { EChartsCoreOption } from 'echarts/core';
import type { RepoDay } from '../../core/api.types';
import type { ChartTokens } from '../../core/theme.service';

/** Small stacked bars of jobs per day, neutral with failures hatched in the danger colour only: a sparkline-sized chart without axes or tooltips. */
export function repoDaysOption(days: readonly RepoDay[], t: ChartTokens): EChartsCoreOption {
  const bars = (key: 'success' | 'failure', itemStyle: object) => ({
    type: 'bar',
    stack: 'jobs',
    silent: true,
    barCategoryGap: '25%',
    itemStyle,
    data: days.map((d) => outcomeCount(d[key])),
  });
  return {
    animation: false,
    grid: { left: 0, right: 0, top: 2, bottom: 2 },
    xAxis: { type: 'category', show: false, data: days.map((d) => d.start) },
    yAxis: { type: 'value', show: false },
    tooltip: { show: false },
    series: [bars('success', outcomeItemStyle('succeeded', outcomeColors(t))), bars('failure', outcomeItemStyle('failed', outcomeColors(t)))],
  };
}
