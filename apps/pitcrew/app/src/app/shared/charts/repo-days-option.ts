import { outcomeCount, outcomeItemStyle, stackCorners, stackSeparatorSeries, stackTops } from '@decryp7/paddock-ui/chart';
import { outcomeColors } from './chart-options';
import type { EChartsCoreOption } from 'echarts/core';
import type { RepoDay } from '../../core/api.types';
import type { ChartTokens } from '../../core/theme.service';

/** A stack's series with its separator gaps in the card colour (stackSeparatorSeries, user decision 267). */
const withGaps = (series: object[], surface: string): object[] => [...series, ...stackSeparatorSeries(series, surface)];

/** Small stacked bars of jobs per day, neutral with failures hatched in the danger colour only: a sparkline-sized chart without axes or tooltips. */
export function repoDaysOption(days: readonly RepoDay[], t: ChartTokens): EChartsCoreOption {
  // Only the top of each day's stack is rounded (stackCorners, the family rule, as in the jobs chart).
  const tops = stackTops([days.map((d) => d.success), days.map((d) => d.failure)]);
  const bars = (key: 'success' | 'failure', s: number, itemStyle: object, extra: object = {}) => ({
    type: 'bar',
    stack: 'jobs',
    silent: true,
    barCategoryGap: '25%',
    itemStyle,
    ...extra,
    data: days.map((d, k) => (tops[k] === s ? { value: outcomeCount(d[key]), itemStyle: { borderRadius: stackCorners(tops, s, k) } } : outcomeCount(d[key]))),
  });
  return {
    animation: false,
    grid: { left: 0, right: 0, top: 2, bottom: 2 },
    xAxis: { type: 'category', show: false, data: days.map((d) => d.start) },
    yAxis: { type: 'value', show: false },
    tooltip: { show: false },
    // A failure is at least 3 px tall: under that its hatch drew 1 to 2 px tips with holes.
    series: withGaps([bars('success', 0, outcomeItemStyle('succeeded', outcomeColors(t))), bars('failure', 1, outcomeItemStyle('failed', outcomeColors(t)), { barMinHeight: 3 })], t.surface),
  };
}
