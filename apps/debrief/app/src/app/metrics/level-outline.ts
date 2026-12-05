import type { EChartsCoreOption } from 'echarts/core';
import { stackGapFits } from '@decryp7/paddock-ui/chart';
import { MIN_BOX_OUTLINE_PX } from '../timeline/histogram';

/** Bars use about this share of their slot (ECharts' default 20% gap between categories). */
const BAR_SHARE = 0.8;

interface Point {
  x: unknown;
  y: number | null;
}

interface SeriesLike {
  type?: string;
  name?: string;
  stack?: string;
  data?: unknown[];
  itemStyle?: Record<string, unknown>;
  /** Set by the option builders on a quiet level's bars (the outline colour, `--hist-quiet-edge`) and on Other's (its own fill). Removed here, ECharts never sees it. */
  debriefOutline?: string;
  [key: string]: unknown;
}

/** The part of ECharts' custom-series API the outline draws with. */
export interface OutlineApi {
  value(dim: number): number;
  coord(value: [number, number]): number[];
  size(value: [number, number]): number[];
}

/** What the outline draws for one bar segment: a stroked box (wide bars) or a filled 1 px cap on the segment top (thin bars). */
export interface OutlineShape {
  type: 'rect';
  shape: { x: number; y: number; width: number; height: number };
  style: { fill: string; stroke?: string; lineWidth?: number };
}

const pointOf = (d: unknown): Point => {
  if (Array.isArray(d)) return { x: d[0], y: typeof d[1] === 'number' ? d[1] : null };
  if (typeof d === 'number') return { x: undefined, y: d };
  // A data item with its own style ({ value, itemStyle }, Home's rounded stack tops): its value is the point.
  if (d !== null && typeof d === 'object' && 'value' in d) return pointOf((d as { value: unknown }).value);
  return { x: undefined, y: null };
};

/** The smallest step between consecutive x values (the bucket), or 0 when there is none. */
function bucketOf(points: Point[]): number {
  let step = 0;
  for (let i = 1; i < points.length; i++) {
    const [a, b] = [points[i - 1]?.x, points[i]?.x];
    if (typeof a === 'number' && typeof b === 'number' && b > a) step = step === 0 ? b - a : Math.min(step, b - a);
  }
  return step;
}

/**
 * The outline of one bar segment, snapped to the pixel grid so its 1 px line is drawn at the full outline colour, not antialiased
 * across two pixel rows at a share of it (at a device pixel ratio of 1 most of an unsnapped 1 px line fell under 3:1). A box is
 * stroked on the half pixel inside whole-pixel edges; a cap is a filled whole-pixel row. Pure: specs pass a fake `api`.
 */
export function outlineShape(api: OutlineApi, bucket: number, colour: string, boxed: boolean, dpr = 1): OutlineShape | null {
  const [ts, bottom, top] = [api.value(0), api.value(1), api.value(2)];
  if (!(top > bottom) || !Number.isFinite(ts)) return null;
  const [cx = 0, yTop = 0] = api.coord([ts, top]);
  const [, yBottom = 0] = api.coord([ts, bottom]);
  const width = (api.size([bucket, 0])[0] ?? 0) * BAR_SHARE;
  // A segment with another on it has the stack's gap at its top, a 1 px border in the surface colour centred on the join (withStackGap,
  // user decisions 267 and 269): its outline starts on the first whole row below that border and never covers it. A stack too dense
  // for the border has none (stackGapPatch), and the outline stays at the top row.
  const above = api.value(3);
  const gapped = Number.isFinite(above) && above > 0 && stackGapFits(width, dpr);
  // Floor and ceil: the outline covers every pixel the bar touches, its partly covered edge columns and top row too, which would
  // otherwise show the fill at a share of its contrast (Other's thin bars measured 1.5 to 1.7:1 at the top edge).
  const x0 = Math.floor(cx - width / 2);
  const x1 = Math.max(x0 + 1, Math.ceil(cx + width / 2));
  const yT = gapped ? Math.ceil(yTop + 0.5) : Math.floor(yTop);
  if (boxed) {
    const yB = Math.max(yT + 1, Math.round(yBottom));
    return { type: 'rect', shape: { x: x0 + 0.5, y: yT + 0.5, width: x1 - x0 - 1, height: yB - yT - 1 }, style: { fill: 'none', stroke: colour, lineWidth: 1 } };
  }
  return { type: 'rect', shape: { x: x0, y: yT, width: x1 - x0, height: 1 }, style: { fill: colour } };
}

/** What the outlines depend on besides the option: the legend's choice and the device pixel ratio. */
export interface OutlineContext {
  /** The legend's `selected` map (ECharts' `legendselectchanged`): a hidden series holds up nothing and draws no outline. */
  selected?: Record<string, boolean>;
  /** The device pixel ratio the chart is drawn at: whether a stack is dense enough to drop its gap is decided in device pixels. */
  dpr?: number;
}

