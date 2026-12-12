import { PD_AXIS_TOOLTIP, PD_LEGEND_LAYOUT, type PaddockChartTokens } from '@decryp7/paddock-ui';
import { outcomeCount, outcomeItemStyle, stackCorners, stackTops, withStackGap } from '@decryp7/paddock-ui/chart';
import type { Dashboard, WatchSummary } from '../../core/api.types';
import { bucketLabel } from '../format';

/** One stacked series of the releases chart. */

/**
 * What these charts used to take from the paddock theme, stated here: the theme carries look only (fonts, ink, split lines, the
 * tooltip and legend text) since a theme default overrode an app's own value three times. The insets are an outer box around the
 * axis labels, bars keep a 25% gap and 4 px top corners and fade a little on hover, and the line is 1.5 px, sampled and symbol-free.
 */
const GRID = { containLabel: true } as const;
const BAR = { barCategoryGap: '25%', emphasis: { itemStyle: { opacity: 0.85 } } } as const;
const BAR_CORNERS = { borderRadius: [4, 4, 0, 0] } as const;
/** A stack's data with the family's corner rule (stackCorners): only the top segment of each bar is rounded, never a join. */
const stacked = (values: readonly (number | null)[], tops: readonly number[], s: number) => values.map((value, k) => ({ value, itemStyle: { borderRadius: stackCorners(tops, s, k) } }));
const LINE = { symbol: 'circle', symbolSize: 4, sampling: 'lttb', connectNulls: false, smooth: false, emphasis: { focus: 'series', lineStyle: { width: 2 } } } as const;

export interface ReleaseSeries {
  name: string;
  data: number[];
}

/** Series for the releases-over-time chart: watches with releases in the range, the busiest first, the rest as "Other". */
export function releaseSeries(d: Dashboard, watches: readonly Pick<WatchSummary, 'id' | 'name'>[], max = 6): ReleaseSeries[] {
  const named = d.watches
    .map((n) => ({ name: watches.find((w) => w.id === n.watchId)?.name ?? n.watchId, data: n.releases, total: n.releases.reduce((a, b) => a + b, 0) }))
    .filter((s) => s.total > 0)
    .sort((a, b) => b.total - a.total);
  const top = named.slice(0, max).map(({ name, data }) => ({ name, data }));
  const rest = named.slice(max);
  if (rest.length) top.push({ name: 'Other', data: d.bucketsMs.map((_, i) => rest.reduce((sum, s) => sum + (s.data[i] ?? 0), 0)) });
  return top;
}

/** A sentence describing the chart for assistive technology. */
export function releaseChartSummary(d: Dashboard, series: readonly ReleaseSeries[]): string {
  const total = series.reduce((a, s) => a + s.data.reduce((x, y) => x + y, 0), 0);
  const unit = d.range === '1y' ? 'week' : 'day';
  return `Releases found per ${unit}: ${total} in total across ${series.length} watch${series.length === 1 ? '' : 'es'}.`;
}

/** Releases per bucket across every watch: the one number the chart shows. */
export function releaseTotals(d: Dashboard): number[] {
  return d.bucketsMs.map((_, i) => d.watches.reduce((sum, n) => sum + (n.releases[i] ?? 0), 0));
}

/**
 * The ECharts option for the releases chart: one series of bars from zero in the accent colour, the unit on the axis
 * and the day (or week) in the tooltip. Fonts and the axis colours come from the paddock theme.
 */
export function releasesOption(d: Dashboard, accent: string, _series?: readonly ReleaseSeries[]): Record<string, unknown> {
  const unit = d.range === '1y' ? 'week' : 'day';
  return {
    grid: { ...GRID, left: 36, right: 8, top: 24, bottom: 24 },
    tooltip: { ...PD_AXIS_TOOLTIP, trigger: 'axis', axisPointer: { type: 'shadow' } },
    xAxis: { type: 'category', data: d.bucketsMs.map(bucketLabel), axisTick: { show: false } },
    yAxis: { type: 'value', minInterval: 1, min: 0, name: `Releases per ${unit}`, nameTextStyle: { align: 'left' } },
    series: [{ ...BAR, name: 'Releases', type: 'bar', data: releaseTotals(d), barMaxWidth: 18, itemStyle: { ...BAR_CORNERS, color: accent }, emphasis: { focus: 'series', itemStyle: { opacity: 0.85 } } }],
  };
}

