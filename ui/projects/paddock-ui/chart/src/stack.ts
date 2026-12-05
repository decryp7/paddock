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
    const o = s as { type?: unknown; stack?: unknown; itemStyle?: { color?: unknown; decal?: unknown; borderColor?: unknown; borderWidth?: unknown } };
    if (o.type !== 'bar' || !o.stack) return s;
    // A patterned series is edged in its own colour (rule NEW-pattern-has-edge), and an edged series keeps its edge.
    const style = o.itemStyle ? withPatternEdge(o.itemStyle) : undefined;
    if (style?.borderColor !== undefined) return (style === o.itemStyle ? s : { ...s, itemStyle: style }) as T;
    return { ...s, pdStackGap: true, itemStyle: { ...stackGap(surface), ...o.itemStyle } } as T;
  });
}

/** A drawn bar as zrender holds it: the flag that snaps its rectangle and border to the pixel grid, and the call that redraws it. */
export interface StackGapElement {
  shape?: { x: number; y: number; width: number; height: number; r?: number | number[] };
  style?: { lineWidth?: number; stroke?: unknown };
  setShape?(shape: { x: number; y: number; width: number; height: number; r?: number | number[] }): void;
  /** zrender's flag that leaves an element out of the drawing. */
  ignore?: boolean;
  markRedraw?(): void;
}

/** What {@link stackGapPatch} and {@link snapStackBars} read of a drawn chart: ECharts' instance, typed to the calls they make. */
export interface StackGapChart {
  getModel(): {
    eachSeries(
      cb: (
        s: {
          subType: string;
          get(path: string | string[]): unknown;
          getData(): { count(): number; getItemLayout(k: number): { x?: number; y?: number; width?: number; height?: number } | null; getItemGraphicEl?(k: number): StackGapElement | null | undefined };
        },
        i: number,
      ) => void,
    ): void;
  };
}


/**
 * The shortest a drawn stack segment may be, in CSS pixels, at `dpr`: 3 device pixels of fill inside a border of `lineWidth` at its top
 * and its bottom ({@link STACK_GAP_MIN_FILL_DEVICE_PX}), on whole pixels.
 */
export function stackMinSegmentPx(lineWidth: number, dpr: number): number {
  return Math.ceil(2 * lineWidth + STACK_GAP_MIN_FILL_DEVICE_PX / dpr);
}

/** One drawn segment of a stack: its laid-out rectangle (CSS px, top-down) and its border, for {@link stackSegmentRects}. */
export interface StackSegment {
  x: number;
  y: number;
  width: number;
  height: number;
  lineWidth: number;
  /** Whether its border is the series' own edge (Failed, Cancelled, Unknown), not the stack gap: two such segments get a gap between. */
  edged?: boolean;
}

/**
 * Where each segment of one stack (bottom to top) is drawn: on whole pixels, and never shorter than {@link stackMinSegmentPx}, so a
 * small value keeps its gap and shows its fill (user decision 272: a 1 to 2 px segment drew only its gap, or merged with its neighbour
 * for colour-vision deficiency without it). A segment pushed up takes its height from the one above it; only when the top segment is
 * squeezed does the bar grow, by at most the minimum per small segment, the way a chart's minimum point length does. Where two edged
 * segments meet (Failed on Cancelled), neither border is the surface colour, so a 1 px gap is left between them. The returned
 * rectangles are outer edges (the border is drawn inside them). Pure.
 */
export function stackSegmentRects(stack: readonly StackSegment[], dpr: number): { x: number; y: number; width: number; height: number }[] {
  let cursor = Number.NaN;
  return stack.map((seg, i) => {
    const [y0, y1] = seg.height < 0 ? [seg.y + seg.height, seg.y] : [seg.y, seg.y + seg.height];
    const [x0, x1] = seg.width < 0 ? [seg.x + seg.width, seg.x] : [seg.x, seg.x + seg.width];
    const gap = seg.edged && stack[i - 1]?.edged ? STACK_GAP_PX : 0;
    const bottom = Number.isNaN(cursor) ? Math.round(y1) : cursor - gap;
    const top = Math.min(Math.round(y0), bottom - stackMinSegmentPx(seg.lineWidth, dpr));
    cursor = top;
    return { x: Math.round(x0), y: top, width: Math.round(x1) - Math.round(x0), height: bottom - top };
  });
}

/**
 * Draws every stack on the pixel grid with a minimum segment height ({@link stackSegmentRects}), so a 1 px border (the gap, Failed's
 * edge) is one whole row, not two rows at half its colour, and a small value is never a gap-coloured sliver. Highcharts snaps its
 * columns the same way ("crisp"); zrender's own `subPixelOptimize` cannot be used, it collapses ECharts' upward (negative-height) bars
 * to 1 px. The rectangles come from ECharts' layout each time, so calling this after every draw settles: it returns how many segments
 * it moved, 0 once all are in place.
 */
