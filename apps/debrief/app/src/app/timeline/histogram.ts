/**
 * The events-per-bucket histogram above the lanes, as SVG paths (pure). One path per level, bars stacked from the
 * baseline with the most severe first, so errors sit on the axis and are never hidden behind a tall info bar; a
 * bucket's error and warning segments keep a minimum height when present, so a single error still shows.
 */
import { Level, LEVELS } from '../core/api.types';
import { HIST_VARS, OUTLINED_LEVELS, QUIET_EDGE_VAR } from '../shared/colors';

/** Height of the drawing space in viewBox units; CSS scales it to `--hist-h`. */
export const HIST_VB = 100;
/** Kept free above the busiest bucket (viewBox units). */
const TOP_PAD = 4;
/** Stack order from the baseline. */
export const HIST_STACK: readonly Level[] = ['Fatal', 'Error', 'Warning', 'Information', 'Debug', 'Verbose'];
/** Smallest segment drawn for a level that is present in a bucket (viewBox units). */
const MIN_SEGMENT: Partial<Record<Level, number>> = { Fatal: 3, Error: 3, Warning: 2 };
/** Bar width as a share of the bucket; the rest is the gap between bars. */
const BAR = 0.76;
/** A quiet level's box outline is drawn only on bars this wide on screen (px); a thinner bar would be all outline and lose its pale fill. */
export const MIN_BOX_OUTLINE_PX = 6;

export interface HistPath {
  level: Level;
  d: string;
  color: string;
  /** The 1 px box outline of a quiet level (see `OUTLINED_LEVELS`) on bars wide enough for it, or null. */
  outline: string | null;
  /** Dense bars: one path of 1 px step lines along the stack tops in the outline colour (the line that carries the 3:1), or ''. */
  edge: string;
}

export interface Histogram {
  paths: HistPath[];
  /** Events in the busiest bucket (the scale). */
  max: number;
}

/**
 * The histogram of `buckets` (`[bucket][level index in LEVELS order]`). `plotPx` is the drawn width: where a bar is under
 * {@link MIN_BOX_OUTLINE_PX} wide, a quiet level gets one top-edge line instead of a box outline, so its pale fill stays visible.
 */
export function histogramPaths(buckets: readonly (readonly number[])[], plotPx = 800): Histogram {
  const barPx = (plotPx / Math.max(1, buckets.length)) * BAR;
  const boxed = barPx >= MIN_BOX_OUTLINE_PX;
  let max = 0;
  for (const b of buckets) max = Math.max(max, b.reduce((a, c) => a + c, 0));
  const scale = (HIST_VB - TOP_PAD) / Math.max(1, max);
  const parts = new Map<Level, string[]>(HIST_STACK.map((l) => [l, []]));
  const edges = new Map<Level, string[]>(HIST_STACK.map((l) => [l, []]));
  const x0 = (1 - BAR) / 2;
  /** The previous bucket's top of each level, while the level's edge runs on (null: the run ended). */
  const last = new Map<Level, number | null>();
  buckets.forEach((b, x) => {
    let y = HIST_VB;
    for (const level of HIST_STACK) {
      const count = b[LEVELS.indexOf(level)] ?? 0;
      const h = count <= 0 ? 0 : Math.min(y, Math.max(count * scale, MIN_SEGMENT[level] ?? 0));
      if (h <= 0) {
        last.set(level, null);
        continue;
      }
      y -= h;
      parts.get(level)?.push(`M${(x + x0).toFixed(2)} ${y.toFixed(2)}h${BAR}v${h.toFixed(2)}h-${BAR}z`);
      // The edge of thin bars is one continuous step line along the tops of a run of buckets (the stack-top line of an area chart):
      // separate caps a bar wide would cover only part of a pixel on bars under a pixel wide and be drawn at a share of their colour.
      const top = y.toFixed(2);
      edges.get(level)?.push(last.get(level) == null ? `M${x} ${top}H${x + 1}` : `V${top}H${x + 1}`);
      last.set(level, y);
    }
  });
  const paths = HIST_STACK.map((level) => ({ level, d: parts.get(level)?.join('') ?? '', color: HIST_VARS[level], outline: boxed && OUTLINED_LEVELS.has(level) ? QUIET_EDGE_VAR : null, edge: !boxed && OUTLINED_LEVELS.has(level) ? (edges.get(level)?.join('') ?? '') : '' })).filter((p) => p.d);
  return { paths, max };
}