/** The colours the reliability and downloads charts use (a subset of the paddock chart tokens, so tests can pass plain values). */
export type OutcomeColors = Pick<PaddockChartTokens, 'neutralBar' | 'neutralBarAlt' | 'surface1' | 'accent' | 'danger' | 'textMuted'>;

const MIB = 1024 * 1024;

/** Checks per bucket across every watch, split into the ones that worked and the ones that failed. */
export function reliabilityTotals(d: Dashboard): { succeeded: number[]; failed: number[] } {
  const failed = d.bucketsMs.map((_, i) => d.watches.reduce((sum, n) => sum + (n.failedChecks[i] ?? 0), 0));
  const succeeded = d.bucketsMs.map((_, i) => Math.max(0, d.watches.reduce((sum, n) => sum + (n.checks[i] ?? 0), 0) - (failed[i] ?? 0)));
  return { succeeded, failed };
}

/** How many checks ran and how many failed in the range. */
export function reliabilityCounts(d: Dashboard): { total: number; failed: number } {
  const t = reliabilityTotals(d);
  const failed = t.failed.reduce((a, b) => a + b, 0);
  return { total: failed + t.succeeded.reduce((a, b) => a + b, 0), failed };
}

/** A sentence describing the reliability chart for assistive technology. */
export function reliabilitySummary(d: Dashboard): string {
  const { total, failed } = reliabilityCounts(d);
  const unit = d.range === '1y' ? 'week' : 'day';
  return `Checks per ${unit}: ${total} in total, ${failed} failed.`;
}

/**
 * The reliability chart: checks per day (week for a year) as stacked bars from zero, the ones that worked in the neutral
 * bar colour and the failed ones hatched in the danger colour on top, with a legend because there are two series.
 */
export function reliabilityOption(d: Dashboard, c: OutcomeColors): Record<string, unknown> {
  const unit = d.range === '1y' ? 'week' : 'day';
  const t = reliabilityTotals(d);
  const tops = stackTops([t.succeeded, t.failed]);
  return {
    grid: { ...GRID, left: 40, right: 8, top: 56, bottom: 28 },
    legend: { ...PD_LEGEND_LAYOUT, top: 0, left: 0, data: ['Succeeded', 'Failed'] },
    tooltip: { ...PD_AXIS_TOOLTIP, trigger: 'axis', axisPointer: { type: 'shadow' } },
    xAxis: { type: 'category', data: d.bucketsMs.map(bucketLabel), axisTick: { show: false } },
    yAxis: { type: 'value', minInterval: 1, min: 0, name: `Checks per ${unit}`, nameTextStyle: { align: 'left' } },
    series: withStackGap(
      [
        { ...BAR, name: 'Succeeded', type: 'bar', stack: 'checks', data: stacked(t.succeeded.map(outcomeCount), tops, 0), barMaxWidth: 18, itemStyle: outcomeItemStyle('succeeded', c) },
        { ...BAR, name: 'Failed', type: 'bar', stack: 'checks', data: stacked(t.failed.map(outcomeCount), tops, 1), barMaxWidth: 18, itemStyle: outcomeItemStyle('failed', c) },
      ],
      c.surface1,
    ),
  };
}

/** Downloads per bucket and the data they moved, in MiB. */
export function downloadTotals(d: Dashboard): { completed: number[]; failed: number[]; mebibytes: number[] } {
  return {
    completed: d.downloads.map((b) => Math.max(0, b.count - b.failed)),
    failed: d.downloads.map((b) => b.failed),
    mebibytes: d.downloads.map((b) => Math.round((b.bytes / MIB) * 10) / 10),
  };
}

