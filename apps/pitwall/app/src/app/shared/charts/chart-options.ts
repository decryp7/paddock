import { maxBucketsForWidth, outcomeItemStyle, stackCorners, stackTops, withStackGap } from '@decryp7/paddock-ui/chart';
import type { EChartsCoreOption } from 'echarts/core';
import type { HistoryPoint, HistoryRange, KeyedSeries, PitwallEvent, ReleaseReason, UsageSeries } from '../../core/api.types';
import { bytes, clock, compact, date, rate } from '../format';
import { REASON_LABEL } from '../labels';
import { seriesColor, type ThemeTokens } from '../theme-tokens';

/**
 * ECharts options for the dashboard's history charts, as pure functions of the data and the theme tokens. Series
 * colours come from the validated categorical palette in a fixed order; text uses the text tokens, never a series
 * colour; one y-axis per plot (two measures of different scale get two plots).
 */

const GB = 1024 ** 3;
/** The left inset of a chart of several grids: room for the widest y label ("128 GB", "1.2k") and its 8 px gap. */
const Y_LABELS = 52;
const FONT = "Inter, system-ui, -apple-system, 'Segoe UI', sans-serif";

/** The x-axis tick text for a range. */
export function timeLabel(range: HistoryRange): (value: number) => string {
  return range === '1h' || range === '24h' ? (v) => clock(v) : (v) => date(v);
}

/** Whether the user asked for less motion (ECharts draws on its own clock, so the CSS rule does not reach it). */
const reducedMotion = (): boolean => typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;

function base(t: ThemeTokens): EChartsCoreOption {
  return {
    animation: !reducedMotion(),
    animationDuration: 300,
    animationDurationUpdate: 250,
    textStyle: { fontFamily: FONT, color: t.text2, fontSize: 11 },
    // The layout the paddock theme used to set (an outer box around the axis labels, a confined tooltip) is stated in each option.
    tooltip: {
      trigger: 'axis',
      confine: true,
      backgroundColor: t.tooltipBg,
      borderWidth: 0,
      padding: [8, 10],
      textStyle: { color: t.tooltipText, fontSize: 12, fontFamily: FONT },
      axisPointer: { type: 'line', lineStyle: { color: t.axis, width: 1 } },
      extraCssText: 'border-radius:8px;box-shadow:0 8px 24px rgba(0,0,0,.25);',
    },
  };
}

function timeAxis(t: ThemeTokens, range: HistoryRange, gridIndex = 0, show = true): Record<string, unknown> {
  return {
    type: 'time',
    gridIndex,
    boundaryGap: false,
    // Few enough ticks that no label needs hiding: hideOverlap dropped some of a denser set, so the labels skipped (13:50, 14:05).
    splitNumber: 4,
    axisLine: { show, lineStyle: { color: t.axis } },
    axisTick: { show: false },
    splitLine: { show: false },
    axisLabel: { show, color: t.text3, fontSize: 11, hideOverlap: true, formatter: timeLabel(range) },
    axisPointer: { label: { show: false } },
  };
}

function valueAxis(t: ThemeTokens, gridIndex: number, formatter: (v: number) => string, extra: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    type: 'value',
    gridIndex,
    splitNumber: 3,
    axisLine: { show: false },
    axisTick: { show: false },
    splitLine: { lineStyle: { color: t.grid } },
    axisLabel: { color: t.text3, fontSize: 11, formatter },
    ...extra,
  };
}

function line(name: string, color: string, data: [number, number | null][], extra: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    name,
    type: 'line',
    data,
    showSymbol: false,
    symbol: 'circle',
    symbolSize: 8,
    smooth: 0.25,
    sampling: 'lttb',
    connectNulls: false,
    lineStyle: { width: 2, color },
    itemStyle: { color, borderWidth: 2, borderColor: 'transparent' },
    emphasis: { focus: 'none', lineStyle: { width: 2 } },
    ...extra,
  };
}

function area(color: string): Record<string, unknown> {
  return {
    areaStyle: {
      color: {
        type: 'linear',
        x: 0,
        y: 0,
        x2: 0,
        y2: 1,
        colorStops: [
          { offset: 0, color: `${color}38` },
          { offset: 1, color: `${color}00` },
        ],
      },
    },
  };
}

