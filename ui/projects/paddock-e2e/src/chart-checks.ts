import type { Expect, Locator, Page, TestType } from '@playwright/test';
import { readdirSync } from 'node:fs';
import { basename, dirname } from 'node:path';
import { pinnedInstant, type PinnedClockSetting } from './pinned-clock.ts';

/**
 * How Paddock's charts are checked (user decision 318, the common practice of charting libraries): what can be read from the chart's
 * own layout is asserted from it, cheaply and exactly; what a chart looks like is a reviewed screenshot golden.
 *
 * - **Layout** ({@link layoutProblems}), read from ECharts' layout and the elements it drew through the instance pd-chart puts on its
 *   drawing surface (`.pd-surface`'s `pdEcharts`), per series and per grid: every bar the data holds is laid out; every bar is at least
 *   {@link MIN_BAR_PX} wide (user decision 272); every join of a stack is separated (the surface-coloured ring of a gapped segment, or
 *   1 px of space between two edged ones: decisions 267, 269, 279); every stack's top is within a device pixel of its value, the
 *   stack's sum through the axis (`convertToPixel`, rule NEW-stack-top-true); every segment of a stack shows the same sides (decision
 *   294); and every stack's edges are on whole device pixels (`crispStacks`). Colours are the token tests' (`npm run test:tokens`).
 * - **Fail closed**: whatever cannot be read is a failure, unless the user approved leaving it out; then it carries that decision as a
 *   typed {@link Exemption} and is listed, never counted as a pass.
 * - **Goldens** ({@link expectChartGoldens}): every chart, as Playwright's `toHaveScreenshot` at device pixel ratios 1 and 2, light
 *   and dark, against the reviewed picture beside the spec. A changed picture fails until a reviewer accepts the new golden (ER-23).
 *   Pictures hold no machine values (ER-46): mock data, the clock fixed at the pin (`Date.now` stands still, timers run), the pinned
 *   zone, the chart font loaded before the first draw, animation off.
 *
 * - **Status cues** ({@link pixelCue}, user decisions 328 and 344): every segment of a status series is read from the pixels it drew, not
 *   its option values: its cue (a tall look or a short shape), a surface row between it and its neighbour, and a shape or a 3:1 grey step
 *   that tells two neighbouring statuses apart.
 *
 * Six layout controls ({@link LAYOUT_CONTROLS}) change the live charts so the layout checks must fail, and two more where a view has what
 * they change ({@link OPT_IN_CONTROLS}).
 */

/** One bar segment as ECharts laid it out and drew it, in CSS pixels from the drawing surface's top left. */
export interface LaidBar {
  series: number;
  seriesName: string;
  /** The grid the bar's axes sit in: charts of several grids are checked per grid. */
  grid: number;
  /** The stack it belongs to, or null for a bar alone. */
  stack: string | null;
  /** Its data index. */
  index: number;
  /** The rectangle drawn (the drawn element's shape and the half of its border outside it), clipped to the plot. */
  x: number;
  y: number;
  width: number;
  height: number;
  /** The width of the series' border when it is the stack gap (`pdStackGap`), else 0. */
  border: number;
  /** The border this bar is drawn with (a short segment is drawn without its series' border). */
  drawnBorder: number;
  /** The height its value lays out to, in CSS pixels. */
  valueHeight: number;
  /** The top its value reaches: the stack's sum at its x, through `convertToPixel`, never the layout (a `barMinHeight` moves both). */
  valueY?: number;
  /** Its laid-out width before the plot clips it (user decision 272). */
  layoutWidth: number;
  /** The plot cut it: its outer side is the plot's, not a whole device pixel. */
  clipped?: boolean;
  /** The status it draws (`pdOutcome` of an outcome series, decision 328), or undefined for a series that is not a status. */
  outcome?: string;
  /**
   * A status segment's drawn pixels, one string per device row of its rectangle: `#` ink, `.` the chart surface (or nothing drawn).
   * Read from the canvas (decision 344), classified by {@link pixelCue}; a tall segment is sampled to its first, middle and last rows.
   */
  ink?: string[];
  /** The radius of each drawn corner (top left, top right, bottom right, bottom left), in device px: a rounded top is not a broken edge. */
  corners?: [number, number, number, number];
  /** The device row just under it, across its width, as {@link ink}: the surface row a stacked neighbour below must leave. */
  inkBelow?: string;
  /** The relative luminance of its ink (the mean of its ink pixels): two neighbouring statuses drawn alike differ by 3:1 in it. */
  grey?: number;
  /** How far its stack grew under and in it, in CSS px: short statuses raised to their least height (`pdRaised`, decision 344). */
  raised?: number;
}

/** A mark (reference line, event marker, band) as the chart draws it: decision 329 puts it beneath the data with no halo. */
export interface LaidMark {
  /** `markLine` or `markArea`, and the series it belongs to. */
  kind: string;
  series: string;
  /** Its z, against the lowest z of the chart's bar series. */
  z: number;
  barZ: number;
  /** The widest shadow blur on it or any of its items (a halo), 0 for none. */
  halo: number;
}

/** A chart's laid-out bars and how many bars its data holds. */
export interface ChartLayout {
  /** The chart's accessible name (`.pd-surface`'s aria-label). */
  name: string;
  dpr: number;
  bars: LaidBar[];
  /** Data items above zero in the chart's vertical bar series: what must be laid out. */
  expected: number;
  /** Bar series laid out vertically: what the layout checks read. */
  barSeries: number;
  /** Bar series laid out horizontally: not read (user decision 280), listed with that decision. */
  horizontal: number;
  /** The chart's reference lines and bands (decision 329). */
  marks?: LaidMark[];
  /** The first shown legend's drawn box, in CSS pixels (round 12: a wrapped legend must not lie over the plot). */
  legend?: Box;
  /** Every grid's plot area. */
  plots?: Box[];
  /** Every drawn axis label's box, with its text. */
  axisLabels?: (Box & { text: string })[];
}

/** A box in CSS pixels. */
export interface Box {
  x: number;
  y: number;
  width: number;
  height: number;
}

/**
 * The user decisions that approved leaving something out of the layout checks, each with what it covers. A check that cannot read
 * something and has no such decision fails (decision 318).
 */
export const EXEMPTIONS = {
  267: 'a stack too thin for the gap is told apart by its colours, not a gap (decisions 267 and 269)',
  269: 'a stack too thin for the gap is told apart by its colours, not a gap (decisions 267 and 269)',
  276: 'a segment below the stack minimum is drawn without its gap at its true height and read from the tooltip',
  280: 'a horizontal bar series is not read by the vertical layout checks',
  344: "a short status too small for any cue is raised to its least height, and its stack's top that much above its value",
  319: "Debrief's timeline histogram keeps a 2 px minimum segment and 2 px buckets",
} as const;
/** An approved exemption, by the number of the user decision that approved it. */
export type Exemption = keyof typeof EXEMPTIONS;

/** Something a layout check left out, with the decision that approved it. */
export interface Exempt {
  /** The chart and the bar or join, as in a problem. */
  what: string;
  decision: Exemption;
}

/** What the layout checks found in one chart or several. */
export interface LayoutReport {
  /** Bars read. */
  measured: number;
  /** Bars the data holds. */
  expected: number;
  /** One line per failing bar, join or stack, and a line when something could not be read without an approved exemption. */
  problems: string[];
  /** What was left out, each with its approving decision: listed, never a pass. */
  exempt: Exempt[];
  /** Joins wide and tall enough for the gap, so checked for it. */
  gapJoins: number;
  /** Stacks of two segments or more a device pixel tall: where the sides control must turn it red. */
  sideStacks: number;
  /** Marks read (decision 329): where the marks control must turn it red. */
  marks: number;
}

/**
 * A cue a segment is drawn with, read from its pixels ({@link pixelCue}): `solid` (all ink), `hatch` (diagonal stripes inside an edge),
 * `dotted` (a field of dots inside an edge), `hollow` (the surface inside an outline), or a row cut by the surface, centred on its bar:
 * `wide cuts` (fill 3, cut 2), `sparse cuts` (fill 2, cut 4), `fine cuts` (fill 1, cut 1), named by rhythm (the row is as tall as its segment). What a broken one draws: `blank` (nothing), `ragged sides` (a
 * row that starts or ends in a cut), `broken edge` (a pattern with no edge on a side), `unknown pattern`.
 */
