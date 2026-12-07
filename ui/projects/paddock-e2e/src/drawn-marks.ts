import type { Locator, Page } from '@playwright/test';

/**
 * What a bar chart DRAWS, measured at the device pixel ratio it is shown at (design guide, section 7; decisions 250, 252 and 269).
 * The geometry comes from the chart's own layout, never from guessing at pixels (rule NEW-drawn-check-uses-layout): pd-chart puts
 * its ECharts instance on its drawing surface (`.pd-surface`'s `pdEcharts`), and every laid-out bar is read with
 * `getModel().getSeriesByIndex(i).getData().getItemLayout(k)`, per series and per grid. Its rectangle, times the device pixel ratio,
 * says exactly which pixels to sample:
 *
 * - **Bar tops**: the top segment of every bar (a bar alone, or the last segment of a stack) is sampled on its first full row inside
 *   its border (or on its own drawn edge), across its inner columns less its rounded corners; at least 80% of the columns (`EDGE_PERCENTILE`) reach `minMark`
 *   against what it is drawn on, sampled just above it (3:1, WCAG 1.4.11; 4.5:1 in a high contrast theme). Each bar is judged on its
 *   own, never as a median across bars.
 * - **Joins**: where two segments of one stack touch, the rows of the join show the gap (user decisions 267 and 269): a row closer to
 *   what the stack is drawn on than half the way from either segment's fill. A bar too thin for the gap (`stackGapFits` false, the
 *   rule pd-chart drops the border by, `gapFits`) keeps its segments apart in every vision instead: a luminance step of `minPair` or a CIEDE2000 of
 *   `minDeltaE` on the drawn fills as each vision sees them (Machado 2009).
 * - **Count**: every bar the data holds (a value above zero) is laid out and measured; a chart where nothing was measured fails. A
 *   segment under one device pixel is counted and listed apart (`slivers`): no chart draws it as a mark.
 * - **Short or thin segments**: a stack too narrow (`gapFits`) or a segment too short (`gapFitsTall`) for the gap is drawn without it
 *   (pd-chart's `stackLayoutPatch`), so its joins are judged by colour in every vision instead.
 * - **Every segment, every width, every top** (rule NEW-check-tests-promises, decision 277): each segment's own mark (fill or edge) at
 *   3:1 against the gap, each bar laid out at least `MIN_BAR_PX` wide, and each stack's drawn top within a device pixel of the stack's
 *   sum through the axis (`convertToPixel`). Every skip carries the user decision that approved it (269, 276, 280).
 */

export interface Pixels {
  width: number;
  height: number;
  data: ArrayLike<number>;
  /** Where the chart's own (0, 0) is in these pixels, in device pixels (a screenshot of an SVG chart at a fractional page offset). */
  originX?: number;
  originY?: number;
}

/** One bar segment as ECharts laid it out, in CSS pixels from the drawing surface's top left, with what it draws. */
export interface LaidBar {
  series: number;
  seriesName: string;
  /** The grid the bar's axes sit in: charts of several grids are measured per grid. */
  grid: number;
  /** The stack it belongs to, or null for a bar alone. */
  stack: string | null;
  /** Its data index. */
  index: number;
  x: number;
  y: number;
  width: number;
  height: number;
  /** The width of its border in CSS pixels when the border is the stack gap (`pdStackGap`), else 0. */
  border: number;
  /** The width of its border in CSS pixels when the border is its own drawn edge (Failed's danger edge, Unknown's outline), else 0. */
  edge?: number;
  /** The radius of its top corners in CSS pixels (a stack's top segment is rounded): those columns are left out of its top edge. */
  radius?: number;
  /** The height its value lays out to, in CSS pixels, when the drawn rectangle differs. */
  valueHeight?: number;
  /**
   * The top its value reaches, in CSS pixels: the stack's sum at its x, through `convertToPixel`, never the layout (a `barMinHeight`
   * would move both). A stack's drawn top stays within a device pixel of it (rule NEW-stack-top-true).
   */
  valueY?: number;
  /** Its laid-out width before the plot clips it: every bar is at least {@link MIN_BAR_PX} wide (user decision 272). */
  layoutWidth?: number;
  /** The border it is drawn with (a short segment is drawn without its series' border, rule NEW-stack-top-true); else `border`/`edge`. */
  drawnBorder?: number;
}

/** A chart's laid-out bars and how many bars its data holds. */
export interface ChartLayout {
  /** The chart's accessible name (`.pd-surface`'s aria-label). */
  name: string;
  dpr: number;
  bars: LaidBar[];
  /** Data items above zero in the chart's vertical bar series: what must be measured. */
  expected: number;
  /** Bar series laid out vertically: what this check measures. */
  barSeries: number;
  /**
   * Vertical lines drawn over the bars (a series' `markLine` at an x value: Debrief's lifecycle markers), in CSS px, with the half width
   * they cover (half the line and its halo). Their columns are another mark's: left out of the bars they cross.
   */
  overlays?: { x: number; half: number }[];
  /** Bar series laid out horizontally: not measured by this check (named in the report). */
  horizontal: number;
  /**
   * What the bars are drawn on (`#rrggbb`), when the chart knows it: a chart whose marks sit on other marks with a gap between (a flame
   * graph) names its surface, since the rows above a mark are another mark. Otherwise it is sampled just above each stack.
   */
  ground?: string;
}

export interface DrawnMarkOptions {
  /** The contrast a bar's top must reach against what it is drawn on (3:1; 4.5:1 for a high contrast theme). */
  minMark?: number;
  /** The luminance step that keeps two segments of a gap-less thin bar apart (1.3:1). */
  minPair?: number;
  /** The CIEDE2000 distance that keeps two segments of a gap-less thin bar apart without a luminance step. */
  minDeltaE?: number;
}

export interface DrawnMarkReport {
  /** Bars measured (each bar's top and each join). */
  measured: number;
  /** Bars the data holds. */
  expected: number;
  /** One line per failing bar or join, and a line when the counts differ or nothing was measured. */
  problems: string[];
  /**
   * Segments laid out under one device pixel either way: counted as measured, judged by nothing (no chart library draws them as a
   * mark), and named here so a spec shows how many values a chart cannot draw; the tooltip and the table carry them.
   */
  slivers: string[];
  /** Joins wide and tall enough for the gap, so judged by it. */
  gapJoins?: number;
}

type Rgb = [number, number, number];

const lin = (c: number): number => {
  const s = c / 255;
  return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
};
const delin = (l: number): number => {
  const c = Math.min(1, Math.max(0, l));
  return 255 * (c <= 0.0031308 ? c * 12.92 : 1.055 * c ** (1 / 2.4) - 0.055);
};
const luminance = ([r, g, b]: Rgb): number => 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);

/** WCAG 2.x contrast of two opaque colours. */
export function drawnContrast(a: Rgb, b: Rgb): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x) as [number, number];
  return (hi + 0.05) / (lo + 0.05);
}

/** The dichromacies a pair must hold in, and normal vision. */
export const VISIONS = ['normal', 'protanopia', 'deuteranopia', 'tritanopia'] as const;
export type Vision = (typeof VISIONS)[number];

// Machado, Oliveira, Fernandes (2009), severity 1.0, in linear RGB: the matrices of paddock-ui's colour maths (shell/src/theme/color.ts,
// registered as a copy in docs/known-copies.toml; drawn-marks.test.ts checks the two agree).
const MATRICES: Record<Exclude<Vision, 'normal'>, number[][]> = {
  protanopia: [
    [0.152286, 1.052583, -0.204868],
    [0.114503, 0.786281, 0.099216],
    [-0.003882, -0.048116, 1.051998],
  ],
  deuteranopia: [
    [0.367322, 0.860646, -0.227968],
    [0.280085, 0.672501, 0.047413],
    [-0.01182, 0.04294, 0.968881],
  ],
  tritanopia: [
    [1.255528, -0.076749, -0.178779],
    [-0.078411, 0.930809, 0.147602],
    [0.004733, 0.691367, 0.3039],
  ],
};