/**
 * Turns the outline flag into what is drawn at this width (the quiet levels' fills are pale and under 3:1, so each is outlined; Other is
 * edged in its own colour so its hatch never breaks its outline):
 * - a bar `MIN_BOX_OUTLINE_PX` wide or more gets a 1 px box outline;
 * - a thinner bar gets a 1 px cap on the top of its segment instead (a box would cover the whole fill): the cap carries the 3:1 and
 *   the pale fill stays.
 * Both are drawn by one silent custom series per outlined series, snapped to the pixel grid (`outlineShape`); they are out of the
 * tooltip and out of the legend (the legend lists the bar series only, and an outlined series' legend key shows the outline).
 */
export function applyLevelOutlines(option: EChartsCoreOption, plotPx: number, o: OutlineContext = {}): EChartsCoreOption {
  const list = (option as { series?: unknown }).series;
  if (!Array.isArray(list) || !list.some((s) => (s as SeriesLike).debriefOutline)) return option;
  const selected = o.selected ?? {};
  const dpr = o.dpr ?? 1;
  // A series hidden through the legend draws nothing, so it holds up nothing: its values count as zero.
  const shownValues = (raw: SeriesLike) => (raw.data ?? []).map((d) => (raw.name !== undefined && selected[raw.name] === false ? 0 : (pointOf(d).y ?? 0)));
  const totals = new Map<string, number[]>();
  // Per stack, each member's values: the segment above a member's (its separator gap) is the next member with a value there.
  const members = new Map<string, number[][]>();
  for (const raw of list as SeriesLike[]) {
    if (raw.type !== 'bar' || !Array.isArray(raw.data)) continue;
    const key = raw.stack ?? raw.name ?? '';
    members.set(key, [...(members.get(key) ?? []), shownValues(raw)]);
  }
  const seen = new Map<string, number>();
  const out: SeriesLike[] = [];
  const outlines: SeriesLike[] = [];
  const names: string[] = [];
  /** Legend entries of outlined series: the swatch shows the same outline as the bar. */
  const keyed = new Map<string, string>();
  for (const raw of list as SeriesLike[]) {
    const { debriefOutline, ...series } = raw;
    out.push(series);
    if (series.name) names.push(series.name);
    if (series.type !== 'bar' || !Array.isArray(series.data)) continue;
    const values = shownValues(series);
    const points = series.data.map((d, i) => ({ x: pointOf(d).x, y: values[i] ?? 0 }));
    const key = series.stack ?? series.name ?? '';
    const index = seen.get(key) ?? 0;
    seen.set(key, index + 1);
    const later = (members.get(key) ?? []).slice(index + 1);
    const aboveOf = (i: number) => (series.stack ? (later.find((m) => (m[i] ?? 0) > 0)?.[i] ?? 0) : 0);
    const below = totals.get(key) ?? points.map(() => 0);
    const above = points.map((p, i) => (below[i] ?? 0) + (p.y ?? 0));
    totals.set(key, above);
    if (!debriefOutline) continue;
    if (series.name) keyed.set(series.name, debriefOutline);
    const boxed = (plotPx / Math.max(1, points.length)) * BAR_SHARE >= MIN_BOX_OUTLINE_PX;
    const bucket = bucketOf(points);
    outlines.push({
      type: 'custom',
      name: `${series.name ?? ''} (outline)`,
      silent: true,
      animation: false,
      legendHoverLink: false,
      tooltip: { show: false },
      z: 4,
      encode: { x: 0, y: [1, 2] },
      // [x, segment bottom, segment top, the segment on it]: where this series has no segment the two are equal and nothing is drawn.
      data: points.map((p, i) => [p.x, below[i] ?? 0, (p.y ?? 0) > 0 ? (above[i] ?? 0) : (below[i] ?? 0), aboveOf(i)]),
      renderItem: (_params: unknown, api: OutlineApi) => outlineShape(api, bucket, debriefOutline, boxed, dpr),
    });
  }
  const given = (option as { legend?: Record<string, unknown> }).legend;
  // The legend keeps the reader's choice: each draw replaces the option, and with it the legend's own state.
  const legend = given && o.selected ? { ...given, selected: { ...(given['selected'] as object | undefined), ...o.selected } } : given;
  if (!legend) return { ...option, series: [...out, ...outlines] } as EChartsCoreOption;
  const entries = ((legend['data'] as unknown[] | undefined) ?? names).map((e) => (typeof e === 'string' ? { name: e } : (e as { name: string })));
  const data = entries.map((e) => {
    const outline = keyed.get(e.name);
    return outline ? { ...e, itemStyle: { ...(e as { itemStyle?: object }).itemStyle, borderColor: outline, borderWidth: 1 } } : e;
  });
  return { ...option, series: [...out, ...outlines], legend: { ...legend, data } } as EChartsCoreOption;
}