export type DrawnCue = 'solid' | 'hatch' | 'dotted' | 'hollow' | 'wide cuts' | 'sparse cuts' | 'fine cuts' | 'blank' | 'ragged sides' | 'broken edge' | 'unknown pattern';

/** The cues each status may be drawn with, tall and short (decision 328): no two statuses share one. */
export const STATUS_CUES: Readonly<Record<string, readonly DrawnCue[]>> = {
  succeeded: ['solid'],
  failed: ['hatch', 'wide cuts'],
  cancelled: ['dotted', 'sparse cuts'],
  unknown: ['hollow', 'fine cuts'],
};

/**
 * The fill and cut of each cut row, in CSS pixels: a registered copy of `SHORT_RHYTHM` in @decryp7/paddock-ui/chart (`status-cues` in
 * docs/known-copies.toml), checked against it by the unit test.
 */
export const SHORT_RHYTHM = { wide: { fill: 3, cut: 2 }, sparse: { fill: 2, cut: 4 }, fine: { fill: 1, cut: 1 } } as const;

/**
 * The rows of a short status taller than one row, in CSS pixels (round 12 P2-3): ink rows of at least `fill`, `cut` of surface between
 * two. A registered copy of `SHORT_ROW_MIN_PX` and `SHORT_ROW_CUT_PX` in @decryp7/paddock-ui/chart (`status-cues`), checked by the unit test.
 */
export const SHORT_ROWS = { fill: 2, cut: 1 } as const;

/** The runs of one row of `#` and `.`, as [char, length]. */
function runsOf(row: string): [string, number][] {
  const out: [string, number][] = [];
  for (const ch of row) {
    const last = out[out.length - 1];
    if (last && last[0] === ch) last[1] += 1;
    else out.push([ch, 1]);
  }
  return out;
}

/**
 * The cue a segment drew, from its pixels: `rows` one string per device row of its rectangle, `#` ink and `.` surface (decision 344).
 * A row cut by the surface has every column all ink or all surface; it must start and end with ink, and its cuts (and the fills between
 * them) name its rhythm. A short status taller than one row is rows of that one row, {@link SHORT_ROWS} of surface between two, ink
 * first and last, no ink row tall enough to hold two (round 12 P2-3: one row as tall as its segment drew a comb). Anything else is read as an edge ring (whole rows and columns of ink at each side) around an inside: all
 * surface is a hollow; two neighbouring rows with surface that differ are a hatch, that match a field of dots. Pure.
 */
export function pixelCue(drawn: readonly string[], dpr: number, corners: readonly number[] = [0, 0, 0, 0]): DrawnCue {
  const h = drawn.length;
  const w = h ? drawn[0]!.length : 0;
  if (!h || !w) return 'blank';
  // A rounded corner is the bar's silhouette, not a broken edge: its square counts as ink.
  const [tl, tr, br, bl] = corners.map((c) => Math.min(Math.ceil(c), h, w));
  const rows = drawn.map((r, y) =>
    Array.from(r, (ch, x) => ((y < tl! && x < tl!) || (y < tr! && x >= w - tr!) || (y >= h - br! && x >= w - br!) || (y >= h - bl! && x < bl!) ? '#' : ch)).join(''),
  );
  const all = rows.join('');
  if (!all.includes('#')) return 'blank';
  if (!all.includes('.')) return 'solid';
  const column = (c: number) => rows.map((r) => r[c]).join('');
  const pattern = rows.find((r) => r.includes('#'))!;
  const blankRow = (r: string) => !r.includes('#');
  if (rows.every((r) => blankRow(r) || r === pattern)) {
    const bands = runsOf(rows.map((r) => (blankRow(r) ? '.' : '#')).join(''));
    if (bands[0]![0] === '.' || bands[bands.length - 1]![0] === '.') return 'ragged sides';
    const [f, c] = [Math.max(1, Math.round(SHORT_ROWS.fill * dpr)), Math.max(1, Math.round(SHORT_ROWS.cut * dpr))];
    if (!pattern.includes('.') || bands.some(([ch, n]) => (ch === '.' ? n !== c : n >= 2 * f + c))) return 'unknown pattern';
    const runs = runsOf(pattern);
    if (runs[0]![0] === '.' || runs[runs.length - 1]![0] === '.') return 'ragged sides';
    const cuts = runs.filter((r) => r[0] === '.').map((r) => r[1] / dpr);
    const fills = runs.slice(1, -1).filter((r) => r[0] === '#').map((r) => r[1] / dpr);
    const near = (v: number, want: number) => Math.abs(v - want) < 0.5 / dpr + 1e-9;
    for (const [rhythm, r] of Object.entries(SHORT_RHYTHM) as [keyof typeof SHORT_RHYTHM, { fill: number; cut: number }][])
      if (cuts.every((v) => near(v, r.cut)) && fills.every((v) => near(v, r.fill))) return `${rhythm} cuts`;
    return 'unknown pattern';
  }
  const inkRow = (r: number) => !rows[r]!.includes('.');
  const inkCol = (c: number) => !column(c).includes('.');
  let [top, bottom, left, right] = [0, 0, 0, 0];
  while (top < h && inkRow(top)) top += 1;
  while (bottom < h - top && inkRow(h - 1 - bottom)) bottom += 1;
  while (left < w && inkCol(left)) left += 1;
  while (right < w - left && inkCol(w - 1 - right)) right += 1;
  if (!top || !bottom || !left || !right) return 'broken edge';
  // The inside, less the rows a rounded corner reaches (an outline's inner arc lies there).
  const first = Math.max(top, tl!, tr!);
  const last = h - Math.max(bottom, br!, bl!);
  const inside = rows.slice(first, last).map((r) => r.slice(left, w - right));
  if (!inside.length) return 'unknown pattern';
  // A stroked outline's inner arc reaches past its radius's rows, by up to the outline's width: in those rows only, ink joined to the
  // inside's side and no wider than the radius is still the arc (the gallery's tall Unknown at ratio 2). It decides a hollow only.
  const radius = Math.max(tl!, tr!, br!, bl!);
  const arcRow = (y: number) => radius > 0 && (y < Math.max(tl!, tr!) + top || y >= h - Math.max(br!, bl!) - bottom);
  const edge = (r: string) => r.replace(new RegExp(`^#{1,${Math.max(radius, 1)}}`), (m) => '.'.repeat(m.length)).replace(new RegExp(`#{1,${Math.max(radius, 1)}}$`), (m) => '.'.repeat(m.length));
  if (inside.every((r, i) => !(arcRow(first + i) ? edge(r) : r).includes('#'))) return 'hollow';
  let [differ, match] = [false, false];
  for (let r = 1; r < inside.length; r += 1)
    if (inside[r]!.includes('.') && inside[r - 1]!.includes('.')) {
      if (inside[r] === inside[r - 1]) match = true;
      else differ = true;
    }
  return differ ? 'hatch' : match ? 'dotted' : 'unknown pattern';
}

export { GENERIC_FONT_FAMILIES } from './chart-fonts.ts';
import { drawnFontProblems, familyCoverage, installFontRecorder, readDrawnFonts, readFamilyFonts, readUsedFonts, usedFontProblems } from './chart-fonts.ts';

/** The contrast of two relative luminances (WCAG's formula). */
const contrast = (a: number, b: number) => (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);

/**
 * Whether a bar `widthPx` wide at `dpr` keeps the stack gap: 3 device pixels of fill inside a 1 px border on both sides. A registered
 * copy of `stackGapFits` in @decryp7/paddock-ui/chart (`stack-gap-fits` in docs/known-copies.toml), checked against it by the unit test.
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

/** The stack gap, in CSS pixels: a registered copy of `STACK_GAP_PX` in @decryp7/paddock-ui/chart. */
export const STACK_GAP_PX = 1;

const EPS = 1e-3;
const label = (b: LaidBar) => `${b.seriesName || `series ${b.series}`} #${b.index}${b.grid ? ` (grid ${b.grid})` : ''}`;
const onGrid = (v: number, dpr: number) => Math.abs(v * dpr - Math.round(v * dpr)) <= EPS;

/**
 * The layout problems of one chart (see the module comment). Pure: specs pass a layout. Bars alone are checked for their width and
 * their top; stacks for those and their joins, sides and whole-pixel edges.
 */