/** A colour as a vision sees it. */
export function seenBy(c: Rgb, vision: Vision): Rgb {
  if (vision === 'normal') return c;
  const v = c.map(lin);
  return MATRICES[vision].map((row) => delin(row.reduce((s, k, i) => s + k * (v[i] ?? 0), 0))) as Rgb;
}

function lab([r, g, b]: Rgb): Rgb {
  const [R, G, B] = [lin(r), lin(g), lin(b)];
  const x = (0.4124564 * R + 0.3575761 * G + 0.1804375 * B) / 0.95047;
  const y = 0.2126729 * R + 0.7151522 * G + 0.072175 * B;
  const z = (0.0193339 * R + 0.119192 * G + 0.9503041 * B) / 1.08883;
  const f = (t: number): number => (t > 216 / 24389 ? Math.cbrt(t) : ((24389 / 27) * t + 16) / 116);
  const [fx, fy, fz] = [f(x), f(y), f(z)];
  return [116 * fy - 16, 500 * (fx - fy), 200 * (fy - fz)];
}

/** CIEDE2000 (Sharma, Wu, Dalal 2005). */
export function drawnDeltaE(x: Rgb, y: Rgb): number {
  const [L1, a1, b1] = lab(x);
  const [L2, a2, b2] = lab(y);
  const rad = Math.PI / 180;
  const Cb = (Math.hypot(a1, b1) + Math.hypot(a2, b2)) / 2;
  const G = 0.5 * (1 - Math.sqrt(Cb ** 7 / (Cb ** 7 + 25 ** 7)));
  const [a1p, a2p] = [(1 + G) * a1, (1 + G) * a2];
  const [C1p, C2p] = [Math.hypot(a1p, b1), Math.hypot(a2p, b2)];
  const hue = (b: number, a: number): number => {
    const v = Math.atan2(b, a) / rad;
    return v < 0 ? v + 360 : v;
  };
  const [h1p, h2p] = [hue(b1, a1p), hue(b2, a2p)];
  let dh = 0;
  if (C1p * C2p !== 0) {
    dh = h2p - h1p;
    if (dh > 180) dh -= 360;
    else if (dh < -180) dh += 360;
  }
  const dL = L2 - L1;
  const dC = C2p - C1p;
  const dH = 2 * Math.sqrt(C1p * C2p) * Math.sin((dh * rad) / 2);
  const Lb = (L1 + L2) / 2;
  const Cbp = (C1p + C2p) / 2;
  let hb = h1p + h2p;
  if (C1p * C2p !== 0) {
    if (Math.abs(h1p - h2p) > 180) hb += hb < 360 ? 360 : -360;
    hb /= 2;
  }
  const T = 1 - 0.17 * Math.cos((hb - 30) * rad) + 0.24 * Math.cos(2 * hb * rad) + 0.32 * Math.cos((3 * hb + 6) * rad) - 0.2 * Math.cos((4 * hb - 63) * rad);
  const dTheta = 30 * Math.exp(-(((hb - 275) / 25) ** 2));
  const RC = 2 * Math.sqrt(Cbp ** 7 / (Cbp ** 7 + 25 ** 7));
  const SL = 1 + (0.015 * (Lb - 50) ** 2) / Math.sqrt(20 + (Lb - 50) ** 2);
  const SC = 1 + 0.045 * Cbp;
  const SH = 1 + 0.015 * Cbp * T;
  const RT = -Math.sin(2 * dTheta * rad) * RC;
  return Math.sqrt((dL / SL) ** 2 + (dC / SC) ** 2 + (dH / SH) ** 2 + RT * (dC / SC) * (dH / SH));
}

const hex = ([r, g, b]: Rgb): string => `#${[r, g, b].map((v) => Math.round(v).toString(16).padStart(2, '0')).join('')}`;

/**
 * Whether a bar `widthPx` wide at `dpr` keeps the stack gap: 3 device pixels of fill inside a 1 px border on both sides. A registered copy of
 * `stackGapFits` in @decryp7/paddock-ui/chart (`stack-gap-fits` in docs/known-copies.toml), checked against it by the unit test.
 */
export function gapFits(widthPx: number, dpr: number): boolean {
  return (widthPx - 2) * dpr >= 3;
}

/**
 * Whether a segment `heightPx` tall at `dpr` keeps its border of `lineWidth`: 3 device pixels of fill inside it at its top and its
 * bottom. A registered copy of `stackMinSegmentPx` (@decryp7/paddock-ui/chart), by which `stackLayoutPatch` draws a shorter segment
 * without its border.
 */
export function gapFitsTall(heightPx: number, dpr: number, lineWidth = 1): boolean {
  return (heightPx - 2 * lineWidth) * dpr >= 3;
}

/** The narrowest a bar is laid out, in CSS pixels (user decision 272): a registered copy of `MIN_BAR_PX` in @decryp7/paddock-ui/chart. */
export const MIN_BAR_PX = 4;