/** How an event is drawn on the memory timeline's event lane: a shape and a colour, never colour alone. */
export interface EventMark {
  glyph: string;
  /** The ECharts symbol of the lane marker; the glyph is its text twin for tooltips and the legend. */
  shape: 'triangle' | 'circle' | 'diamond' | 'rect';
  color: string;
  label: string;
}

/**
 * The lane's vocabulary: a triangle for a load, a circle for a release, a diamond for a release forced by memory pressure
 * or a failure, a square for an engine restart. Only the forced ones use a status colour; the rest are neutral.
 */
export function eventMark(e: PitwallEvent, t: ThemeTokens): EventMark | null {
  if (e.kind === 'modelLoaded') return { glyph: '▲', shape: 'triangle', color: t.text2, label: 'Model loaded' };
  if (e.kind === 'modelUnloaded' || e.kind === 'contextReleased') {
    const reason: ReleaseReason = e.reason ?? 'manual';
    const forced = reason === 'pressure' || reason === 'failed';
    return forced ? { glyph: '◆', shape: 'diamond', color: t.bad, label: `Released (${REASON_LABEL[reason]})` } : { glyph: '●', shape: 'circle', color: t.text2, label: `Released (${REASON_LABEL[reason]})` };
  }
  if (e.kind === 'engineRestarted' || e.kind === 'engineFailed') return { glyph: '■', shape: 'rect', color: t.bad, label: 'Engine restarted' };
  return null;
}

function eventsInStep(events: PitwallEvent[], at: number, stepMs: number): PitwallEvent[] {
  return events.filter((e) => e.at > at - stepMs && e.at <= at);
}

function tooltipRows(params: unknown, unit: (v: number) => string): string {
  const list = (Array.isArray(params) ? params : [params]) as { marker: string; seriesName: string; value: [number, number | null] }[];
  return list
    .filter((p) => p.value && p.value[1] !== null && p.value[1] !== undefined)
    .map((p) => `<div style="display:flex;gap:12px;justify-content:space-between"><span>${p.marker}${p.seriesName}</span><b>${unit(p.value[1]!)}</b></div>`)
    .join('');
}

function escapeHtml(s: string): string {
  return s.replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]!);
}

export interface MemoryChartInput {
  points: HistoryPoint[];
  events: PitwallEvent[];
  range: HistoryRange;
  stepMs: number;
  /** Show the zoom slider (the large chart only). */
  zoom?: boolean;
}

const gbText = (v: number) => `${(v / GB).toFixed(1)} GB`;

/** Height of the event lane under the plot (px), and the room the time axis labels need between them. */
const LANE = 24;
const AXIS_LABELS = 22;

/**
 * RAM, VRAM and Pitwall's own memory over time (the guide's sky blue, orange and bluish green; Pitwall's line dashed),
 * with loads, releases and restarts on their own lane under the plot instead of lines drawn through the data.
 */
/**
 * The row of each lane marker (in the order given), so markers that would touch go in another row instead of over each other (round
 * 10 P2-12: the shape is the cue, and an overlapped shape cannot be told): greedy in time, a marker takes the first row whose last
 * marker is `minGapMs` or more before it, else the row whose last marker is farthest (an overlap only past `rows` at one spot). Pure.
 */
export function laneRows(times: readonly number[], minGapMs: number, rows = 2): number[] {
  const out = new Array<number>(times.length).fill(0);
  const last = new Array<number>(rows).fill(-Infinity);
  const order = times.map((_, i) => i).sort((a, b) => times[a]! - times[b]!);
  for (const i of order) {
    const at = times[i]!;
    let row = last.findIndex((l) => at - l >= minGapMs);
    if (row < 0) row = last.indexOf(Math.min(...last));
    out[i] = row;
    last[row] = at;
  }
  return out;
}

/** The narrowest plot the memory chart is drawn at (px): the dashboard at the window's 860 px minimum, less the sidebar and insets. */
const MIN_PLOT_PX = 400;
/** The lane marker's size (px), and the clear space kept between two in one row. */
const LANE_SYMBOL = 9;
const LANE_CLEAR = 2;
/** The lane rows' centres on its 0 to 1 axis: one row centred, two rows 2 px apart in the 24 px lane. */
const LANE_ROW_Y = [0.27, 0.73] as const;