/** How many downloads ran and how many failed in the range. */
export function downloadCounts(d: Dashboard): { total: number; failed: number } {
  return { total: d.downloads.reduce((a, b) => a + b.count, 0), failed: d.downloads.reduce((a, b) => a + b.failed, 0) };
}

/** A sentence describing the downloads chart for assistive technology. */
export function downloadsSummary(d: Dashboard): string {
  const { total, failed } = downloadCounts(d);
  const mib = Math.round(d.downloads.reduce((a, b) => a + b.bytes, 0) / MIB);
  return `Downloads: ${total} in total, ${failed} failed, ${mib} MiB.`;
}

/**
 * A legend key drawn as a line across the middle of the key's box. ECharts stretches a path to the key's width and height by its
 * bounding box; the two bare moves hold that box at 14 by 12, so the bar stays a sixth of the key's height.
 */
export const LEGEND_LINE_ICON = 'path://M0,0M14,12M0,5H14V7H0Z';

/**
 * The downloads chart, two panels that share the time axis: the count per day as stacked bars (completed in the neutral
 * bar colour, failed hatched in the danger colour) above, and the data downloaded in MiB as one line below.
 */
export function downloadsOption(d: Dashboard, c: OutcomeColors): Record<string, unknown> {
  const unit = d.range === '1y' ? 'week' : 'day';
  const t = downloadTotals(d);
  const labels = d.bucketsMs.map(bucketLabel);
  const tops = stackTops([t.completed, t.failed]);
  return {
    // Two panels on one time axis: stated insets with the labels inside them, no containLabel (the family grid rule), so the bars
    // and the line below them stand on the same x.
    grid: [
      { left: 48, right: 8, top: 56, height: 96, containLabel: false },
      { left: 48, right: 8, top: 204, height: 80, containLabel: false },
    ],
    // Downloaded is a line: its key is a line too (LEGEND_LINE_ICON), never a grey square beside Completed's (round 9, P2-13).
    legend: { ...PD_LEGEND_LAYOUT, top: 0, left: 0, data: ['Completed', 'Failed', { name: 'Downloaded', icon: LEGEND_LINE_ICON }] },
    tooltip: { ...PD_AXIS_TOOLTIP, trigger: 'axis', axisPointer: { type: 'line', link: [{ xAxisIndex: 'all' }] } },
    xAxis: [
      { type: 'category', gridIndex: 0, data: labels, axisTick: { show: false }, axisLabel: { show: false } },
      { type: 'category', gridIndex: 1, data: labels, axisTick: { show: false } },
    ],
    yAxis: [
      { type: 'value', gridIndex: 0, minInterval: 1, min: 0, name: `Downloads per ${unit}`, nameTextStyle: { align: 'left' } },
      { type: 'value', gridIndex: 1, min: 0, splitNumber: 2, name: 'Downloaded (MiB)', nameTextStyle: { align: 'left' } },
    ],
    series: withStackGap([
      // Completed is an outcome (succeeded): the neutral bar, never a hue beside the red of Failed.
      { ...BAR, name: 'Completed', type: 'bar', stack: 'count', xAxisIndex: 0, yAxisIndex: 0, data: stacked(t.completed.map(outcomeCount), tops, 0), barMaxWidth: 18, itemStyle: outcomeItemStyle('succeeded', c) },
      { ...BAR, name: 'Failed', type: 'bar', stack: 'count', xAxisIndex: 0, yAxisIndex: 0, data: stacked(t.failed.map(outcomeCount), tops, 1), barMaxWidth: 18, itemStyle: outcomeItemStyle('failed', c) },
      { ...LINE, name: 'Downloaded', type: 'line', xAxisIndex: 1, yAxisIndex: 1, data: t.mebibytes, lineStyle: { width: 1.5, color: c.textMuted }, itemStyle: { color: c.textMuted }, showSymbol: false },
    ], c.surface1),
  };
}
