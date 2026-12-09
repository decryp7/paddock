import { PD_AXIS_TOOLTIP, PD_LEGEND_LAYOUT } from '@decryp7/paddock-ui';
import { withPatternEdge, withStackGap } from '@decryp7/paddock-ui/chart';
import type { EChartsCoreOption } from 'echarts/core';
import { ChartData, ChartDef, ChartSeries, Level } from '../core/api.types';
import { formatDateTime, formatNumber } from '../core/format';
import { LEVEL_STACK, levelOutline, otherDecal } from '../shared/colors';
import { ChartTokens } from './chart-theme';

// The pure part of a chart: its ECharts option from the engine's data. Kept apart from the `ChartCard` component so that
// code which only builds options (dashboards, the monitor, the browser mocks) does not load the component or ECharts.

/** Live charts animate their updates briefly (none with reduced motion). */
export const LIVE_UPDATE_MS = 200;

function reducedMotion(): boolean {
  return typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
}

/** Option for a live chart: the same chart, with short update transitions so merged updates glide. */
export function liveOption(option: EChartsCoreOption, reduced = reducedMotion()): EChartsCoreOption {
  return reduced ? option : { ...option, animation: true, animationDuration: 0, animationDurationUpdate: LIVE_UPDATE_MS, animationEasingUpdate: 'linear' };
}

const MAX_NAMED = 4;
/** Plot box of every chart (ECharts `grid`), px; the right inset grows when series are labelled directly. */
export const CHART_GRID = { left: 56, top: 30, bottom: 28, right: 20, rightLabelled: 130 } as const;
/** Buckets of a chart whose width is not known (not laid out). */
export const CHART_DEFAULT_BUCKETS = 400;
/** Blur of the surface-coloured halo of a named line over Other's lines (px). */
export const HALO_BLUR_PX = 4;
/**
 * Series z of the lines, bottom to top: Other's lines, then the named lines with their halos. Set on every line series (an
 * option key set to `undefined` is not ECharts' default of 2: it drew the named lines under Other's).
 */
export const LINE_Z = { other: 1, named: 3 } as const;
const OTHER = $localize`:@@metrics.chart.other:Other`;
const LEGEND_PER_ROW = 4;
const LEGEND_ROW_PX = 20;

interface Prepared {
  name: string;
  color: string;
  points: [number, number | null][];
  other: boolean;
  /** Set for a series split by level: the quiet levels get an outline. */
  level?: Level;
}

/** Keeps the first four series in the validated palette and folds the rest into a neutral "Other". */
function prepare(def: ChartDef, series: ChartSeries[], t: ChartTokens): Prepared[] {
  const byLevel = def.splitBy.length === 1 && def.splitBy[0] === '@level';
  if (byLevel) {
    return LEVEL_STACK.map((l) => series.find((s) => s.key === l))
      .filter((s): s is ChartSeries => !!s)
      .map((s) => ({ name: s.key, color: t.levels[s.key] ?? t.other, points: s.points, other: false, level: s.key as Level }));
  }
  const named = series.slice(0, MAX_NAMED).map((s, i) => ({ name: s.key, color: t.series[i] ?? t.other, points: s.points, other: false }));
  const rest = series.slice(MAX_NAMED);
  const firstRest = rest[0];
  if (!firstRest) return named;
  if (def.type === 'line') {
    // Averages cannot be summed: draw the remainder as thin neutral lines sharing one legend entry.
    return [...named, ...rest.map((s) => ({ name: OTHER, color: t.other, points: s.points, other: true }))];
  }
  const sum = firstRest.points.map(([ts], i): [number, number | null] => {
    let total: number | null = null;
    for (const s of rest) {
      const v = s.points[i]?.[1];
      if (v != null) total = (total ?? 0) + v;
    }
    return [ts, total];
  });
  return [...named, { name: $localize`:@@metrics.chart.otherCount:Other (${rest.length}:count:)`, color: t.other, points: sum, other: true }];
}

