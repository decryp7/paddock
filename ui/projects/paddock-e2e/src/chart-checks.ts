import type { Expect, Locator, Page, TestType } from '@playwright/test';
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
 * Three layout controls ({@link LAYOUT_CONTROLS}) change the live charts so the layout checks must fail: no gap, 3 px bars, inflated
 * tops.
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
}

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
  const out: LayoutReport = { measured: layout.bars.length, expected: layout.expected, problems: [], exempt: [], gapJoins: 0 };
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
      const off = Math.abs(drawnTop - top.valueY) * dpr;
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
  return host.locator('.pd-surface').first().evaluate((surface) => {
    // The ECharts model is walked untyped here: it is ECharts' own API, read in the page.
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const inst = (surface as any).pdEcharts;
    if (!inst) throw new Error('chart check: no pdEcharts on .pd-surface (pd-chart has not drawn yet)');
    const model = inst.getModel();
    const bars: LaidBar[] = [];
    let [expected, horizontal, barSeries] = [0, 0, 0];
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
        if (!sh || ![sh.x, sh.width, sh.y, sh.height].every(Number.isFinite)) continue; // not drawn: counted against `expected`
        const inset = Math.min(drawnBorder, Math.abs(l.width), Math.abs(l.height)) / 2;
        const x0 = Math.min(sh.x, sh.x + sh.width) - inset;
        const w0 = Math.abs(sh.width) + 2 * inset;
        const [x, right] = area ? [Math.max(x0, area.x), Math.min(x0 + w0, area.x + area.width)] : [x0, x0 + w0];
        if (right - x <= 0) {
          if (Number.isFinite(v) && v > 0) expected -= 1; // outside the plot: not drawn, so not a bar to read
          continue;
        }
        bars.push({
          series: i,
          seriesName: String(s.name ?? ''),
          grid,
          stack,
          index: k,
          x,
          y: Math.min(sh.y, sh.y + sh.height) - inset,
          width: right - x,
          height: Math.abs(sh.height) + 2 * inset,
          border: gapBorder,
          drawnBorder,
          valueHeight: Math.abs(l.height),
          valueY: Number.isFinite(valueY) ? valueY : undefined,
          layoutWidth: Math.abs(l.width),
          clipped: x !== x0 || right !== x0 + w0,
        });
      }
    });
    return { name: surface.getAttribute('aria-label') ?? '', dpr: window.devicePixelRatio, bars, expected, barSeries, horizontal };
  });
}

/**
 * Waits until every chart under `selector` that has drawn has stopped changing (its canvas pixels or its svg markup the same for
 * twelve frames), so a check reads the settled drawing, never a frame of an animation. Ends at `timeout` with an error.
 */
