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

/**
 * Whether the stored item style `have` already draws `want` ({@link stackLayoutPatch}'s settle test): every key `want` sets, a decal's
 * key by key. ECharts fills a decal's defaults into the option it stores, so a style compared whole would be set again on every pass.
 */
function drawsAs(have: Record<string, unknown> | undefined, want: Record<string, unknown>): boolean {
  const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
  return Object.entries(want).every(([k, v]) =>
    k === 'decal' && v && typeof v === 'object' ? Object.entries(v).every(([dk, dv]) => same((have?.['decal'] as Record<string, unknown> | undefined)?.[dk], dv)) : same(have?.[k], v),
  );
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
            /** Item `k`'s own option: {@link crispStacks} reads its `pdShortDraw` (decision 344). */
            getItemModel?(k: number): { get(path: string | string[]): unknown } | null | undefined;
          };
        },
        i: number,
      ) => void,
    ): void;
    /** A component's model (the first legend): {@link stackLayoutPatch} reads its keys and formatter (user decision 351). */
    getComponent?(type: string, index?: number): { get(path: string | string[]): unknown } | null | undefined;
  };
}

/** A drawn bar as zrender holds it: its shape (the layout less half its border on each side), its border and the call that moves it. */
export interface CrispElement {
  shape?: { x: number; y: number; width: number; height: number };
  style?: { lineWidth?: number; stroke?: unknown; fill?: unknown; decal?: unknown };
  setShape?(shape: { y: number; height: number; x?: number; width?: number }): void;
  /** Sets one style key and redraws (zrender's `setStyle`): a short status's row ({@link crispStacks}). */
  setStyle?(key: string, value: unknown): void;
  /**
   * How far, in CSS pixels, the stack has grown under and in this segment: the short statuses raised to their least height
   * ({@link PdShortDraw}, decision 344). The chart check allows the stack's top that much above its value, listed with the decision.
   */
  pdRaised?: number;
}

/**
 * Makes the image of one cut row: `runs` device pixels long, alternately `ink` and `surface`, starting and ending with ink, one pixel
 * tall, turned `offset` pixels to the right (what falls off its end comes back at its start). {@link crispStacks} fills a short status
 * with it as a pattern from the drawing's origin: turned by the bar's left modulo its own width, it starts exactly at the bar (decision
 * 344). A turn, not a translated pattern: zrender's SVG renderer writes the translation as `translate(10px,0px)`, which an SVG transform
 * attribute does not take, so the SVG drawing (Pitcrew) lost it. A status taller than one row ({@link shortRowBands}, round 12 P2-3)
 * passes its `bands` (device rows: ink, surface, ink, ...) and `bandOffset`, the turn by its top modulo its height, so its rows start at
 * its top; without them the image is one row tall. The default draws on a canvas; a spec passes its own.
 */
export type RowImage = (runs: readonly number[], ink: string, surface: string, offset: number, bands?: readonly number[], bandOffset?: number) => unknown;

const rowImages = new Map<string, unknown>();

/** The default {@link RowImage}: a 1 px tall canvas, cached by its runs and colours; null where there is no 2D canvas (a test DOM). */
export function canvasRowImage(runs: readonly number[], ink: string, surface: string, offset: number, bands: readonly number[] = [1], bandOffset = 0): unknown {
  const rows = bands.length > 1 ? bands : [1];
  const key = `${runs.join(',')}|${ink}|${surface}|${offset}|${rows.join(',')}|${rows.length > 1 ? bandOffset : 0}`;
  if (rowImages.has(key)) return rowImages.get(key);
  const width = runs.reduce((a, b) => a + b, 0);
  const height = rows.reduce((a, b) => a + b, 0);
  const canvas = typeof document === 'undefined' ? null : document.createElement('canvas');
  // canvas-font: rows of runs, no text
  const ctx = canvas?.getContext('2d') ?? null;
  if (!canvas || !ctx || width <= 0 || height <= 0) return null;
  canvas.width = width;
  canvas.height = height;
  ctx.fillStyle = surface;
  ctx.fillRect(0, 0, width, height);
  ctx.fillStyle = ink;
  let y = rows.length > 1 ? bandOffset : 0;
  rows.forEach((b, j) => {
    if (j % 2 === 0) {
      let x = offset;
      runs.forEach((r, i) => {
        // Drawn four times, one width and one height apart, so the part turned past an end shows at the start.
        if (i % 2 === 0) for (const [dx, dy] of [[0, 0], [-width, 0], [0, -height], [-width, -height]] as const) ctx.fillRect(x + dx, y + dy, r, b);
        x += r;
      });
    }
    y += b;
  });
  // Bounded: one image per bar width, colour scheme and rhythm a chart draws.
  if (rowImages.size > 256) rowImages.clear();
  rowImages.set(key, canvas);
  return canvas;
}