export function buildOption(data: ChartData, t: ChartTokens, tz: 'utc' | 'local', kindLabels: Map<string, string>): EChartsCoreOption {
  const def = data.def;
  const prepared = prepare(def, data.series, t);
  const stacked = def.type === 'stacked';
  const isLine = def.type === 'line';
  const directLabels = isLine && prepared.filter((p) => !p.other).length <= MAX_NAMED;
  const unit = def.unit ? ` ${def.unit}` : '';
  // Half a bucket: where a bar is placed after its bucket's start (a line's point stays at the start).
  const barShift = isLine ? 0 : data.bucketMs / 2;

  const markLine = {
    silent: true,
    symbol: ['none', 'none'],
    animation: false,
    data: data.lifecycle.slice(0, 200).map((e) => ({
      xAxis: e.ts,
      // Beneath the data and without a halo (user decision 329, pd-chart's marksBeneath): a surface-coloured halo washed out the
      // Error and Warning bars it crossed (round 9, P2-10). Its dash and its tooltip name tell it from a bar of its own hue.
      lineStyle: { color: t.markers[e.kind] ?? t.muted, type: 'dashed', width: 1, opacity: 0.8 },
      label: { show: false },
      name: `${kindLabels.get(e.kind) ?? e.kind} · ${e.group}`,
    })),
  };

  // Where Other's lines are drawn, each named line gets a halo in the surface colour (a canvas shadow of the line itself, the cartographic
  // casing), so a named line is never lost in the grey bundle under it. One series per line: a second casing series would sit in the
  // axis tooltip, and taking it out with its own `tooltip.show: false` stopped the axis tooltip of the whole chart.
  const halo = isLine && prepared.some((p) => p.other);
  const series = prepared.map((p, i) => ({
    name: p.name,
    type: isLine ? 'line' : 'bar',
    stack: stacked ? 'total' : undefined,
    // A zero bar is empty data, not a bar of height 0: its border would draw a line across its neighbour (outcomeCount's rule).
    // A bar spans its bucket: it is placed at the bucket's middle (round 9, P2-12: placed at its start, the 09:00 bucket spanned 08:35
    // to 09:25 and the chart looked empty for its last half bucket).
    // Its third value keeps the bucket's start, which a note anchored on the bar names (pointOf).
    data: isLine ? p.points : p.points.map(([x, v]): [number, number | null, number] => [x + barShift, v === 0 ? null : v, x]),
    showSymbol: false,
    // The hover symbol and emphasis the paddock theme used to supply (it carries look only now, user decision 254).
    ...(isLine ? { symbol: 'circle', symbolSize: 4, smooth: false } : {}),
    connectNulls: false,
    sampling: isLine ? 'lttb' : undefined,
    barCategoryGap: '20%',
    color: p.color,
    // Other's lines are thin, unlabelled and drawn under the named ones (a lower z), at full opacity: a translucent line would fall under
    // 3:1 where it is drawn. Width and the direct labels tell the named lines from Other without colour.
    lineStyle: isLine ? { width: p.other ? 1 : 2, ...(halo && !p.other ? { shadowColor: t.surface, shadowBlur: HALO_BLUR_PX } : {}) } : undefined,
    ...(isLine ? { z: p.other ? LINE_Z.other : LINE_Z.named } : {}),
    // Other's bars carry the surface-coloured hatch (the cue that is not colour), and their legend key with them, edged in their own
    // colour so the hatch never breaks their outline (rule NEW-pattern-has-edge, withPatternEdge).
    // A quiet level's pale fill is edged in the quiet edge colour (its 3:1 mark), as ECharts' own border (pd-chart's stackLayoutPatch
    // keeps that edge on a short segment).
    itemStyle: !isLine
      ? {
          borderRadius: stacked ? 0 : [2, 2, 0, 0],
          ...(p.other ? withPatternEdge({ color: p.color, decal: otherDecal(t.surface) }) : {}),
          ...(p.level && levelOutline(p.level, t.quietEdge) ? { borderColor: t.quietEdge, borderWidth: 1 } : {}),
        }
      : undefined,
    emphasis: isLine ? { focus: 'series', lineStyle: { width: 2 } } : { focus: 'series', itemStyle: { opacity: 0.85 } },
    endLabel: directLabels && !p.other ? { show: true, formatter: '{a}', color: t.text, fontSize: 10.5, fontFamily: t.fontMono } : undefined,
    labelLayout: directLabels && !p.other ? { moveOverlap: 'shiftY', hideOverlap: true } : undefined,
    markLine: i === 0 ? markLine : undefined,
  }));
  // The legend wraps (never pages); reserve a row of headroom per ~LEGEND_PER_ROW entries so it cannot overlap the plot.
  const legendRows = Math.max(1, Math.ceil(new Set(prepared.map((p) => p.name)).size / LEGEND_PER_ROW));
  const gridTop = CHART_GRID.top + (legendRows - 1) * LEGEND_ROW_PX;

  return {
    animation: false,
    textStyle: { fontFamily: t.fontSans, color: t.muted },
    grid: { left: CHART_GRID.left, right: directLabels ? CHART_GRID.rightLabelled : CHART_GRID.right, top: gridTop, bottom: CHART_GRID.bottom },
    legend: { ...PD_LEGEND_LAYOUT,
      type: 'plain',
      left: CHART_GRID.left,
      top: 0,
      right: directLabels ? CHART_GRID.rightLabelled : CHART_GRID.right,
      textStyle: { color: t.text, fontFamily: t.fontMono, fontSize: 11 },
      icon: isLine ? 'roundRect' : 'rect',
      itemWidth: 14,
      itemHeight: isLine ? 3 : 8,
    },
    tooltip: { ...PD_AXIS_TOOLTIP,
      trigger: 'axis',
      backgroundColor: t.tooltipBg,
      borderColor: t.border,
      textStyle: { color: t.text, fontSize: 12 },
      axisPointer: { type: 'line', lineStyle: { color: t.border } },
      valueFormatter: (v: unknown) => (typeof v === 'number' ? `${formatNumber(v)}${unit}` : '—'),
    },
    xAxis: {
      type: 'time',
      min: data.from,
      max: data.to,
      axisLine: { lineStyle: { color: t.grid } },
      axisTick: { show: false },
      splitLine: { show: false },
      axisLabel: {
        color: t.faint,
        fontFamily: t.fontMono,
        fontSize: 10,
        hideOverlap: true,
        // ECharts 6 adds a tick at each end of a time window that ends between two nice ticks (scale/Time.js, a `notNice` tick) and
        // labels it beside the nearest real tick label: a second "14:30". The window's ends are not labelled.
        showMinLabel: false,
        showMaxLabel: false,
        formatter: (v: number) => formatDateTime(v, tz).split(' ').slice(2).join(' ').slice(0, 5),
      },
      // The pointer names a bucket by its start (a bar is placed at its middle).
      axisPointer: { label: { formatter: (p: { value: number }) => formatDateTime(p.value - barShift, tz, true) } },
    },
    yAxis: {
      type: 'value',
      splitNumber: 3,
      axisLabel: { color: t.faint, fontFamily: t.fontMono, fontSize: 10, formatter: (v: number) => formatNumber(v) },
      splitLine: { lineStyle: { color: t.grid } },
    },
    brush: { xAxisIndex: 0, brushType: 'lineX', brushMode: 'single', throttleType: 'debounce', brushStyle: { color: t.accentSoft, borderColor: t.accent, borderWidth: 1 }, outOfBrush: { colorAlpha: 1 } },
    // Brushing is armed programmatically (see EChart), not from toolbox buttons.
    toolbox: { show: false },
    // A stack's segments never touch: a 1 px border in the chart surface on each (withStackGap, user decisions 267 and 269).
    series: withStackGap(series, t.surface),
  };
}
