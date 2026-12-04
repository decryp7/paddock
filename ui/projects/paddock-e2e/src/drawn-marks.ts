import type { Locator, Page } from '@playwright/test';

/**
 * What a bar chart DRAWS, measured on its pixels at the device pixel ratio it is shown at (design guide, section 7; decisions 250 and
 * 252): a token check passes while the drawn result fails, because antialiasing gives a thin bar's edge, a 1 px outline or a stack
 * join only a share of its colour. The analysis is pure (`drawnMarkProblems` over RGBA pixels); `chartPixels` takes them from a
 * screenshot.
 *
 * - **Bar tops**: walking up from the baseline, the top edge of every bar (the best of its first three rows against the plot surface)
 *   reaches `minMark` (3:1, WCAG 1.4.11) in the median column of the bar. A bar's antialiased side columns are allowed below it.
 * - **Neighbours**: in every column of a bar drawn at its full top edge, each pair of touching segments (runs of `minRun` px or more,
 *   reported when it fails in two columns or in the only one measured) stays apart in
 *   every vision (normal and the three dichromacies, Machado 2009): a luminance step of `minPair` or a CIEDE2000 of `minDeltaE`,
 *   measured on the drawn colours as that vision sees them. A pair passes on a cue that is not colour: a separator line under
 *   `minRun` px that is `minMark` against both, or a hatch (a run in the surface colour inside either segment).
 */

/** RGBA pixels, row by row (what a canvas `getImageData` or a decoded PNG gives). */
export interface Pixels {
  width: number;
  height: number;
  data: ArrayLike<number>;
}

export interface DrawnMarkOptions {
  /** The plot box in pixels (default: the whole image). */
  box?: { x: number; y: number; w: number; h: number };
  /** The contrast a bar top must reach against the surface (3:1; 4.5:1 for a high contrast theme). */
  minMark?: number;
  /** The luminance step that keeps two touching segments apart (1.3:1; Debrief's problem levels ask 1.5:1). */
  minPair?: number;
  /** The CIEDE2000 distance that keeps two touching segments apart without a luminance step. */
  minDeltaE?: number;
  /** How many levels a channel may differ inside one run (antialiasing and compression noise). */
  tolerance?: number;
  /** The shortest run counted as a segment, in pixels: 3, as a segment under 3 px tall gets no separator gap (SEPARATOR_MIN_PX). */
  minRun?: number;
  /** Measure touching segments too (default); `false` measures bar tops only, for a chart whose joins are measured elsewhere. */
  pairs?: boolean;
}