/** `#rgb`, `#rrggbb` or `rgb(r, g, b)` as a colour, or null. */
export function parseColour(c: string): Rgb | null {
  const t = c.trim();
  const short = /^#([0-9a-f])([0-9a-f])([0-9a-f])$/i.exec(t);
  if (short) return [1, 2, 3].map((i) => parseInt(short[i]! + short[i]!, 16)) as Rgb;
  const long = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(t);
  if (long) return [1, 2, 3].map((i) => parseInt(long[i]!, 16)) as Rgb;
  const rgb = /^rgba?\(\s*(\d+)[\s,]+(\d+)[\s,]+(\d+)/i.exec(t);
  return rgb ? ([1, 2, 3].map((i) => Number(rgb[i])) as Rgb) : null;
}

/** The geometry of one bar in device pixels: its inner columns and rows (inside its border). */
function inner(b: LaidBar, dpr: number): { x0: number; x1: number; top: number; bottom: number; band: number; last: number } {
  // ECharts draws a bar's border inside its laid-out rectangle (BarView insets the shape by half the border, the stroke straddles it).
  // The columns leave out a gap border only: a drawn edge is the mark's own colour, part of what the top edge shows.
  // A short segment is drawn without its border (drawnBorder 0): its columns and rows are all fill.
  const gap = b.border > 0 ? (b.drawnBorder ?? b.border) : 0;
  const edge = (b.edge ?? 0) > 0 ? (b.drawnBorder ?? b.edge ?? 0) : 0;
  const inset = Math.max(gap, edge);
  // Columns wholly inside the bar's sides: a bar at a fractional x (ECharts centres a whole-pixel width on its slot, decision 278)
  // antialiases its first and last column, and with few columns left beside a marker line (Debrief's bar at 10:40) that column decided.
  const side = Math.max(gap, edge);
  return {
    x0: Math.ceil((b.x + side) * dpr),
    x1: Math.floor((b.x + b.width - side) * dpr) - 1,
    top: Math.ceil((b.y + inset) * dpr),
    bottom: Math.floor((b.y + b.height - inset) * dpr) - 1,
    // The last row inside the bar's rectangle.
    last: Math.ceil((b.y + b.height) * dpr) - 1,
    // The first row an outline can reach: a bar's top on a fractional y antialiases into the row above, and an outline drawn over a
    // bar's top (Debrief's quiet levels) straddles it.
    band: Math.floor((b.y - 0.5) * dpr),
  };
}

/** How far apart, in device pixels, the sides of a stack's segments may be measured (anti-aliasing; a cap is a whole CSS pixel). */
const SIDE_TOLERANCE = 0.6;

/** The share of a top edge's columns allowed under the mark contrast: a marker or label crossing a few columns, never a pattern. */
// Exemption approved by the user (user decision 280, 2026-12-06; rule NEW-check-tests-promises): a top edge passes with up to 20% of its columns under 3:1 (a marker or label crossing it).
export const EDGE_PERCENTILE = 0.2;

const percentile = (xs: number[], q: number): number => [...xs].sort((a, b) => a - b)[Math.floor(xs.length * q)] ?? 0;
const median = (xs: number[]): number => percentile(xs, 0.5);

/**
 * The problems of one chart: its laid-out bars sampled at the positions their layout gives (see the module comment). Pure: specs pass
 * a layout and pixels.
 */
export function layoutProblems(given: ChartLayout, px: Pixels, o: DrawnMarkOptions = {}): DrawnMarkReport {
  const [minMark, minPair, minDeltaE] = [o.minMark ?? 3, o.minPair ?? 1.3, o.minDeltaE ?? 20];
  const { dpr } = given;
  // A screenshot's origin (where the chart's own (0, 0) is in the pixels) is folded into the geometry.
  const [fx, fy] = [(px.originX ?? 0) / dpr, (px.originY ?? 0) / dpr];
  const layout: ChartLayout = fx || fy
    ? {
        ...given,
        bars: given.bars.map((b) => ({ ...b, x: b.x + fx, y: b.y + fy, ...(b.valueY !== undefined ? { valueY: b.valueY + fy } : {}) })),
        overlays: given.overlays?.map((v) => ({ ...v, x: v.x + fx })),
      }
    : given;
  const [ox, oy] = [0, 0];
  const at = (cx: number, cy: number): Rgb | null => {
    const [x, y] = [cx + ox, cy + oy];
    if (x < 0 || y < 0 || x >= px.width || y >= px.height) return null;
    const i = (y * px.width + x) * 4;
    return [Number(px.data[i]), Number(px.data[i + 1]), Number(px.data[i + 2])];
  };
  // A column under a line drawn over the bars belongs to that line (and its halo), not to the bar.
  // Exemption approved by the user (user decision 280, 2026-12-06; rule NEW-check-tests-promises): columns under a vertical markLine (Debrief's lifecycle markers) are left out.
  // A column any part of which the line (or its antialiased edge, a device pixel more) covers: Debrief's two dashed markers at 10:40
  // tinted the column between them, and the level chart's Information edge read 2.65:1 there.
  const overlaid = (x: number) => (layout.overlays ?? []).some((o) => Math.abs((x + 0.5) / dpr - o.x) <= o.half + 1 / dpr);
  const row = (y: number, x0: number, x1: number, all = false): Rgb[] => {
    const out: Rgb[] = [];
    for (let x = x0; x <= x1; x += 1) {
      if (!all && overlaid(x)) continue;
      const c = at(x, y);
      if (c) out.push(c);
    }
    return out;
  };
  const mid = (cs: Rgb[]): Rgb => {
    if (cs.length === 0) return [0, 0, 0];
    const L = cs.map((c) => drawnContrast(c, [0, 0, 0]));
    const m = median(L);
    return cs[L.indexOf(m)] ?? cs[0]!;
  };
  const problems: string[] = [];
  const slivers: string[] = [];
  const label = (b: LaidBar) => `${b.seriesName || `series ${b.series}`} #${b.index} (grid ${b.grid})`;
  const visible = layout.bars.filter((b) => b.height > 0 && b.width > 0);
  // What each bar is drawn on: the most common colour a few device pixels above its stack (or itself).
  const named = layout.ground ? parseColour(layout.ground) : null;
  if (layout.ground && !named) problems.push(`${layout.name}: its surface colour ${layout.ground} cannot be read (not measured)`);
  const behind = (x0: number, x1: number, topY: number): Rgb => {
    if (named) return named;
    const seen = new Map<string, { c: Rgb; n: number }>();
    // Every column: the most common colour is the ground even where a line and its halo (in the ground's own colour) cross it; with the
    // crossed columns left out, a bar wholly under a line had no ground and was judged against white.
    for (let y = topY - Math.max(2, Math.round(4 * dpr)); y < topY - 1; y += 1)
      for (const c of row(y, x0, x1, true)) {
        const k = c.join(',');
        const e = seen.get(k);
        if (e) e.n += 1;
        else seen.set(k, { c, n: 1 });
      }
    // A bar that reaches the top of the image (a sparkline at its full height) has no row above it: the columns beside it, at its top.
    if (!seen.size)
      for (let y = Math.max(0, topY); y < topY + Math.max(2, Math.round(4 * dpr)); y += 1)
        for (const c of [...row(y, x0 - 3, x0 - 1, true), ...row(y, x1 + 1, x1 + 3, true)]) {
          const k = c.join(',');
          const e = seen.get(k);
          if (e) e.n += 1;
          else seen.set(k, { c, n: 1 });
        }
    return [...seen.values()].sort((a, b) => b.n - a.n)[0]?.c ?? [255, 255, 255];
  };
  // Stacks: segments of one stack at one data index and grid, bottom to top.
  const groups = new Map<string, LaidBar[]>();
  for (const b of visible) {
    const key = b.stack === null ? `alone|${b.series}|${b.index}` : `${b.grid}|${b.stack}|${b.index}`;
    groups.set(key, [...(groups.get(key) ?? []), b]);
  }
  // Neighbouring categories of a stack keep at least 1 device pixel between them (bars are drawn inside their layout): two stacks that
  // touch read as one (Debrief's contrast theme at a device pixel ratio of 1, review 2026-12-05).
  const columns = new Map<string, { l: number; r: number; b: LaidBar }[]>();
  for (const segs of groups.values()) {
    const b = segs[0]!;
    if (b.stack === null) continue;
    // The rectangles are outer edges already (a border is drawn inside them).
    const col = { l: Math.min(...segs.map((s) => s.x)), r: Math.max(...segs.map((s) => s.x + s.width)), b };
    const key = `${b.grid}|${b.stack}`;
    columns.set(key, [...(columns.get(key) ?? []), col]);
  }
  for (const cols of columns.values()) {
    cols.sort((a, b) => a.l - b.l);
    for (let i = 1; i < cols.length; i += 1) {
      const space = cols[i]!.l - cols[i - 1]!.r;
      if (space * dpr < 1 - 1e-6) problems.push(`${layout.name}: ${label(cols[i]!.b)}: ${Math.max(0, space).toFixed(1)} px from the category before it (at least 1 device pixel)`);
    }
  }
  let measured = 0;
  let gapJoins = 0;
  for (const segs of groups.values()) {
    segs.sort((a, b) => b.y + b.height - (a.y + a.height)); // bottom first (larger y is lower)
    const top = segs[segs.length - 1]!;
    const g = inner(top, dpr);
    const ground = behind(g.x0, g.x1, Math.floor(top.y * dpr));
    // A segment under one device pixel either way is a sliver: antialiased into its neighbours, it shows no mark of its own.
    // A value under one device pixel is listed apart (counted, never failed); it is judged as well wherever the chart draws it larger.
    // A segment below the stack minimum (3 device pixels of fill inside a gap at its top and bottom) is drawn at its true height without
    // its gap and is read from the tooltip (rule NEW-stack-top-true, as Grafana and Kibana draw small values): listed, counted, not judged.
    // Exemption approved by the user (decision 276, 2026-12-05): a short segment is read from the tooltip, its joins not judged.
    // By the laid-out height, as pd-chart decides it (stackLayoutPatch): the drawn one is crisped by up to a device pixel either way.
    const short = (b: LaidBar) => b.stack !== null && !gapFitsTall(b.valueHeight ?? b.height, dpr, Math.max(b.border, b.edge ?? 0));
    for (const b of segs) {
      const value = b.valueHeight ?? b.height;
      // Exemption approved by the user (decision 276, 2026-12-05): a value under a device pixel is listed, read from the tooltip.
      if (b.width * dpr < 1 || value * dpr < 1) slivers.push(`${layout.name}: ${label(b)} (${b.width.toFixed(1)} x ${value.toFixed(1)} px)`);
      else if (short(b)) slivers.push(`${layout.name}: ${label(b)} (${value.toFixed(1)} px, below the stack minimum: read from the tooltip)`);
    }
    const away = (c: Rgb) => Math.hypot(c[0] - ground[0], c[1] - ground[1], c[2] - ground[2]);
    // The stack's drawn top is within a device pixel of its value (rule NEW-stack-top-true), read from the pixels (rule
    // NEW-pixel-promise-from-pixels, decision 294): in each of the top segment's inner columns (less its rounded corners and the
    // marker-line columns, decision 280), from a row inside its fill just under the value, up through the rows drawn there (at least
    // half as far from the ground as the weakest colour the column draws below: a quiet fill and a hatch's light stripe count, a
    // surface border is the ground); their median is the top.
    // A row drawn just outside the stack on both sides too is a line across the plot (Dyno's 90 line touching a bar), not the stack:
    // the walk stops under it. Whatever the stack itself draws above its value (any of its colours) counts, so a fill that starts a
    // border below its value (gallery Tue, ratio 2) and a bar drawn above it (the inflated-tops control) both fail.
    if (top.valueY !== undefined && top.width * dpr >= 1) {
      const vy = top.valueY * dpr;
      const ownH = (top.valueHeight ?? top.height) * dpr;
      const start = Math.floor(vy + Math.max(0.5, Math.min(1.5 * dpr + 1, ownH / 2)));
      const corner = Math.max(0, Math.min((top.radius ?? 0) * dpr, (g.x1 - g.x0) / 2) - (g.x0 - Math.ceil(top.x * dpr)));
      // The gap between this stack and its neighbours: the nearest column on each side that is the ground at the start row (bars of
      // other heights never draw there; a line across the plot does). Not found (no gap): no row is taken for a line.
      // Up to 3 columns of it, so a dashed line shows in one of them where its dash is off in another (Debrief's dashed lines).
      const gapAt = (from: number, step: 1 | -1): number[] | undefined => {
        for (let k = 0, x = from; k < 4 * dpr; k += 1, x += step) {
          const c = at(x, start);
          if (c && away(c) < 4) {
            const cols = [x];
            for (let n = 1; n < 3; n += 1) {
              const d = at(x + n * step, start);
              if (d && away(d) < 4) cols.push(x + n * step);
              else break;
            }
            return cols;
          }
        }
        return undefined;
      };
      const [outL, outR] = [gapAt(Math.floor(top.x * dpr) - 1, -1), gapAt(Math.ceil((top.x + top.width) * dpr), 1)];
      const rows: number[] = [];
      // A thin bar has no inner column left beside its edges and corners: its centre column (the top of a rounded end is there).
      let [c0, c1] = [Math.ceil(g.x0 + corner), Math.floor(g.x1 - corner)];
      if (c0 > c1) c0 = c1 = Math.floor((top.x + top.width / 2) * dpr);
      // Every column under a marker line (decision 280 leaves them out): its top cannot be read. Listed as not measured, never passed.
      const open = Array.from({ length: c1 - c0 + 1 }, (_, k) => c0 + k).filter((x) => !overlaid(x));
      if (!open.length) slivers.push(`${layout.name}: ${label(top)} (under a marker line, decision 280: its drawn top not measured)`);
      for (const x of open) {
        // The nearest drawn row to the start, within 3 px (an inflated bar's own border can sit on the value's row).
        let from = Number.NaN;
        for (let k = 0; k <= 6 * dpr && Number.isNaN(from); k += 1) {
          const y = start + (k % 2 ? -(k + 1) / 2 : k / 2);
          const c = at(x, y);
          if (c && away(c) >= 4) from = y;
        }
        if (Number.isNaN(from)) continue;
        const fill = at(x, from)!;
        // Half the distance of the weakest colour this column draws below the start (a hatch's light stripe counts as drawn).
        let weakest = away(fill);
        for (let y = from + 1; y <= Math.min(Math.floor(vy + ownH) - 1, from + 8 * dpr); y += 1) {
          const c = at(x, y);
          if (c && away(c) >= 4) weakest = Math.min(weakest, away(c));
        }
        const inked = (c: Rgb | null | undefined) => !!c && away(c) >= Math.max(4, weakest / 2);
        // A line row: drawn in a gap beside the stack (no bar ever draws there) and, in this column, in that same colour (the line itself,
        // over the bar or above it). One side is enough: a 2-column gap can fall wholly in a dash's off phase on the other (Debrief's
        // Warning #5). A split line the bar is drawn over shows the bar's colour here, so it is the bar's row (Debrief's console theme).
        const same = (a: Rgb | null, b: Rgb | null) => !!a && !!b && Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]) < 12;
        const lineRow = (y: number) => {
          const c = at(x, y);
          const seen = [...(outL ?? []), ...(outR ?? [])].map((g) => at(g, y)).filter(inked);
          return seen.some((g) => same(c, g));
        };
        const drawn = (y: number) => inked(at(x, y)) && !lineRow(y);
        let y = from;
        while (y > from - 6 * dpr && drawn(y - 1)) y -= 1;
        rows.push(y);
      }
      const r = rows.length ? median(rows) : Number.NaN;
      // With no column read, what was looked at (its columns, the start row and the colours there).
      const looked = Number.isFinite(r) ? '' : `; columns ${c0}-${c1}, start row ${start}: ${[c0, Math.floor((c0 + c1) / 2), c1].map((x) => hex(at(x, start) ?? ground)).join(' ')} on ${hex(ground)}`;
      // Open columns that show no fill at the start row (only a side of a bar mostly under a marker): not measured either.
      if (open.length && !rows.length) slivers.push(`${layout.name}: ${label(top)} (no column beside the marker lines shows its fill: its drawn top not measured${looked})`);
      if (rows.length && Math.abs(r - vy) > 1 + 1e-6)
        problems.push(`${layout.name}: ${label(top)}: its drawn top is ${(Math.abs(r - vy) / dpr).toFixed(1)} px from its value (at most 1 device pixel; first drawn row ${r}, value at ${vy.toFixed(1)}, element at ${(top.y * dpr).toFixed(1)}; columns ${open[0]}-${open[open.length - 1]} on ${hex(ground)})`);
    }
    // The top edge: per column the best of the rows from the outline band at the laid-out top down to the first whole row inside the
    // bar, so an edge or an outline drawn there counts, and a gap or antialiased row costs nothing. Each column must reach the mark
    // contrast: the check takes the column at the 20th percentile, so a hatch whose stripes reach the top (40% of the columns) fails,
    // while a marker crossing a few columns does not decide it.
    // A short top segment is judged too: drawn in its own colour without a border, it is the stack's top edge (a stack whose tops were all
    // short went unjudged, and its control stayed green: Pitwall's tokens per app, review of decision 276).
    if (top.width * dpr >= 1 && top.height * dpr >= 1) {
      // Rounded top corners are left out: their columns curve away from the top row. A bar narrower than its corners keeps its middle.
      // Exemption approved by the user (user decision 280, 2026-12-06; rule NEW-check-tests-promises): the columns of rounded top corners are left out.
      const cut = Math.max(0, Math.min((top.radius ?? 0) * dpr, (g.x1 - g.x0) / 2) - (g.x0 - Math.ceil(top.x * dpr)));
      let [c0, c1] = [Math.ceil(g.x0 + cut), Math.floor(g.x1 - cut)];
      if (c1 < c0) c0 = c1 = Math.floor((top.x + top.width / 2) * dpr);
      // A rounded top is an arc across a narrow bar: its first row is antialiased in every column, so one more row is read there.
      const lastRow = Math.max(g.band, Math.min(g.top + ((top.radius ?? 0) > 0 ? 1 : 0), g.last));
      const cols: number[] = [];
      for (let x = c0; x <= c1; x += 1) {
        if (overlaid(x)) continue;
        let best = 0;
        for (let y = g.band; y <= lastRow; y += 1) {
          const c = at(x, y);
          if (c) best = Math.max(best, drawnContrast(c, ground));
        }
        cols.push(best);
      }
      const m = percentile(cols, EDGE_PERCENTILE);
      // A bar wholly under a vertical marker line shows no top of its own: listed, counted, not judged (user decision 280).
      if (cols.length === 0) slivers.push(`${layout.name}: ${label(top)} (under a line drawn over it)`);
      else if (m < minMark) problems.push(`${layout.name}: ${label(top)}: its top edge is ${m.toFixed(2)}:1 against ${hex(ground)} (needs ${minMark})`);
    }
    measured += segs.length;
    // The stack's sides are straight (decision 294 review: an edged cap 1 px wider on each side than the gapped bar under it), read
    // from the pixels: over each segment's inner rows (the median), each side's position to a fraction of a device pixel, from how much of the
    // outermost drawn column is covered (its distance from the ground against the fully drawn column next to it, inward). A column
    // partly covered by a fractional x blends differently with each colour, so counting columns over a threshold would differ by one
    // where nothing does; the sides agree within 0.6 device pixels, and the cap, a whole CSS pixel per side, does not.
    const spans = segs
      .filter((b) => !short(b) && b.height * dpr >= 4)
      .map((b) => {
        const side = (y: number, from: number, step: 1 | -1, limit: number): number => {
          for (let x = from; step > 0 ? x <= limit : x >= limit; x += step) {
            if (overlaid(x)) return Number.NaN;
            const c = at(x, y);
            if (!c || away(c) < 4) continue;
            const inner = [at(x + step, y), at(x + 2 * step, y)].map((n) => (n ? away(n) : 0));
            const cover = Math.min(1, away(c) / Math.max(1e-6, ...inner));
            return step > 0 ? x + 1 - cover : x + cover;
          }
          return Number.NaN;
        };
        const [x0, x1] = [Math.floor(b.x * dpr) - 1, Math.ceil((b.x + b.width) * dpr)];
        // The median over its inner rows (up to 9, evenly spread): a line crossing one row (Pitwall's dashed average) moves one.
        const [ya, yb] = [Math.ceil(b.y * dpr) + 1, Math.floor((b.y + b.height) * dpr) - 2];
        const count = Math.max(0, Math.min(9, yb - ya + 1));
        const ys = Array.from({ length: count }, (_, n) => Math.floor(ya + ((yb - ya + 1) * (n + 0.5)) / count));
        const fin = (v: number[]) => v.filter(Number.isFinite);
        const [ls, rs] = [fin(ys.map((y) => side(y, x0, 1, x1))), fin(ys.map((y) => side(y, x1, -1, x0)))];
        return { b, l: ls.length ? median(ls) : Number.NaN, r: rs.length ? median(rs) : Number.NaN };
      })
      .filter((v) => Number.isFinite(v.l) && Number.isFinite(v.r));
    if (spans.length > 1) {
      const [ls, rs] = [spans.map((v) => v.l), spans.map((v) => v.r)];
      if (Math.max(...ls) - Math.min(...ls) > SIDE_TOLERANCE || Math.max(...rs) - Math.min(...rs) > SIDE_TOLERANCE)
        problems.push(`${layout.name}: ${label(top)}: its segments' sides differ (${spans.map((v) => `${v.b.seriesName || v.b.series} ${v.l.toFixed(1)}-${v.r.toFixed(1)}`).join(', ')}; within ${SIDE_TOLERANCE} device px)`);
    }
    // Every bar at least MIN_BAR_PX wide as laid out (user decision 272): the time buckets are chosen so.
    const laidWidth = Math.max(...segs.map((s) => s.layoutWidth ?? s.width));
    if (laidWidth < MIN_BAR_PX - 1e-6) problems.push(`${layout.name}: ${label(top)}: it is ${laidWidth.toFixed(1)} px wide (at least ${MIN_BAR_PX})`);
    // Every other segment's own mark against the gap colour, as the top one's (rule NEW-check-tests-promises, decision 277): its first
    // row inside its border (or its own edge), on every column (decision 295). A short one is read from the tooltip (decision 276).
    for (const b of segs.slice(0, -1)) {
      if (short(b) || b.width * dpr < 1) continue;
      const gb = inner(b, dpr);
      // A plain segment's mark is its fill (its first row inside the gap); an edged one's is its edge (Debrief's quiet levels: a pale
      // fill inside an edge at 3:1), read across the rows a fractional top spreads it over.
      const edge = (b.edge ?? 0) > 0 ? (b.drawnBorder ?? b.edge ?? 0) : 0;
      const [r0, r1] = edge > 0 ? [Math.floor(b.y * dpr), Math.min(gb.last, Math.ceil((b.y + edge) * dpr))] : [Math.min(gb.top, gb.last), Math.min(gb.top, gb.last)];
      const marks: number[] = [];
      // Its fully drawn columns, from its measured sides where it has them (an edged segment in a mixed stack is drawn 1 px in).
      const span = spans.find((v) => v.b === b);
      const [c0, c1] = span ? [Math.max(gb.x0, Math.ceil(span.l)), Math.min(gb.x1, Math.floor(span.r) - 1)] : [gb.x0, gb.x1];
      for (let x = c0; x <= c1; x += 1) {
        if (overlaid(x)) continue;
        let best = 0;
        for (let y = r0; y <= r1; y += 1) {
          const c = at(x, y);
          if (c) best = Math.max(best, drawnContrast(c, ground));
        }
        marks.push(best);
      }
      if (!marks.length) slivers.push(`${layout.name}: ${label(b)} (under a marker line, decision 280: its fill not measured)`);
      // Every column (decision 295: the 20% allowance is for top edges only).
      const m = Math.min(...marks);
      if (marks.length && m < minMark) problems.push(`${layout.name}: ${label(b)}: its fill is ${m.toFixed(2)}:1 against the gap ${hex(ground)} (needs ${minMark})`);
    }
    // The stack's width, as pd-chart's gap rule takes it.
    const columnWidth = Math.max(...segs.map((s) => s.width));
    // The joins, bottom to top.
    for (let s = 1; s < segs.length; s += 1) {
      const [lo, up] = [segs[s - 1]!, segs[s]!];
      // The join: from the upper segment's bottom to the lower one's top (one line, or the gap pd-chart leaves between two edged ones).
      const [joinTop, join] = [Math.min(up.y + up.height, lo.y), lo.y];
      const gl = inner(lo, dpr);
      const gu = inner(up, dpr);
      const [x0, x1] = [Math.max(gl.x0, gu.x0), Math.min(gl.x1, gu.x1)];
      if (x1 < x0 || short(lo) || short(up)) continue; // no shared column, or a segment below the minimum (listed above)
      // What touches at the join: the lower segment's first row and the upper one's last, inside a gap border (an edge is part of it).
      const rowLo = Math.min(Math.ceil((join + lo.border) * dpr), gl.last);
      const rowUp = Math.max(Math.floor((joinTop - up.border) * dpr) - 1, Math.floor(up.y * dpr));
      if (row(rowLo, x0, x1).length === 0) continue; // the join lies wholly under a vertical marker line (user decision 280)
      const fillLo = mid(row(rowLo, x0, x1));
      const fillUp = mid(row(rowUp, x0, x1));
      // Exemption approved by the user (decision 269, 2026-12-05): a stack too thin for the gap is judged by its colours instead.
      // The design rule decides, not the border the chart claims: a stack wide enough for the gap must draw it (a chart that set no
      // border fails here), and only a stack too dense for it is judged by its colours.
      if (gapFits(columnWidth, dpr) && gapFitsTall(lo.height, dpr) && gapFitsTall(up.height, dpr)) {
        gapJoins += 1;
        // The gap: some row of the join is closer to the ground than half the way from either fill.
        const d = (c: Rgb) => Math.abs(luminance(c) - luminance(ground));
        const need = 0.5 * Math.min(d(fillLo), d(fillUp));
        let shown = false;
        // Only the rows between the two segments' touching rows: their borders, or the gap left between them. A pale fill further in
        // is not a gap (two touching quiet levels would pass on their own pale fill).
        for (let y = rowUp + 1; y < rowLo; y += 1) {
          const c = mid(row(y, x0, x1));
          if (d(c) <= need) shown = true;
        }
        if (!shown) problems.push(`${layout.name}: ${label(lo)} and ${label(up)} touch with no gap drawn at their join (y ${join.toFixed(1)})`);
      } else {
        // A thin bar without a gap: the two fills apart in every vision.
        const lost = VISIONS.filter((v) => {
          const [a, b] = [seenBy(fillLo, v), seenBy(fillUp, v)];
          return drawnContrast(a, b) < minPair && drawnDeltaE(a, b) < minDeltaE;
        });
        if (lost.length) problems.push(`${layout.name}: ${label(lo)} ${hex(fillLo)} and ${label(up)} ${hex(fillUp)} touch without a gap and merge for ${lost.join(', ')}`);
      }
    }
  }
  if (measured === 0) problems.push(`${layout.name}: no bar was measured (not measured is never a pass)`);
  // A value whose true height rounds to no pixel is drawn at 0 px (rule NEW-stack-top-true): counted, listed, read from the tooltip.
  // Exemption approved by the user (decision 276, 2026-12-05).
  for (const b of layout.bars)
    if (b.width > 0 && b.height <= 0 && (b.valueHeight ?? 0) > 0) {
      slivers.push(`${layout.name}: ${label(b)} (${(b.valueHeight ?? 0).toFixed(2)} px, drawn at 0 px: read from the tooltip)`);
      measured += 1;
    }
  if (measured !== layout.expected) problems.push(`${layout.name}: ${measured} bars measured, the data holds ${layout.expected}`);
  return { measured, expected: layout.expected, problems, slivers, gapJoins };
}

