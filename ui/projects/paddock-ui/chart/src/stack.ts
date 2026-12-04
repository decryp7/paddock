/**
 * Corners of stacked bars, one rule for the family (review of the stacked charts, 2026-12-04): only the segment on top of each
 * stack has rounded top corners, so a stack reads as one bar with a rounded data end. A corner on every segment notches each
 * join; a corner on the last series alone leaves a square top wherever that series is empty.
 */

/** The radius of a bar's data end (design guide, section 7). */
export const PD_BAR_RADIUS = 4;

/**
 * For each category, the index of the series drawn on top of its stack: the last series with a value above zero, or -1 when the
 * category is empty. `series[s][k]` is series `s` at category `k`; `null`, `undefined` and zero draw nothing.
 */
export function stackTops(series: readonly (readonly (number | null | undefined)[])[]): number[] {
  const width = Math.max(0, ...series.map((s) => s.length));
  return Array.from({ length: width }, (_, k) => {
    for (let s = series.length - 1; s >= 0; s -= 1) {
      const v = series[s]?.[k];
      if (typeof v === 'number' && v > 0) return s;
    }
    return -1;
  });
}

/** The `borderRadius` of series `s` at category `k`: rounded top corners on the top segment, square on every other one. */
export function stackCorners(tops: readonly number[], s: number, k: number, radius: number = PD_BAR_RADIUS): [number, number, number, number] | 0 {
  return tops[k] === s ? [radius, radius, 0, 0] : 0;
}

/**
 * The gap between touching stacked segments (user decision 267, 2026-12-04): a 1 px row in the chart's background colour at every join,
 * on the pixel grid, so two segments never touch. Drawn at a device pixel ratio of 1, palette neighbours that a colour-vision
 * deficiency cannot tell apart (Pitwall's green on orange under protanopia) and antialiased thin segments merged where they touched.
 * A segment under SEPARATOR_MIN_PX tall keeps its join without a gap: one row of gap would leave it under 2 px of fill.
 */
export const SEPARATOR_MIN_PX = 3;

/** Whether a gap is drawn at a join between segments `belowPx` and `abovePx` tall (in pixels): both keep 2 px of fill or more. */
export function separatorDrawn(belowPx: number, abovePx: number): boolean {
  return belowPx >= SEPARATOR_MIN_PX && abovePx >= SEPARATOR_MIN_PX;
}

/** The part of ECharts' custom-series API the separators are drawn with. */
export interface SeparatorApi {
  value(dim: number): number;
  coord(value: [number, number]): number[];
  size(value: [number, number]): number[];
}

/** The 1 px row of one join: the slot's width (wider than the bar: the overhang is drawn in the background colour on background). */
export interface SeparatorShape {
  type: 'rect';
  shape: { x: number; y: number; width: number; height: number };
  style: { fill: string };
}

/**
 * One join's gap on the pixel grid, or null when either segment is too short for one (`separatorDrawn`). The row is the one the join
 * line crosses (floor): the segment above keeps the rows over it, the one below the rows under it. Pure: specs pass a fake `api`.
 */
export function separatorShape(api: SeparatorApi, slot: number, colour: string): SeparatorShape | null {
  const [x, join, below, above] = [api.value(0), api.value(1), api.value(2), api.value(3)];
  if (![x, join, below, above].every(Number.isFinite)) return null;
  const [cx = 0, y = 0] = api.coord([x, join]);
  const px = (v: number) => Math.abs(api.size([0, v])[1] ?? 0);
  if (!separatorDrawn(px(below), px(above))) return null;
  const half = (api.size([slot, 0])[0] ?? 0) / 2;
  const x0 = Math.floor(cx - half);
  return { type: 'rect', shape: { x: x0, y: Math.floor(y), width: Math.max(1, Math.ceil(cx + half) - x0), height: 1 }, style: { fill: colour } };
}

/** A stacked bar series as the separators read it. */
interface StackedLike {
  type?: string;
  stack?: string;
  data?: readonly unknown[];
  xAxisIndex?: number;
  yAxisIndex?: number;
}

const xy = (d: unknown, k: number): [unknown, number] => {
  const v = d !== null && typeof d === 'object' && !Array.isArray(d) && 'value' in d ? (d as { value: unknown }).value : d;
  if (Array.isArray(v)) return [v[0], typeof v[1] === 'number' && v[1] > 0 ? v[1] : 0];
  return [k, typeof v === 'number' && v > 0 ? v : 0];
};

/**
 * The custom series that draws the gaps of every stack in `series` (one per stack and axis pair): silent, out of the tooltip and the
 * legend, over the bars. Its data is one row per join, `[x, join value, segment below, segment above]`. Empty when nothing is stacked.
 * The chart must register ECharts' custom chart (`CustomChart`).
 */
export function stackSeparatorSeries(series: readonly unknown[], colour: string, z = 3): object[] {
  const groups = new Map<string, { axes: StackedLike; members: StackedLike[] }>();
  for (const s of series as StackedLike[]) {
    if (s?.type !== 'bar' || !s.stack || !Array.isArray(s.data)) continue;
    const key = `${s.stack}|${s.xAxisIndex ?? 0}|${s.yAxisIndex ?? 0}`;
    const g = groups.get(key) ?? { axes: s, members: [] };
    g.members.push(s);
    groups.set(key, g);
  }
  const out: object[] = [];
  for (const { axes, members } of groups.values()) {
    if (members.length < 2) continue;
    const width = Math.max(0, ...members.map((m) => m.data!.length));
    const xs: unknown[] = [];
    const rows: [unknown, number, number, number][] = [];
    for (let k = 0; k < width; k += 1) {
      let total = 0;
      let below = 0;
      for (const m of members) {
        const [x, v] = xy(m.data![k], k);
        xs[k] ??= x;
        if (v <= 0) continue;
        if (below > 0) rows.push([x, total, below, v]);
        total += v;
        below = v;
      }
    }
    if (rows.length === 0) continue;
    const numeric = xs.filter((x): x is number => typeof x === 'number');
    let slot = 1;
    for (let i = 1; i < numeric.length; i += 1) {
      const step = numeric[i]! - numeric[i - 1]!;
      if (step > 0 && (slot === 1 || step < slot)) slot = step;
    }
    out.push({
      type: 'custom',
      silent: true,
      animation: false,
      legendHoverLink: false,
      tooltip: { show: false },
      z,
      xAxisIndex: axes.xAxisIndex ?? 0,
      yAxisIndex: axes.yAxisIndex ?? 0,
      encode: { x: 0, y: 1 },
      data: rows,
      renderItem: (_params: unknown, api: SeparatorApi) => separatorShape(api, slot, colour),
    });
  }
  return out;
}
