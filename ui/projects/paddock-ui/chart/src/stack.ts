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

/** Whether a bar `widthPx` CSS pixels wide, drawn at `dpr`, keeps the gap: its fill inside the border on both sides is wide enough. */
export function stackGapFits(widthPx: number, dpr: number): boolean {
  return (widthPx - 2 * STACK_GAP_PX) * dpr >= STACK_GAP_MIN_FILL_DEVICE_PX;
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
  setStyle?(style: { lineWidth: number }): void;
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
          getData(): {
            count(): number;
            getItemLayout(k: number): { x?: number; y?: number; width?: number; height?: number } | null;
            getItemGraphicEl?(k: number): StackGapElement | null | undefined;
            getItemVisual?(k: number, key: 'style'): { lineWidth?: number; stroke?: unknown } | undefined;
          };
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

/** A segment of a stack as drawn: its outer rectangle (CSS px, top-down), and whether it is below the stack minimum. */
export interface StackSegmentRect {
  x: number;
  y: number;
  width: number;
  height: number;
  /** Below {@link stackMinSegmentPx}: drawn at its true height without its gap border, its value read from the tooltip. */
  short: boolean;
}

/**
 * Where each segment of one stack (bottom to top) is drawn: on whole pixels, at its true height (rule NEW-stack-top-true, user
 * decision 276): the stack's drawn top is never more than half a pixel from its value. A segment below {@link stackMinSegmentPx} is
 * marked `short`: it is drawn without its gap border, at its true height, and read from the tooltip, as Grafana and Kibana draw small
 * values. Where two edged segments meet (Failed on Cancelled), neither border is the surface colour, so 1 px is left between them,
 * taken from the upper one, so the top does not move. The edges are taken inside the layout (ceil and floor), so at least 1 px stays
 * between two categories (Debrief's contrast theme at a device pixel ratio of 1: rounded edges touched), and an edged segment is drawn 1
 * px in on each side, as wide as a plain segment's fill inside its gap, so the stack's outline is straight. The returned rectangles are
 * outer edges (a border is drawn inside them). Pure.
 */
export function stackSegmentRects(stack: readonly StackSegment[], dpr: number): StackSegmentRect[] {
  let cursor = Number.NaN;
  return stack.map((seg, i) => {
    const [y0, y1] = seg.height < 0 ? [seg.y + seg.height, seg.y] : [seg.y, seg.y + seg.height];
    const [x0, x1] = seg.width < 0 ? [seg.x + seg.width, seg.x] : [seg.x, seg.x + seg.width];
    const gap = seg.edged && stack[i - 1]?.edged ? STACK_GAP_PX : 0;
    const base = Number.isNaN(cursor) ? Math.round(y1) : cursor;
    const top = Math.min(Math.round(y0), base);
    cursor = top;
    const bottom = Math.max(top, base - gap);
    const inset = seg.edged ? STACK_GAP_PX : 0;
    const [left, right] = [Math.ceil(x0) + inset, Math.floor(x1) - inset];
    const height = bottom - top;
    return { x: left, y: top, width: Math.max(0, right - left), height, short: seg.lineWidth > 0 && height < stackMinSegmentPx(seg.lineWidth, dpr) };
  });
}

/**
 * Draws every stack on the pixel grid at its true height ({@link stackSegmentRects}), so a 1 px border (the gap, Failed's edge) is one
 * whole row, not two rows at half its colour. Highcharts snaps its columns the same way ("crisp"); zrender's own `subPixelOptimize`
 * cannot be used, it collapses ECharts' upward (negative-height) bars to 1 px. A segment below the minimum is drawn without its gap
 * border (its whole rectangle in its fill; an edged one keeps an edge no wider than itself), and gets its border back once it is tall
 * enough. The rectangles come from ECharts' layout each time, so calling this after every draw settles: it returns how many segments
 * it changed, 0 once all are in place.
 */
export function snapStackBars(chart: StackGapChart, dpr = 1): number {
  const stacks = new Map<string, { el: StackGapElement; seg: StackSegment; gapped: boolean }[]>();
  let moved = 0;
  chart.getModel().eachSeries((s) => {
    const stack = s.get('stack');
    if (s.subType !== 'bar' || !stack) return;
    const gapped = !!s.get('pdStackGap');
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
      // The border the series asks for (its visual style), not the one drawn now: a short segment's is set to 0 below.
      const visual = data.getItemVisual?.(k, 'style') ?? el.style;
      const lineWidth = visual?.stroke && visual.stroke !== 'none' ? (visual.lineWidth ?? 0) : 0;
      const key = `${String(stack)}|${Math.round(l.x ?? 0)}`;
      const edged = lineWidth > 0 && !gapped;
      stacks.set(key, [...(stacks.get(key) ?? []), { el, gapped, seg: { x: l.x ?? 0, y: l.y ?? 0, width: l.width ?? 0, height: l.height ?? 0, lineWidth, edged } }]);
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
      // Below the minimum: no gap border (its fill is its whole rectangle); an edge no wider than the segment (it is the mark's colour).
      const width = r.short ? (seg.edged ? Math.min(seg.lineWidth, r.height / 2) : 0) : seg.lineWidth;
      const restyled = (el.style?.lineWidth ?? 0) !== width && !!el.setStyle;
      if (restyled) el.setStyle!({ lineWidth: width });
      const half = width / 2;
      // A segment too short for its rounded corners and its minimum fill is drawn square: an arc across all of a 4 px top left no row of
      // its colour whole (Debrief Home's small Error and Warning tops at 2.71 to 2.89:1).
      const radius = Array.isArray(el.shape?.r) ? Math.max(0, ...el.shape.r) : (el.shape?.r ?? 0);
      const square = radius > 0 && r.height < stackMinSegmentPx(seg.lineWidth, dpr) + 2 * radius;
      const next = { x: r.x + half, y: r.y + half, width: Math.max(0, r.width - width), height: Math.max(0, r.height - width), ...(square ? { r: 0 } : {}) };
      const now = el.shape;
      const placed = now && now.x === next.x && now.y === next.y && now.width === next.width && now.height === next.height && (!square || !now.r);
      if (!placed) el.setShape!(next);
      // One count per segment changed, its border or its place.
      if (restyled || !placed) moved += 1;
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
 * What drawing a bar on whole pixels can take off its width: `stackSegmentRects` takes both edges inside the layout (ceil and floor),
 * up to 1 px each, so 1 px always stays between two categories.
 */
export const BAR_ROUNDING_PX = 2;

/**
 * The width a time chart's buckets lay a bar out at, in CSS pixels: 5 px drawn (3 px of fill inside a 1 px gap on each side, at a
 * device pixel ratio of 1, so the stack gap fits), plus what whole pixels can take ({@link BAR_ROUNDING_PX}). It is more than
 * {@link MIN_BAR_PX}, the floor of the rule.
 */
export const BUCKET_BAR_PX = 2 * STACK_GAP_PX + STACK_GAP_MIN_FILL_DEVICE_PX + BAR_ROUNDING_PX;

/**
 * The most time buckets a plot `plotPx` wide can show with every bar at least {@link MIN_BAR_PX} wide, when a bar takes `barShare`
 * of its slot (ECharts' default gap between categories is 20%). Every app's time-bucket choice reads this. Pure.
 */
export function maxBucketsForWidth(plotPx: number, barShare = 0.8): number {
  if (!Number.isFinite(plotPx) || plotPx <= 0) return 1;
  return Math.max(1, Math.floor((plotPx * barShare) / BUCKET_BAR_PX));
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

/**
 * The post-draw pass of pd-chart ({@link stackGapPatch}, then {@link snapStackBars}) run to the end on a chart drawn outside pd-chart: an
 * export rendered off-screen (Debrief's PNG and SVG) draws its stacks as the screen does. At most four passes; each settles in one.
 */
export function settleStackDrawing(chart: StackGapChart & { setOption(option: unknown): void }, dpr: number): void {
  // Each pass reads the drawn chart in memory; the loop is bounded (no request per pass).
  for (let pass = 0; pass < 4; pass += 1) {
    const patch = stackGapPatch(chart, dpr);
    if (patch) {
      chart.setOption(patch);
      continue;
    }
    if (snapStackBars(chart, dpr) === 0) return;
  }
}
