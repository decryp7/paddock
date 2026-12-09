import { type PaddockChartTokens, withAlpha } from './tokens';

/** Gradient definition ECharts accepts without importing its classes (top 28% alpha to 0 at the baseline). */
export interface AreaGradient {
  type: 'linear';
  x: number;
  y: number;
  x2: number;
  y2: number;
  colorStops: { offset: number; color: string }[];
}

export function areaGradient(color: string, topAlpha = 0.28): AreaGradient {
  return {
    type: 'linear',
    x: 0,
    y: 0,
    x2: 0,
    y2: 1,
    colorStops: [
      { offset: 0, color: withAlpha(color, topAlpha) },
      { offset: 1, color: withAlpha(color, 0) },
    ],
  };
}

/** Event marker shapes: circle, triangle, diamond, square. Meaning is carried by shape plus a toggling legend, not colour. */
export const EVENT_SHAPES = ['circle', 'triangle', 'diamond', 'rect'] as const;
export type EventShape = (typeof EVENT_SHAPES)[number];

/**
 * The ECharts theme (guide section 7) built from tokens. It carries look only: the system font, 11 px axis labels in the subtle
 * colour, no axis lines except the baseline, hairline dashed horizontal gridlines, the legend's icon and text, the tooltip's surface-3
 * frame and text and the crosshair's ink, 300 ms draw animation on first draw only. It sets no layout (`grid`, where the legend sits,
 * how the tooltip triggers), no series default, no mark style and no colour: each chart's own option states those (pd-chart's
 * `chartOption` does; `PD_AXIS_TOOLTIP` and `PD_LEGEND_LAYOUT` are the layouts the theme used to set). A theme default silently overrode an app's own value
 * three times: a bar colour twice (445477767), then `grid.containLabel`, which turned Debrief's grid insets into an outer box.
 */
export function createEchartsTheme(t: PaddockChartTokens): Record<string, unknown> {
  const axisLabel = { color: t.textSubtle, fontSize: 11, fontFamily: t.fontFamily };
  const baseline = { show: true, lineStyle: { color: t.borderStrong, width: 1 } };
  const grid = { show: true, lineStyle: { color: t.hairline, width: 1, type: [2, 4] } };
  const axis = {
    axisLine: { show: false },
    axisTick: { show: false },
    axisLabel,
    splitLine: { show: false },
    splitArea: { show: false },
    nameTextStyle: axisLabel,
  };
  return {
    darkMode: t.scheme === 'dark',
    backgroundColor: 'transparent',
    textStyle: { fontFamily: t.fontFamily, fontSize: 11, color: t.textMuted },
    animation: true,
    animationDuration: 300,
    animationEasing: 'cubicOut',
    // Live updates do not animate between ticks.
    animationDurationUpdate: 0,
    title: { textStyle: { color: t.text, fontFamily: t.fontFamily, fontSize: 13, fontWeight: 600 }, subtextStyle: { color: t.textMuted, fontSize: 12 } },
    categoryAxis: { ...axis, axisLine: baseline, splitLine: { show: false } },
    timeAxis: { ...axis, axisLine: baseline, splitLine: { show: false } },
    valueAxis: { ...axis, splitLine: grid },
    logAxis: { ...axis, splitLine: grid },
    legend: {
      icon: 'roundRect',
      itemWidth: 10,
      itemHeight: 10,
      textStyle: { color: t.textMuted, fontSize: 12, fontFamily: t.fontFamily },
      inactiveColor: t.textSubtle,
    },
    tooltip: {
      backgroundColor: t.surface3,
      borderColor: t.hairline,
      borderWidth: 1,
      padding: [8, 12],
      textStyle: { color: t.text, fontSize: 12, fontFamily: t.fontFamily },
      extraCssText: 'border-radius:10px;box-shadow:0 8px 24px rgba(0,0,0,.25);font-variant-numeric:tabular-nums;',
      axisPointer: { lineStyle: { color: t.borderStrong, width: 1, type: 'solid' }, crossStyle: { color: t.borderStrong }, label: { show: false } },
    },
    toolbox: { iconStyle: { borderColor: t.textMuted } },
  };
}