/**
 * The layout of the chart in `host` (a `pd-chart`, or anything that holds one), read through the ECharts instance pd-chart puts on its
 * drawing surface: every vertical bar series' laid-out bars, per series and per grid, and how many bars the data holds.
 */
export async function chartLayout(host: Locator): Promise<ChartLayout> {
  const own = host.locator('[data-drawn-layout]').first();
  // A chart drawn without ECharts (Debrief's flame graph) states its own layout on its canvas (`pdLayout`, the same shape).
  if ((await own.count()) > 0) return own.evaluate((el) => (el as unknown as { pdLayout: ChartLayout }).pdLayout);
  return host.locator('.pd-surface').first().evaluate((surface) => {
    // The ECharts model is walked untyped here: it is ECharts' own API, read in the page.
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const inst = (surface as any).pdEcharts;
    if (!inst) throw new Error('drawn check: no pdEcharts on .pd-surface (pd-chart has not drawn yet)');
    const model = inst.getModel();
    const bars: LaidBar[] = [];
    let [expected, horizontal, barSeries] = [0, 0, 0];
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    model.eachSeries((s: any, i: number) => {
      if (s.subType !== 'bar') return;
      const data = s.getData();
      const base = s.getBaseAxis?.();
      if (base && base.dim !== 'x') {
        // Exemption approved by the user (user decision 280, 2026-12-06; rule NEW-check-tests-promises): horizontal bar series are named, not measured.
        horizontal += 1;
        return;
      }
      barSeries += 1;
      const grid = s.getReferringComponents('xAxis', { useDefault: true }).models[0]?.get('gridIndex') ?? 0;
      const valueDim = data.mapDimension('y');
      const stack = s.get('stack') ?? null;
      // ECharts clips a bar to its grid's plot: a bar at either end of a time axis is drawn in part, or not at all.
      const area = s.coordinateSystem?.getArea?.() as { x: number; y: number; width: number; height: number } | undefined;
      for (let k = 0; k < data.count(); k += 1) {
        const v = Number(data.get(valueDim, k));
        if (Number.isFinite(v) && v > 0) expected += 1;
        const l = data.getItemLayout(k);
        if (!l || !Number.isFinite(l.height) || l.height === 0) continue;
        // The series' border (the gap, or the bar's own edge) and the one this bar is drawn with (a short one has none).
        const el = data.getItemGraphicEl(k);
        const style = el?.style ?? data.getItemVisual(k, 'style') ?? {};
        const drawnBorder = style.stroke && style.stroke !== 'none' ? Number(style.lineWidth) || 0 : 0;
        const stroke = s.get(['itemStyle', 'borderColor']) && s.get(['itemStyle', 'borderColor']) !== 'none' ? Number(s.get(['itemStyle', 'borderWidth'])) || 0 : 0;
        // pd-chart's gap border marks its series (withStackGap); any other border is the bar's own drawn edge.
        const [border, edge] = s.get('pdStackGap') ? [stroke, 0] : [0, stroke];
        // The value's top: the stack's sum at this x, through the axis (convertToPixel), never the layout.
        const valueHeight = Math.abs(l.height);
        const sumDim = data.getCalculationInfo?.('stackResultDimension');
        const sum = Number(sumDim ? data.get(sumDim, k) : v);
        const xv = data.get(data.mapDimension('x'), k);
        const valueY = Number(inst.convertToPixel({ seriesIndex: i }, [xv, sum])?.[1]);
        // The rectangle drawn: from the drawn element, which pd-chart puts on whole device pixels and draws 1 px in where a segment of
        // a gapped stack has no border of its own (crispStacks, decisions 279 and 294). ECharts draws the shape inside the layout by
        // min(border, |width|, |height|) / 2.
        const sh = el?.shape;
        const inset = Math.min(drawnBorder, Math.abs(l.width), Math.abs(l.height)) / 2;
        const drawn = sh && [sh.x, sh.width, sh.y, sh.height].every(Number.isFinite)
          ? { x: Math.min(sh.x, sh.x + sh.width) - inset, width: Math.abs(sh.width) + 2 * inset, y: Math.min(sh.y, sh.y + sh.height) - inset, height: Math.abs(sh.height) + 2 * inset }
          : l;
        const [y, height] = drawn.height < 0 ? [drawn.y + drawn.height, -drawn.height] : [drawn.y, drawn.height];
        const [x0, w0] = drawn.width < 0 ? [drawn.x + drawn.width, -drawn.width] : [drawn.x, drawn.width];
        const [x, right] = area ? [Math.max(x0, area.x), Math.min(x0 + w0, area.x + area.width)] : [x0, x0 + w0];
        const width = right - x;
        if (width <= 0) {
          if (Number.isFinite(v) && v > 0) expected -= 1; // outside the plot: not drawn, so not a bar to measure
          continue;
        }
        const corners = data.getItemModel(k).get(['itemStyle', 'borderRadius']);
        const radius = Array.isArray(corners) ? Math.max(Number(corners[0]) || 0, Number(corners[1]) || 0) : Number(corners) || 0;
        bars.push({ series: i, seriesName: String(s.name ?? ''), grid, stack, index: k, x, y, width, height, border, edge, radius, valueHeight, valueY: Number.isFinite(valueY) ? valueY : undefined, layoutWidth: Math.abs(l.width ?? w0), drawnBorder });
      }
    });
    // Vertical lines a series draws over the plot (markLine at an x value), and what they cover: half the line and its halo.
    const overlays: { x: number; half: number }[] = [];
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    model.eachSeries((s: any, i: number) => {
      const ml = s.get('markLine');
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      for (const d of (ml?.data ?? []) as any[]) {
        if (d === null || typeof d !== 'object' || Array.isArray(d)) continue;
        if (d.xAxis === undefined) continue;
        const at = inst.convertToPixel({ seriesIndex: i }, [d.xAxis, 0])?.[0];
        const style = { ...ml.lineStyle, ...d.lineStyle };
        // A canvas shadow of blur b is a Gaussian of sigma b / 2 (HTML canvas, "shadowBlur"): it reaches about 3 sigma, 1.5 b.
        if (Number.isFinite(at)) overlays.push({ x: at, half: (Number(style.width) || 1) / 2 + 1.5 * (Number(style.shadowBlur) || 0) });
      }
    });
    return { name: surface.getAttribute('aria-label') ?? '', dpr: window.devicePixelRatio, bars, expected, barSeries, horizontal, overlays };
  });
}

