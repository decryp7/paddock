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
 * `pdStackGap` so pd-chart drops the border where the bars are too thin for it ({@link stackLayoutPatch}). A series that draws its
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

/** A data item of a bar series as its option holds it: a value, or an object with a value and its own item style. */
type BarItem = number | string | null | undefined | readonly unknown[] | { value?: unknown; itemStyle?: Record<string, unknown>; pdItemStyle?: Record<string, unknown>; [k: string]: unknown };

/** What {@link stackLayoutPatch} and {@link plotArea} read of a laid-out chart: ECharts' instance, typed to the calls they make. */
export interface StackLayoutChart {
  getModel(): undefined | {
    eachSeries(
      cb: (
        s: {
          subType: string;
          get(path: string | string[]): unknown;
          coordinateSystem?: { getArea?(): { x: number; y: number; width: number; height: number } };
          getData(): {
            count(): number;
            getItemLayout(k: number): { x?: number; y?: number; width?: number; height?: number } | null;
            /** The rectangle ECharts drew for item `k` (zrender's Rect): read and moved by {@link crispStacks} only. */
            getItemGraphicEl?(k: number): CrispElement | null | undefined;
          };
        },
        i: number,
      ) => void,
    ): void;
    /** The chart's legend, when it has one: {@link stackLayoutPatch} gives a series its own legend key (`pdLegend`). */
    getComponent?(type: string): { get(path: string | string[]): unknown } | undefined;
  };
}

/** A drawn bar as zrender holds it: its shape (the layout less half its border on each side), its border and the call that moves it. */
export interface CrispElement {
  shape?: { x: number; y: number; width: number; height: number };
  style?: { lineWidth?: number; stroke?: unknown };
  setShape?(shape: { y: number; height: number; x?: number; width?: number }): void;
}

/**
 * Puts every edge of every stack segment on a whole device pixel, as Highcharts' `crisp` does (user decision 279, which partly
 * reverses 278; the sides since the review of ea05e5867): a segment boundary laid out between two rows blended the 1 px gap (or an edge)
 * over both at half its colour, a side between two columns split a 1 px outline over both, and
 * two edged segments (Failed on Cancelled, Debug on Information) touched: of two edged segments the upper one is drawn from 1 px higher. Every other
 * edge moves at most half a device pixel, so a stack's top stays within that of its value (rule NEW-stack-top-true); the bar width is
 * still the whole-pixel `barWidth` of {@link stackLayoutPatch}, its left edge rounded.
 * It relies on two facts of ECharts' BarView, pinned by a spec against the real library: the drawn rectangle is the layout less
 * `min(borderWidth, |width|, |height|) / 2` on each side, and `setShape` on it draws until the next render. pd-chart calls it after each
 * `finished` (no setOption, so no timer); it returns how many segments it moved, 0 once all are in place.
 */
