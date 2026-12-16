/**
 * The Home dashboard's pure view helpers: sparkline geometry, the history chart's ECharts option, the time range of a
 * history bucket and the recent-activity feed. Every number comes from the engine (`HomeSummary`); these only lay it
 * out.
 */
import { PD_AXIS_TOOLTIP, PD_LEGEND_LAYOUT } from '@decryp7/paddock-ui';
import type { EChartsCoreOption } from 'echarts/core';
import { HomeMarkerRole, HomeSummary, Level, LEVELS } from '../core/api.types';
import { formatDateTime, formatNumber, TimeZoneMode } from '../core/format';
import type { Breadcrumb } from '../core/activity/types';
import type { ChartTokens } from '../metrics/chart-theme';
import { LEVEL_STACK, levelOutline } from '../shared/colors';
import { outcomeCount, stackCorners, stackTops, withStackGap } from '@decryp7/paddock-ui/chart';

/** The history buckets Home asks for before its chart is measured; then it asks for as many as its plot keeps wide enough. */
export const HOME_BUCKETS = 60;
/** What the history chart's grid takes off its width (`left: 48, right: 16` in {@link historyOption}). */
export const HOME_GRID_X_PX = 64;
/** Least time between two refreshes pushed by imports, live tail or profile changes. */
export const HOME_REFRESH_MS = 2000;
/** Entries the recent activity feed shows. */
export const FEED_SIZE = 8;

/** The sparkline's drawing space (viewBox units; CSS scales it). */
export const SPARK_W = 100;
export const SPARK_H = 24;

/** An SVG path (line) through `values`, scaled to the largest; '' with fewer than two points. */
export function sparklinePath(values: readonly number[], w = SPARK_W, h = SPARK_H): string {
  if (values.length < 2) return '';
  const max = Math.max(1, ...values);
  const step = w / (values.length - 1);
  // 1 unit of headroom at both edges so the 2px line is not clipped.
  const y = (v: number) => (h - 1 - (Math.max(0, v) / max) * (h - 2)).toFixed(2);
  return values.map((v, i) => `${i ? 'L' : 'M'}${(i * step).toFixed(2)} ${y(v)}`).join('');
}

/** The time range of history bucket `index` (the click target that sets the time range); null outside the history. */
export function bucketRange(summary: Pick<HomeSummary, 'from' | 'bucketMs' | 'histogram'>, index: number): { from: number; to: number } | null {
  if (summary.from === null || summary.bucketMs <= 0 || !Number.isInteger(index) || index < 0 || index >= summary.histogram.length) return null;
  const from = Math.floor(summary.from + index * summary.bucketMs);
  return { from, to: Math.max(from + 1, Math.ceil(summary.from + (index + 1) * summary.bucketMs)) };
}

/** The bucket a time falls in (the chart reports clicks as times). */
export function bucketAt(summary: Pick<HomeSummary, 'from' | 'bucketMs' | 'histogram'>, ts: number): number {
  if (summary.from === null || summary.bucketMs <= 0) return -1;
  return Math.min(summary.histogram.length - 1, Math.floor((ts - summary.from) / summary.bucketMs));
}

/** Height of the marker lane under the history plot, in px. */
const MARKER_LANE = 14;

/**
 * The symbol of each marker role on the lane: the shape tells the kind apart besides colour (WCAG 1.4.1), and every role has its
 * own, Fatal included. The engine sends the role (`HomeMarker.role`); the shape is never read from the kind's name.
 */
const MARKER_SYMBOL: Record<HomeMarkerRole, string> = {
  fatal: 'pin',
  error: 'circle',
  exception: 'diamond',
  warning: 'triangle',
  other: 'arrow',
  stop: 'rect',
  start: 'rect',
};

/** The text of a bucket marker's tooltip: its time, then every kind in the bucket with its count, the most severe first. ECharts reads it as HTML. */
function markerTooltip(m: HomeSummary['markers'][number], tz: TimeZoneMode, labels: HistoryLabels): string {
  const escape = (text: string) => text.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
  const lines = m.kinds.map((k) => `${escape(labels.marker(k.kind))} ×${formatNumber(k.count)}`);
  return [escape(formatDateTime(m.ts, tz)), ...lines].join('<br/>');
}

/** Levels in the history chart's stack, from the baseline: the one order of every level chart. */
const STACK: readonly Level[] = LEVEL_STACK;

export interface HistoryLabels {
  level: (level: Level) => string;
  marker: (kind: string) => string;
  /** Name of the marker lane under the plot (tooltip and legend-free). */
  markerLane: string;
  anomaly: string;
}