/**
 * The pixels of `target` as the chart drew them, in its own device pixels (layout times the device pixel ratio). A canvas chart is read
 * from its canvases, composited over the first opaque background behind it: exact, where a screenshot of an element at a fractional
 * page offset was shifted a pixel against the layout (Dyno's score card at y 180.53). An SVG chart (Pitcrew) is a screenshot of the
 * page around it, with the offset of the chart's origin in it.
 */
export async function chartPixels(page: Page, target: Locator): Promise<Pixels> {
  const direct = await target.evaluate((el) => {
    const canvases = el instanceof HTMLCanvasElement ? [el] : [...el.querySelectorAll('canvas')];
    const first = canvases[0];
    if (!first || first.width === 0 || first.height === 0) return null;
    const out = document.createElement('canvas');
    [out.width, out.height] = [first.width, first.height];
    const ctx = out.getContext('2d');
    if (!ctx) return null;
    let bg = 'rgb(255, 255, 255)';
    for (let e: Element | null = el; e; e = e.parentElement) {
      const c = getComputedStyle(e).backgroundColor;
      if (c && c !== 'transparent' && !/rgba\([^)]*,\s*0\)$/.test(c)) {
        bg = c;
        break;
      }
    }
    ctx.fillStyle = bg;
    ctx.fillRect(0, 0, out.width, out.height);
    for (const c of canvases) ctx.drawImage(c, 0, 0);
    const img = ctx.getImageData(0, 0, out.width, out.height);
    return { width: img.width, height: img.height, data: Array.from(img.data) };
  });
  if (direct) return direct;
  const box = await target.boundingBox();
  if (!box) throw new Error('drawn check: the chart has no box on the page (not visible)');
  const dpr = await page.evaluate(() => window.devicePixelRatio);
  const clip = { x: Math.floor(box.x), y: Math.floor(box.y), width: Math.ceil(box.x + box.width) - Math.floor(box.x), height: Math.ceil(box.y + box.height) - Math.floor(box.y) };
  const b64 = (await page.screenshot({ clip, animations: 'disabled' })).toString('base64');
  const probe = await page.context().newPage();
  try {
    const decoded = await probe.evaluate(async (png) => {
      const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${png}`)).blob());
      const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
      const ctx = canvas.getContext('2d')!;
      ctx.drawImage(bitmap, 0, 0);
      const img = ctx.getImageData(0, 0, bitmap.width, bitmap.height);
      return { width: img.width, height: img.height, data: Array.from(img.data) };
    }, b64);
    // The browser puts an SVG on whole CSS pixels (rounded): measured on Pitcrew's activity card at 658.5, drawn from 659 at device
    // pixel ratios 1 and 2 (its 1 px gap one white row, two at 2).
    return { ...decoded, originX: (Math.round(box.x) - clip.x) * dpr, originY: (Math.round(box.y) - clip.y) * dpr };
  } finally {
    await probe.close();
  }
}

/**
 * Waits until every chart under `selector` that has drawn has stopped changing (its canvas pixels or its svg markup the same for
 * twelve frames), so the pixels are the settled drawing, never a frame of an animation. Ends at `timeout` with an error.
 */
export async function waitChartsSettled(page: Page, selector = 'pd-chart', timeout = 15_000): Promise<void> {
  await page.evaluate(() => {
    (window as unknown as { __pdSettle?: { sig: string; same: number } }).__pdSettle = { sig: '', same: 0 };
  });
  await page.waitForFunction(
    (sel) => {
      const hosts = [...document.querySelectorAll(sel)];
      if (hosts.length === 0) return false;
      // A cheap signature that sees colour as well as shape: each canvas drawn down to 96 x 48 and summed (a full-size read every
      // frame at a device pixel ratio of 2 made a spec run past its time limit under load), each SVG's markup hashed.
      const small = Object.assign(document.createElement('canvas'), { width: 96, height: 48 });
      const sctx = small.getContext('2d', { willReadFrequently: true });
      const sig = hosts
        .map((h) => {
          const cv = h.querySelector('canvas');
          // A chart not shown (a closed tab, the gallery's) has a canvas of no size: drawing it throws, and it has nothing to settle.
          if (cv && (cv.width === 0 || cv.height === 0)) return 'hidden';
          if (cv && sctx) {
            sctx.clearRect(0, 0, 96, 48);
            sctx.drawImage(cv, 0, 0, 96, 48);
            const d = sctx.getImageData(0, 0, 96, 48).data;
            let n = 0;
            for (let i = 0; i < d.length; i += 1) n = (n * 31 + (d[i] ?? 0)) | 0;
            return `c${n}`;
          }
          const svg = h.querySelector('svg')?.outerHTML ?? '';
          let n = 0;
          for (let i = 0; i < svg.length; i += 1) n = (n * 31 + svg.charCodeAt(i)) | 0;
          return `s${n}`;
        })
        .join(',');
      const w = window as unknown as { __pdSettle: { sig: string; same: number } };
      w.__pdSettle.same = w.__pdSettle.sig === sig ? w.__pdSettle.same + 1 : 0;
      w.__pdSettle.sig = sig;
      return w.__pdSettle.same >= 12;
    },
    selector,
    { timeout, polling: 'raf' },
  );
}

/** The drawn check over several charts: what {@link layoutProblems} reports, summed, and the charts it measured and left out. */
export interface DrawnChartsReport extends DrawnMarkReport {
  /** The names of the charts measured, in page order. */
  charts: string[];
  /** Per chart, the joins wide and tall enough for the gap: where a gap control must turn it red (a chart with none has no gap). */
  gapJoinsByChart: Record<string, number>;
  /** The charts with no vertical bar series, with why. */
  skipped: string[];
}

/** Which charts `drawnChartProblems` measures, by the accessible name of their drawing surface. */
export interface ChartFilter {
  include?: RegExp;
  /** Leave out the charts whose name matches (with a reason in the caller's comment). */
  exclude?: RegExp;
}

/**
 * The problems of every drawn chart under `selector` (pd-chart hosts): each chart's layout, its pixels, and the checks of the module
 * comment, prefixed with the chart's name. Bars laid out horizontally are not measured; a chart whose vertical bars hold no data is
 * reported, never passed (count every chart you mean to measure with `include`).
 */
export async function drawnChartProblems(page: Page, selector = 'pd-chart', o: DrawnMarkOptions & ChartFilter = {}): Promise<DrawnChartsReport> {
  const hosts = page.locator(selector);
  const out: DrawnChartsReport = { measured: 0, expected: 0, problems: [], slivers: [], charts: [], skipped: [], gapJoinsByChart: {}, gapJoins: 0 };
  for (let i = 0; i < (await hosts.count()); i += 1) {
    const host = hosts.nth(i);
    if (!(await host.isVisible())) continue;
    const own = host.locator('[data-drawn-layout]').first();
    const surface = (await own.count()) > 0 ? own : host.locator('.pd-surface').first();
    if ((await surface.count()) === 0) continue;
    const name = (await surface.getAttribute('aria-label')) ?? (await surface.getAttribute('data-drawn-layout')) ?? `chart ${i}`;
    if ((o.include && !o.include.test(name)) || o.exclude?.test(name)) continue;
    // A surface with no size (a chart in a closed panel) draws nothing and never scrolls into view: named as left out, never waited on.
    const box = await surface.boundingBox();
    if (!box || box.width < 1 || box.height < 1) {
      out.skipped.push(`${name} (not shown: no size)`);
      continue;
    }
    await surface.scrollIntoViewIfNeeded();
    const layout = await chartLayout(host);
    if (layout.barSeries === 0) {
      // A line, area or horizontal bar chart: no bar tops to measure. Named, so a spec sees what it left out.
      out.skipped.push(`${name} (${layout.horizontal > 0 ? 'horizontal bars' : 'no bars'})`);
      continue;
    }
    const px = await chartPixels(page, surface);
    const dir = process.env['DRAWN_MARKS_OUT'];
    if (dir) await surface.screenshot({ path: `${dir}/${name.replace(/[^\w-]+/g, '_').slice(0, 60)}-${i}-${Date.now()}.png`, animations: 'disabled' });
    const r = layoutProblems(layout, px, o);
    out.charts.push(name);
    out.measured += r.measured;
    out.expected += r.expected;
    out.problems.push(...r.problems);
    out.slivers.push(...r.slivers);
    out.gapJoins = (out.gapJoins ?? 0) + (r.gapJoins ?? 0);
    out.gapJoinsByChart[name] = r.gapJoins ?? 0;
  }
  return out;
}

/** A grey `ratio`:1 from `ground`: darker on a light ground, lighter on a dark one (a control colour). Pure. */
export function greyAt(ratio: number, ground: Rgb): Rgb {
  const lg = luminance(ground);
  const target = lg > 0.18 ? (lg + 0.05) / ratio - 0.05 : (lg + 0.05) * ratio - 0.05;
  const v = Math.round(delin(target));
  return [v, v, v];
}

/**
 * What a control does to the drawn bars: take the stack gap out, keep it but paint it in each segment's own fill (the geometry
 * unchanged, only the pixels show no gap), paint every bar one colour (`#rrggbb`), lay every bar out `width` px wide, or raise every
 * bar to `minHeight` px (`barMinHeight`: a drawn top far from its value).
 */
export interface BarRepaint {
  gap?: false;
  gapInFill?: true;
  color?: string;
  width?: number;
  minHeight?: number;
}

/**
 * A control (rule NEW-drawn-check-uses-layout): repaints the bar series of every chart under `selector` through its live ECharts
 * instance, so the drawn check must go red on the app's real charts. An app whose chart colours come from CSS tokens repaints them
 * through its token table instead (Spotter, Pitcrew); this is the way in for the apps whose token tables are compiled TypeScript.
 */
export async function repaintBars(page: Page, selector: string, o: BarRepaint): Promise<number> {
  return page.locator(`${selector} .pd-surface`).evaluateAll((surfaces, r: BarRepaint) => {
    let n = 0;
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const apply = (inst: any): void => {
      const model = inst.getModel();
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      const series = (inst.getOption().series as any[]).map((s, i) => {
        if (s.type !== 'bar') return {};
        n += 1;
        // The series' fill as drawn (its own colour, or the palette's), for the gap painted in it.
        const fill = model.getSeriesByIndex(i)?.getData().getVisual('style')?.fill;
        // A pattern (Failed's hatch) stays: it only adds surface-coloured stripes, so a control bar fails all the more.
        const style = { ...(r.gap === false ? { borderWidth: 0 } : {}), ...(r.color ? { color: r.color } : {}), ...(r.gapInFill && typeof fill === 'string' ? { borderColor: fill } : {}) };
        // eslint-disable-next-line @typescript-eslint/no-explicit-any
        const data = (s.data as any[]).map((d) => (d !== null && typeof d === 'object' && !Array.isArray(d) ? { ...d, itemStyle: { ...d.itemStyle, ...style, ...(r.gapInFill && d.itemStyle?.color ? { borderColor: d.itemStyle.color } : {}) } } : d));
        return { ...(r.gap === false ? { pdStackGap: false } : {}), ...(r.width ? { barWidth: r.width } : {}), ...(r.minHeight ? { barMinHeight: r.minHeight } : {}), itemStyle: style, data };
      });
      inst.__pdControlSet.call(inst, { series });
    };
    for (const surface of surfaces) {
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      const inst = (surface as any).pdEcharts;
      if (!inst) continue;
      // The control stays on: an app that sets its option again (Pitcrew's activity, as each runner's reply arrives) gets it re-applied
      // after its own draw, so a late refresh cannot turn a control green.
      if (!inst.__pdControlSet) {
        inst.__pdControlSet = inst.setOption;
        inst.setOption = function (option: unknown, opts?: unknown): void {
          inst.__pdControlSet.call(inst, option, opts);
          if (inst.__pdControl && !inst.__pdControlApplying) {
            inst.__pdControlApplying = true;
            try {
              inst.__pdControl(inst);
            } finally {
              inst.__pdControlApplying = false;
            }
          }
        };
      }
      inst.__pdControl = apply;
      inst.__pdControlApplying = true;
      try {
        apply(inst);
      } finally {
        inst.__pdControlApplying = false;
      }
    }
    return n;
  }, o);
}

/** The colour of the page under the first chart's drawing surface, at its top left corner: what a control's grey is measured from. */
export async function chartGround(page: Page, selector = 'pd-chart'): Promise<Rgb> {
  const px = await chartPixels(page, page.locator(`${selector} .pd-surface`).first());
  return [Number(px.data[0]), Number(px.data[1]), Number(px.data[2])];
}

/** The controls every app's drawn spec keeps (rule NEW-drawn-check-uses-layout): each must turn the check red. */
export const DRAWN_CONTROLS = ['no gap', 'gap in fill colour', '1.25:1 bars', '2:1 bars', '3 px bars', 'inflated tops'] as const;
export type DrawnControl = (typeof DRAWN_CONTROLS)[number];

/** The problem each control must raise on every chart it touches: what a control spec asserts per chart (never `some` chart). */
export function controlCue(control: DrawnControl): RegExp {
  switch (control) {
    case 'no gap':
    case 'gap in fill colour':
      return /touch with no gap drawn|touch without a gap/;
    case '3 px bars':
      return /px wide \(at least/;
    case 'inflated tops':
      return /drawn top is/;
    default:
      return /top edge is|its fill is/;
  }
}

/**
 * Applies `control` to the charts under `selector` through their live instances ({@link repaintBars}) and measures them again. A
 * colour control paints every bar a grey at that ratio to the chart's ground; the gap control takes the stack gap out.
 */
export async function controlProblems(page: Page, selector: string, control: DrawnControl, o: DrawnMarkOptions & ChartFilter = {}): Promise<DrawnChartsReport> {
  if (control === 'no gap') await repaintBars(page, selector, { gap: false });
  else if (control === 'gap in fill colour') await repaintBars(page, selector, { gapInFill: true });
  else if (control === '3 px bars') await repaintBars(page, selector, { width: 3 });
  else if (control === 'inflated tops') await repaintBars(page, selector, { minHeight: 10_000 });
  else await repaintBars(page, selector, { color: hex(greyAt(control === '1.25:1 bars' ? 1.25 : 2, await chartGround(page, selector))) });
  // The settle wait reads the DOM with querySelectorAll: every chart, since `selector` may use Playwright's own syntax (:has-text).
  await waitChartsSettled(page);
  return drawnChartProblems(page, selector, o);
}