export function crispStacks(chart: StackLayoutChart, dpr: number): number {
  let moved = 0;
  const snap = (v: number) => Math.round(v * dpr) / dpr;
  type Seg = { el: CrispElement; top: number; bottom: number; left: number; width: number; inset: number; edged: boolean; gapped: boolean };
  const stacks = new Map<string, Seg[]>();
  chart.getModel()?.eachSeries((s) => {
    if (s.subType !== 'bar' || !s.get('stack')) return;
    const data = s.getData();
    const gapped = !!s.get('pdStackGap');
    // Reads each bar's layout and drawn element in memory (no request per bar).
    for (let k = 0; k < data.count(); k += 1) {
      const l = data.getItemLayout(k);
      const el = data.getItemGraphicEl?.(k);
      if (!l || !el?.shape || !el.setShape || !l.height || !Number.isFinite(l.y) || !Number.isFinite(l.height)) continue;
      const [top, bottom] = l.height < 0 ? [l.y! + l.height, l.y!] : [l.y!, l.y! + l.height];
      const stroke = el.style?.stroke && el.style.stroke !== 'none' ? (el.style.lineWidth ?? 0) : 0;
      const inset = Math.min(stroke, Math.abs(l.width ?? 0), Math.abs(l.height)) / 2;
      const key = `${String(s.get('stack'))}|${Math.round((l.x ?? 0) * 2)}`;
      const [left, width] = (l.width ?? 0) < 0 ? [(l.x ?? 0) + (l.width ?? 0), -(l.width ?? 0)] : [l.x ?? 0, l.width ?? 0];
      stacks.set(key, [...(stacks.get(key) ?? []), { el, top, bottom, left, width, inset, edged: !gapped && stroke > 0, gapped: gapped && stroke > 0 }]);
    }
  });
  for (const segs of stacks.values()) {
    segs.sort((a, b) => b.bottom - a.bottom); // bottom first
    // A segment with the surface border shows its fill 1 px in from its sides; one without it (edged, or short with its border
    // dropped) shows its colour at its sides. In a stack of both, the ones without are drawn 1 px in on each side, so the stack's sides
    // are straight (no cap wider than the bar: Pitcrew's Failed, Pitwall's short Prompt).
    const mixed = segs.some((g) => g.gapped) && segs.some((g) => !g.gapped);
    // The stack's visible top: the highest segment still at least a device pixel tall once snapped (a sliver above it, a tiny value of
    // another series, draws nothing and must not take the lift: Debrief's Error under such a sliver kept its border inside its top).
    let topIndex = segs.length - 1;
    while (topIndex > 0 && snap(segs[topIndex]!.bottom) - snap(segs[topIndex]!.top) < 1 / dpr - 1e-9) topIndex -= 1;
    segs.forEach((g, i) => {
      // A boundary shared by two segments rounds the same for both, so they stay flush; where two segments that each draw their own
      // edge meet, the upper one starts 1 px higher, so its edge and the lower one's never touch (the gap a surface border gives).
      const below = segs[i - 1];
      const [t, b0] = [snap(g.top), snap(g.bottom)];
      // Not from a segment of 1 px: it would vanish (it touches, and is read from the tooltip as a short segment, decision 276).
      const b = below && below.edged && g.edged && b0 - t >= 2 * STACK_GAP_PX ? b0 - STACK_GAP_PX : b0;
      const inset = Math.min(g.inset, (b - t) / 2);
      // The top of a gapped stack: its surface-coloured border goes above the value, so the fill starts at the value (it started a
      // border's width below it: 2 device pixels at a ratio of 2, the drawn check's gallery Tue).
      const lift = g.gapped && i === topIndex ? 2 * inset : 0;
      const side = mixed && !g.gapped ? STACK_GAP_PX : 0;
      // The sides on whole device pixels too (review of ea05e5867, P1-2): a 1 px outline at a fractional x split across two columns at
      // a device pixel ratio of 1 (Debrief's quiet levels on Home's history, calm light). Every segment of a stack snaps the same edges.
      const [left, right] = [snap(g.left), snap(g.left + g.width)];
      const next = { y: t - lift + inset, height: Math.max(0, b - t + lift - 2 * inset), x: left + inset + side, width: Math.max(0, right - left - 2 * inset - 2 * side) };
      const sh = g.el.shape!;
      const [nowTop, nowH] = sh.height < 0 ? [sh.y + sh.height, -sh.height] : [sh.y, sh.height];
      const [nowX, nowW] = sh.width < 0 ? [sh.x + sh.width, -sh.width] : [sh.x, sh.width];
      if ([nowTop - next.y, nowH - next.height, nowX - next.x, nowW - next.width].every((d) => Math.abs(d) < 1e-6)) return;
      g.el.setShape!(next);
      moved += 1;
    });
  }
  return moved;
}

