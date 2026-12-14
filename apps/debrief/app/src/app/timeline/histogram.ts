/**
 * The events-per-bucket histogram above the lanes, as SVG paths (pure). One path per level, bars stacked from the
 * baseline in the one level order (`LEVEL_STACK`: the quiet levels at the bottom, the problems on top); a bucket's
 * error and warning segments keep a minimum height when present, so a single error still shows on the top of its bar.
 */
import { Level, LEVELS } from '../core/api.types';
import { HIST_VARS, LEVEL_STACK, OUTLINED_LEVELS } from '../shared/colors';

/** Height of the drawing space in viewBox units; CSS scales it to `--hist-h`. */
export const HIST_VB = 100;
/** Kept free above the busiest bucket (viewBox units). */
const TOP_PAD = 4;
/** Stack order from the baseline: the one order of every level chart ({@link LEVEL_STACK}). */
export const HIST_STACK: readonly Level[] = LEVEL_STACK;
/**
 * Smallest segment drawn for a level that is present in a bucket (viewBox units). Approved by the user (user decision 319, in chat):
 * the timeline histogram keeps this minimum segment and its 2 px buckets, an exception to rule NEW-stack-top-true, so a rare level
 * stays visible in the narrow strip.
 */
const MIN_SEGMENT: Partial<Record<Level, number>> = { Fatal: 3, Error: 3, Warning: 2 };
/** Bar width as a share of the bucket; the rest is the gap between bars. */
const BAR = 0.76;
/** A quiet level's box outline is drawn only on bars this wide on screen (px); a thinner bar would be all outline and lose its pale fill. */
export const MIN_BOX_OUTLINE_PX = 6;

export interface HistPath {
  level: Level;
  /** The bars, in view-box units (scaled to the plot by the SVG). */
  d: string;
  color: string;
  /**
   * The quiet outline of this level (see `OUTLINED_LEVELS`), or '' for another level: whole-pixel filled rectangles in the plot's own
   * pixels, drawn by an unscaled SVG over the bars. A box ring on bars `MIN_BOX_OUTLINE_PX` wide or more; on thinner bars one step line
   * along the tops of each run of buckets (the stack-top line of an area chart). Whole pixels, never a 1 px stroke through a scaled view
   * box: Chromium antialiased such a stroke, `crispEdges` included, at some scales (a 48 px plot over the 100-unit view box).
   */
  line: string;
  /** How `line` draws the outline: a box ring, a stack-top step line, or nothing. */
  lineKind: 'box' | 'edge' | null;
}

export interface Histogram {
  paths: HistPath[];
  /** Events in the busiest bucket (the scale). */
  max: number;
}

/**
 * The heights of one bucket's segments (view-box units): each level's share of the scale, and at least its minimum when present (a
 * single error still shows). Where the minimums would push the stack over the top, the levels without one give way, so the problems on
 * top of the stack always keep theirs.
 */
function segmentHeights(bucket: readonly number[], scale: number): Map<Level, number> {
  const out = new Map<Level, number>();
  let fixed = 0;
  let free = 0;
  for (const level of HIST_STACK) {
    const count = bucket[LEVELS.indexOf(level)] ?? 0;
    if (count <= 0) continue;
    const h = Math.max(count * scale, MIN_SEGMENT[level] ?? 0);
    out.set(level, h);
    if (MIN_SEGMENT[level] !== undefined) fixed += h;
    else free += h;
  }
  const room = HIST_VB - fixed;
  if (free > room && free > 0) {
    const shrink = Math.max(0, room) / free;
    for (const [level, h] of out) if (MIN_SEGMENT[level] === undefined) out.set(level, h * shrink);
  }
  return out;
}

/** A filled rectangle of whole pixels, as a path. */
const rect = (x: number, y: number, w: number, h: number): string => (w > 0 && h > 0 ? `M${x} ${y}h${w}v${h}h${-w}z` : '');

/**
 * The histogram of `buckets` (`[bucket][level index in LEVELS order]`). `plotPx` and `heightPx` are the drawn size of the plot: where a
 * bar is under {@link MIN_BOX_OUTLINE_PX} wide, a quiet level gets one stack-top line instead of a box outline, so its pale fill stays
 * visible, and the outline is laid out on the plot's whole pixels.
 */
export function histogramPaths(buckets: readonly (readonly number[])[], plotPx = 800, heightPx = HIST_VB): Histogram {
  const n = Math.max(1, buckets.length);
  const barPx = (plotPx / n) * BAR;
  const boxed = barPx >= MIN_BOX_OUTLINE_PX;
  const [sx, sy] = [plotPx / n, heightPx / HIST_VB];
  const px = (v: number) => Math.round(v * sx);
  /** The pixel row of a view-box height, inside the plot. */
  const row = (v: number) => Math.max(0, Math.min(Math.round(heightPx) - 1, Math.floor(v * sy)));
  let max = 0;
  for (const b of buckets) max = Math.max(max, b.reduce((a, c) => a + c, 0));
  const scale = (HIST_VB - TOP_PAD) / Math.max(1, max);
  const parts = new Map<Level, string[]>(HIST_STACK.map((l) => [l, []]));
  const lines = new Map<Level, string[]>(HIST_STACK.map((l) => [l, []]));
  const x0 = (1 - BAR) / 2;
  /** The pixel row of the previous bucket's top of each level, while its step line runs on (null: the run ended). */
  const last = new Map<Level, number | null>();
  buckets.forEach((b, x) => {
    const heights = segmentHeights(b, scale);
    let y = HIST_VB;
    for (const level of HIST_STACK) {
      const h = Math.min(y, heights.get(level) ?? 0);
      if (h <= 0) {
        last.set(level, null);
        continue;
      }
      y -= h;
      parts.get(level)?.push(`M${(x + x0).toFixed(2)} ${y.toFixed(2)}h${BAR}v${h.toFixed(2)}h-${BAR}z`);
      if (!OUTLINED_LEVELS.has(level)) continue;
      const top = row(y);
      if (boxed) {
        // A 1 px ring on the bar's whole-pixel box: its top, bottom, left and right sides.
        const [l, r, bottom] = [px(x + x0), Math.max(px(x + x0) + 1, px(x + x0 + BAR)), Math.max(top + 1, Math.round((y + h) * sy))];
        lines.get(level)?.push(rect(l, top, r - l, 1), rect(l, bottom - 1, r - l, 1), rect(l, top, 1, bottom - top), rect(r - 1, top, 1, bottom - top));
        continue;
      }
      // One step line along the tops of a run of buckets, whole buckets wide; a riser joins two tops at the bucket boundary.
      const [l, r] = [px(x), Math.max(px(x) + 1, px(x + 1))];
      lines.get(level)?.push(rect(l, top, r - l, 1));
      const prev = last.get(level);
      if (prev != null && prev !== top) lines.get(level)?.push(rect(l, Math.min(prev, top), 1, Math.abs(prev - top) + 1));
      last.set(level, top);
    }
  });
  const kind: HistPath['lineKind'] = boxed ? 'box' : 'edge';
  const paths = HIST_STACK.map((level) => {
    const outlined = OUTLINED_LEVELS.has(level);
    return { level, d: parts.get(level)?.join('') ?? '', color: HIST_VARS[level], line: outlined ? (lines.get(level) ?? []).join('') : '', lineKind: outlined ? kind : null };
  }).filter((p) => p.d);
  return { paths, max };
}