export function layoutProblems(layout: ChartLayout): LayoutReport {
  const { dpr, name } = layout;
  const out: LayoutReport = { measured: layout.bars.length, expected: layout.expected, problems: [], exempt: [], gapJoins: 0, sideStacks: 0, marks: 0 };
  // Status cues (decisions 328 and 344): every segment of a status series shows one of its status's cues, at any size, read from its pixels.
  const cues = new Map<LaidBar, DrawnCue>();
  for (const b of layout.bars) {
    if (!b.outcome) continue;
    const allowed = STATUS_CUES[b.outcome];
    const cue = b.ink ? pixelCue(b.ink, dpr, b.corners) : undefined;
    if (cue) cues.set(b, cue);
    if (!allowed) out.problems.push(`${name}: ${label(b)}: its status "${b.outcome}" has no cues declared (not measured)`);
    else if (!cue) out.problems.push(`${name}: ${label(b)}: a ${b.outcome} segment has no pixels read (not measured)`);
    else if (!allowed.includes(cue)) out.problems.push(`${name}: ${label(b)}: a ${b.outcome} segment is drawn ${cue}, not as ${allowed.join(' or ')} (decision 328: a status keeps its cue at any size)`);
  }
  // The legend (round 12): clear of every plot and every axis label. A legend that wraps onto a second line (the status keys of decision
  // 351 at a narrow width) must move the plot down, never lie over it.
  if (layout.legend) {
    const lg = layout.legend;
    const hit = (b: Box) => lg.x < b.x + b.width - EPS && b.x < lg.x + lg.width - EPS && lg.y < b.y + b.height - EPS && b.y < lg.y + lg.height - EPS;
    const at = (b: Box) => `${b.x.toFixed(1)},${b.y.toFixed(1)} ${b.width.toFixed(1)}x${b.height.toFixed(1)}`;
    for (const p of layout.plots ?? []) if (hit(p)) out.problems.push(`${name}: the legend overlaps the plot (legend ${at(lg)}, plot ${at(p)})`);
    for (const l of layout.axisLabels ?? []) if (hit(l)) out.problems.push(`${name}: the legend overlaps the axis label "${l.text}" (legend ${at(lg)}, label ${at(l)})`);
  }
  // Marks (decision 329): beneath the bars, and no halo.
  for (const m of layout.marks ?? []) {
    out.marks += 1;
    if (m.z >= m.barZ) out.problems.push(`${name}: a ${m.kind} of ${m.series} draws over the bars (z ${m.z}, bars ${m.barZ}; decision 329: beneath the data)`);
    if (m.halo > 0) out.problems.push(`${name}: a ${m.kind} of ${m.series} casts a halo (shadow blur ${m.halo}; decision 329: no halo over the data)`);
  }
  if (layout.horizontal > 0) out.exempt.push({ what: `${name}: ${layout.horizontal} horizontal bar series`, decision: 280 });
  if (layout.barSeries > 0 && layout.bars.length === 0) out.problems.push(`${name}: no bar could be read (not measured)`);
  if (layout.bars.length < layout.expected) out.problems.push(`${name}: ${layout.expected - layout.bars.length} of the ${layout.expected} bars the data holds were not laid out (not measured)`);
  // Stacks: segments of one stack at one data index and grid; a bar alone is a stack of one.
  const groups = new Map<string, LaidBar[]>();
  for (const b of layout.bars) {
    const key = b.stack === null ? `alone|${b.series}|${b.index}` : `${b.grid}|${b.stack}|${b.index}`;
    groups.set(key, [...(groups.get(key) ?? []), b]);
  }
  const ring = (b: LaidBar) => b.border > 0 && b.drawnBorder > 0;
  const short = (b: LaidBar) => !gapFitsTall(b.valueHeight, dpr, STACK_GAP_PX);
  for (const segs of groups.values()) {
    segs.sort((a, b) => b.y + b.height - (a.y + a.height)); // bottom first
    // The visible top: the highest segment at least a device pixel tall (a sliver above it draws nothing, as crispStacks has it).
    const tall = segs.filter((b) => b.height * dpr >= 1 - EPS);
    const top = tall[tall.length - 1] ?? segs[segs.length - 1]!;
    // Width (user decision 272).
    const laid = Math.max(...segs.map((b) => b.layoutWidth));
    if (laid < MIN_BAR_PX - EPS) out.problems.push(`${name}: ${label(top)}: it is ${laid.toFixed(1)} px wide (at least ${MIN_BAR_PX})`);
    // Top true to its value (rule NEW-stack-top-true): the first row it draws (inside a gapped top's surface ring) against the value.
    if (top.valueY === undefined || !Number.isFinite(top.valueY)) out.problems.push(`${name}: ${label(top)}: its value has no position on the axis (not measured)`);
    else {
      const drawnTop = top.y + (ring(top) ? top.drawnBorder : 0);
      // A stack lifted by short statuses raised to their least height (decision 344): that much above its value, listed.
      const raised = Math.max(0, ...segs.map((b) => b.raised ?? 0));
      if (raised > 0) out.exempt.push({ what: `${name}: ${label(top)}: raised ${raised.toFixed(2)} px`, decision: 344 });
      const off = Math.max(0, Math.abs(drawnTop - top.valueY) - (drawnTop < top.valueY ? raised : 0)) * dpr;
      if (off > 1 + EPS) out.problems.push(`${name}: ${label(top)}: its drawn top is ${(off / dpr).toFixed(1)} px from its value (at most 1 device pixel; drawn at ${drawnTop.toFixed(2)}, value at ${top.valueY.toFixed(2)})`);
    }
    if (segs.length < 2 || segs[0]!.stack === null) continue;
    // Joins (decisions 267, 269, 279): a gapped segment's ring is the gap; two segments without one keep 1 px of space.
    for (let k = 1; k < segs.length; k += 1) {
      const [lo, up] = [segs[k - 1]!, segs[k]!];
      const what = `${name}: ${label(up)} on ${label(lo)}`;
      if (!gapFits(laid, dpr)) {
        out.exempt.push({ what, decision: 269 });
        continue;
      }
      // Two statuses (decision 344): a surface row between them, read from the pixels, at any size; drawn alike, 3:1 apart in grey.
      if (lo.outcome && up.outcome) {
        out.gapJoins += 1;
        if (up.inkBelow === undefined) out.problems.push(`${what}: no row read between them (not measured)`);
        else if (up.inkBelow.split('').filter((c) => c === '.').length < 0.9 * up.inkBelow.length) out.problems.push(`${what}: no surface row between them (they touch with no gap drawn; decision 344)`);
        const [cl, cu] = [cues.get(lo), cues.get(up)];
        if (cl && cl === cu && lo.grey !== undefined && up.grey !== undefined && contrast(lo.grey, up.grey) < 3)
          out.problems.push(`${what}: they look alike: both ${cl}, ${contrast(lo.grey, up.grey).toFixed(2)}:1 in grey (decision 344: a shape or 3:1)`);
        continue;
      }
      if (short(lo) || short(up)) {
        out.exempt.push({ what, decision: 276 });
        continue;
      }
      out.gapJoins += 1;
      const space = lo.y - (up.y + up.height);
      if (!ring(lo) && !ring(up) && space < STACK_GAP_PX - EPS) out.problems.push(`${what}: they touch with no gap drawn (${Math.max(0, space).toFixed(2)} px apart, no surface ring)`);
    }
    // Sides (decision 294): every segment shows the same columns, a gapped one inside its ring, an edged or short one at its edge.
    const shown = tall.map((b) => [b.x + (ring(b) ? b.drawnBorder : 0), b.x + b.width - (ring(b) ? b.drawnBorder : 0)] as const);
    if (shown.length > 1) out.sideStacks += 1;
    const [ls, rs] = [shown.map((v) => v[0]), shown.map((v) => v[1])];
    if (shown.length > 1 && (Math.max(...ls) - Math.min(...ls) > EPS || Math.max(...rs) - Math.min(...rs) > EPS))
      out.problems.push(`${name}: ${label(top)}: its segments' sides differ (${tall.map((b, n) => `${b.seriesName || b.series} ${shown[n]![0].toFixed(2)}-${shown[n]![1].toFixed(2)}`).join(', ')})`);
    // Whole device pixels (crispStacks, decision 279 and the review of ea05e5867): every edge of every segment, the plot's cut aside.
    for (const b of tall) {
      const edges = [b.y, b.y + b.height, ...(b.clipped ? [] : [b.x, b.x + b.width])];
      if (!edges.every((v) => onGrid(v, dpr))) out.problems.push(`${name}: ${label(b)}: an edge is off the device pixel grid (${edges.map((v) => (v * dpr).toFixed(2)).join(', ')} device px)`);
    }
  }
  return out;
}