/**
 * The runs of a cut row `width` device pixels long with fill `fill` and cut `cut` (device pixels), centred on its bar so it starts and
 * ends with fill (decision 344; round 10, P2-4: a pattern anchored to the canvas began with a cut on one bar and ended in a 1 px sliver on
 * the next): as many whole cuts as fit between whole fills, the rest split between the two ends. Narrower than a cut between two fills,
 * one cut is centred with at least a pixel of fill at each end; narrower still, the row is solid (the chart check reports it). Pure.
 */
export function cutRowRuns(width: number, fill: number, cut: number): number[] {
  const w = Math.max(0, Math.round(width));
  const n = Math.floor((w - fill) / (fill + cut));
  if (n >= 1) {
    const slack = w - ((n + 1) * fill + n * cut);
    const runs = [fill + Math.floor(slack / 2)];
    for (let k = 0; k < n; k += 1) runs.push(cut, k === n - 1 ? fill + slack - Math.floor(slack / 2) : fill);
    return runs;
  }
  if (w >= cut + 2) {
    const left = Math.floor((w - cut) / 2);
    return [left, cut, w - cut - left];
  }
  return [w];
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
export function crispStacks(chart: StackLayoutChart, dpr: number, rowImage: RowImage = canvasRowImage): number {
  let moved = 0;
  const snap = (v: number) => Math.round(v * dpr) / dpr;
  type Seg = { el: CrispElement; top: number; bottom: number; left: number; width: number; inset: number; gapped: boolean; draw?: PdShortDraw };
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
      const draw = (data.getItemModel?.(k)?.get(['itemStyle', 'pdShortDraw']) ?? undefined) as PdShortDraw | undefined;
      stacks.set(key, [...(stacks.get(key) ?? []), { el, top, bottom, left, width, inset, gapped: gapped && stroke > 0, draw }]);
    }
  });
  for (const segs of stacks.values()) {
    segs.sort((a, b) => b.bottom - a.bottom); // bottom first
    // The stack's visible top: the highest segment still at least a device pixel tall once snapped (a sliver above it, a tiny value of
    // another series, draws nothing and must not take the lift: Debrief's Error under such a sliver kept its border inside its top).
    let topIndex = segs.length - 1;
    while (topIndex > 0 && snap(segs[topIndex]!.bottom) - snap(segs[topIndex]!.top) < 1 / dpr - 1e-9) topIndex -= 1;
    // How far the stack has grown under the segment at hand: a short status too small for any cue is raised to its least height
    // (decision 344), and every segment above it moves up as much.
    let raised = 0;
    segs.forEach((g, i) => {
      // A boundary shared by two segments rounds the same for both, so they stay flush; where two segments with no surface ring meet
      // (each edged, or short), the upper one starts 1 px higher, so they never touch (the gap a surface border gives). A plain segment
      // gives it only where it keeps a pixel (one of 1 px would vanish: read from the tooltip, decision 276); a short status always
      // does, and is raised to its least height instead (decision 344; round 10 P2-3: a short Cancelled drawn straight on a short
      // Failed, 1.09:1 in grey).
      const below = segs[i - 1];
      const [t0, b0] = [snap(g.top) - raised, snap(g.bottom) - raised];
      const gives = !!below && !below.gapped && !g.gapped && (g.draw !== undefined || b0 - t0 >= 2 * STACK_GAP_PX);
      const b = gives ? b0 - STACK_GAP_PX : b0;
      let t = t0;
      if (g.draw && b - t < g.draw.need - 1e-9) {
        const up = snap(g.draw.need - (b - t));
        t -= up;
        raised += up;
      }
      const inset = Math.min(g.inset, (b - t) / 2);
      // The top of a gapped stack: its surface-coloured border goes above the value, so the fill starts at the value (it started a
      // border's width below it: 2 device pixels at a ratio of 2, the drawn check's gallery Tue).
      const lift = g.gapped && i === topIndex ? 2 * inset : 0;
      // The sides on whole device pixels too (review of ea05e5867, P1-2): a 1 px outline at a fractional x split across two columns at
      // a device pixel ratio of 1 (Debrief's quiet levels on Home's history, calm light). Every segment shows its colour from the laid
      // left to the laid right (round 9, P2-11): a gapped one's surface ring goes outside them, as its top's does, so a stack of gapped,
      // edged and short segments is as wide as its neighbours and its sides are straight.
      const [left, right] = [snap(g.left), snap(g.left + g.width)];
      const out = g.gapped ? inset : -inset;
      const next = { y: t - lift + inset, height: Math.max(0, b - t + lift - 2 * inset), x: left - out, width: Math.max(0, right - left + 2 * out) };
      if (raised > 0 || g.el.pdRaised !== undefined) g.el.pdRaised = raised;
      if (g.draw?.row && g.el.setStyle) {
        // The cut row, one image the bar's own width, turned to start at its left (decision 344): a pattern from the drawing's origin
        // started and ended each bar at a different phase (round 10 P2-4). The series' decal is switched off on the element.
        const r = g.draw.row;
        // Taller than one row: its rows, turned by its top modulo its height (round 12 P2-3).
        const width = Math.round((right - left) * dpr);
        const offset = width > 0 ? ((Math.round(left * dpr) % width) + width) % width : 0;
        const height = Math.round(next.height * dpr);
        const bands = shortRowBands(height, dpr);
        const bandOffset = height > 0 ? ((Math.round(next.y * dpr) % height) + height) % height : 0;
        const image = bands.length > 1 ? rowImage(cutRowRuns(width, r.fill * dpr, r.cut * dpr), r.ink, r.surface, offset, bands, bandOffset) : rowImage(cutRowRuns(width, r.fill * dpr, r.cut * dpr), r.ink, r.surface, offset);
        const fill = g.el.style?.fill as { image?: unknown } | undefined;
        if (image && (fill?.image !== image || g.el.style?.decal !== null)) {
          g.el.setStyle('fill', { image, repeat: 'repeat', scaleX: 1 / dpr, scaleY: 1 / dpr });
          g.el.setStyle('decal', null);
          moved += 1;
        }
      }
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
export function layOutAndCrisp(chart: StackLayoutChart & LegendLayoutChart & { setOption(option: unknown): void }, dpr: number): void {
  if (!chart.getModel()) return;
  const patch = stackLayoutPatch(chart, dpr);
  if (patch) chart.setOption(patch);
  // After the legend keys (the stack patch draws them): a legend that wrapped moves the plot down, and the stacks are laid out again
  // for the new plot (round 12).
  const clear = legendClearancePatch(chart);
  if (clear) {
    chart.setOption(clear);
    const again = stackLayoutPatch(chart, dpr);
    if (again) chart.setOption(again);
  }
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
 *   edge kept, no wider than half the segment; rule NEW-stack-top-true), with square corners, and gets its own style back once it is
 *   tall enough;
 * - an item of a status series (`pdShort`, decision 328) too small for its look in height or width takes its short shape
 *   ({@link shortCueStyle}): a row cut by the surface or a 1 px outline, never a plain fill;
 * - a chart with status series gets the legend patch of `statusLegendPatch`: each status key shows its short row too (decision 351).
 * Merged by series index. It reads only ECharts' layout, which `setOption` computes at once, so pd-chart applies it straight after: no
 * post-draw pass, no pixel snapping (the edges of a bar centred on a fractional x stay soft at a device pixel ratio of 2). Pure over
 * the chart it reads, but for the legend keys' row images (`rowImage`, cached canvases by default).
 */
export function stackLayoutPatch(chart: StackLayoutChart, dpr: number, rowImage: RowImage = canvasRowImage): { series: object[]; legend?: object } | null {
  const patch: object[] = [];
  let changed = false;
  // An instance with no option yet (a theme set first) has no model: nothing to lay out.
  const model = chart.getModel();
  if (!model) return null;
  const legend = statusLegendPatch(model, dpr, rowImage);
  // Per stack and data index, whether the segment on top so far has a surface ring: ECharts stacks in series order, so this is what
  // the series at hand sits on. A segment on one without a ring gives it the 1 px gap (crispStacks) and is drawn that much shorter.
  const under = new Map<string, boolean>();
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
    const [stackKey, ringed] = [String(s.get('stack')), !!s.get('pdStackGap')];
    const gives = heights.map((_, k) => under.get(`${stackKey}|${k}`) === false && !ringed);
    heights.forEach((h, k) => {
      if (h > 0) under.set(`${stackKey}|${k}`, ringed);
    });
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
    // A status series (`pdShort`, decision 328) is short where its look does not fit, in height or in width, and takes its short shape.
    const shape = s.get(['itemStyle', 'pdShort']) as PdShortShape | undefined;
    const items = (s.get('data') as BarItem[] | undefined) ?? [];
    let itemsChanged = false;
    const next = items.map((item, k) => {
      if (item === null || item === undefined) return item;
      const obj = typeof item === 'object' && !Array.isArray(item) ? (item as Exclude<BarItem, readonly unknown[] | number | string | null | undefined>) : null;
      const own = obj ? (obj.pdItemStyle ?? obj.itemStyle) : undefined;
      const h = heights[k]!;
      // A status is judged by the height it is drawn at, less the gap it gives (round 10 P2-5: the gap was added to every look's size).
      const drawn = h - (gives[k] ? STACK_GAP_PX : 0);
      const short = shape?.cue ? !(drawn >= shape.fits && width >= shape.fits) : border > 0 && h < stackMinSegmentPx(border, dpr);
      if (!short) {
        if (!obj?.pdItemStyle) return item;
        itemsChanged = true;
        const { pdItemStyle, ...rest } = obj;
        return { ...rest, itemStyle: pdItemStyle };
      }
      let want: Record<string, unknown>;
      if (shape?.cue) want = { ...own, ...shortCueStyle(shape, Number.isFinite(drawn) ? drawn : 0, dpr) };
      else {
        // The gap is dropped. A segment with its own edge is drawn solid in that edge's colour, its pattern off: too short for the
        // pattern inside its edge, the stripes broke its top (1.1 to 2.0:1). Square corners: a radius on a segment of a few pixels drew
        // off-colour corner pixels (Debrief's Home, round 9).
        const edgeColour = gapped ? undefined : s.get(['itemStyle', 'borderColor']);
        const edge = gapped ? 0 : Math.min(border, Math.floor(h / 2));
        // ECharts has no "no decal" for an item (a null inherits the series' one): a decal in the fill's own colour draws nothing.
        want = { ...own, borderWidth: edge, borderRadius: 0, ...(typeof edgeColour === 'string' ? { color: edgeColour, decal: { symbol: 'rect', color: edgeColour } } : {}) };
      }
      if (obj?.pdItemStyle && drawsAs(obj.itemStyle, want)) return item;
      itemsChanged = true;
      return obj ? { ...obj, pdItemStyle: own ?? {}, itemStyle: want } : { value: item, pdItemStyle: {}, itemStyle: want };
    });
    if (itemsChanged) out.data = next;
    if (Object.keys(out).length) {
      patch[i] = out;
      changed = true;
    }
  });
  if (!changed && !legend) return null;
  return legend ? { series: patch.map((p) => p ?? {}), legend } : { series: patch.map((p) => p ?? {}) };
}

/** The width of a legend key's short row, in CSS pixels (user decision 351): three periods of the sparsest rhythm. */
export const LEGEND_ROW_PX = 16;

/**
 * The legend patch of a chart with status series (user decision 351; round 11 P2-2): every status key also shows its short look, a row
 * of its rhythm {@link SHORT_ROW_MIN_PX} tall drawn beside its name (rich text whose background is the row's image), so a reader without
 * colour can match a short segment to its name; Succeeded's row is solid. The series' own legend icon stays the tall look. The first
 * legend's formatter is wrapped (the original kept as `pdFormatter`); `pdKeys` records what was drawn, so the patch settles and is drawn
 * again when a colour or the device pixel ratio changes. Null when there is nothing to change, or no row image can be made (no canvas).
 */
function statusLegendPatch(model: NonNullable<ReturnType<StackLayoutChart['getModel']>>, dpr: number, rowImage: RowImage): object | null {
  const legend = model.getComponent?.('legend', 0);
  if (!legend) return null;
  const keys: { name: string; fill: string; surface: string; rhythm: { fill: number; cut: number } | null }[] = [];
  model.eachSeries((s) => {
    const outcome = s.get(['itemStyle', 'pdOutcome']);
    if (typeof outcome !== 'string') return;
    const shape = s.get(['itemStyle', 'pdShort']) as PdShortShape | undefined;
    const name = String(s.get('name') ?? '');
    const colour = s.get(['itemStyle', 'color']);
    if (shape) keys.push({ name, fill: shape.fill, surface: shape.surface, rhythm: shape.cue === 'wide-cuts' ? SHORT_RHYTHM.wide : shape.cue === 'sparse-cuts' ? SHORT_RHYTHM.sparse : SHORT_RHYTHM.fine });
    else if (typeof colour === 'string') keys.push({ name, fill: colour, surface: colour, rhythm: null });
  });
  if (keys.length === 0) return null;
  const sig = JSON.stringify([dpr, keys]);
  if (legend.get('pdKeys') === sig) return null;
  const width = Math.round(LEGEND_ROW_PX * dpr);
  const rich: Record<string, object> = {};
  const index = new Map<string, number>();
  for (const [i, k] of keys.entries()) {
    const runs = k.rhythm ? cutRowRuns(width, k.rhythm.fill * dpr, k.rhythm.cut * dpr) : [width];
    const image = rowImage(runs, k.fill, k.surface, 0);
    if (!image) return null;
    rich[`pdk${i}`] = { width: LEGEND_ROW_PX, height: SHORT_ROW_MIN_PX, backgroundColor: { image }, verticalAlign: 'middle' };
    index.set(k.name, i);
  }
  const had = legend.get('pdKeys') !== undefined;
  const original = (had ? legend.get('pdFormatter') : legend.get('formatter')) as ((name: string) => string) | string | null | undefined;
  const label = (name: string) => (typeof original === 'function' ? original(name) : typeof original === 'string' ? original.replace(/\{name\}/g, name) : name);
  const formatter = (name: string) => {
    const i = index.get(name);
    return i === undefined ? label(name) : `{pdk${i}|} ${label(name)}`;
  };
  const textStyle = (legend.get('textStyle') as { rich?: object } | undefined) ?? {};
  return { pdKeys: sig, pdFormatter: original ?? null, formatter, textStyle: { rich: { ...(textStyle.rich ?? {}), ...rich } } };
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

/**
 * The fill and cut lengths of a cut row, in CSS pixels: what each short cue draws (`fine` is a hollow too short for its outline). Named by
 * their rhythm along the row, not by a shape: the row is as tall as its segment, so one rhythm draws dashes, blocks or ticks by height
 * (round 11 P3-1).
 */
export const SHORT_RHYTHM = { wide: { fill: 3, cut: 2 }, sparse: { fill: 2, cut: 4 }, fine: { fill: 1, cut: 1 } } as const;

/**
 * The least height of a cut row, in CSS pixels: 2 (round 11 P2-1: at 1 px, at a device pixel ratio of 1, a row averaged 1.4 to 2.0:1
 * against the surface and a single cancelled job read as faint as a grid line). A shorter status is raised to it (decision 344).
 */
export const SHORT_ROW_MIN_PX = 2;

/**
 * The surface row between two rows of a short status, in CSS pixels (round 12 P2-3). A status taller than one row draws as rows of its
 * legend sample, each at least {@link SHORT_ROW_MIN_PX} tall, with this much surface between two ({@link shortRowBands}): one row as tall
 * as its segment drew a comb that matched neither legend sample, and Failed against Cancelled in grey only by its duty cycle.
 */
export const SHORT_ROW_CUT_PX = 1;

/**
 * The rows of a short status `height` device pixels tall at `dpr`: as many ink rows of at least {@link SHORT_ROW_MIN_PX} as fit with
 * {@link SHORT_ROW_CUT_PX} of surface between two, ink first and last, the ink shared out evenly (the first rows take a pixel left over).
 * No ink row is tall enough to hold two. Pure.
 */
export function shortRowBands(height: number, dpr: number): number[] {
  const h = Math.max(0, Math.round(height));
  const f = Math.max(1, Math.round(SHORT_ROW_MIN_PX * dpr));
  const c = Math.max(1, Math.round(SHORT_ROW_CUT_PX * dpr));
  const k = Math.max(1, Math.floor((h + c) / (f + c)));
  const ink = h - (k - 1) * c;
  const out: number[] = [];
  for (let i = 0; i < k; i += 1) {
    if (i > 0) out.push(c);
    out.push(Math.floor(ink / k) + (i < ink % k ? 1 : 0));
  }
  return out;
}

/** What a series carries for its short segments (`pdShort` in its item style): read by `stackLayoutPatch`. */
export interface PdShortShape {
  /** A row cut by the surface (`wide-cuts`: 3 on, 2 off; `sparse-cuts`: 2 on, 4 off) or a 1 px outline (`hollow`; fine cuts below that). */
  cue: 'wide-cuts' | 'sparse-cuts' | 'hollow';
  /** The segment's colour: the fill of a cut row, the outline of a hollow. */
  fill: string;
  /** The chart surface: the cuts of a row, the inside of a hollow. */
  surface: string;
  /** The least height and width, in CSS pixels, the tall look needs: its edge on both sides and one period of its pattern. */
  fits: number;
}

/**
 * What a short status segment needs from {@link crispStacks} (decision 344), carried on its item style as `pdShortDraw` by
 * {@link stackLayoutPatch}.
 */
export interface PdShortDraw {
  /** Its least drawn height, in CSS pixels, once its stack gap is given: a status too small to show any cue is raised to it. */
  need: number;
  /** A row cut by the surface: its rhythm (CSS pixels) and colours, drawn as one image per bar anchored at the bar's left. */
  row?: { fill: number; cut: number; ink: string; surface: string };
}

/**
 * A row cut by the surface: `fill` px of colour then `cut` px of surface, across the segment, at any height (no edge), centred on its
 * bar so both ends are fill ({@link cutRowRuns}). The option draws the plain fill with the series' pattern off (a decal in the fill's
 * own colour draws nothing); {@link crispStacks} fills it with the row (`pdShortDraw`), at least {@link SHORT_ROW_MIN_PX} tall.
 */
function cutRow(shape: PdShortShape, rhythm: { fill: number; cut: number }): Record<string, unknown> {
  const pdShortDraw: PdShortDraw = { need: SHORT_ROW_MIN_PX, row: { fill: rhythm.fill, cut: rhythm.cut, ink: shape.fill, surface: shape.surface } };
  return { color: shape.fill, borderWidth: 0, borderRadius: 0, decal: { symbol: 'rect', color: shape.fill }, pdShortDraw };
}

/**
 * The item style of a segment `heightPx` tall drawn at `dpr` in its short shape (decision 328). Square corners: a radius on a segment of
 * a few pixels drew off-colour corner pixels. Pure.
 */
export function shortCueStyle(shape: PdShortShape, heightPx: number, dpr: number): Record<string, unknown> {
  if (shape.cue === 'hollow') {
    // A 1 px outline at its top and bottom and at least a device pixel of surface between them.
    const need = 2 + 1 / dpr;
    if (heightPx >= need - 1e-9) return { color: shape.surface, borderColor: shape.fill, borderWidth: 1, borderRadius: 0, decal: { symbol: 'rect', color: shape.surface }, pdShortDraw: { need } satisfies PdShortDraw };
    return cutRow(shape, SHORT_RHYTHM.fine);
  }
  return cutRow(shape, shape.cue === 'wide-cuts' ? SHORT_RHYTHM.wide : SHORT_RHYTHM.sparse);
}

/**
 * A legend above a plot keeps clear of it (round 12). A legend wraps onto a second line when its keys do not fit the chart's width
 * (the status keys of user decision 351 in a narrow card did), and ECharts does not move the plot for it: the second line lay over the
 * plot and its top axis label. {@link legendClearancePatch} reads the drawn legend and moves the plot's top down by what it needs, and
 * back up to the option's own top when the legend is one line again.
 */

/** The least room, in CSS pixels, between a legend above a plot and the first thing the plot draws under it (its top axis label). */
export const LEGEND_CLEARANCE_PX = 4;

/** A box in CSS pixels. */
interface Box {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** A drawn zrender element: its own box and its transform to the chart (a group's box holds its children's). */
interface Drawn {
  type?: string;
  ignore?: boolean;
  invisible?: boolean;
  style?: { text?: unknown };
  getBoundingRect?(): { clone(): Box & { applyTransform(m: unknown): void } };
  getComputedTransform?(): unknown;
  traverse?(cb: (el: Drawn) => void): void;
}

/** A component's model: its options and, for a grid, its laid-out rectangle. */
interface ComponentModel {
  get(path: string | string[]): unknown;
  coordinateSystem?: { getRect?(): Box };
}

/** What {@link legendClearancePatch} reads of a laid-out chart: ECharts' instance, typed to the calls it makes. */
export interface LegendLayoutChart {
  getModel(): undefined | { getComponent?(type: string, index?: number): ComponentModel | null | undefined };
  getViewOfComponentModel?(model: ComponentModel): { group?: Drawn } | null | undefined;
}

function boxOf(el: Drawn | undefined): Box | null {
  const r = el?.getBoundingRect?.()?.clone();
  if (!r) return null;
  const m = el?.getComputedTransform?.();
  if (m) r.applyTransform(m);
  return [r.x, r.y, r.width, r.height].every(Number.isFinite) ? { x: r.x, y: r.y, width: r.width, height: r.height } : null;
}

/**
 * The grid patch that keeps the first legend clear of the plot under it, or null when it is clear (the patch settles: a second call
 * after it is applied returns null: whole pixels, rounded). Only a chart with one grid whose `top` is a number of pixels is moved, and only by a legend that
 * starts above its plot (a donut's legend at its side or below is left alone). The option's own top is kept as `pdTop`, the least
 * the plot's top goes back to.
 */
export function legendClearancePatch(chart: LegendLayoutChart): { grid: { top: number; pdTop: number } } | null {
  // A test kit's fake instance has no model.
  const model = typeof chart.getModel === 'function' ? chart.getModel() : undefined;
  const legend = model?.getComponent?.('legend', 0);
  const grid = model?.getComponent?.('grid', 0);
  if (!model?.getComponent || !legend || !grid || model.getComponent('grid', 1) || legend.get('show') === false || !chart.getViewOfComponentModel) return null;
  const top = grid.get('top');
  const area = grid.coordinateSystem?.getRect?.();
  const box = boxOf(chart.getViewOfComponentModel(legend)?.group ?? undefined);
  if (typeof top !== 'number' || !area || !box || box.height <= 0 || box.y >= area.y) return null;
  // The first thing the plot draws under the legend: its top, or an axis label above it (a value axis's top label is centred on it).
  let first = area.y;
  for (const type of ['xAxis', 'yAxis'])
    for (let i = 0; ; i += 1) {
      const axis = model.getComponent(type, i);
      if (!axis) break;
      chart.getViewOfComponentModel(axis)?.group?.traverse?.((el) => {
        if (el.type !== 'text' || el.ignore || el.invisible || String(el.style?.text ?? '') === '') return;
        const b = boxOf(el);
        if (b && b.height > 0 && b.x < box.x + box.width && box.x < b.x + b.width) first = Math.min(first, b.y);
      });
    }
  const own = grid.get('pdTop');
  const base = typeof own === 'number' ? own : top;
  const want = Math.max(base, Math.round(top + box.y + box.height + LEGEND_CLEARANCE_PX - first));
  return want === top ? null : { grid: { top: want, pdTop: base } };
}
