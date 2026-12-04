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
 * The gap between touching stacked segments (user decisions 267 and 269): a 1 px border in the chart's background colour on every
 * stacked segment, ECharts' own `itemStyle` border, as Highcharts draws its stacks. Drawn at a device pixel ratio of 1, palette
 * neighbours a colour-vision deficiency cannot tell apart (Pitwall's green on orange under protanopia) merged where they touched.
 */
export const STACK_GAP_PX = 1;

/**
 * The fill a bar keeps inside its gap border, in device pixels: a stack whose bars are narrower drops the gap (border 0), as Highcharts
 * drops its column border "when the columns are so dense that a border would cover the next column". Those thin bars keep their
 * segments apart by colour, every pair measured in each vision (the token test and the drawn check).
 */
export const STACK_GAP_MIN_FILL_DEVICE_PX = 3;

/** Whether a bar `widthPx` CSS pixels wide, drawn at `dpr`, keeps the gap: its fill inside the border is wide enough. */
export function stackGapFits(widthPx: number, dpr: number): boolean {
  return (widthPx - STACK_GAP_PX) * dpr >= STACK_GAP_MIN_FILL_DEVICE_PX;
}

/** The item style of the gap in the chart background colour `surface`. */
export function stackGap(surface: string): { borderColor: string; borderWidth: number } {
  return { borderColor: surface, borderWidth: STACK_GAP_PX };
}

/**
 * The series of a chart with the gap on every stacked bar series: its `itemStyle` gets {@link stackGap} under its own keys (a hollow
 * outcome keeps its outline), and the series is marked `pdStackGap` so pd-chart drops the border where the drawn bars are too thin
 * for it ({@link stackGapPatch}). Other series pass through.
 */
export function withStackGap<T extends object>(series: readonly T[], surface: string): T[] {
  return series.map((s) => {
    const o = s as { type?: unknown; stack?: unknown; itemStyle?: object };
    return o.type === 'bar' && o.stack ? ({ ...s, pdStackGap: true, itemStyle: { ...stackGap(surface), ...o.itemStyle } } as T) : s;
  });
}

/** What {@link stackGapPatch} reads of a drawn chart: ECharts' instance, typed to the calls it makes. */
export interface StackGapChart {
  getModel(): {
    eachSeries(cb: (s: { subType: string; get(path: string | string[]): unknown; getData(): { count(): number; getItemLayout(k: number): { width?: number } | null } }, i: number) => void): void;
  };
}

/**
 * The option patch that sets each gap-marked series' border to what its drawn bars fit (1 px, or 0 where the narrowest bar would keep
 * less than {@link STACK_GAP_MIN_FILL_DEVICE_PX} of fill), or null when every series already has it. Merged by series index; applying
 * it draws again and the next call returns null.
 */
export function stackGapPatch(chart: StackGapChart, dpr: number): { series: object[] } | null {
  const patch: object[] = [];
  let changed = false;
  chart.getModel().eachSeries((s, i) => {
    patch[i] = {};
    if (s.subType !== 'bar' || !s.get('pdStackGap')) return;
    const data = s.getData();
    let narrowest = Number.POSITIVE_INFINITY;
    // per-item: reads ECharts' own layout of each bar, in memory.
    for (let k = 0; k < data.count(); k += 1) {
      const w = Math.abs(data.getItemLayout(k)?.width ?? Number.NaN);
      if (w > 0) narrowest = Math.min(narrowest, w);
    }
    if (!Number.isFinite(narrowest)) return;
    const want = stackGapFits(narrowest, dpr) ? STACK_GAP_PX : 0;
    if (s.get(['itemStyle', 'borderWidth']) !== want) {
      patch[i] = { itemStyle: { borderWidth: want } };
      changed = true;
    }
  });
  return changed ? { series: patch.map((p) => p ?? {}) } : null;
}