/**
 * pd-chart's whole lay-out pass on a chart ECharts has just laid out, shared by the screen (pd-chart) and an export (Debrief's PNG and
 * SVG) so both draw the same (ER-22): the option patch ({@link stackLayoutPatch}, applied with `setOption`), then the vertical crisping
 * ({@link crispStacks}). A chart with no model yet is left as it is.
 */
export function layOutAndCrisp(chart: StackLayoutChart & { setOption(option: unknown): void }, dpr: number): void {
  if (!chart.getModel()) return;
  const patch = stackLayoutPatch(chart, dpr);
  if (patch) chart.setOption(patch);
  crispStacks(chart, dpr);
}

/**
 * The shortest a stack segment may be laid out with its border, in CSS pixels, at `dpr`: 3 device pixels of fill inside a border of
 * `lineWidth` at its top and its bottom ({@link STACK_GAP_MIN_FILL_DEVICE_PX}). A shorter one is drawn at its true height without its
 * border (rule NEW-stack-top-true).
 */
export function stackMinSegmentPx(lineWidth: number, dpr: number): number {
  return 2 * lineWidth + STACK_GAP_MIN_FILL_DEVICE_PX / dpr;
}

/** The plot of a chart, in CSS pixels: the area of its first series' coordinate system (ECharts' grid), or null before it is laid out. */
export function plotArea(chart: StackLayoutChart): { x: number; y: number; width: number; height: number } | null {
  let area: { x: number; y: number; width: number; height: number } | null = null;
  // An instance with no option yet has no model.
  chart.getModel()?.eachSeries((s) => {
    area ??= s.coordinateSystem?.getArea?.() ?? null;
  });
  return area;
}

/** The share of its slot a bar takes: one less its `barCategoryGap` (a percentage, ECharts' default 20%). */
function barShare(gap: unknown): number {
  const pct = typeof gap === 'string' && gap.endsWith('%') ? Number(gap.slice(0, -1)) / 100 : Number.NaN;
  return Number.isFinite(pct) ? Math.min(1, Math.max(0, 1 - pct)) : 0.8;
}

/**
 * The option patch that draws a chart's stacks with ECharts' own options (user decision 278), or null when the chart already has it:
 * - every stacked bar series gets a whole-pixel `barWidth` from the slot ECharts laid its bars in (the plot's grid, never the host's
 *   width), at most its `barMaxWidth`, and at least 1 px less than the slot, so two categories never touch;
 * - a gap-marked series ({@link withStackGap}) keeps its 1 px border in the surface colour where that width fits it
 *   ({@link stackGapFits}), and drops it where the bars are too thin, as Highcharts does;
 * - an item laid out shorter than {@link stackMinSegmentPx} (a zero too) is drawn at its true height without its gap border (an own
 *   edge kept, no wider than half the segment; rule NEW-stack-top-true), and gets its own style back once it is tall enough.
 * Merged by series index. It reads only ECharts' layout, which `setOption` computes at once, so pd-chart applies it straight after: no
 * post-draw pass, no pixel snapping (the edges of a bar centred on a fractional x stay soft at a device pixel ratio of 2). Pure over
 * the chart it reads.
 */