/**
 * The layout of the chart in `host` (a `pd-chart`, or anything that holds one), read through the ECharts instance pd-chart puts on its
 * drawing surface: every vertical bar series' laid-out and drawn bars, per series and per grid, and how many bars the data holds.
 */
export async function chartLayout(host: Locator): Promise<ChartLayout> {
  const layout = await host.locator('.pd-surface').first().evaluate(async (surface) => {
    // The ECharts model is walked untyped here: it is ECharts' own API, read in the page.
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const inst = (surface as any).pdEcharts;
    if (!inst) throw new Error('chart check: no pdEcharts on .pd-surface (pd-chart has not drawn yet)');
    const model = inst.getModel();
    const bars: LaidBar[] = [];
    let [expected, horizontal, barSeries] = [0, 0, 0];
    const dpr = window.devicePixelRatio || 1;
    // The drawn pixels of status segments (decision 344), read from the chart's canvas: ink, or the surface (the colour cuts are drawn
    // in, or nothing drawn). The surface is a status series' own cut colour (`pdShort.surface`), else the chart's surface token.
    // The canvas renderer's own canvas; the SVG renderer's drawing (Pitcrew) rasterised by the browser at the device pixel ratio, in the
    // same coordinates.
    let canvas = surface.querySelector('canvas');
    if (!canvas) {
      const svg = surface.querySelector('svg');
      if (svg) {
        const box = svg.getBoundingClientRect();
        const img = new Image();
        img.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(new XMLSerializer().serializeToString(svg))}`;
        await img.decode().catch(() => undefined);
        canvas = document.createElement('canvas');
        canvas.width = Math.round(box.width * dpr);
        canvas.height = Math.round(box.height * dpr);
        const c2 = canvas.getContext('2d');
        c2?.scale(dpr, dpr);
        if (img.complete && img.naturalWidth > 0) c2?.drawImage(img, 0, 0, box.width, box.height);
        else canvas = null;
      }
    }
    const ctx = canvas?.getContext('2d', { willReadFrequently: true }) ?? null;
    const rgbOf = (css: string): [number, number, number] | null => {
      const probe = document.createElement('canvas').getContext('2d');
      if (!probe || !css) return null;
      probe.fillStyle = css;
      probe.fillRect(0, 0, 1, 1);
      const d = probe.getImageData(0, 0, 1, 1).data;
      return [d[0]!, d[1]!, d[2]!];
    };
    let surfaceRgb: [number, number, number] | null = null;
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    model.eachSeries((s: any) => {
      surfaceRgb ??= rgbOf(String(s.get(['itemStyle', 'pdShort'])?.surface ?? ''));
    });
    surfaceRgb ??= rgbOf(getComputedStyle(surface).getPropertyValue('--pd-surface-1').trim());
    const lum = (c: number) => (c / 255 <= 0.04045 ? c / 255 / 12.92 : ((c / 255 + 0.055) / 1.055) ** 2.4);
    /** One device row, `#` ink or `.` surface, and the ink's colour sums, of the canvas from (`x0`, `y`) `w` px long. */
    const rowAt = (x0: number, y: number, w: number, sum?: number[]): string | undefined => {
      if (!ctx || !canvas || y < 0 || y >= canvas.height || w <= 0) return undefined;
      const d = ctx.getImageData(x0, y, w, 1).data;
      let row = '';
      for (let p = 0; p < w; p += 1) {
        const [r, g, b, a] = [d[4 * p]!, d[4 * p + 1]!, d[4 * p + 2]!, d[4 * p + 3]!];
        const bare = a < 128 || (!!surfaceRgb && Math.max(Math.abs(r - surfaceRgb[0]), Math.abs(g - surfaceRgb[1]), Math.abs(b - surfaceRgb[2])) <= 24);
        row += bare ? '.' : '#';
        if (!bare && sum) {
          sum[0]! += r;
          sum[1]! += g;
          sum[2]! += b;
          sum[3]! += 1;
        }
      }
      return row;
    };
    /** A segment's pixels: its rows (a tall one sampled to its first, middle and last 16), the row under it and its ink's luminance. */
    const pixelsOf = (x: number, y: number, w: number, h: number) => {
      const [X, Y, W, H] = [Math.round(x * dpr), Math.round(y * dpr), Math.round(w * dpr), Math.round(h * dpr)];
      const pick = H > 48 ? [...Array.from({ length: 16 }, (_, k) => k), ...Array.from({ length: 16 }, (_, k) => Math.floor(H / 2) - 8 + k), ...Array.from({ length: 16 }, (_, k) => H - 16 + k)] : Array.from({ length: H }, (_, k) => k);
      const sum = [0, 0, 0, 0];
      const ink = pick.map((k) => rowAt(X, Y + k, W, sum));
      if (ink.some((r) => r === undefined)) return {};
      const grey = sum[3]! ? 0.2126 * lum(sum[0]! / sum[3]!) + 0.7152 * lum(sum[1]! / sum[3]!) + 0.0722 * lum(sum[2]! / sum[3]!) : undefined;
      return { ink: ink as string[], inkBelow: rowAt(X, Y + H, W), grey };
    };
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    model.eachSeries((s: any, i: number) => {
      if (s.subType !== 'bar') return;
      const data = s.getData();
      const base = s.getBaseAxis?.();
      if (base && base.dim !== 'x') {
        horizontal += 1;
        return;
      }
      barSeries += 1;
      const grid = s.getReferringComponents('xAxis', { useDefault: true }).models[0]?.get('gridIndex') ?? 0;
      const valueDim = data.mapDimension('y');
      const stack = s.get('stack') ?? null;
      // ECharts clips a bar to its grid's plot: a bar at either end of a time axis is drawn in part, or not at all.
      const area = s.coordinateSystem?.getArea?.() as { x: number; y: number; width: number; height: number } | undefined;
      const gapBorder = s.get('pdStackGap') && s.get(['itemStyle', 'borderColor']) ? Number(s.get(['itemStyle', 'borderWidth'])) || 0 : 0;
      const outcome = s.get(['itemStyle', 'pdOutcome']) as string | undefined;
      for (let k = 0; k < data.count(); k += 1) {
        const v = Number(data.get(valueDim, k));
        if (Number.isFinite(v) && v > 0) expected += 1;
        const l = data.getItemLayout(k);
        if (!l || !Number.isFinite(l.height) || l.height === 0) continue;
        const el = data.getItemGraphicEl(k);
        const style = el?.style ?? {};
        const drawnBorder = style.stroke && style.stroke !== 'none' ? Number(style.lineWidth) || 0 : 0;
        const sumDim = data.getCalculationInfo?.('stackResultDimension');
        const sum = Number(sumDim ? data.get(sumDim, k) : v);
        const valueY = Number(inst.convertToPixel({ seriesIndex: i }, [data.get(data.mapDimension('x'), k), sum])?.[1]);
        // The rectangle drawn: the element's shape and the half of its border ECharts insets it by (BarView: min(border, |w|, |h|) / 2).
        const sh = el?.shape;
        // Not drawn (no shape, or an element zrender skips): counted against `expected`.
        if (!sh || el.ignore || el.invisible || ![sh.x, sh.width, sh.y, sh.height].every(Number.isFinite)) continue;
        const inset = Math.min(drawnBorder, Math.abs(l.width), Math.abs(l.height)) / 2;
        const x0 = Math.min(sh.x, sh.x + sh.width) - inset;
        const w0 = Math.abs(sh.width) + 2 * inset;
        const [x, right] = area ? [Math.max(x0, area.x), Math.min(x0 + w0, area.x + area.width)] : [x0, x0 + w0];
        if (right - x <= 0) {
          // Outside the plot: not a bar to read only when its x is outside the axis range the app set (round 9, P2-6: a time-axis bug
          // that moved bars out of the plot was read as "not drawn" and passed). A bar whose x is inside the range and is not drawn is
          // counted against `expected`.
          const xv = Number(data.get(data.mapDimension('x'), k));
          const ext = base?.scale?.getExtent?.() as [number, number] | undefined;
          // An axis range that cannot be read leaves it counted (not measured, round 10 P3-9: it was taken as outside).
          const outside = !!ext && Number.isFinite(xv) && (xv < ext[0] || xv > ext[1]);
          if (outside && Number.isFinite(v) && v > 0) expected -= 1;
          continue;
        }
        const [by, bh] = [Math.min(sh.y, sh.y + sh.height) - inset, Math.abs(sh.height) + 2 * inset];
        bars.push({
          series: i,
          seriesName: String(s.name ?? ''),
          grid,
          stack,
          index: k,
          x,
          y: by,
          width: right - x,
          height: bh,
          border: gapBorder,
          drawnBorder,
          valueHeight: Math.abs(l.height),
          valueY: Number.isFinite(valueY) ? valueY : undefined,
          layoutWidth: Math.abs(l.width),
          clipped: x !== x0 || right !== x0 + w0,
          outcome: outcome ?? undefined,
          raised: Number(el.pdRaised) || undefined,
          corners: ((r: unknown) => (Array.isArray(r) ? [0, 1, 2, 3].map((n) => (Number(r[n]) || 0) * dpr) : [0, 0, 0, 0].map(() => (Number(r) || 0) * dpr)))(sh.r) as [number, number, number, number],
          // Inside a surface ring (a gapped segment's border is the gap, not its look).
          ...(outcome ? (gapBorder > 0 && drawnBorder > 0 ? pixelsOf(x + drawnBorder, by + drawnBorder, right - x - 2 * drawnBorder, bh - 2 * drawnBorder) : pixelsOf(x, by, right - x, bh)) : {}),
        });
      }
    });
    // Marks (decision 329): every series' markLine and markArea as the chart holds them (its option, ECharts' defaults filled in).
    const marks: LaidMark[] = [];
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const opt = inst.getOption() as { series?: any[] };
    const barZ = Math.min(...(opt.series ?? []).filter((x) => x?.type === 'bar').map((x) => (typeof x.z === 'number' ? x.z : 2)), Number.POSITIVE_INFINITY);
    for (const sr of opt.series ?? [])
      for (const kind of ['markLine', 'markArea']) {
        const m = sr?.[kind];
        if (!m || !Array.isArray(m.data) || m.data.length === 0 || !Number.isFinite(barZ)) continue;
        // eslint-disable-next-line @typescript-eslint/no-explicit-any
        const blur = (st: any) => Number(st?.shadowBlur) || 0;
        // eslint-disable-next-line @typescript-eslint/no-explicit-any
        const items = (m.data as any[]).flat();
        const halo = Math.max(blur(m.lineStyle), blur(m.itemStyle), ...items.map((d) => Math.max(blur(d?.lineStyle), blur(d?.itemStyle))));
        // ECharts' default z of a mark line and a mark area (MarkLineModel, MarkAreaModel): above the series.
        marks.push({ kind, series: String(sr.name ?? ''), z: typeof m.z === 'number' ? m.z : 5, barZ, halo });
      }
    // The legend, the plots and the axis labels as drawn (round 12), in CSS pixels: each element's box through its whole transform.
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const boxOf = (el: any): Box | null => {
      const r = el?.getBoundingRect?.()?.clone?.();
      if (!r) return null;
      const m = el.getComputedTransform?.();
      if (m) r.applyTransform(m);
      return [r.x, r.y, r.width, r.height].every(Number.isFinite) ? { x: r.x, y: r.y, width: r.width, height: r.height } : null;
    };
    let legend: Box | undefined;
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    model.eachComponent('legend', (lm: any) => {
      if (legend || lm.get('show') === false) return;
      const b = boxOf(inst.getViewOfComponentModel(lm)?.group);
      if (b && b.width > 0 && b.height > 0) legend = b;
    });
    const plots: Box[] = [];
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    model.eachComponent('grid', (gm: any) => {
      const a = gm.coordinateSystem?.getRect?.();
      if (a) plots.push({ x: a.x, y: a.y, width: a.width, height: a.height });
    });
    const axisLabels: (Box & { text: string })[] = [];
    for (const comp of ['xAxis', 'yAxis'])
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      model.eachComponent(comp, (am: any) => {
        // eslint-disable-next-line @typescript-eslint/no-explicit-any
        inst.getViewOfComponentModel(am)?.group?.traverse((el: any) => {
          const text = String(el?.style?.text ?? '');
          if (el.type !== 'text' || el.ignore || el.invisible || !text) return;
          const b = boxOf(el);
          if (b && b.width > 0 && b.height > 0) axisLabels.push({ ...b, text });
        });
      });
    return { name: surface.getAttribute('aria-label') ?? '', dpr, bars, expected, barSeries, horizontal, marks, legend, plots, axisLabels };
  });
  return layout;
}

/**
 * The options of the settle wait's `page.waitForFunction`, stated in full (user decision 355; register: chart-check-options.json): read
 * on every frame, and a hang detector of 15 s, not a speed limit (ER-12).
 */
export const SETTLE_WAIT_OPTIONS = { polling: 'raf' as const, timeout: 15_000 };

/**
 * Waits until every chart under `selector` that has drawn has stopped changing (its canvas pixels or its svg markup the same for
 * twelve frames), so a check reads the settled drawing, never a frame of an animation. Ends at {@link SETTLE_WAIT_OPTIONS}' timeout
 * with an error.
 */
export async function waitChartsSettled(page: Page, selector = 'pd-chart'): Promise<void> {
  await page.evaluate(() => {
    (window as unknown as { __pdSettle?: { sig: string; same: number; looks: number } }).__pdSettle = { sig: '', same: 0, looks: 0 };
  });
  await page.waitForFunction(
    (sel) => {
      const hosts = [...document.querySelectorAll(sel)];
      if (hosts.length === 0) return false;
      // An SVG chart's patterns (the status hatches and dots) are <image> elements with data URLs that load after the markup is in place,
      // so under load the markup can stay the same for the whole settle while a pattern is not yet drawn (round 12: a Pitcrew golden was
      // written with its Failed hatch missing). Each picture is decoded once; until all are, and every <image> has its size, the chart
      // has not settled.
      const st = window as unknown as { __pdDecoded?: Map<string, boolean> };
      const decoded = (st.__pdDecoded ??= new Map());
      let pending = false;
      for (const im of hosts.flatMap((h) => [...h.querySelectorAll('svg image')])) {
        const href = im.getAttribute('href') ?? im.getAttributeNS('http://www.w3.org/1999/xlink', 'href') ?? '';
        if (!href) continue;
        if (!decoded.has(href)) {
          decoded.set(href, false);
          const img = new Image();
          img.src = href;
          // A picture that cannot be decoded is not waited for: the golden comparison then shows what the browser drew.
          void img.decode().then(
            () => decoded.set(href, true),
            () => decoded.set(href, true),
          );
        }
        if (!decoded.get(href)) pending = true;
        // zrender gives a pattern's <image> its size only when its own copy of the picture has loaded (svg/graphic.js): until then the
        // pattern draws nothing.
        if (!(Number(im.getAttribute('width')) > 0 && Number(im.getAttribute('height')) > 0)) pending = true;
      }
      // A cheap signature that sees colour as well as shape: each canvas drawn down to 96 x 48 and summed, each SVG's markup hashed.
      const small = Object.assign(document.createElement('canvas'), { width: 96, height: 48 });
      const sctx = small.getContext('2d', { willReadFrequently: true });
      const sig = hosts
        .map((h) => {
          const cv = h.querySelector('canvas');
          // A pd-chart that has not drawn has not settled, however quiet it is: its library may still be loading (an app may load ECharts
          // on demand, decision 416) or its instance may exist with no option applied yet (a blank canvas, an unchanged signature). The
          // surface carries the instance (`pdEcharts`, set when it is created); `getOption()` is empty until the first option is applied.
          const surface = h.querySelector('.pd-surface');
          if (surface && !surface.hasAttribute('hidden')) {
            const inst = (surface as unknown as { pdEcharts?: { getOption?: () => unknown } }).pdEcharts;
            if (!inst || !inst.getOption?.()) pending = true;
          }
          // A chart not shown (a closed tab) has a canvas of no size: drawing it throws, and it has nothing to settle.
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
      const w = window as unknown as { __pdSettle: { sig: string; same: number; looks: number } };
      // `looks` counts the evaluations of this wait (its own progress, read by the positive control of the wait).
      w.__pdSettle.looks += 1;
      w.__pdSettle.same = !pending && w.__pdSettle.sig === sig ? w.__pdSettle.same + 1 : 0;
      w.__pdSettle.sig = sig;
      return w.__pdSettle.same >= 12;
    },
    selector,
    SETTLE_WAIT_OPTIONS,
  );
}

/** The layout checks over several charts: what {@link layoutProblems} reports, summed, and the charts it read and left out. */
export interface ChartsReport extends LayoutReport {
  /** The names of the bar charts read, in page order. */
  charts: string[];
  /** Per chart, the joins checked for the gap: where the gap control must turn it red (a chart with none has no gap to take out). */
  gapJoinsByChart: Record<string, number>;
  /** Per chart, its stacks of two segments or more: where the sides controls must turn it red. */
  sideStacksByChart: Record<string, number>;
  /** Per chart, its marks: where the marks control must turn it red. */
  marksByChart: Record<string, number>;
  /** Per chart, its status segments: where the status cue control must turn it red. */
  statusBarsByChart: Record<string, number>;
  /** The charts with no vertical bar series (lines, areas, donuts): checked by their goldens only. */
  skipped: string[];
}

/** Which charts a check reads, by the accessible name of their drawing surface. */
export interface ChartFilter {
  include?: RegExp;
  /** Leave out the charts whose name matches (with a reason in the caller's comment). */
  exclude?: RegExp;
}

/** The shown drawing surfaces under `selector`, with their accessible names (a closed panel's chart, of no size, is not shown). */
async function shownSurfaces(page: Page, selector: string, o: ChartFilter): Promise<{ host: Locator; surface: Locator; name: string }[]> {
  const hosts = page.locator(selector);
  const out: { host: Locator; surface: Locator; name: string }[] = [];
  for (let i = 0; i < (await hosts.count()); i += 1) {
    const host = hosts.nth(i);
    if (!(await host.isVisible())) continue;
    // pd-chart's drawing surface, or the canvas of a chart drawn without ECharts that names itself (Debrief's flame graph).
    const surface = host.locator('.pd-surface, [data-drawn-layout]').first();
    if ((await surface.count()) === 0) continue;
    const name = (await surface.getAttribute('aria-label')) ?? (await surface.getAttribute('data-drawn-layout')) ?? `chart ${i}`;
    if ((o.include && !o.include.test(name)) || o.exclude?.test(name)) continue;
    const box = await surface.boundingBox();
    if (!box || box.width < 1 || box.height < 1) continue;
    out.push({ host, surface, name });
  }
  return out;
}

/** The layout problems of every shown bar chart under `selector` (pd-chart hosts), each prefixed with the chart's name. */
export async function chartLayoutProblems(page: Page, selector = 'pd-chart', o: ChartFilter = {}): Promise<ChartsReport> {
  const out: ChartsReport = { measured: 0, expected: 0, problems: [], exempt: [], gapJoins: 0, sideStacks: 0, marks: 0, charts: [], gapJoinsByChart: {}, sideStacksByChart: {}, marksByChart: {}, statusBarsByChart: {}, skipped: [] };
  for (const { host, surface, name } of await shownSurfaces(page, selector, o)) {
    await surface.scrollIntoViewIfNeeded();
    const layout = await chartLayout(host);
    if (layout.barSeries === 0) {
      out.skipped.push(`${name} (${layout.horizontal > 0 ? 'horizontal bars' : 'no bars'})`);
      if (layout.horizontal > 0) out.exempt.push({ what: `${name}: ${layout.horizontal} horizontal bar series`, decision: 280 });
      continue;
    }
    const r = layoutProblems(layout);
    out.charts.push(name);
    out.measured += r.measured;
    out.expected += r.expected;
    out.problems.push(...r.problems);
    out.exempt.push(...r.exempt);
    out.gapJoins += r.gapJoins;
    out.gapJoinsByChart[name] = r.gapJoins;
    out.sideStacks += r.sideStacks;
    out.sideStacksByChart[name] = r.sideStacks;
    out.marks += r.marks;
    out.marksByChart[name] = r.marks;
    out.statusBarsByChart[name] = layout.bars.filter((b) => b.outcome && b.outcome !== 'succeeded').length;
  }
  return out;
}

/**
 * The layout controls (decision 318; round 9, P1-4: one per check): each changes the live charts so one check must turn red. The first
 * six every view with stacks keeps; `marks above` and `status cues lost` a view keeps where it draws marks or status series.
 */
export const LAYOUT_CONTROLS = ['no gap', '3 px bars', 'inflated tops', 'sides off the grid', 'one segment narrower', 'one bar hidden'] as const;
/** The controls a view keeps only where it has what they change (decisions 328 and 329). */
export const OPT_IN_CONTROLS = ['marks above', 'status cues lost'] as const;
export type LayoutControl = (typeof LAYOUT_CONTROLS)[number] | (typeof OPT_IN_CONTROLS)[number];

/** The problem each control must raise on every chart it touches: what a control spec asserts per chart (never `some` chart). */
export function controlCue(control: LayoutControl): RegExp {
  switch (control) {
    case 'no gap':
      return /touch with no gap drawn/;
    case '3 px bars':
      return /px wide \(at least/;
    case 'inflated tops':
      return /drawn top is/;
    case 'sides off the grid':
      return /off the device pixel grid/;
    case 'one segment narrower':
      return /sides differ/;
    case 'one bar hidden':
      return /were not laid out/;
    case 'marks above':
      return /draws over the bars|casts a halo/;
    case 'status cues lost':
      return /keeps its cue at any size/;
  }
}

/** The charts a control can change, by what the layout read of each (a control with nothing to change would pass vacuously). */
export function controlReaches(control: LayoutControl, r: ChartsReport): string[] {
  const by = (m: Record<string, number>) => r.charts.filter((n) => (m[n] ?? 0) > 0);
  switch (control) {
    case 'no gap':
      return by(r.gapJoinsByChart);
    case 'sides off the grid':
    case 'one segment narrower':
      return by(r.sideStacksByChart);
    case 'marks above':
      return by(r.marksByChart);
    case 'status cues lost':
      return by(r.statusBarsByChart);
    default:
      return r.charts;
  }
}

/**
 * A control: changes the bar series of every chart under `selector` through its live ECharts instance. The option controls (no gap,
 * every bar 3 px wide, every bar raised by `barMinHeight`, marks above the bars with a halo, the status cues taken off) are re-applied
 * after the app sets its option again, so a late refresh cannot turn them green. The shape controls (every stacked segment half a
 * device pixel to the right, the top segment of each stack a device pixel narrower, the first bar not drawn) move the drawn
 * elements as `crispStacks` does and stop pd-chart's crisping (its `finished` handler), so nothing puts them back.
 */
export async function applyControl(page: Page, selector: string, control: LayoutControl): Promise<number> {
  return page.locator(`${selector} .pd-surface`).evaluateAll((surfaces, c: LayoutControl) => {
    let n = 0;
    const dpr = window.devicePixelRatio || 1;
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const shapes = (inst: any): void => {
      inst.off('finished');
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      const stacks = new Map<string, any[]>();
      let hidden = false;
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      inst.getModel().eachSeries((s: any) => {
        if (s.subType !== 'bar') return;
        const data = s.getData();
        for (let k = 0; k < data.count(); k += 1) {
          const el = data.getItemGraphicEl(k);
          if (!el?.shape || !el.setShape || !(Math.abs(el.shape.height) * dpr >= 1)) continue;
          if (c === 'one bar hidden' && !hidden) {
            el.ignore = true;
            hidden = true;
            n += 1;
          }
          if (!s.get('stack')) continue;
          if (c === 'sides off the grid') {
            el.setShape({ x: el.shape.x + 0.5 / dpr });
            n += 1;
          }
          const key = `${s.get('stack')}|${Math.round(data.getItemLayout(k)?.x ?? 0)}`;
          stacks.set(key, [...(stacks.get(key) ?? []), el]);
        }
      });
      if (c === 'one segment narrower')
        for (const els of stacks.values()) {
          if (els.length < 2) continue;
          // The topmost segment (the smallest y), a device pixel narrower on its right.
          const top = els.reduce((a, b) => (Math.min(b.shape.y, b.shape.y + b.shape.height) < Math.min(a.shape.y, a.shape.y + a.shape.height) ? b : a));
          top.setShape({ width: top.shape.width - 1 / dpr });
          n += 1;
        }
      inst.getZr().refresh();
    };
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const apply = (inst: any): void => {
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      const series = (inst.getOption().series as any[]).map((s) => {
        if (s.type !== 'bar') return {};
        if (c === 'marks above') {
          if (!s.markLine && !s.markArea) return {};
          n += 1;
          const halo = { shadowBlur: 4, shadowColor: '#ffffff' };
          return { ...(s.markLine ? { markLine: { z: 10, lineStyle: halo } } : {}), ...(s.markArea ? { markArea: { z: 10, itemStyle: halo } } : {}) };
        }
        if (c === 'status cues lost') {
          const short = s.itemStyle?.pdShort;
          if (!s.itemStyle?.pdOutcome || s.itemStyle.pdOutcome === 'succeeded' || !short?.fill) return {};
          n += 1;
          // The plain fill, and no row for crispStacks to draw (its pass is stopped too).
          inst.off('finished');
          const plain = { color: short.fill, borderWidth: 0, decal: { symbol: 'rect', color: short.fill }, pdShortDraw: null };
          // eslint-disable-next-line @typescript-eslint/no-explicit-any
          const data = (s.data as any[]).map((d) => (d !== null && typeof d === 'object' && !Array.isArray(d) ? { ...d, itemStyle: { ...d.itemStyle, ...plain } } : d));
          return { itemStyle: plain, data };
        }
        n += 1;
        if (c === 'no gap') {
          // No gap mechanism at all: the rings and crispStacks' 1 px between edged segments (pd-chart's `finished` handler) both go.
          inst.off('finished');
          // eslint-disable-next-line @typescript-eslint/no-explicit-any
          const data = (s.data as any[]).map((d) => (d !== null && typeof d === 'object' && !Array.isArray(d) ? { ...d, itemStyle: { ...d.itemStyle, borderWidth: 0 } } : d));
          return { pdStackGap: false, itemStyle: { borderWidth: 0 }, data };
        }
        return c === '3 px bars' ? { barWidth: 3 } : { barMinHeight: 10_000 };
      });
      inst.__pdControlSet.call(inst, { series });
    };
    const shaped = c === 'sides off the grid' || c === 'one segment narrower' || c === 'one bar hidden';
    for (const surface of surfaces) {
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      const inst = (surface as any).pdEcharts;
      if (!inst) continue;
      if (shaped) {
        shapes(inst);
        continue;
      }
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
  }, control);
}

/** Applies `control` to the charts under `selector` ({@link applyControl}) and reads their layout again. */
export async function controlProblems(page: Page, selector: string, control: LayoutControl, o: ChartFilter = {}): Promise<ChartsReport> {
  await applyControl(page, selector, control);
  await waitChartsSettled(page);
  return chartLayoutProblems(page, selector, o);
}

/**
 * Where goldens are compared (user decision 327: one reviewed set per OS, as Playwright keeps them): the Linux set in CI's pinned image
 * (the CI Linux runner), the macOS set on the development Mac outside CI; Chromium only (round 9, P2-9: the specs' WebKit projects have
 * no set). Elsewhere the golden test is skipped with this reason, reported as skipped, never as a pass (round 9, P1-3; ER-33).
 * `PADDOCK_CHART_GOLDENS=1` forces it on, `=0` off.
 */
export function goldensSkipReason(
  browserName: string,
  platform: string = process.platform,
  env: Record<string, string | undefined> = process.env,
  kept: readonly GoldenPlatform[] = GOLDEN_PLATFORMS,
): string | null {
  const forced = env['PADDOCK_CHART_GOLDENS'];
  if (forced === '1') return null;
  if (forced === '0') return 'PADDOCK_CHART_GOLDENS=0';
  if (browserName !== 'chromium') return `the chart goldens are Chromium pictures; this is ${browserName} (round 9, P2-9)`;
  if ((platform === 'linux' || platform === 'darwin') && !kept.includes(platform)) return `no reviewed ${platform} set is kept for these charts yet (decision 327; the suite's \`goldens\`)`;
  if (platform === 'linux') return env['CI'] ? null : 'the Linux chart goldens are the CI image\'s pictures, compared in CI (decision 327)';
  if (platform === 'darwin') return env['CI'] ? 'the macOS chart goldens are compared on the development Mac; CI compares the Linux set (decision 327)' : null;
  return `no chart goldens are kept for ${platform} (decision 327: Linux in CI, macOS on the development Mac)`;
}

/** The OSes a reviewed golden set is kept for (user decision 327). */
export type GoldenPlatform = 'darwin' | 'linux';
export const GOLDEN_PLATFORMS: readonly GoldenPlatform[] = ['darwin', 'linux'];

/**
 * The goldens kept on disk for `prefix`, by file name, beside the spec: what a golden test compares against the charts it showed
 * (round 9, P2-7: a chart that stopped rendering left its golden unread, and a count floor passed).
 */
export function keptGoldens(dir: string, prefix: string, suffix: string): string[] {
  try {
    return readdirSync(dir)
      .filter((f) => f.startsWith(`${prefix}-`) && f.endsWith(suffix))
      .sort();
  } catch {
    return [];
  }
}

/** A golden's file-name part from a chart's accessible name: lower case, words joined by `-`, at most 60 characters. */
export function goldenSlug(name: string): string {
  return name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '').slice(0, 60).replace(/-$/, '') || 'chart';
}

/**
 * The options of every golden comparison (`toHaveScreenshot`), stated in full: none is left to Playwright's default or a config's (user
 * decision 355; register: chart-check-options.json, which its test reads against Playwright's own option list).
 * - `threshold` 0 and no pixel allowed: each OS has its own reviewed set (decision 327), so the pictures are exact. Playwright's default
 *   colour threshold (0.2 in YIQ) passed every Cancelled pixel repainted in Succeeded's grey and every grid line taken out (round 12
 *   P1-1). Not settable through Playwright: pixelmatch still skips a pixel it judges anti-aliased (`includeAA` false); the negative
 *   controls in chart-check-options.test.ts measure what it sees (one status recoloured by one grey step, one label moved a pixel).
 * - `timeout`: Playwright's default (the configs' expect timeout, 5 s), a hang detector for its wait for two equal screenshots (ER-12).
 */
export const GOLDEN_SCREENSHOT_OPTIONS = {
  animations: 'disabled' as const,
  caret: 'hide' as const,
  scale: 'device' as const,
  omitBackground: false,
  mask: [] as Locator[],
  maskColor: '#FF00FF',
  stylePath: [] as string[],
  threshold: 0,
  maxDiffPixels: 0,
  maxDiffPixelRatio: 0,
  timeout: 5_000,
};

/**
 * Every shown chart under `selector` against its reviewed golden (`toHaveScreenshot` of its drawing surface, at the page's device
 * pixel ratio), named `<prefix>-<chart>`. Returns the names compared, so a spec can assert it saw every chart it means to.
 */
export async function expectChartGoldens(page: Page, expect: Expect, prefix: string, selector = 'pd-chart', o: ChartFilter = {}): Promise<string[]> {
  // No hover state in a golden: the pointer off every chart.
  await page.mouse.move(0, 0);
  const names: string[] = [];
  const files: string[] = [];
  const seen = new Map<string, number>();
  for (const { surface, name } of await shownSurfaces(page, selector, o)) {
    await surface.scrollIntoViewIfNeeded();
    const slug = goldenSlug(name);
    const n = (seen.get(slug) ?? 0) + 1;
    seen.set(slug, n);
    const file = `${prefix}-${slug}${n > 1 ? `-${n}` : ''}.png`;
    await expect.soft(surface).toHaveScreenshot(file, GOLDEN_SCREENSHOT_OPTIONS);
    names.push(name);
    files.push(file);
  }
  lastGoldenFiles = files;
  return names;
}

/** The golden file names the last {@link expectChartGoldens} compared (for the set check of {@link defineChartChecks}). */
let lastGoldenFiles: string[] = [];

/** A view of an app: how to open it and the bar charts its layout checks must read, by accessible name in page order. */
export interface ChartView {
  /** A short name, used in test titles and golden file names. */
  name: string;
  open(page: Page, scheme: 'light' | 'dark', theme?: string): Promise<void>;
  /** The bar charts the layout checks must read, in page order. */
  charts: RegExp[];
  /** The pd-chart hosts of this view (default every `pd-chart`). */
  selector?: string;
  /**
   * The view's charts draw no text at all (Pitcrew's sparklines, Debrief's timeline strip), with the reason: its font check then asserts
   * that nothing drew text, instead of failing as not measured (user decision 350).
   */
  drawsNoText?: string;
  /** Leave the layout checks out (a chart that is not an ECharts bar chart: Debrief's flame graph): goldens only, with the reason. */
  goldensOnly?: string;
  /** The user decision that approved leaving this view's layout out, listed as such (Debrief's timeline histogram: 319). */
  exempt?: Exemption;
  /** The layout controls this view keeps (default {@link LAYOUT_CONTROLS}): say beside it why one is left out or opted in. */
  controls?: readonly LayoutControl[];
}

/** The chart checks of one app (decision 318): its views, and the themes it draws them in. */
export interface ChartSuite {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  test: TestType<any, any>;
  expect: Expect;
  views: readonly ChartView[];
  /** The app's themes (Debrief's four), each light and dark; default one theme. */
  themes?: readonly string[];
  /** The OSes this suite keeps a reviewed golden set for (default both, {@link GOLDEN_PLATFORMS}); say beside it why one is missing. */
  goldens?: readonly GoldenPlatform[];
}

/**
 * Defines an app's chart tests: at device pixel ratios 1 and 2, in each theme, light and dark, every view's layout checks, and its
 * goldens as a test of their own (skipped, with the reason, where no set is compared: {@link goldensSkipReason}); and, light at each
 * ratio, every layout control on every view that keeps them.
 */
export function defineChartChecks(s: ChartSuite): void {
  const { test, expect } = s;
  const themes = s.themes ?? [undefined];
  for (const dpr of [1, 2]) {
    test.describe(`device pixel ratio ${dpr}`, () => {
      test.use({ deviceScaleFactor: dpr });
      for (const theme of themes)
        for (const scheme of ['light', 'dark'] as const)
          for (const view of s.views) {
            const look = `${theme ? `${theme} ` : ''}${scheme}`;
            const open = async (page: Page, pinnedClock?: PinnedClockSetting) => {
              // The pinned clock runs on from its instant, so a time axis drawn from "now" moved by a fraction between runs and a bar
              // on a .5 px tie took the other column (two goldens of Pitwall's request chart). Date.now stays at the pin; timers run.
              if (pinnedClock) await page.clock.setFixedTime(pinnedInstant(pinnedClock));
              await view.open(page, scheme, theme);
            };
            if (view.goldensOnly)
              test(`${view.name} (${look}): the layout checks are left out`, async () => {
                test.info().annotations.push({ type: view.exempt ? `left out (user decision ${view.exempt})` : 'layout checks left out', description: view.goldensOnly! });
                test.skip(true, view.goldensOnly);
              });
            else
              test(`${view.name} (${look}): the layout holds`, async ({ page, pinnedClock }: { page: Page; pinnedClock?: PinnedClockSetting }) => {
                await open(page, pinnedClock);
                const r = await chartLayoutProblems(page, view.selector);
                expect.soft(r.charts.length, `read ${r.charts.join(' | ')}; left out ${r.skipped.join(' | ')}`).toBe(view.charts.length);
                view.charts.forEach((name, k) => expect.soft(r.charts[k]).toMatch(name));
                expect.soft(r.measured).toBeGreaterThan(0);
                for (const e of r.exempt) test.info().annotations.push({ type: `left out (user decision ${e.decision})`, description: e.what });
                expect.soft(r.problems).toEqual([]);
              });
            // Fonts (user decisions 345 and 350): what the browser drew with, in every view (the goldens-only ones too: Debrief's flame
            // graph is a plain canvas), at one ratio (a font does not change with it).
            if (dpr === 1)
              test(`${view.name} (${look}): draws text only in fonts the app bundles or generic ones`, async ({ page, pinnedClock }: { page: Page; pinnedClock?: PinnedClockSetting }) => {
                await installFontRecorder(page);
                await open(page, pinnedClock);
                const drawn = await readDrawnFonts(page, view.selector ?? 'pd-chart');
                // User decision 354: one bundled family in every app, and every font drawn starts with it.
                const family = await readFamilyFonts(page);
                if (view.drawsNoText) {
                  test.info().annotations.push({ type: 'draws no text', description: view.drawsNoText });
                  expect(drawn.filter((f) => f.draws > 0).map((f) => f.font), `${view.name} declares it draws no text`).toEqual([]);
                } else expect(drawnFontProblems(view.name, drawn, family)).toEqual([]);
                // The page's own text, by the fonts Chromium rendered it with (WebKit has no such probe: not measured there, ER-33).
                const used = await readUsedFonts(page);
                if (used === null) test.info().annotations.push({ type: 'not measured', description: `${view.name}: the page text fonts (CSS.getPlatformFontsForNode is Chromium only)` });
                else expect(usedFontProblems(view.name, used, family, familyCoverage())).toEqual([]);
              });
            test(`${view.name} (${look}): every chart matches its reviewed golden`, async ({ page, pinnedClock, browserName }: { page: Page; pinnedClock?: PinnedClockSetting; browserName: string }) => {
              const skip = goldensSkipReason(browserName, process.platform, process.env, s.goldens);
              test.skip(skip !== null, skip ?? '');
              await open(page, pinnedClock);
              const prefix = `${view.name}-${theme ? `${theme}-` : ''}${scheme}-dpr${dpr}`;
              await expectChartGoldens(page, expect, prefix, view.selector);
              // The charts shown are exactly the goldens kept for this view (round 9, P2-7): one that stopped rendering leaves its golden
              // unread and fails here; a new one fails until its golden is reviewed.
              const probe = test.info().snapshotPath(`${prefix}-x.png`);
              const suffix = basename(probe).slice(`${prefix}-x`.length);
              const kept = keptGoldens(dirname(probe), prefix, suffix);
              const shown = lastGoldenFiles.map((f) => f.replace(/\.png$/, suffix)).sort();
              // While goldens are being written (`--update-snapshots`), a renamed chart's old file is still on disk: compared otherwise.
              if (['none', 'missing'].includes(test.info().config.updateSnapshots)) expect(shown, `goldens kept in ${dirname(probe)}`).toEqual(kept);
              expect(shown.length, 'goldens compared').toBeGreaterThanOrEqual(Math.max(1, view.charts.length));
              // The golden run (golden-run.ts, user decision 350) counts the toHaveScreenshot steps Playwright ran, not a number from here.
            });
          }
      for (const view of s.views.filter((v) => !v.goldensOnly))
        for (const control of view.controls ?? LAYOUT_CONTROLS)
          test(`control: ${control} turns every bar chart of ${view.name} red`, async ({ page }) => {
            await view.open(page, 'light', s.themes?.[0]);
            const r = await controlProblems(page, view.selector ?? 'pd-chart', control);
            // Every named chart read first: a control that read nothing would pass.
            expect(r.charts.length, `read ${r.charts.join(' | ')}`).toBe(view.charts.length);
            expect(r.measured).toBeGreaterThan(0);
            const cue = controlCue(control);
            // Exemption approved by the user (user decisions 267 and 269: the gap is between touching stacked segments; decision 276: a
            // segment below the stack minimum has no gap): the gap control applies to the charts with a join wide and tall enough for it;
            // each other control to the charts that have what it changes (stacks of two, marks, status series).
            const touched = controlReaches(control, r);
            expect(touched.length, `no chart of ${view.name} has what "${control}" changes: leave it out of the view's controls`).toBeGreaterThan(0);
            for (const name of touched) expect(r.problems.some((p) => p.startsWith(name) && cue.test(p)), `${name}: ${r.problems.join('\n')}`).toBe(true);
          });
    });
  }
}