export function snapStackBars(chart: StackGapChart, dpr = 1): number {
  const stacks = new Map<string, { el: StackGapElement; seg: StackSegment }[]>();
  let moved = 0;
  chart.getModel().eachSeries((s) => {
    const stack = s.get('stack');
    if (s.subType !== 'bar' || !stack) return;
    const data = s.getData();
    // Reads ECharts' layout and drawn element of each bar, in memory (no request per bar).
    for (let k = 0; k < data.count(); k += 1) {
      const el = data.getItemGraphicEl?.(k);
      const l = data.getItemLayout(k) as { x?: number; y?: number; width?: number; height?: number } | null;
      // A zero value laid out at height 0 still strokes its border: a 1 px line in the gap colour across its neighbour's edge
      // (Debrief's empty Error and Fatal drew a white line over Information's top). It is left out of the drawing.
      const empty = !l || !Number.isFinite(l.height) || !l.height;
      if (el && !!el.ignore !== empty) {
        el.ignore = empty;
        el.markRedraw?.();
        moved += 1;
      }
      if (!el?.setShape || empty || !Number.isFinite(l.y)) continue;
      const lineWidth = el.style?.stroke && el.style.stroke !== 'none' ? (el.style.lineWidth ?? 0) : 0;
      const key = `${String(stack)}|${Math.round(l.x ?? 0)}`;
      const edged = lineWidth > 0 && !s.get('pdStackGap');
      stacks.set(key, [...(stacks.get(key) ?? []), { el, seg: { x: l.x ?? 0, y: l.y ?? 0, width: l.width ?? 0, height: l.height ?? 0, lineWidth, edged } }]);
    }
  });
  for (const members of stacks.values()) {
    // Bottom to top: the segment whose base is lowest on screen first.
    members.sort((a, b) => Math.max(b.seg.y, b.seg.y + b.seg.height) - Math.max(a.seg.y, a.seg.y + a.seg.height));
    const rects = stackSegmentRects(
      members.map((m) => m.seg),
      dpr,
    );
    members.forEach(({ el, seg }, i) => {
      const r = rects[i]!;
      const half = seg.lineWidth / 2;
      // A segment too short for its rounded corners and its minimum fill is drawn square: an arc across all of a 4 px top left no row of
      // its colour whole (Debrief Home's small Error and Warning tops at 2.71 to 2.89:1).
      const radius = Array.isArray(el.shape?.r) ? Math.max(0, ...el.shape.r) : (el.shape?.r ?? 0);
      const square = radius > 0 && r.height < stackMinSegmentPx(seg.lineWidth, dpr) + 2 * radius;
      const next = { x: r.x + half, y: r.y + half, width: Math.max(0, r.width - seg.lineWidth), height: Math.max(0, r.height - seg.lineWidth), ...(square ? { r: 0 } : {}) };
      const now = el.shape;
      if (now && now.x === next.x && now.y === next.y && now.width === next.width && now.height === next.height && (!square || !now.r)) return;
      el.setShape!(next);
      moved += 1;
    });
  }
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

/**
 * The bar width a time chart must keep, in CSS pixels (user decision 272): its buckets are chosen so every bar is at least this wide at
 * the chart's actual width, as Kibana's auto interval does. A narrower bar has no room for the stack gap, and its segments merged for
 * colour-vision deficiency (Debrief's 1.3 to 1.6 px bars).
 */
export const MIN_BAR_PX = 4;

/**
 * What drawing a bar on whole pixels can take off its width (`stackSegmentRects` rounds both edges): a bar laid out 4.2 px wide was
 * drawn 3 or 4 px wide, and at 3.9 px pd-chart dropped its gap (Debrief's 1 min 30 s buckets). The bucket rule keeps this margin.
 */
export const BAR_ROUNDING_PX = 1;

/**
 * The most time buckets a plot `plotPx` wide can show with every bar at least {@link MIN_BAR_PX} wide, when a bar takes `barShare`
 * of its slot (ECharts' default gap between categories is 20%). Every app's time-bucket choice reads this. Pure.
 */
export function maxBucketsForWidth(plotPx: number, barShare = 0.8): number {
  if (!Number.isFinite(plotPx) || plotPx <= 0) return 1;
  return Math.max(1, Math.floor((plotPx * barShare) / (MIN_BAR_PX + BAR_ROUNDING_PX)));
}

/**
 * An item style with a pattern (an ECharts `decal`) and the edge rule NEW-pattern-has-edge: a border in the mark's own colour, so
 * the pattern's surface-coloured stripes or dots never break its silhouette (Failed's hatch drew its top edge at 1.1 to 2.8:1 without
 * it, Debrief's flame Other at 1.10:1). A style without a decal, or with its own border already, is returned as it is. Pure.
 */
export function withPatternEdge<T extends { color?: unknown; decal?: unknown; borderColor?: unknown; borderWidth?: unknown }>(style: T): T {
  if (!style.decal || style.borderColor !== undefined || typeof style.color !== 'string') return style;
  return { ...style, borderColor: style.color, borderWidth: PATTERN_EDGE_PX };
}

/**
 * The width of a pattern's edge, in CSS pixels: 2, so one whole row of it lies outside the pattern. ECharts insets a bar's shape by half
 * its border and draws the decal over the shape, so a 1 px edge shared its row with the stripes at a device pixel ratio of 1 (Debrief's
 * Other tops at 1.7 to 2.9:1).
 */
export const PATTERN_EDGE_PX = 2;