export function stackLayoutPatch(chart: StackLayoutChart, dpr: number): { series?: object[]; legend?: { data: unknown[] } } | null {
  const patch: object[] = [];
  let changed = false;
  // An instance with no option yet (a theme set first) has no model: nothing to lay out.
  const model = chart.getModel();
  if (!model) return null;
  model.eachSeries((s, i) => {
    patch[i] = {};
    if (s.subType !== 'bar' || !s.get('stack')) return;
    const data = s.getData();
    const centres: number[] = [];
    const heights: number[] = [];
    // Reads ECharts' layout of each bar, in memory (no request per bar).
    for (let k = 0; k < data.count(); k += 1) {
      const l = data.getItemLayout(k);
      heights[k] = Math.abs(l?.height ?? Number.NaN);
      if (l && Number.isFinite(l.x) && Number.isFinite(l.width)) centres.push((l.x ?? 0) + (l.width ?? 0) / 2);
    }
    if (centres.length === 0) return;
    centres.sort((a, b) => a - b);
    let slot = s.coordinateSystem?.getArea?.()?.width ?? Number.POSITIVE_INFINITY;
    for (let k = 1; k < centres.length; k += 1) if (centres[k]! - centres[k - 1]! > 0.5) slot = Math.min(slot, centres[k]! - centres[k - 1]!);
    if (!Number.isFinite(slot)) return;
    const max = Number(s.get('barMaxWidth'));
    const width = Math.max(1, Math.min(Math.floor(slot * barShare(s.get('barCategoryGap'))), Number.isFinite(max) && max > 0 ? Math.floor(max) : Number.POSITIVE_INFINITY, Math.floor(slot) - 1));
    const gapped = !!s.get('pdStackGap');
    const border = gapped ? (stackGapFits(width, dpr) ? STACK_GAP_PX : 0) : Number(s.get(['itemStyle', 'borderWidth'])) || 0;
    const out: { barWidth?: number; itemStyle?: object; data?: BarItem[] } = {};
    if (s.get('barWidth') !== width) out.barWidth = width;
    if (gapped && s.get(['itemStyle', 'borderWidth']) !== border) out.itemStyle = { borderWidth: border };
    // Items below the minimum: their own style overridden (their original kept in `pdItemStyle`), restored once they are tall enough.
    const items = (s.get('data') as BarItem[] | undefined) ?? [];
    let itemsChanged = false;
    const next = items.map((item, k) => {
      if (item === null || item === undefined) return item;
      const obj = typeof item === 'object' && !Array.isArray(item) ? (item as Exclude<BarItem, readonly unknown[] | number | string | null | undefined>) : null;
      const own = obj ? (obj.pdItemStyle ?? obj.itemStyle) : undefined;
      const short = border > 0 && heights[k]! < stackMinSegmentPx(border, dpr);
      if (!short) {
        if (!obj?.pdItemStyle) return item;
        itemsChanged = true;
        const { pdItemStyle, ...rest } = obj;
        return { ...rest, itemStyle: pdItemStyle };
      }
      // The gap is dropped. A segment with its own edge (Failed, Cancelled, Unknown) is drawn solid in that edge's colour, its pattern
      // off: too short for the pattern inside its edge, the stripes broke its top (Pitcrew's sparklines, 1.1 to 2.0:1) and a hollow
      // Unknown showed nothing. Corners stay: ECharts fits a radius into a short bar itself.
      const edgeColour = gapped ? undefined : s.get(['itemStyle', 'borderColor']);
      // A series that asks for it (`pdShortHollow`, Cancelled: user decision 320) is drawn as a hollow 1 px outline in its edge colour
      // instead: a shape, not a grey shade beside Succeeded's grey. Too short for a hollow (under 2 px) it is solid like the others.
      const hollow = s.get(['itemStyle', 'pdShortHollow']);
      const hollowFill = typeof hollow === 'string' && heights[k]! >= 2 * STACK_GAP_PX ? hollow : undefined;
      const edge = gapped ? 0 : Math.min(hollowFill ? STACK_GAP_PX : border, Math.floor(heights[k]! / 2));
      const fill = hollowFill ?? edgeColour;
      // ECharts has no "no decal" for an item (a null inherits the series' one): a decal in the fill's own colour draws nothing.
      const want = {
        ...own,
        borderWidth: edge,
        ...(typeof fill === 'string' ? { color: fill, decal: { symbol: 'rect', color: fill } } : {}),
        // The hollow's outline is stated, never inherited from the series.
        ...(hollowFill && typeof edgeColour === 'string' ? { borderColor: edgeColour } : {}),
      };
      if (obj?.pdItemStyle && obj.itemStyle?.['borderWidth'] === edge) return item;
      itemsChanged = true;
      return obj ? { ...obj, pdItemStyle: own ?? {}, itemStyle: want } : { value: item, pdItemStyle: {}, itemStyle: want };
    });
    if (itemsChanged) out.data = next;
    if (Object.keys(out).length) {
      patch[i] = out;
      changed = true;
    }
  });
  // A series' own legend key (`pdLegend` in its item style, Cancelled's hollow outline: user decision 320), set once.
  const legend = model.getComponent?.('legend');
  let legendPatch: { data: unknown[] } | undefined;
  if (legend) {
    const keys: { name: string; style: unknown }[] = [];
    model.eachSeries((s) => keys.push({ name: String(s.get('name') ?? ''), style: s.get(['itemStyle', 'pdLegend']) }));
    if (keys.some((k) => k.style && typeof k.style === 'object')) {
      const data = keys.map((k) => (k.style && typeof k.style === 'object' ? { name: k.name, itemStyle: k.style } : k.name));
      // Compared by name and the key's colour, border colour and width: ECharts fills a decal's defaults into the stored key, so a
      // settled legend compared whole would be set again on every pass.
      const norm = (items: unknown): string =>
        JSON.stringify(
          (Array.isArray(items) ? items : []).map((d) => {
            const o = (typeof d === 'string' ? { name: d } : d) as { name?: unknown; itemStyle?: { color?: unknown; borderColor?: unknown; borderWidth?: unknown } };
            return [o.name, o.itemStyle?.color, o.itemStyle?.borderColor, o.itemStyle?.borderWidth];
          }),
        );
      if (norm(legend.get('data')) !== norm(data)) legendPatch = { data };
    }
  }
  if (!changed && !legendPatch) return null;
  return { ...(changed ? { series: patch.map((p) => p ?? {}) } : {}), ...(legendPatch ? { legend: legendPatch } : {}) };
}