export function memoryChart(input: MemoryChartInput, t: ThemeTokens): EChartsCoreOption {
  const { points, events, range, stepMs } = input;
  const [cRam, cVram, cOwn] = t.history;
  const ram = points.map((p) => [p.at, p.ramUsed] as [number, number]);
  const vram = points.map((p) => [p.at, p.vramUsed] as [number, number | null]);
  const own = points.map((p) => [p.at, p.pitwallRss] as [number, number]);
  const total = points[points.length - 1]?.ramTotal ?? null;
  const from = points[0]?.at ?? 0;
  const to = points[points.length - 1]?.at ?? 0;
  const shown = events
    .filter((e) => e.at >= from)
    .map((e) => ({ e, m: eventMark(e, t) }))
    .filter((x): x is { e: PitwallEvent; m: EventMark } => x.m !== null);
  // Markers closer than their own width at the narrowest plot go in a second row (zooming in only spreads them further).
  const rows = laneRows(shown.map(({ e }) => e.at), ((to - from) * (LANE_SYMBOL + LANE_CLEAR)) / MIN_PLOT_PX);
  const twoRows = rows.some((r) => r > 0);
  const marks = shown.map(({ e, m }, i) => ({ name: `${m.label}: ${e.message}`, value: [e.at, twoRows ? LANE_ROW_Y[rows[i]!]! : 0.5], symbol: m.shape, itemStyle: { color: m.color } }));
  const tf = timeLabel(range);
  const sliderRoom = input.zoom ? 34 : 0;
  const laneBottom = 6 + sliderRoom;
  const x = (gridIndex: number, show: boolean) => ({ ...timeAxis(t, range, gridIndex, show), min: from || undefined, max: to || undefined });
  return {
    ...base(t),
    color: [cRam, cVram, cOwn],
    grid: [
      // Stated insets, the GB labels inside the left one and room for half the last time label on the right: the events lane lines
      // up with the plot (the family grid rule; ECharts 6 would otherwise pull the plot in to keep that label inside the chart).
      { left: Y_LABELS, right: 24, top: 22, bottom: laneBottom + LANE + AXIS_LABELS, containLabel: false },
      { left: Y_LABELS, right: 24, height: LANE, bottom: laneBottom, containLabel: false },
    ],
    axisPointer: { link: [{ xAxisIndex: 'all' }] },
    legend: { show: false },
    tooltip: {
      ...(base(t)['tooltip'] as object),
      formatter: (params: unknown) => {
        const first = (Array.isArray(params) ? params[0] : params) as { value: [number, number] } | undefined;
        const at = first?.value[0] ?? 0;
        const evs = eventsInStep(events, at, stepMs)
          .map((e) => `<div style="margin-top:6px;max-width:280px;white-space:normal;opacity:.85">${escapeHtml(e.message)}</div>`)
          .join('');
        return `<div style="opacity:.7;margin-bottom:4px">${range === '1h' || range === '24h' ? clock(at) : date(at, true)}</div>${tooltipRows(params, gbText)}${evs}`;
      },
    },
    xAxis: [x(0, true), { ...x(1, false), axisLine: { show: false } }],
    yAxis: [
      valueAxis(t, 0, (v) => `${Math.round(v / GB)} GB`, { max: total ?? undefined, interval: total ? total / 4 : undefined }),
      { type: 'value', gridIndex: 1, min: 0, max: 1, show: false },
    ],
    dataZoom: [{ type: 'inside', xAxisIndex: [0, 1], filterMode: 'none' }, ...(input.zoom ? [zoomSlider(t, tf)] : [])],
    series: [
      line('RAM used', cRam, ram, { ...area(cRam) }),
      line('VRAM used', cVram, vram),
      line('Pitwall', cOwn, own, { lineStyle: { width: 2, color: cOwn, type: [4, 3] } }),
      {
        name: 'Events',
        type: 'scatter',
        xAxisIndex: 1,
        yAxisIndex: 1,
        data: marks,
        symbolSize: LANE_SYMBOL,
        // A 1 px edge in the card surface keeps touching markers apart (the paddock theme used to supply it).
        itemStyle: { borderColor: t.surface, borderWidth: 1 },
        animation: false,
        tooltip: { trigger: 'item', formatter: (p: { name: string }) => escapeHtml(p.name) },
        emphasis: { scale: 1.4 },
      },
    ],
  };
}