/**
 * The tooltip layout the paddock theme used to set, for a chart to state in its own option: an axis tooltip kept inside the chart,
 * with a crosshair. `tooltip: { ...PD_AXIS_TOOLTIP, ...own }` (an own `axisPointer` replaces the pointer: give it a `type`).
 */
export const PD_AXIS_TOOLTIP = { trigger: 'axis', confine: true, axisPointer: { type: 'cross' } } as const;

/** The legend layout the paddock theme used to set, for a chart to state in its own option: top-left, 12 px between entries. */
export const PD_LEGEND_LAYOUT = { left: 0, top: 0, itemGap: 12 } as const;

export interface ChartEvent {
  /** Milliseconds since epoch (a time axis) or a category value. */
  at: number | string;
  kind: string;
  label?: string;
}

export interface EventLaneOptions {
  /** Maps an event kind to its marker shape (shape-coded, never colour only). Unknown kinds use a circle. */
  shapes: Record<string, EventShape>;
  /** Index of the x axis the lane aligns with. Default 0. */
  xAxisIndex?: number;
  /** Space below the plot reserved for the lane, in px. Default 14 (the guide's lane). */
  laneHeight?: number;
  /** Where the plot ends (px from the bottom of the chart). Default 8. */
  bottom?: number;
}

/**
 * An option fragment that puts event markers on a dedicated lane under the plot instead of vertical lines across it.
 * Merge into the chart option: `grid`, `xAxis`, `yAxis` and `series` are arrays; append them to the chart's own.
 * `gridIndex` is the index the lane grid will have in the merged option.
 */
export function eventLaneFragment(events: readonly ChartEvent[], t: PaddockChartTokens, gridIndex: number, opts: EventLaneOptions) {
  const lane = opts.laneHeight ?? 14;
  const bottom = opts.bottom ?? 8;
  return {
    plotBottom: bottom + lane + 8,
    grid: { left: 8, right: 8, bottom, height: lane, containLabel: false, show: false },
    xAxis: { type: 'time', gridIndex, show: false, axisPointer: { show: false } },
    yAxis: { type: 'value', gridIndex, show: false, min: 0, max: 1 },
    series: {
      type: 'scatter',
      name: 'Events',
      xAxisIndex: gridIndex,
      yAxisIndex: gridIndex,
      symbolSize: 9,
      itemStyle: { color: t.textMuted, borderColor: t.surface1, borderWidth: 1 },
      data: events.map((e) => ({ value: [e.at, 0.5], name: e.label ?? e.kind, symbol: opts.shapes[e.kind] ?? 'circle' })),
      tooltip: { trigger: 'item', formatter: (p: { name: string }) => p.name },
      z: 5,
    },
  };
}

/** Minimal structural type of the `echarts` namespace this package needs: `registerTheme` only. */
export interface EchartsRegistry {
  registerTheme(name: string, theme: object): void;
}

/** The prefixes of the theme names registered by {@link registerPaddockTheme}, one per scheme. */
export const PADDOCK_THEME_LIGHT = 'paddock-light';
export const PADDOCK_THEME_DARK = 'paddock-dark';

/**
 * Registers the paddock theme for the tokens and returns the name to pass to `echarts.init(el, name)`: the scheme's prefix and a hash
 * of the theme. ECharts' registry is global, so one fixed name per scheme let a chart that read other tokens (a host not laid out yet:
 * no colours, the font fallen back to system-ui) replace the theme a chart created after it drew with; the same tokens give the same
 * name. Call again on a scheme or accent change (tokens re-read) and `setTheme`/re-init the chart; data need not reload.
 */
export function registerPaddockTheme(echarts: EchartsRegistry, tokens: PaddockChartTokens): string {
  const theme = createEchartsTheme(tokens);
  const name = `${tokens.scheme === 'light' ? PADDOCK_THEME_LIGHT : PADDOCK_THEME_DARK}-${contentHash(JSON.stringify(theme))}`;
  echarts.registerTheme(name, theme);
  return name;
}

/** FNV-1a, 32 bits, as 8 hex digits: a short, stable name for a theme's content. Pure. */
function contentHash(text: string): string {
  let h = 0x811c9dc5;
  // per-item: one multiply per character of one theme's JSON (a few kilobytes), no I/O.
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 0x01000193);
  return (h >>> 0).toString(16).padStart(8, '0');
}
