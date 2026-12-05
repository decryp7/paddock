import { maxBucketsForWidth, outcomeCount, outcomeItemStyle, stackCorners, stackTops, withStackGap } from '@decryp7/paddock-ui/chart';
import { outcomeColors } from './chart-options';
import type { EChartsCoreOption } from 'echarts/core';
import type { RepoDay } from '../../core/api.types';
import type { ChartTokens } from '../../core/theme.service';


/** The narrowest the sparkline cell is drawn (`.spark`'s min-width in insights-page.scss): the bars are chosen to fit it. */
export const SPARK_MIN_PX = 120;
/** The share of its slot a sparkline bar takes (its `barCategoryGap` of 25%). */
const SPARK_BAR_SHARE = 0.75;

/**
 * The days grouped so every bar is laid out 7 px wide at `plotPx` (user decision 272, `maxBucketsForWidth`): consecutive days are summed,
 * newest group last, each group starting on its first day. 7 days keep a bar a day; 14 days draw 2 days a bar, 30 days 3. Pure.
 */
export function groupDaysToFit(days: readonly RepoDay[], plotPx = SPARK_MIN_PX): RepoDay[] {
  const per = Math.max(1, Math.ceil(days.length / maxBucketsForWidth(plotPx, SPARK_BAR_SHARE)));
  if (per === 1) return [...days];
  const out: RepoDay[] = [];
  // Groups end at the newest day, so the latest bar is always whole.
  for (let end = days.length; end > 0; end -= per) {
    const group = days.slice(Math.max(0, end - per), end);
    out.unshift({ start: group[0]!.start, success: group.reduce((a, d) => a + d.success, 0), failure: group.reduce((a, d) => a + d.failure, 0) });
  }
  return out;
}

/**
 * Small stacked bars of jobs per day (or per group of days, so a bar is never under 4 px), neutral with failures hatched in the danger
 * colour only: a sparkline-sized chart without axes or tooltips.
 */
export function repoDaysOption(all: readonly RepoDay[], t: ChartTokens, plotPx = SPARK_MIN_PX): EChartsCoreOption {
  const days = groupDaysToFit(all, plotPx);
  // Only the top of each day's stack is rounded (stackCorners, the family rule, as in the jobs chart).
  const tops = stackTops([days.map((d) => d.success), days.map((d) => d.failure)]);
  const bars = (key: 'success' | 'failure', s: number, itemStyle: object) => ({
    type: 'bar',
    stack: 'jobs',
    silent: true,
    barCategoryGap: '25%',
    itemStyle,
    data: days.map((d, k) => (tops[k] === s ? { value: outcomeCount(d[key]), itemStyle: { borderRadius: stackCorners(tops, s, k) } } : outcomeCount(d[key]))),
  });
  return {
    animation: false,
    grid: { left: 0, right: 0, top: 2, bottom: 2 },
    xAxis: { type: 'category', show: false, data: days.map((d) => d.start) },
    yAxis: { type: 'value', show: false },
    tooltip: { show: false },
    // A failure is drawn at its true height (rule NEW-stack-top-true): a small one keeps an edge no wider than itself; the
    // row's success rate and the chart's label name it (a sparkline has no tooltip).
    series: withStackGap([bars('success', 0, outcomeItemStyle('succeeded', outcomeColors(t))), bars('failure', 1, outcomeItemStyle('failed', outcomeColors(t)))], t.surface),
  };
}