/**
 * The history chart: events per bucket stacked by level (level colours, the timeline's), markers on a lane under the plot
 * and anomalies as shaded ranges. One axis, a legend (≥ 2 series), an axis tooltip; drag across it to select a
 * range (`EChart` arms brushing).
 */
/**
 * The value axis of Home's short history plot: 2 or 3 intervals (review of ea05e5867, P2-2; ECharts takes `splitNumber` as a hint and
 * drew 4 or 5 lines there). The interval is the nice step (1, 2 or 5 times a power of ten, at least 1: counts are whole) at or above a
 * third of the tallest stack; the axis ends at the next step above it. Pure.
 */
export function historyTicks(peak: number): { max: number; interval: number } {
  const third = Math.max(peak, 1) / 3;
  const pow = 10 ** Math.floor(Math.log10(third));
  const interval = Math.max(1, [1, 2, 5, 10].map((m) => m * pow).find((v) => v >= third - 1e-9) ?? 10 * pow);
  return { interval, max: Math.max(interval, Math.ceil(Math.max(peak, 1) / interval - 1e-9) * interval) };
}

export function historyOption(summary: HomeSummary, t: ChartTokens, tz: TimeZoneMode, labels: HistoryLabels): EChartsCoreOption | null {
  if (summary.from === null || summary.to === null || !summary.histogram.length) return null;
  const from = summary.from;
  const mid = (i: number) => Math.round(from + (i + 0.5) * summary.bucketMs);
  const present = STACK.filter((level) => summary.histogram.some((b) => (b[LEVELS.indexOf(level)] ?? 0) > 0));
  const markArea = {
    silent: false,
    itemStyle: { color: t.accentSoft, opacity: 0.3 },
    label: { show: false },
    data: summary.anomalies.map((a) => [{ xAxis: a.from, name: `${labels.anomaly}: ${a.message}` }, { xAxis: Math.max(a.to, a.from + 1) }]),
  };
  const counts = present.map((level) => summary.histogram.map((b) => b[LEVELS.indexOf(level)] ?? 0));
  const tops = stackTops(counts);
  const series = present.map((level, i) => ({
    name: labels.level(level),
    type: 'bar',
    stack: 'events',
    barCategoryGap: '20%',
    color: t.levels[level],
    // Rounded data end on the top segment of each bucket only (stackCorners, the family rule): where Error is empty, Warning's.
    // A quiet level's pale fill is edged in the quiet edge colour, as ECharts' own border.
    itemStyle: levelOutline(level, t.quietEdge) ? { borderColor: t.quietEdge, borderWidth: 1 } : undefined,
    emphasis: { focus: 'series', itemStyle: { opacity: 0.85 } },
    // A zero is empty data: an outline would draw a zero-height bar as a line.
    data: summary.histogram.map((b, x) => ({ value: [mid(x), outcomeCount(b[LEVELS.indexOf(level)] ?? 0)], itemStyle: { borderRadius: stackCorners(tops, i, x, 2) } })),
  }));
  // Markers sit on their own lane under the plot, shape-coded, never as rules through the bars. One marker per bucket, the most severe
  // kind in it (the engine picks it: `HomeMarker.role` and `.severity`, user decision 428), so none hides another. Neighbours still overlap by a pixel
  // or two, so the series are stacked in severity order, the most severe last and on top. A series is one role, so one shape: ECharts
  // keeps an updated symbol where it was in its group and adds a re-made one (its shape changed) at the end, so a series that mixed shapes
  // stacked neighbours by the history of what was drawn before; each has an id, so it keeps its place between draws (a test draws after
  // other data and expects the same stack). The anomaly band is a series of its own: it is drawn once, whatever markers there are.
  const markerStyle = {
    type: 'scatter',
    xAxisIndex: 1,
    yAxisIndex: 1,
    symbolSize: 9,
    // A 1 px edge in the chart surface keeps touching markers apart (the paddock theme used to supply it).
    itemStyle: { borderColor: t.surface, borderWidth: 1 },
    z: 4,
  };
  const groups = new Map<HomeMarkerRole, { severity: number; markers: HomeSummary['markers'] }>();
  for (const m of summary.markers) {
    const group = groups.get(m.role) ?? { severity: m.severity, markers: [] };
    group.markers.push(m);
    groups.set(m.role, group);
  }
  const markers = [
    // Anomalies are a band on this lane, not a tint behind the bars: a bar on the tint lost its 3:1 (Error 2.62:1, decision 272).
    { ...markerStyle, id: 'marker-anomalies', name: labels.markerLane, data: [], markArea: summary.anomalies.length ? markArea : undefined },
    ...[...groups.entries()]
      .sort(([, a], [, b]) => a.severity - b.severity)
      .map(([role, g]) => ({
        ...markerStyle,
        id: `marker-${role}`,
        name: labels.markerLane,
        symbol: MARKER_SYMBOL[role],
        data: g.markers.map((m) => ({
          // At the bucket's centre, where its bars are: neighbours are one bucket apart, never on top of each other.
          value: [mid(m.bucket), 0],
          itemStyle: { color: t.markers[m.kind] ?? t.muted },
          tooltip: { formatter: markerTooltip(m, tz, labels) },
        })),
      })),
  ];
  const laneH = summary.markers.length || summary.anomalies.length ? MARKER_LANE : 0;
  return {
    animation: false,
    textStyle: { fontFamily: t.fontSans, color: t.muted },
    // The legend wraps (never pages): headroom for a row per four entries, so it cannot overlap the plot.
    grid: [
      { left: 48, right: 16, top: 12 + Math.ceil(present.length / 4) * 20, bottom: 28 + laneH }, // HOME_GRID_X_PX
      { left: 48, right: 16, height: laneH, bottom: 4 },
    ],
    legend: { ...PD_LEGEND_LAYOUT, type: 'plain', data: present.map((l) => labels.level(l)), left: 48, top: 0, right: 16, textStyle: { color: t.text, fontSize: 11 }, icon: 'rect', itemWidth: 12, itemHeight: 8 },
    tooltip: { ...PD_AXIS_TOOLTIP,
      trigger: 'axis',
      backgroundColor: t.tooltipBg,
      borderColor: t.border,
      textStyle: { color: t.text, fontSize: 12 },
      axisPointer: { type: 'shadow', shadowStyle: { color: t.accentSoft, opacity: 0.4 } },
      valueFormatter: (v: unknown) => (typeof v === 'number' ? formatNumber(v) : '—'),
    },
    xAxis: [
      {
      type: 'time',
      min: from,
      max: summary.to,
      axisLine: { lineStyle: { color: t.grid } },
      axisTick: { show: false },
      splitLine: { show: false },
      axisLabel: { color: t.faint, fontSize: 11, hideOverlap: true, formatter: (v: number) => formatDateTime(v, tz).split(' ').slice(2).join(' ').slice(0, 5) },
      axisPointer: { label: { formatter: (p: { value: number }) => formatDateTime(p.value, tz) } },
      },
      { type: 'time', gridIndex: 1, min: from, max: summary.to, show: false },
    ],
    yAxis: [
      { type: 'value', min: 0, ...historyTicks(Math.max(0, ...summary.histogram.map((b) => present.reduce((sum, level) => sum + (b[LEVELS.indexOf(level)] ?? 0), 0)))), axisLabel: { color: t.faint, fontSize: 11, formatter: (v: number) => formatNumber(v) }, splitLine: { lineStyle: { color: t.grid, type: 'dashed' } } },
      { type: 'value', gridIndex: 1, min: -1, max: 1, show: false },
    ],
    brush: { xAxisIndex: [0, 1], brushType: 'lineX', brushMode: 'single', throttleType: 'debounce', brushStyle: { color: t.accentSoft, borderColor: t.accent, borderWidth: 1 }, outOfBrush: { colorAlpha: 1 } },
    toolbox: { show: false },
    // The level segments never touch: a 1 px border in the chart surface on each (withStackGap, user decisions 267 and 269).
    series: [...withStackGap(series, t.surface), ...(laneH ? markers : [])],
  };
}

/** One line of the recent activity feed. */
export interface FeedItem {
  key: string;
  time: string;
  label: string;
  failed: boolean;
}

/** Bookkeeping entries the feed leaves out: they would drown the user's actions. */
const NOISE = /^(selection\.|search\.change$|query\.change$|filter\.change$|dock\.(autoHide|pin)$|timeRange\.)/;

/** The latest activity, newest first: the user's and the engine's actions, labelled by `label` (e.g. command titles). */
export function feedItems(crumbs: readonly Breadcrumb[], label: (c: Breadcrumb) => string, n = FEED_SIZE): FeedItem[] {
  return crumbs
    .filter((c) => !NOISE.test(c.operation))
    .slice(-n)
    .reverse()
    .map((c, i) => ({ key: `${c.operationId ?? c.time}:${i}`, time: c.time, label: label(c), failed: c.outcome === 'error' }));
}
