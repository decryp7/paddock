import { durationAxisInterval, outcomeCount, outcomeItemStyle, stackCorners, stackTops, withStackGap, type PdOutcomeColors } from '@decryp7/paddock-ui/chart';
import type { EChartsCoreOption } from 'echarts/core';
import type { JobDay } from '../../core/api.types';
import type { ChartTokens } from '../../core/theme.service';
import { formatAxisDuration, formatBytes, formatDay, formatDuration, formatHour, formatShortDate, formatTime } from '../format';

/**
 * Pure builders of ECharts options from what the backend returned and the theme's chart tokens. Shaping only: sums
 * for display, axis formats, colours. Chart text is escaped (ECharts writes tooltips as HTML).
 */

/**
 * What the lines used to take from the paddock theme, stated here (the theme carries look only since a theme default overrode an
 * app's own value three times, user decision 254): sampled, gaps left open, straight, a 4 px circle on hover unless a series sets
 * its own, and the hovered series in front with a 2 px stroke. Spread first, so a series' own keys win.
 */

const LINE = { symbol: 'circle', symbolSize: 4, sampling: 'lttb', connectNulls: false, smooth: false, emphasis: { focus: 'series', lineStyle: { width: 2 } } } as const;

/** A named time series (`[time, value]` points). */
export interface TimeSeries {
  name: string;
  points: [number, number][];
}