export interface DrawnMarkReport {
  /** How many bars were found and measured (0 means nothing was measured: not a pass). */
  bars: number;
  /** One line per failing bar or pair. */
  problems: string[];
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

/** Two runs closer than this (CIEDE2000) are shades of one mark (its edge drawn over its antialiased fill), never two marks. */
const SAME_MARK_DELTA_E = 5;

/** A band behind the bars is at most this far from the surface (WCAG contrast): Debrief's anomaly band is 1.17 to 1.33:1. A bar's own
 * top under it is never this faint (a faint fill is outlined, and the outline is what is drawn at its top). */
const BAND_MAX_CONTRAST = 1.4;

/** Colours this close to the surface (WCAG contrast) are background: bands, translucent fills and shades. A fill that faint is never a
 * mark on its own (a quiet level is outlined, and its outline is the mark measured). */
const BACKDROP = 1.3;

/** The rows a bar's top edge is read from: a partly covered row, a 1 px edge or border, then the mark itself. */
const EDGE_ROWS = 3;

interface Run {
  colour: Rgb;
  start: number;
  len: number;
}

/** The bars and touching segments of a bar chart's pixels, measured (see the module comment). */
export function drawnMarkProblems(px: Pixels, o: DrawnMarkOptions = {}): DrawnMarkReport {
  const box = o.box ?? { x: 0, y: 0, w: px.width, h: px.height };
  const [minMark, minPair, minDeltaE, tol, minRun] = [o.minMark ?? 3, o.minPair ?? 1.3, o.minDeltaE ?? 20, o.tolerance ?? 6, o.minRun ?? 3];
  const at = (x: number, y: number): Rgb => {
    const i = (y * px.width + x) * 4;
    return [Number(px.data[i]), Number(px.data[i + 1]), Number(px.data[i + 2])];
  };
  const same = (a: Rgb, b: Rgb): boolean => Math.abs(a[0] - b[0]) <= tol && Math.abs(a[1] - b[1]) <= tol && Math.abs(a[2] - b[2]) <= tol;
  const [x0, x1, y0, y1] = [Math.max(0, box.x), Math.min(px.width, box.x + box.w), Math.max(0, box.y), Math.min(px.height, box.y + box.h)];

  // The plot surface: the most frequent colour in the box.
  const counts = new Map<string, { c: Rgb; n: number }>();
  for (let y = y0; y < y1; y += 1)
    for (let x = x0; x < x1; x += 1) {
      const c = at(x, y);
      const k = c.join(',');
      const e = counts.get(k);
      if (e) e.n += 1;
      else counts.set(k, { c, n: 1 });
    }
  const surface = [...counts.values()].sort((a, b) => b.n - a.n)[0]?.c ?? [255, 255, 255];
  // The background: the surface, and anything within BACKDROP of it (a highlighted band, a translucent area fill, a hover shade). It is
  // never a mark: a mark that faint fails as soon as it is anything else, and a band behind the bars must not be read as one.
  const isSurface = (c: Rgb): boolean => same(c, surface) || drawnContrast(c, surface) < BACKDROP;

  // The baseline: in the lower half, a row with a long unbroken drawn run (the x axis line, or the row every bar stands on), not the
  // row with the most drawn pixels (a lane of event markers under the plot has more); axis labels under it are never walked into, as
  // every bar is walked up from it.
  // The lowest row whose run is at least half the longest one: a quiet level's outline over its feet is a full row too, and longer.
  const longestRun = new Map<number, number>();
  for (let y = y1 - 1; y >= y0 + Math.floor((y1 - y0) / 2); y -= 1) {
    let [run, longest] = [0, 0];
    for (let x = x0; x < x1; x += 1) {
      run = isSurface(at(x, y)) ? 0 : run + 1;
      longest = Math.max(longest, run);
    }
    longestRun.set(y, longest);
  }
  const most = Math.max(0, ...longestRun.values());
  const baseline = [...longestRun.entries()].filter(([, n]) => n >= most / 2).map(([y]) => y).sort((a, b) => b - a)[0];
  if (baseline === undefined || most < 2) return { bars: 0, problems: [] };
  // The plot's x range: the longest drawn run on the baseline row (the axis line, or the bars' feet), so an axis label that ends on
  // that row is never read as a bar.
  let [runFrom, runTo, bestFrom, bestTo] = [-1, -1, x0, x0 - 1];
  for (let x = x0; x <= x1; x += 1) {
    const drawn = x < x1 && !isSurface(at(x, baseline));
    if (drawn && runFrom < 0) runFrom = x;
    if (drawn) runTo = x;
    if ((!drawn || x === x1) && runFrom >= 0) {
      if (runTo - runFrom > bestTo - bestFrom) [bestFrom, bestTo] = [runFrom, runTo];
      runFrom = -1;
    }
  }

  // Each column's bar: up from the baseline while the pixels are drawn, crossing surface-coloured gaps of up to 4 px (a hatch). A column
  // drawn on the baseline row alone is the axis line, not a bar.
  const behind = (_x: number): Rgb => surface;
  const isBack = (_x: number, c: Rgb): boolean => isSurface(c);
  const tops: (number | null)[] = [];
  for (let x = x0; x < x1; x += 1) {
    let top = baseline;
    let gap = 0;
    for (let y = baseline; y >= y0; y -= 1) {
      if (isBack(x, at(x, y))) {
        gap += 1;
        if (gap > 4) break;
      } else {
        gap = 0;
        top = y;
      }
    }
    // A band behind the bars (an anomaly, a selection) is a faint run at the top of the column with nothing drawn above it: it is
    // background, and the bar starts under it (over a tall bar only a pixel or two of the band shows).
    for (;;) {
      const c = at(x, top);
      let end = top;
      while (end + 1 < baseline && same(at(x, end + 1), c)) end += 1;
      if (drawnContrast(c, surface) < BAND_MAX_CONTRAST && end + 1 < baseline) top = end + 1;
      else break;
    }
    tops.push(baseline - top >= 1 && x >= bestFrom && x <= bestTo ? top : null);
  }

  // Bars: runs of columns with a bar.
  const bars: { from: number; to: number }[] = [];
  for (let i = 0; i < tops.length; i += 1) {
    if (tops[i] === null) continue;
    const from = i;
    while (i + 1 < tops.length && tops[i + 1] !== null) i += 1;
    bars.push({ from: from + x0, to: i + x0 });
  }

  const problems: string[] = [];
  const pairSeen = new Map<string, number>();
  for (const bar of bars) {
    // The top edge, per column: the best of its first EDGE_ROWS rows against the surface (an antialiased row, then a 1 px border or
    // edge, then the mark); the bar's median column must reach minMark.
    const edge: number[] = [];
    for (let x = bar.from; x <= bar.to; x += 1) {
      const top = tops[x - x0]!;
      let best = 0;
      for (let y = top; y < Math.min(top + EDGE_ROWS, baseline + 1); y += 1) best = Math.max(best, drawnContrast(at(x, y), behind(x)));
      edge.push(best);
    }
    // A bar's outermost columns are partly covered (its sides are on fractional pixels): from 3 px wide on they are left out.
    const inner = edge.length >= 3 ? edge.slice(1, -1) : edge;
    const median = [...inner].sort((a, b) => a - b)[Math.floor(inner.length / 2)] ?? 0;
    if (median < minMark) problems.push(`bar at x ${bar.from}-${bar.to}: its top edge is ${median.toFixed(2)}:1 against what it is drawn on, ${hex(behind(bar.from + Math.floor((bar.to - bar.from) / 2)))} (needs ${minMark})`);

    // Touching segments, in every column of the bar that is drawn at its full top edge (an antialiased side column blends the
    // segments with the surface). A pair is reported when it fails in two columns or more, or in the only column measured.
    const columns = o.pairs === false ? [] : edge.map((c, i) => ({ c, x: bar.from + i })).filter(({ c }) => c >= median);
    const failing = new Map<string, { count: number; text: string }>();
    for (const { x } of columns) {
      const runs: Run[] = [];
      for (let y = tops[x - x0]!; y <= baseline; y += 1) {
        const c = at(x, y);
        const last = runs[runs.length - 1];
        if (last && same(last.colour, c)) last.len += 1;
        else runs.push({ colour: c, start: y, len: 1 });
      }
      const hatched = (i: number): boolean => runs.some((r, j) => Math.abs(j - i) <= 2 && isSurface(r.colour));
      const segments = runs.map((r, i) => ({ ...r, i })).filter((r) => r.len >= minRun && !isSurface(r.colour));
      for (let k = 1; k < segments.length; k += 1) {
        const [a, b] = [segments[k - 1]!, segments[k]!];
        if (same(a.colour, b.colour) || drawnDeltaE(a.colour, b.colour) < SAME_MARK_DELTA_E) continue; // one mark: a thin line crossed it, or its own edge

        const between = runs.slice(a.i + 1, b.i);
        if (between.some((r) => isSurface(r.colour))) continue; // a hatch or a gap: not a join
        if (hatched(a.i) || hatched(b.i)) continue; // a hatched segment is told apart by its pattern
        // A pattern drawn too thin to keep its surface-coloured stripes (a hatch on a 1 to 2 px bar) alternates two shades: one mark.
        const repeats = (i: number, c: Rgb) => [i - 2, i + 2].some((j) => runs[j] !== undefined && same(runs[j]!.colour, c));
        if (repeats(a.i, a.colour) || repeats(b.i, b.colour)) continue;
        if (between.some((r) => drawnContrast(r.colour, a.colour) >= minMark && drawnContrast(r.colour, b.colour) >= minMark)) continue; // a separator
        const lost = VISIONS.filter((v) => {
          const [sa, sb] = [seenBy(a.colour, v), seenBy(b.colour, v)];
          return drawnContrast(sa, sb) < minPair && drawnDeltaE(sa, sb) < minDeltaE;
        });
        if (lost.length === 0) continue;
        const key = `${hex(a.colour)} on ${hex(b.colour)}`;
        const seen = failing.get(key);
        if (seen) seen.count += 1;
        else failing.set(key, { count: 1, text: `segments ${key} touch at x ${x} and merge for ${lost.join(', ')} (${drawnContrast(a.colour, b.colour).toFixed(2)}:1, delta-E ${drawnDeltaE(a.colour, b.colour).toFixed(1)})` });
      }
    }
    for (const [key, f] of failing) {
      if ((f.count >= 2 || columns.length === 1) && !pairSeen.has(key)) {
        pairSeen.set(key, f.count);
        problems.push(f.text);
      }
    }
  }
  return { bars: bars.length, problems };
}

/**
 * The pixels of `target` as the page draws them, at the page's device pixel ratio: a screenshot decoded in a second page of the
 * same context (the app's page is left alone).
 */
export async function chartPixels(page: Page, target: Locator): Promise<Pixels> {
  const b64 = (await target.screenshot({ animations: 'disabled' })).toString('base64');
  const probe = await page.context().newPage();
  try {
    return await probe.evaluate(async (png) => {
      const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${png}`)).blob());
      const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
      const ctx = canvas.getContext('2d')!;
      ctx.drawImage(bitmap, 0, 0);
      const img = ctx.getImageData(0, 0, bitmap.width, bitmap.height);
      return { width: img.width, height: img.height, data: Array.from(img.data) };
    }, b64);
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
      const sig = hosts
        .map((h) => {
          const cv = h.querySelector('canvas');
          if (cv) {
            const d = cv.getContext('2d')?.getImageData(0, 0, cv.width, cv.height).data;
            let n = 0;
            if (d) for (let i = 3; i < d.length; i += 4) if ((d[i] ?? 0) > 0) n += 1;
            return `c${n}`;
          }
          return `s${h.querySelector('svg')?.outerHTML.length ?? 0}`;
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

/** Which charts `drawnChartProblems` measures: bar charts with vertical bars (lines, areas, heatmaps and horizontal bars are not). */
export interface ChartFilter {
  /** Measure only the charts whose accessible name (or `chart <index>`) matches. */
  include?: RegExp;
  /** Leave out the charts whose accessible name matches (with a reason in the caller's comment). */
  exclude?: RegExp;
  /** Pixels under the plot to leave out (a lane of event markers under it, which would otherwise read as the baseline). */
  insetBottom?: number;
}

/** The problems of every drawn chart under `selector` on the page, each line prefixed with the chart's accessible name or index. */
export async function drawnChartProblems(page: Page, selector = 'pd-chart', o: DrawnMarkOptions & ChartFilter = {}): Promise<DrawnMarkReport> {
  const hosts = page.locator(selector);
  const out: DrawnMarkReport = { bars: 0, problems: [] };
  for (let i = 0; i < (await hosts.count()); i += 1) {
    const host = hosts.nth(i);
    if (!(await host.isVisible())) continue;
    const surface = host.locator('canvas, svg').first();
    if ((await surface.count()) === 0) continue;
    await surface.scrollIntoViewIfNeeded();
    const name = (await host.getAttribute('label')) ?? (await host.getAttribute('aria-label')) ?? `chart ${i}`;
    if ((o.include && !o.include.test(name)) || o.exclude?.test(name)) continue;
    const px = await chartPixels(page, surface);
    const box = o.insetBottom ? { x: 0, y: 0, w: px.width, h: Math.max(0, px.height - o.insetBottom) } : o.box;
    const r = drawnMarkProblems(px, { ...o, box });
    // The evidence, when asked for: the pixels measured, as PNG files in DRAWN_MARKS_OUT.
    const dir = process.env['DRAWN_MARKS_OUT'];
    if (dir) await surface.screenshot({ path: `${dir}/${name.replace(/[^\w-]+/g, '_').slice(0, 60)}-${i}-${Date.now()}.png`, animations: 'disabled' });
    out.bars += r.bars;
    out.problems.push(...r.problems.map((p) => `${name}: ${p}`));
  }
  return out;
}