function zoomSlider(t: ThemeTokens, tf: (v: number) => string): Record<string, unknown> {
  return {
    type: 'slider',
    height: 22,
    bottom: 6,
    filterMode: 'none',
    borderColor: t.grid,
    backgroundColor: 'transparent',
    fillerColor: `${t.accent}1f`,
    dataBackground: { lineStyle: { color: t.axis }, areaStyle: { color: t.grid } },
    selectedDataBackground: { lineStyle: { color: t.accent }, areaStyle: { color: `${t.accent}22` } },
    handleStyle: { color: t.surface, borderColor: t.axis },
    moveHandleStyle: { color: t.axis },
    textStyle: { color: t.text3, fontSize: 10 },
    labelFormatter: (v: number) => tf(v),
  };
}

/** Generation and prompt tokens per second as two stacked plots sharing the time axis (different scales). */
export function throughputChart(points: HistoryPoint[], range: HistoryRange, t: ThemeTokens): EChartsCoreOption {
  const gen = points.map((p) => [p.at, p.genTps || null] as [number, number | null]);
  const prompt = points.map((p) => [p.at, p.promptTps || null] as [number, number | null]);
  return {
    ...base(t),
    tooltip: { ...(base(t)['tooltip'] as object), formatter: (p: unknown) => tooltipRows(p, (v) => `${rate(v)} tok/s`) },
    axisPointer: { link: [{ xAxisIndex: 'all' }] },
    grid: [
      // One left inset for both plots, their labels inside it: the two plots line up under the shared time axis.
      { left: Y_LABELS, right: 12, top: 30, height: '30%', containLabel: false },
      { left: Y_LABELS, right: 12, top: '66%', bottom: 22, containLabel: false },
    ],
    title: [
      { text: 'Generation', left: 4, top: 0, textStyle: { fontSize: 11, fontWeight: 500, color: t.text2 } },
      { text: 'Prompt processing', left: 4, top: '52%', textStyle: { fontSize: 11, fontWeight: 500, color: t.text2 } },
    ],
    xAxis: [timeAxis(t, range, 0, false), timeAxis(t, range, 1)],
    yAxis: [valueAxis(t, 0, (v) => `${Math.round(v)}`, { splitNumber: 2 }), valueAxis(t, 1, (v) => (v >= 1000 ? `${(v / 1000).toFixed(1)}k` : `${Math.round(v)}`), { splitNumber: 2 })],
    dataZoom: [{ type: 'inside', xAxisIndex: [0, 1], filterMode: 'none' }],
    series: [line('Generation', seriesColor(t, 0), gen, { ...area(seriesColor(t, 0)) }), line('Prompt', seriesColor(t, 1), prompt, { xAxisIndex: 1, yAxisIndex: 1 })],
  };
}

/**
 * The unit of a latency axis: one per axis, chosen by its largest value, so ticks never mix `0 ms` and `1.0 s`. The axis
 * labels and the tooltip use the same unit.
 */
export function latencyUnit(values: readonly (number | null | undefined)[]): (v: number) => string {
  const max = Math.max(0, ...values.filter((v): v is number => typeof v === 'number' && Number.isFinite(v)));
  if (max < 1000) return (v) => `${Math.round(v)} ms`;
  return (v) => (v === 0 ? '0 s' : `${(v / 1000).toFixed(1)} s`);
}