export async function waitChartsSettled(page: Page, selector = 'pd-chart', timeout = 15_000): Promise<void> {
  await page.evaluate(() => {
    (window as unknown as { __pdSettle?: { sig: string; same: number } }).__pdSettle = { sig: '', same: 0 };
  });
  await page.waitForFunction(
    (sel) => {
      const hosts = [...document.querySelectorAll(sel)];
      if (hosts.length === 0) return false;
      // A cheap signature that sees colour as well as shape: each canvas drawn down to 96 x 48 and summed, each SVG's markup hashed.
      const small = Object.assign(document.createElement('canvas'), { width: 96, height: 48 });
      const sctx = small.getContext('2d', { willReadFrequently: true });
      const sig = hosts
        .map((h) => {
          const cv = h.querySelector('canvas');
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
      const w = window as unknown as { __pdSettle: { sig: string; same: number } };
      w.__pdSettle.same = w.__pdSettle.sig === sig ? w.__pdSettle.same + 1 : 0;
      w.__pdSettle.sig = sig;
      return w.__pdSettle.same >= 12;
    },
    selector,
    { timeout, polling: 'raf' },
  );
}

/** The layout checks over several charts: what {@link layoutProblems} reports, summed, and the charts it read and left out. */
export interface ChartsReport extends LayoutReport {
  /** The names of the bar charts read, in page order. */
  charts: string[];
  /** Per chart, the joins checked for the gap: where the gap control must turn it red (a chart with none has no gap to take out). */
  gapJoinsByChart: Record<string, number>;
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
  const out: ChartsReport = { measured: 0, expected: 0, problems: [], exempt: [], gapJoins: 0, charts: [], gapJoinsByChart: {}, skipped: [] };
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
  }
  return out;
}

/** The layout controls every app's chart spec keeps (decision 318): each must turn the layout checks red. */
export const LAYOUT_CONTROLS = ['no gap', '3 px bars', 'inflated tops'] as const;
export type LayoutControl = (typeof LAYOUT_CONTROLS)[number];

/** The problem each control must raise on every chart it touches: what a control spec asserts per chart (never `some` chart). */
export function controlCue(control: LayoutControl): RegExp {
  switch (control) {
    case 'no gap':
      return /touch with no gap drawn/;
    case '3 px bars':
      return /px wide \(at least/;
    case 'inflated tops':
      return /drawn top is/;
  }
}

/**
 * A control: changes the bar series of every chart under `selector` through its live ECharts instance (no gap, every bar 3 px wide, or
 * every bar raised by `barMinHeight`), re-applied after the app sets its option again, so a late refresh cannot turn it green.
 */
export async function applyControl(page: Page, selector: string, control: LayoutControl): Promise<number> {
  return page.locator(`${selector} .pd-surface`).evaluateAll((surfaces, c: LayoutControl) => {
    let n = 0;
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const apply = (inst: any): void => {
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      const series = (inst.getOption().series as any[]).map((s) => {
        if (s.type !== 'bar') return {};
        n += 1;
        if (c === 'no gap') {
          // eslint-disable-next-line @typescript-eslint/no-explicit-any
          const data = (s.data as any[]).map((d) => (d !== null && typeof d === 'object' && !Array.isArray(d) ? { ...d, itemStyle: { ...d.itemStyle, borderWidth: 0 } } : d));
          return { pdStackGap: false, itemStyle: { borderWidth: 0 }, data };
        }
        return c === '3 px bars' ? { barWidth: 3 } : { barMinHeight: 10_000 };
      });
      inst.__pdControlSet.call(inst, { series });
    };
    for (const surface of surfaces) {
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      const inst = (surface as any).pdEcharts;
      if (!inst) continue;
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
 * Where goldens are compared: the machine they were taken on, a Mac outside CI (the platform is in their file names). Elsewhere the
 * golden step is skipped with this reason, named in the test's annotations; `PADDOCK_CHART_GOLDENS=1` forces it on, `=0` off.
 */
export function goldensSkipReason(): string | null {
  const forced = process.env['PADDOCK_CHART_GOLDENS'];
  if (forced === '1') return null;
  if (forced === '0') return 'PADDOCK_CHART_GOLDENS=0';
  if (process.platform !== 'darwin') return `the chart goldens are macOS pictures; this is ${process.platform} (decision 318)`;
  if (process.env['CI']) return 'the chart goldens are compared on the development Mac, not in CI (decision 318)';
  return null;
}

/** A golden's file-name part from a chart's accessible name: lower case, words joined by `-`, at most 60 characters. */
export function goldenSlug(name: string): string {
  return name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '').slice(0, 60).replace(/-$/, '') || 'chart';
}

/**
 * Every shown chart under `selector` against its reviewed golden (`toHaveScreenshot` of its drawing surface, at the page's device
 * pixel ratio), named `<prefix>-<chart>`. Returns the names compared, so a spec can assert it saw every chart it means to.
 */
export async function expectChartGoldens(page: Page, expect: Expect, prefix: string, selector = 'pd-chart', o: ChartFilter = {}): Promise<string[]> {
  // No hover state in a golden: the pointer off every chart.
  await page.mouse.move(0, 0);
  const names: string[] = [];
  const seen = new Map<string, number>();
  for (const { surface, name } of await shownSurfaces(page, selector, o)) {
    await surface.scrollIntoViewIfNeeded();
    const slug = goldenSlug(name);
    const n = (seen.get(slug) ?? 0) + 1;
    seen.set(slug, n);
    await expect.soft(surface).toHaveScreenshot(`${prefix}-${slug}${n > 1 ? `-${n}` : ''}.png`, { animations: 'disabled', caret: 'hide', scale: 'device', maxDiffPixels: 0 });
    names.push(name);
  }
  return names;
}

/** A view of an app: how to open it and the bar charts its layout checks must read, by accessible name in page order. */
export interface ChartView {
  /** A short name, used in test titles and golden file names. */
  name: string;
  open(page: Page, scheme: 'light' | 'dark', theme?: string): Promise<void>;
  /** The bar charts the layout checks must read, in page order. */
  charts: RegExp[];
  /** The pd-chart hosts of this view (default every `pd-chart`). */
  selector?: string;
  /** Leave the layout checks out (a chart that is not an ECharts bar chart: Debrief's flame graph): goldens only, with the reason. */
  goldensOnly?: string;
  /** The layout controls this view keeps (default all): a view with no stacks has no gap to take out (say so beside it). */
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
}

/**
 * Defines an app's chart tests: at device pixel ratios 1 and 2, in each theme, light and dark, every view's layout checks and its
 * goldens; and, light at each ratio, every layout control on every view that keeps them.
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
            test(`${view.name} (${look}): the layout holds and every chart matches its golden`, async ({ page, pinnedClock }: { page: Page; pinnedClock?: PinnedClockSetting }) => {
              // The pinned clock runs on from its instant, so a time axis drawn from "now" moved by a fraction between runs and a bar
              // on a .5 px tie took the other column (two goldens of Pitwall's request chart). Date.now stays at the pin; timers run.
              if (pinnedClock) await page.clock.setFixedTime(pinnedInstant(pinnedClock));
              await view.open(page, scheme, theme);
              if (view.goldensOnly) test.info().annotations.push({ type: 'layout checks left out', description: view.goldensOnly });
              else {
                const r = await chartLayoutProblems(page, view.selector);
                expect.soft(r.charts.length, `read ${r.charts.join(' | ')}; left out ${r.skipped.join(' | ')}`).toBe(view.charts.length);
                view.charts.forEach((name, k) => expect.soft(r.charts[k]).toMatch(name));
                expect.soft(r.measured).toBeGreaterThan(0);
                for (const e of r.exempt) test.info().annotations.push({ type: `left out (user decision ${e.decision})`, description: e.what });
                expect.soft(r.problems).toEqual([]);
              }
              const skip = goldensSkipReason();
              if (skip) test.info().annotations.push({ type: 'goldens not compared', description: skip });
              else {
                const shown = await expectChartGoldens(page, expect, `${view.name}-${theme ? `${theme}-` : ''}${scheme}-dpr${dpr}`, view.selector);
                expect(shown.length, `goldens of ${shown.join(' | ')}`).toBeGreaterThanOrEqual(Math.max(1, view.charts.length));
              }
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
            // segment below the stack minimum has no gap): the gap control applies to the charts with a join wide and tall enough for it.
            const touched = r.charts.filter((n) => control !== 'no gap' || (r.gapJoinsByChart[n] ?? 0) > 0);
            if (control === 'no gap') expect(touched.length, 'no chart has a gap to take out').toBeGreaterThan(0);
            for (const name of touched) expect(r.problems.some((p) => p.startsWith(name) && cue.test(p)), `${name}: ${r.problems.join('\n')}`).toBe(true);
          });
    });
  }
}
