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
 * ECharts draws a bar's border inside its rectangle (BarView insets the shape by half the border), so two plain segments are 2 px
 * apart (1 px of each) and a plain segment next to one with its own edge 1 px.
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
 * The series of a chart with the gap on every stacked bar series: its `itemStyle` gets {@link stackGap}, and the series is marked
 * `pdStackGap` so pd-chart drops the border where the drawn bars are too thin for it ({@link stackGapPatch}). A series that draws its
 * own edge (Failed's danger edge, which keeps its hatch from breaking its silhouette; Unknown's outline) keeps it: ECharts draws every
 * border inside its bar, so its neighbours' gap borders still keep 1 px of surface at its joins. Other series pass through.
 */
export function withStackGap<T extends object>(series: readonly T[], surface: string): T[] {
  return series.map((s) => {
    const o = s as { type?: unknown; stack?: unknown; itemStyle?: { borderColor?: unknown } };
    if (o.type !== 'bar' || !o.stack) return s;
    if (o.itemStyle?.borderColor !== undefined) return s;
    return { ...s, pdStackGap: true, itemStyle: { ...stackGap(surface), ...o.itemStyle } } as T;
  });
}

/** A drawn bar as zrender holds it: the flag that snaps its rectangle and border to the pixel grid, and the call that redraws it. */
export interface StackGapElement {
  shape?: { x: number; y: number; width: number; height: number };
  style?: { lineWidth?: number; stroke?: unknown };
  setShape?(shape: { x: number; y: number; width: number; height: number }): void;
  setStyle?(style: { lineWidth: number }): void;
}

/** What {@link stackGapPatch} and {@link snapStackBars} read of a drawn chart: ECharts' instance, typed to the calls they make. */
export interface StackGapChart {
  getModel(): {
    eachSeries(
      cb: (
        s: {
          subType: string;
          get(path: string | string[]): unknown;
          getData(): { count(): number; getItemLayout(k: number): { width?: number } | null; getItemGraphicEl?(k: number): StackGapElement | null | undefined };
        },
        i: number,
      ) => void,
    ): void;
  };
}

/**
 * The rectangle of a drawn bar with its outer edges on whole CSS pixels: ECharts draws a bar's border inside its rectangle (the shape
 * is the layout inset by half the border, the stroke straddles it), so the outer edge is the shape less half the border. A negative
 * height (a bar drawn up from its base, as ECharts lays them out) is turned positive first. Pure.
 */
export function snappedBar(shape: { x: number; y: number; width: number; height: number }, lineWidth: number): { x: number; y: number; width: number; height: number } {
  const [x, w] = shape.width < 0 ? [shape.x + shape.width, -shape.width] : [shape.x, shape.width];
  const [y, h] = shape.height < 0 ? [shape.y + shape.height, -shape.height] : [shape.y, shape.height];
  const half = lineWidth / 2;
  const [left, right] = [Math.round(x - half), Math.round(x + w + half)];
  const [top, bottom] = [Math.round(y - half), Math.round(y + h + half)];
  return { x: left + half, y: top + half, width: Math.max(0, right - left - lineWidth), height: Math.max(0, bottom - top - lineWidth) };
}

/**
 * Snaps every drawn segment of a stack to the pixel grid, so a 1 px border (the gap, Failed's edge) is one whole row, not two rows at
 * half its colour: drawn at a device pixel ratio of 1 unsnapped, a border at a fractional join blended into a soft line. Highcharts
 * snaps its columns the same way ("crisp"). zrender's own `subPixelOptimize` cannot be used: it collapses a negative height, which is
 * how ECharts lays out a bar drawn up from its base, to 1 px.
 *
 * A gap-bordered segment too short to keep {@link STACK_GAP_MIN_FILL_DEVICE_PX} of fill inside its border at the top and the bottom is
 * drawn without its border, over its whole rectangle: its neighbours' borders, drawn inside their own bars, still keep it apart, and
 * its value shows as fill instead of a gap-coloured sliver (Pitwall's 1 to 2 px token segments drew no fill at all). A series' own edge
 * (Failed) is never dropped. Returns how many segments changed; 0 once all are done, so calling it after every draw settles.
 */
export function snapStackBars(chart: StackGapChart, dpr = 1): number {
  let moved = 0;
  chart.getModel().eachSeries((s) => {
    if (s.subType !== 'bar' || !s.get('stack')) return;
    const gapped = !!s.get('pdStackGap');
    const data = s.getData();
    // Reads and sets the shape of each drawn element ECharts already holds, in memory (no request per bar).
    for (let k = 0; k < data.count(); k += 1) {
      const el = data.getItemGraphicEl?.(k);
      const shape = el?.shape;
      if (!el?.setShape || !shape || !Number.isFinite(shape.height) || shape.height === 0) continue;
      const lineWidth = el.style?.stroke && el.style.stroke !== 'none' ? (el.style.lineWidth ?? 0) : 0;
      let next = snappedBar(shape, lineWidth);
      if (gapped && lineWidth > 0 && el.setStyle && (next.height - lineWidth) * dpr < STACK_GAP_MIN_FILL_DEVICE_PX) {
        // Too short for its gap: the whole rectangle in its fill, no border.
        next = { x: next.x - lineWidth / 2, y: next.y - lineWidth / 2, width: next.width + lineWidth, height: next.height + lineWidth };
        el.setStyle({ lineWidth: 0 });
      }
      if (next.x === shape.x && next.y === shape.y && next.width === shape.width && next.height === shape.height) continue;
      el.setShape(next);
      moved += 1;
    }
  });
  return moved;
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
    // Reads ECharts' own layout of each bar, in memory (no request per bar).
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