/** Time to first token p50 and p95. */
export function latencyChart(points: HistoryPoint[], range: HistoryRange, t: ThemeTokens): EChartsCoreOption {
  const unit = latencyUnit(points.flatMap((p) => [p.p50Ms, p.p95Ms]));
  return {
    ...base(t),
    tooltip: { ...(base(t)['tooltip'] as object), formatter: (p: unknown) => tooltipRows(p, unit) },
    legend: legend(t, ['p50', 'p95']),
    grid: { left: 8, right: 12, top: 30, bottom: 4, containLabel: true },
    xAxis: timeAxis(t, range),
    yAxis: valueAxis(t, 0, unit),
    dataZoom: [{ type: 'inside', filterMode: 'none' }],
    series: [line('p50', seriesColor(t, 0), points.map((p) => [p.at, p.p50Ms])), line('p95', seriesColor(t, 1), points.map((p) => [p.at, p.p95Ms]))],
  };
}

function legend(t: ThemeTokens, names: string[]): Record<string, unknown> {
  return { show: true, data: names, top: 0, right: 4, icon: 'roundRect', itemWidth: 10, itemHeight: 10, itemGap: 14, textStyle: { color: t.text2, fontSize: 11 } };
}

/** At most this many keyed series get their own colour; the rest fold into "Other". */
export const MAX_KEYED = 5;
const OTHER = 'Other';

/** Folds keyed series beyond {@link MAX_KEYED} (smallest totals) into "Other", keeping the given order otherwise. */
export function foldKeyed(series: KeyedSeries[], max = MAX_KEYED): KeyedSeries[] {
  if (series.length <= max) return series;
  const total = (s: KeyedSeries) => s.values.reduce((a, b) => a + b, 0);
  const ranked = [...series].sort((a, b) => total(b) - total(a));
  const keep = new Set(ranked.slice(0, max - 1).map((s) => s.key));
  const kept = series.filter((s) => keep.has(s.key));
  const rest = series.filter((s) => !keep.has(s.key));
  const len = Math.max(0, ...rest.map((s) => s.values.length));
  const other = { key: OTHER, values: Array.from({ length: len }, (_, i) => rest.reduce((sum, s) => sum + (s.values[i] ?? 0), 0)) };
  return [...kept, other];
}

/** At most this many bars per chart, however wide: more steps are summed into buckets (thin bars read as noise). */
export const MAX_BARS = 48;

/**
 * The bars a requests chart whose plot is `plotPx` wide shows: as many as keep every bar wide enough for the stack gap
 * (`maxBucketsForWidth`, user decision 272; bars take 75% of their slot), at most {@link MAX_BARS}. The plot's width is pd-chart's
 * `plotWidth` (ECharts' grid); until the chart is laid out it is {@link MAX_BARS}.
 */
export function requestBars(plotPx: number | undefined): number {
  return plotPx && plotPx > 0 ? Math.min(MAX_BARS, maxBucketsForWidth(plotPx, 0.75)) : MAX_BARS;
}

/** The time one request bar spans, in ms: the history's step times the steps summed into it ({@link bucketKeyed}). */
export function requestBucketMs(at: readonly number[], plotPx: number | undefined): number {
  const step = at.length >= 2 ? at[1]! - at[0]! : 0;
  const max = requestBars(plotPx);
  return step * (at.length <= max ? 1 : Math.ceil(at.length / max));
}

/** A bucket's span in words, for a chart's name and title: "30 s", "40 min", "2 h", "1 day", "3 days". */
export function bucketSpan(ms: number): string {
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${Math.round(s / 60)} min`;
  if (s < 86_400) return `${+(s / 3600).toFixed(1)} h`;
  const d = +(s / 86_400).toFixed(1);
  return `${d} ${d === 1 ? 'day' : 'days'}`;
}

/** The range a bucket ending at `end` covers, for a tooltip's header: "14:00–14:40", or the dates for a bucket of a day or more. */
export function bucketRange(end: number, ms: number): string {
  const f = (t: number) => {
    const d = new Date(t);
    return ms >= 86_400_000 ? `${d.toLocaleDateString(undefined, { month: 'short', day: 'numeric' })}` : `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
  };
  return `${f(end - ms)}–${f(end)}`;
}

/** Sums consecutive steps into at most `max` buckets, each stamped with its last step's time. */
export function bucketKeyed(at: number[], series: KeyedSeries[], max = MAX_BARS): { at: number[]; series: KeyedSeries[] } {
  if (at.length <= max) return { at, series };
  const size = Math.ceil(at.length / max);
  const buckets = Math.ceil(at.length / size);
  const times = Array.from({ length: buckets }, (_, b) => at[Math.min(at.length - 1, (b + 1) * size - 1)]!);
  const sum = (values: number[]) => Array.from({ length: buckets }, (_, b) => values.slice(b * size, (b + 1) * size).reduce((x, y) => x + y, 0));
  return { at: times, series: series.map((s) => ({ key: s.key, values: sum(s.values) })) };
}