/**
 * The bar width a time chart must keep, in CSS pixels (user decision 272): its buckets are chosen so every bar is at least this wide at
 * the chart's actual width, as Kibana's auto interval does. A narrower bar has no room for the stack gap, and its segments merged for
 * colour-vision deficiency (Debrief's 1.3 to 1.6 px bars).
 */
export const MIN_BAR_PX = 4;


/** What a whole-pixel `barWidth` can take off a bar's share of its slot ({@link stackLayoutPatch} rounds it down). */
export const BAR_ROUNDING_PX = 1;

/**
 * The width a time chart's buckets give a bar's share of its slot, in CSS pixels: 5 px drawn (3 px of fill inside a 1 px gap on each
 * side, at a device pixel ratio of 1, so the stack gap fits), plus what a whole-pixel width can take ({@link BAR_ROUNDING_PX}). It is
 * more than {@link MIN_BAR_PX}, the floor of the rule.
 */
export const BUCKET_BAR_PX = 2 * STACK_GAP_PX + STACK_GAP_MIN_FILL_DEVICE_PX + BAR_ROUNDING_PX;

/**
 * The same for a chart with a patterned series (Failed's hatch, Other's): its 2 px edge on each side ({@link PATTERN_EDGE_PX}) and 4 px
 * of pattern inside, so the pattern shows (Debrief's Other and Pitcrew's sparkline Failed drew solid in 5 px bars).
 */
export const PATTERN_BAR_PX = 2 * 2 + 4 + BAR_ROUNDING_PX;

/**
 * The most time buckets a plot `plotPx` wide can show with every bar at least {@link MIN_BAR_PX} wide, when a bar takes `share`
 * of its slot (ECharts' default gap between categories is 20%), laid out `barPx` wide ({@link BUCKET_BAR_PX}, or {@link PATTERN_BAR_PX} for a patterned chart). Every app's time-bucket choice reads this. Pure.
 */
export function maxBucketsForWidth(plotPx: number, share = 0.8, barPx = BUCKET_BAR_PX): number {
  if (!Number.isFinite(plotPx) || plotPx <= 0) return 1;
  return Math.max(1, Math.floor((plotPx * share) / barPx));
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
