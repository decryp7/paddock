import { maxBucketsForWidth, outcomeCount, PATTERN_BAR_PX, outcomeItemStyle, stackCorners, stackTops, withStackGap } from '@decryp7/paddock-ui/chart';
import { outcomeColors } from './chart-options';
import type { EChartsCoreOption } from 'echarts/core';
import type { RepoDay } from '../../core/api.types';
import type { ChartTokens } from '../../core/theme.service';


/** The narrowest the sparkline cell is drawn (`.spark`'s min-width in insights-page.scss): the bars are chosen to fit it. */
export const SPARK_MIN_PX = 120;
/** The radius of a sparkline bar's top: 2 px, since the family's 4 px made domes of bars under 10 px wide (review 2026-12-05). */
export const SPARK_RADIUS_PX = 2;

/**
 * The days one sparkline bar sums: as many as keep every bar wide enough, with room for Failed's hatch inside its 2 px edge
 * (`PATTERN_BAR_PX`, decision 278; it drew solid in 5 px bars). 7 days keep a bar a day; 14 days draw 2 a bar, 30 and 90 days 3 and 9.
 */
export function daysPerBar(days: number, plotPx = SPARK_MIN_PX): number {
  return Math.max(1, Math.ceil(days / maxBucketsForWidth(plotPx, SPARK_BAR_SHARE, PATTERN_BAR_PX)));
}

/** The share of its slot a sparkline bar takes (its `barCategoryGap` of 25%). */
const SPARK_BAR_SHARE = 0.75;

/** What a sparkline bar needs beyond `PATTERN_BAR_PX` to show Failed's hatch whole: below it the hatch showed as a fragment. */
export const SPARK_PATTERN_MARGIN_PX = 2;

/** Whether Failed is drawn solid in its colour: its bars, `count` of them across `plotPx`, are too narrow for its hatch to show whole. */
export function sparkFailedSolid(count: number, plotPx = SPARK_MIN_PX): boolean {
  const bar = Math.floor((plotPx / Math.max(1, count)) * SPARK_BAR_SHARE);
  return bar < PATTERN_BAR_PX + SPARK_PATTERN_MARGIN_PX;
}

/**
 * The sparkline's accessible name: the range's totals and the bucket one bar sums (review of decision 294: the totals read as a rate
 * per bucket). "acme/api: 412 succeeded and 17 failed jobs in 30 days, one bar per 3 days".
 */
export function sparkLabel(repo: string, success: number, failure: number, days: number, plotPx = SPARK_MIN_PX): string {
  const per = daysPerBar(days, plotPx);
  const range = `${days} ${days === 1 ? 'day' : 'days'}`;
  return `${repo}: ${success} succeeded and ${failure} failed ${failure === 1 ? 'job' : 'jobs'} in ${range}, one bar per ${per === 1 ? 'day' : `${per} days`}`;
}

/**
 * The days grouped so every bar keeps room for its gap and pattern at `plotPx` (user decision 272, `maxBucketsForWidth`): consecutive days are summed,
 * newest group last, each group starting on its first day ({@link daysPerBar}). Pure.
 */
export function groupDaysToFit(days: readonly RepoDay[], plotPx = SPARK_MIN_PX): RepoDay[] {
  const per = daysPerBar(days.length, plotPx);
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
    data: days.map((d, k) => (tops[k] === s ? { value: outcomeCount(d[key]), itemStyle: { borderRadius: stackCorners(tops, s, k, SPARK_RADIUS_PX) } } : outcomeCount(d[key]))),
  });
  return {
    animation: false,
    grid: { left: 0, right: 0, top: 2, bottom: 2 },
    xAxis: { type: 'category', show: false, data: days.map((d) => d.start) },
    yAxis: { type: 'value', show: false },
    tooltip: { show: false },
    // A failure is drawn at its true height (rule NEW-stack-top-true): a small one keeps an edge no wider than itself; the
    // row's success rate and the chart's label name it (a sparkline has no tooltip).
    // Bars too narrow for the hatch draw Failed solid in its colour (a fragment of hatch read as noise); the label names the counts.
    series: withStackGap([bars('success', 0, outcomeItemStyle('succeeded', outcomeColors(t))), bars('failure', 1, sparkFailedSolid(days.length, plotPx) ? { color: outcomeItemStyle('failed', outcomeColors(t)).color } : outcomeItemStyle('failed', outcomeColors(t)))], t.surface),
  };
}