/** One entry of a legend drawn beside a chart (HTML, so it wraps with the card instead of running into the axis). */
export interface LegendEntry {
  name: string;
  color: string;
}

/** The series of a stacked chart in the chart's order and colours: the keys that keep their own colour, then "Other". */
export function stackedLegend(series: KeyedSeries[], t: ThemeTokens, nameOf: (key: string) => string = (k) => k): LegendEntry[] {
  return foldKeyed(series).map((s, i) => ({ name: s.key === OTHER ? OTHER : nameOf(s.key), color: seriesColor(t, i) }));
}

/** Requests per step as stacked bars, one colour per key in a fixed order; the legend is the card's ({@link stackedLegend}). */
export function stackedRequestsChart(
  points: HistoryPoint[],
  series: KeyedSeries[],
  range: HistoryRange,
  t: ThemeTokens,
  nameOf: (key: string) => string = (k) => k,
  plotPx?: number,
): EChartsCoreOption {
  // As many bars as the plot's width keeps wide enough for the gap (pd-chart's `plotWidth`, ECharts' grid).
  const steps = points.map((p) => p.at);
  const { at, series: bucketed } = bucketKeyed(steps, foldKeyed(series), requestBars(plotPx));
  const bucketMs = requestBucketMs(steps, plotPx);
  const folded = bucketed.map((s) => ({ ...s, key: s.key === OTHER ? OTHER : nameOf(s.key) }));
  const requestTops = stackTops(folded.map((s) => s.values));
  return {
    ...base(t),
    tooltip: {
      ...(base(t)['tooltip'] as object),
      axisPointer: { type: 'shadow', shadowStyle: { color: `${t.text3}14` } },
      // The bucket's range heads the rows: a bar is the sum of its steps (decision 277 review: name the bucket drawn).
      formatter: (p: unknown) => {
        const end = (Array.isArray(p) ? (p[0] as { value?: [number, number] } | undefined) : (p as { value?: [number, number] }))?.value?.[0];
        const head = end !== undefined && bucketMs > 0 ? `<div style="margin-bottom:4px">${bucketRange(end, bucketMs)}</div>` : '';
        return head + tooltipRows(p, (v) => `${Math.round(v)}`);
      },
    },
    legend: { show: false },
    grid: { left: 8, right: 12, top: 10, bottom: 4, containLabel: true },
    xAxis: timeAxis(t, range),
    yAxis: valueAxis(t, 0, (v) => (v >= 1000 ? `${(v / 1000).toFixed(1)}k` : `${Math.round(v)}`)),
    dataZoom: [{ type: 'inside', filterMode: 'none' }],
    series: withStackGap(folded.map((s, i) => ({
      name: s.key,
      type: 'bar',
      stack: 'requests',
      barMaxWidth: 14,
      barCategoryGap: '25%',
      // Only the top of each stack is rounded (stackCorners, the family rule): where the last key is empty, the one under it.
      data: s.values.map((v, k) => ({ value: [at[k] ?? 0, v], itemStyle: { borderRadius: stackCorners(requestTops, i, k, 2) } })),
      itemStyle: { color: seriesColor(t, i) }, // withStackGap adds the gap: a 1 px border in the card colour
      emphasis: { focus: 'series', itemStyle: { opacity: 0.85 } },
    })), t.surface),
  };
}

/** What a usage chart plots. */
export type UsageMetric = 'tokens' | 'requests' | 'memory';

/** How the stacks of a usage chart divide: by app (the dashboard) or by kind (one app: prompt/completion, ok/errors). */
export type UsageSplit = 'app' | 'kind';

/**
 * Usage over time from the server's complete buckets. Tokens and requests are stacked bars (by app, or by kind for one
 * app: prompt and completion tokens, successful and failed requests); peak memory is one line per app (the largest
 * model footprint attributed in each bucket, so it is a level, never a sum). Failed requests use the status colour and
 * are named "Errors" in the legend and tooltip, so colour is never the only cue.
 */