export function escapeHtml(s: string): string {
  return s.replace(/[&<>"']/g, (ch) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[ch] ?? ch);
}

interface Row {
  color: string;
  label: string;
  value: string;
}

/** Tooltip markup: a title and one row per series, all text escaped. */
export function tooltipHtml(title: string, rows: Row[]): string {
  const lines = rows
    .map(
      (r) =>
        `<div style="display:flex;align-items:center;gap:8px;justify-content:space-between">` +
        `<span style="display:inline-flex;align-items:center;gap:6px"><span style="width:8px;height:8px;border-radius:2px;background:${escapeHtml(r.color)}"></span>${escapeHtml(r.label)}</span>` +
        `<b style="font-weight:600;font-variant-numeric:tabular-nums">${escapeHtml(r.value)}</b></div>`,
    )
    .join('');
  return `<div style="min-width:150px;display:grid;gap:4px"><div style="opacity:.7">${escapeHtml(title)}</div>${lines}</div>`;
}

/** Sums several runners' job days by day (for "all runners"). */
export function sumJobDays(lists: JobDay[][]): JobDay[] {
  const byStart = new Map<number, JobDay & { queued: number; queuedDays: number }>();
  for (const list of lists) {
    for (const d of list) {
      const acc = byStart.get(d.start) ?? { start: d.start, success: 0, failure: 0, cancelled: 0, unknown: 0, avgQueuedMs: null, queued: 0, queuedDays: 0 };
      acc.success += d.success;
      acc.failure += d.failure;
      acc.cancelled += d.cancelled;
      acc.unknown += d.unknown;
      if (d.avgQueuedMs !== null) {
        acc.queued += d.avgQueuedMs;
        acc.queuedDays += 1;
      }
      byStart.set(d.start, acc);
    }
  }
  return [...byStart.values()]
    .sort((a, b) => a.start - b.start)
    .map(({ queued, queuedDays, ...d }) => ({ ...d, avgQueuedMs: queuedDays > 0 ? Math.round(queued / queuedDays) : null }));
}

function base(t: ChartTokens): EChartsCoreOption {
  return {
    animationDuration: 300,
    animationDurationUpdate: 200,
    textStyle: { color: t.text2, fontSize: 11 },
    grid: { left: 8, right: 12, top: 36, bottom: 8, containLabel: true },
    tooltip: {
      trigger: 'axis',
      confine: true,
      backgroundColor: t.surface,
      borderColor: t.axis,
      borderWidth: 1,
      padding: [8, 10],
      textStyle: { color: t.text, fontSize: 12 },
      extraCssText: 'border-radius:8px;box-shadow:0 8px 24px rgba(0,0,0,.18);',
      axisPointer: { type: 'line', lineStyle: { color: t.axis, width: 1 } },
    },
    legend: {
      type: 'scroll',
      top: 0,
      left: 0,
      pageIconColor: t.text2,
      pageIconInactiveColor: t.faint,
      pageTextStyle: { color: t.text3 },
      icon: 'roundRect',
      itemWidth: 10,
      itemHeight: 10,
      itemGap: 14,
      textStyle: { color: t.text2, fontSize: 12 },
      inactiveColor: t.faint,
    },
  };
}

/** The colours the shared outcome encoding needs, from Pitcrew's chart tokens. */
export function outcomeColors(t: ChartTokens): PdOutcomeColors {
  return { neutralBar: t.neutralBar, neutralBarAlt: t.neutralBarAlt, danger: t.danger, surface1: t.surface };
}

/** The largest value of a duration chart, to pick whole-minute ticks. */
const maxOf = (values: (number | null)[]): number => values.reduce<number>((m, v) => Math.max(m, v ?? 0), 0);

/** A duration axis from zero on whole-minute ticks (`durationAxisInterval`); the maximum is the next tick, so no label squeezes in above the last one. */
function durationAxis(t: ChartTokens, maxMs: number): EChartsCoreOption {
  const interval = durationAxisInterval(maxMs);
  return { ...valueAxis(t, (v) => formatAxisDuration(v), interval), min: 0, max: Math.max(1, Math.ceil(maxMs / interval)) * interval };
}

/** A value axis. `interval` fixes the tick step (a chart with a fixed maximum uses a quarter of it, so the last tick is not squeezed against the one before it). */
function valueAxis(t: ChartTokens, format: (v: number) => string, interval?: number): EChartsCoreOption {
  return {
    type: 'value',
    splitNumber: 3,
    ...(interval === undefined ? {} : { interval }),
    axisLabel: { color: t.text3, formatter: format },
    splitLine: { lineStyle: { color: t.grid, width: 1 } },
    axisLine: { show: false },
    axisTick: { show: false },
  };
}

/**
 * The least gap in px between two time labels. Inter's digits are proportional, so labels a day apart differ by a pixel or two; with no gap
 * the overlap pass hid one label where two just touched (Oct 16, 17, 18, 19, 21). With a gap the near-ties are clear overlaps and whole
 * steps drop evenly. ECharts 6 `axisLabel.minMargin`.
 */
export const TIME_LABEL_GAP = 8;

function timeAxis(t: ChartTokens, hours: number): EChartsCoreOption {
  return {
    type: 'time',
    axisLabel: { color: t.text3, hideOverlap: true, minMargin: TIME_LABEL_GAP, formatter: (v: number) => (hours <= 24 ? formatTime(v) : formatShortDate(v)) },
    axisLine: { lineStyle: { color: t.axis } },
    axisTick: { show: false },
    splitLine: { show: false },
  };
}

function zoom(enabled: boolean, t: ChartTokens): EChartsCoreOption[] {
  if (!enabled) return [];
  return [
    { type: 'inside', throttle: 50 },
    {
      type: 'slider',
      height: 14,
      bottom: 4,
      borderColor: 'transparent',
      backgroundColor: t.grid,
      fillerColor: `${t.series[0]}33`,
      dataBackground: { lineStyle: { color: t.muted }, areaStyle: { color: t.faint } },
      handleStyle: { color: t.surface, borderColor: t.axis },
      moveHandleSize: 0,
      showDetail: false,
      textStyle: { color: t.text3 },
    },
  ];
}

const OUTCOMES = [
  { key: 'success', label: 'Succeeded' },
  { key: 'failure', label: 'Failed' },
  { key: 'cancelled', label: 'Cancelled' },
  { key: 'unknown', label: 'Outcome unknown' },
] as const;

/**
 * Jobs per day stacked by outcome, with the shared outcome encoding (`outcomeItemStyle`): succeeded the neutral bar colour, failed the
 * danger colour hatched, cancelled the second neutral, unknown hollow; a status never takes a palette slot and is never a green next to
 * a red. The legend swatches show the same keys and the tooltip names every outcome.
 */
export function jobsPerDayOption(days: JobDay[], t: ChartTokens, withZoom: boolean, hourly = false): EChartsCoreOption {
  const c = outcomeColors(t);
  const styles = {
    success: outcomeItemStyle('succeeded', c),
    failure: outcomeItemStyle('failed', c),
    cancelled: outcomeItemStyle('cancelled', c),
    unknown: outcomeItemStyle('unknown', c),
  } satisfies Record<(typeof OUTCOMES)[number]['key'], object>;
  // The tooltip swatch is a plain colour: the hollow "unknown" shows its outline colour.
  const colors: Record<(typeof OUTCOMES)[number]['key'], string> = { success: c.neutralBar, failure: c.danger, cancelled: c.neutralBarAlt, unknown: c.neutralBar };
  const present = OUTCOMES.filter((o) => days.some((d) => d[o.key] > 0));
  const shown = present.length > 0 ? present : OUTCOMES.slice(0, 1);
  // Only the top of each day's stack is rounded (stackCorners, the family rule).
  const tops = stackTops(shown.map((s) => days.map((d) => d[s.key])));
  const o = base(t);
  return {
    ...o,
    grid: { ...(o['grid'] as object), bottom: withZoom ? 28 : 8 },
    tooltip: {
      ...(o['tooltip'] as object),
      axisPointer: { type: 'shadow', shadowStyle: { color: `${t.muted}22` } },
      formatter: (params: { dataIndex: number }[]) => {
        const d = days[params[0]?.dataIndex ?? 0];
        if (!d) return '';
        const total = d.success + d.failure + d.cancelled + d.unknown;
        return tooltipHtml(`${hourly ? formatHour(d.start) : formatDay(d.start)} · ${total} ${total === 1 ? 'job' : 'jobs'}`, shown.map((s) => ({ color: colors[s.key], label: s.label, value: String(d[s.key]) })));
      },
    },
    xAxis: {
      type: 'category',
      data: days.map((d) => (hourly ? formatHour(d.start) : days.length > 14 ? formatShortDate(d.start) : formatDay(d.start))),
      axisLabel: { color: t.text3, hideOverlap: true },
      axisLine: { lineStyle: { color: t.axis } },
      axisTick: { show: false },
    },
    yAxis: valueAxis(t, (v) => String(v)),
    dataZoom: zoom(withZoom, t),
    // The segments never touch: a 1 px border in the card colour on each (withStackGap, user decisions 267 and 269).
    series: withStackGap(shown.map((s, si) => ({
      name: s.label,
      type: 'bar',
      stack: 'jobs',
      barMaxWidth: 24,
      itemStyle: styles[s.key],
      // A small outcome is drawn at its true height (rule NEW-stack-top-true) and read from the tooltip; barMinHeight overlapped the
      // segment above it in a stack.
      emphasis: { focus: 'series', itemStyle: { opacity: 0.85 } },
      data: days.map((d, di) => ({ value: outcomeCount(d[s.key]), itemStyle: { borderRadius: stackCorners(tops, si, di) } })),
    })),
      t.surface,
    ),
  };
}

/** Average job duration per day, one line per runner (categorical colours in fixed order). */
export function durationOption(series: TimeSeries[], t: ChartTokens, hours: number): EChartsCoreOption {
  const o = base(t);
  return {
    ...o,
    legend: { ...(o['legend'] as object), show: series.length > 1 },
    grid: { ...(o['grid'] as object), top: series.length > 1 ? 36 : 12 },
    tooltip: {
      ...(o['tooltip'] as object),
      formatter: (params: { seriesName: string; value: [number, number]; color: string }[]) =>
        tooltipHtml(
          formatDay(params[0]?.value[0] ?? 0),
          params.map((p) => ({ color: p.color, label: p.seriesName, value: formatDuration(p.value[1]) })),
        ),
    },
    xAxis: timeAxis(t, hours),
    yAxis: durationAxis(t, maxOf(series.flatMap((x) => x.points.map((p) => p[1])))),
    dataZoom: [{ type: 'inside', throttle: 50 }],
    series: series.map((s, i) => ({
      ...LINE,
      name: s.name,
      type: 'line',
      symbol: 'circle',
      symbolSize: 6,
      showSymbol: s.points.length <= 10,
      lineStyle: { width: 2, color: t.series[i % t.series.length] },
      itemStyle: { color: t.series[i % t.series.length], borderColor: t.surface, borderWidth: 2 },
      data: s.points.filter((p) => p[1] > 0),
    })),
  };
}

/** Average queue wait per day (needs a Gitea read token; days without data are gaps). */
export function queueOption(days: JobDay[], t: ChartTokens): EChartsCoreOption {
  const o = base(t);
  return {
    ...o,
    legend: { show: false },
    grid: { ...(o['grid'] as object), top: 12 },
    tooltip: {
      ...(o['tooltip'] as object),
      formatter: (params: { value: [number, number | null] }[]) => {
        const p = params[0];
        return p ? tooltipHtml(formatDay(p.value[0]), [{ color: t.series[2], label: 'Average wait', value: p.value[1] === null ? 'no data' : formatDuration(p.value[1]) }]) : '';
      },
    },
    xAxis: timeAxis(t, days.length * 24),
    yAxis: durationAxis(t, maxOf(days.map((d) => d.avgQueuedMs))),
    series: [
      {
        ...LINE,
        name: 'Queue wait',
        type: 'line',
        connectNulls: false,
        symbol: 'circle',
        symbolSize: 6,
        showSymbol: days.length <= 10,
        lineStyle: { width: 2, color: t.series[2] },
        itemStyle: { color: t.series[2], borderColor: t.surface, borderWidth: 2 },
        areaStyle: { color: `${t.series[2]}1a` },
        data: days.map((d) => [d.start + 12 * 3_600_000, d.avgQueuedMs]),
      },
    ],
  };
}

/** Runner folder sizes over time with the cleanups marked as thin vertical lines. */
export function diskOption(series: TimeSeries[], cleanups: number[], t: ChartTokens, hours: number): EChartsCoreOption {
  const o = base(t);
  return {
    ...o,
    legend: { ...(o['legend'] as object), show: series.length > 1 },
    grid: { ...(o['grid'] as object), top: series.length > 1 ? 36 : 12 },
    tooltip: {
      ...(o['tooltip'] as object),
      formatter: (params: { seriesName: string; value: [number, number]; color: string }[]) => {
        const at = params[0]?.value[0] ?? 0;
        return tooltipHtml(
          hours <= 24 ? formatTime(at) : `${formatShortDate(at)} ${formatTime(at)}`,
          params.map((p) => ({ color: p.color, label: p.seriesName, value: formatBytes(p.value[1]) })),
        );
      },
    },
    xAxis: timeAxis(t, hours),
    yAxis: valueAxis(t, (v) => formatBytes(v, 0)),
    dataZoom: [{ type: 'inside', throttle: 50 }],
    series: series.map((s, i) => ({
      ...LINE,
      name: s.name,
      type: 'line',
      showSymbol: false,
      lineStyle: { width: 2, color: t.series[i % t.series.length] },
      itemStyle: { color: t.series[i % t.series.length] },
      data: s.points,
      markLine:
        i === 0 && cleanups.length > 0
          ? {
              silent: true,
              symbol: 'none',
              label: { show: false },
              // A cleanup line is a mark: the 3:1 neutral (the muted text colour was 1.9:1 as a line on the light card).
              lineStyle: { color: t.neutralBar, width: 1, type: 'solid' },
              data: cleanups.map((x) => ({ xAxis: x })),
            }
          : undefined,
    })),
  };
}

/** A moment of the machine's load split into the runners' share and the machine's total. */
export interface LoadPoint {
  at: number;
  runners: number;
  machine: number;
}

/**
 * Runners against the rest of the machine as two stacked areas (the top edge is the machine's total). `max` fixes the
 * axis (1000 per mille, installed memory); the runners' share is clamped to the total so the stack never exceeds it.
 */
export function loadOption(points: LoadPoint[], format: (v: number) => string, max: number | undefined, t: ChartTokens, hours: number): EChartsCoreOption {
  const o = base(t);
  const runners = points.map((p): [number, number] => [p.at, Math.min(p.runners, p.machine)]);
  const rest = points.map((p): [number, number] => [p.at, Math.max(0, p.machine - p.runners)]);
  const area = (name: string, color: string, data: [number, number][], fill = color) => ({
    ...LINE,
    name,
    type: 'line',
    stack: 'load',
    showSymbol: false,
    lineStyle: { width: 1.5, color },
    itemStyle: { color },
    areaStyle: { color: fill, opacity: 0.35 },
    data,
  });
  return {
    ...o,
    legend: { ...(o['legend'] as object), show: true },
    tooltip: {
      ...(o['tooltip'] as object),
      formatter: (params: { seriesName: string; value: [number, number]; color: string }[]) => {
        const at = params[0]?.value[0] ?? 0;
        const run = params.find((p) => p.seriesName === 'Runners')?.value[1] ?? 0;
        const other = params.find((p) => p.seriesName === 'Rest of machine')?.value[1] ?? 0;
        return tooltipHtml(hours <= 24 ? formatTime(at) : `${formatShortDate(at)} ${formatTime(at)}`, [
          { color: t.series[0], label: 'Runners', value: format(run) },
          { color: t.neutralBar, label: 'Rest of machine', value: format(other) },
          { color: t.text3, label: 'Machine', value: format(run + other) },
        ]);
      },
    },
    xAxis: timeAxis(t, hours),
    yAxis: { ...valueAxis(t, format, max === undefined ? undefined : max / 4), min: 0, ...(max === undefined ? {} : { max }) },
    dataZoom: [{ type: 'inside', throttle: 50 }],
    // The rest of the machine is a 3:1 neutral line (the neutral bar token; the muted text colour was 1.9:1 as a line) over a pale fill.
    series: [area('Runners', t.series[0], runners), area('Rest of machine', t.neutralBar, rest, t.muted)],
  };
}