export function usageChart(series: UsageSeries, metric: UsageMetric, split: UsageSplit, t: ThemeTokens, nameOf: (appId: string) => string = (k) => k): EChartsCoreOption {
  const at = series.starts;
  const pts = (values: number[]) => values.map((v, i) => [at[i] ?? 0, v] as [number, number]);
  const unit = metric === 'memory' ? (v: number) => bytes(v) : (v: number) => (metric === 'tokens' ? `${compact(v)} tokens` : `${Math.round(v)} requests`);
  type Entry = { name: string; color: string; values: number[]; style?: object };
  const outcomes = { neutralBar: t.neutralBar, neutralBarAlt: t.neutralBarAlt, danger: t.bad, surface1: t.surface };
  let entries: Entry[];
  if (split === 'kind') {
    const tot = series.total;
    entries =
      metric === 'tokens'
        ? [
            { name: 'Prompt', color: seriesColor(t, 0), values: tot.map((c) => c.promptTokens) },
            { name: 'Completion', color: seriesColor(t, 1), values: tot.map((c) => c.completionTokens) },
          ]
        : metric === 'requests'
          ? [
              // Outcomes, never a palette pair: Errors over Successful was red on blue at 1.06:1 in luminance. Successful is the neutral
              // bar, Errors the danger colour with the surface-coloured failure hatch (the bars and their legend keys).
              { name: 'Successful', color: t.neutralBar, values: tot.map((c) => c.requests - c.errors), style: outcomeItemStyle('succeeded', outcomes) },
              { name: 'Errors', color: t.bad, values: tot.map((c) => c.errors), style: outcomeItemStyle('failed', outcomes) },
            ]
          : [{ name: 'Peak memory', color: seriesColor(t, 0), values: tot.map((c) => c.peakMemoryBytes) }];
  } else {
    const pick = (c: UsageSeries['total'][number]) => (metric === 'tokens' ? c.promptTokens + c.completionTokens : metric === 'requests' ? c.requests : c.peakMemoryBytes);
    entries = series.apps.map((a, i) => ({ name: a.appId === 'other' ? 'Other' : nameOf(a.appId), color: seriesColor(t, i), values: a.points.map(pick) }));
  }
  const bars = metric !== 'memory';
  const wide = Math.max(1, series.stepMs / 3_600_000);
  const usageTops = stackTops(entries.map((e) => e.values));
  return {
    ...base(t),
    tooltip: {
      ...(base(t)['tooltip'] as object),
      axisPointer: { type: bars ? 'shadow' : 'line', shadowStyle: { color: `${t.text3}14` }, lineStyle: { color: t.axis, width: 1 } },
      formatter: (p: unknown) => tooltipRows(p, unit),
    },
    // By app, the card's table under the chart names each app beside its colour: no second legend for the same fact.
    legend: split === 'app' ? { show: false } : { ...legend(t, entries.map((e) => e.name)), top: 'auto', bottom: 0, left: 0, right: 0 },
    grid: { left: 8, right: 12, top: 10, bottom: split === 'app' ? 4 : entries.length > 3 ? 64 : 44, containLabel: true },
    xAxis: { ...timeAxis(t, series.range), boundaryGap: false },
    yAxis: valueAxis(t, 0, (v) => (metric === 'memory' ? bytes(v, 0) : compact(v)), { min: 0 }),
    series: withStackGap(entries.map((e, i) =>
      bars
        ? {
            name: e.name,
            type: 'bar',
            stack: metric,
            barMaxWidth: wide > 1 ? 14 : 10,
            barCategoryGap: '25%',
            data: pts(e.values).map((value, k) => ({ value, itemStyle: { borderRadius: stackCorners(usageTops, i, k, 2) } })),
            itemStyle: { color: e.color, ...e.style },
            emphasis: { focus: 'series', itemStyle: { opacity: 0.85 } },
          }
        : line(e.name, e.color, pts(e.values), { step: 'end', smooth: false, ...(entries.length === 1 ? area(e.color) : {}) }),
    ), t.surface),
  };
}
