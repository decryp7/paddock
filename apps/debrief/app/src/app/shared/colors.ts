import { Level } from '../core/api.types';

/** Validated categorical slots; anything beyond folds into "Other". Never cycle. */
export const SERIES_VARS = ['var(--s1)', 'var(--s2)', 'var(--s3)', 'var(--s4)'];
export const OTHER_VAR = 'var(--s-other)';

/**
 * The token of the surface the stripes of Other's hatch and the halo of named lines are drawn in (`--bg-1`). It sets an ink, not the
 * surfaces marks are measured on. Debrief draws its charts on bg-1 (the timeline histogram, the metrics cards, the flame graph) and on
 * bg-2 (the timeline minimap, the process monitor's cards), measured 2026-12-03 in the calm theme, light and dark, by walking from every
 * chart canvas and histogram SVG to the first ancestor with a background; the home tiles and the dashboard tiles set bg-2 in their
 * styles. No chart sat on bg-0, bg-3, bg-hover, bg-active or bg-sel. The token test measures every mark on both (`--pd-surface-1`,
 * `--pd-surface-2`), and the stripes against the fill they are drawn on, which holds on either surface.
 */
export const CHART_SURFACE_TOKEN = 'bg-1';

/**
 * The second cue of the folded "Other": a diagonal hatch of surface-coloured stripes over its neutral fill. The stripes are the chart
 * surface, so they differ from the fill exactly as much as the fill differs from the surface (3:1 or more), and they make Other recede:
 * about two fifths of its area is the surface. The same geometry is drawn by ECharts (`otherDecal`) and the flame graph's canvas.
 */
export const OTHER_HATCH = { stripePx: 2, gapPx: 3, angle: Math.PI / 4 } as const;

/** The ECharts decal of an Other bar and its legend key: {@link OTHER_HATCH} in `surface` (the chart surface, `--bg-1`). */
export function otherDecal(surface: string): { symbol: 'rect'; dashArrayX: number[]; dashArrayY: number[]; rotation: number; color: string } {
  return { symbol: 'rect', dashArrayX: [1, 0], dashArrayY: [OTHER_HATCH.stripePx, OTHER_HATCH.gapPx], rotation: OTHER_HATCH.angle, color: surface };
}

export const LEVEL_VARS: Record<Level, string> = {
  Verbose: 'var(--lvl-verbose)',
  Debug: 'var(--lvl-debug)',
  Information: 'var(--lvl-info)',
  Warning: 'var(--lvl-warn)',
  Error: 'var(--lvl-error)',
  Fatal: 'var(--lvl-fatal)',
};

export const LEVEL_CODES: Record<Level, string> = {
  Verbose: 'VRB',
  Debug: 'DBG',
  Information: 'INF',
  Warning: 'WRN',
  Error: 'ERR',
  Fatal: 'FTL',
};

/**
 * Chart fill per level: the quiet levels are pale so the problems (Warning, Error, Fatal) stand out, and neighbours in {@link LEVEL_STACK}
 * differ in luminance, not only in hue (the problem levels by 1.5:1 or more).
 */
export const HIST_VARS: Record<Level, string> = {
  Verbose: 'var(--hist-verbose)',
  Debug: 'var(--hist-debug)',
  Information: 'var(--hist-info)',
  Warning: 'var(--hist-warn)',
  Error: 'var(--hist-error)',
  Fatal: 'var(--hist-fatal)',
};

/**
 * The one stack order of every level chart (the timeline histogram, the metrics charts split by level, the home history), from the
 * baseline: the quiet levels at the bottom and the problems on top, where the stack's outline is read. The token test measures every
 * pair of neighbours in this order.
 */
export const LEVEL_STACK: readonly Level[] = ['Verbose', 'Debug', 'Information', 'Warning', 'Error', 'Fatal'];

/** The outline of the quiet levels' bars (`--hist-quiet-edge`): its own token, apart from Other, so neither can make the other loud. */
export const QUIET_EDGE_VAR = 'var(--hist-quiet-edge)';

/**
 * The quiet levels: their pale fills are under 3:1 on the chart surfaces, so each is also drawn with a 1 px outline in the quiet edge
 * colour (`--hist-quiet-edge`, 3:1 on the surface it borders and no louder than Warning): the hollow technique, as Grafana's bars with a fill
 * opacity and a line width, so a bar is a mark at 3:1 whatever its fill.
 */
export const OUTLINED_LEVELS: ReadonlySet<Level> = new Set<Level>(['Verbose', 'Debug', 'Information']);
/** The outline colour a level's bars carry (`outline` for a quiet level, nothing for another): a flag the chart wrapper turns into a box outline or a stack-top line by bar width. */
export function levelOutline(level: Level, outline: string): string | undefined {
  return OUTLINED_LEVELS.has(level) ? outline : undefined;
}

export const MARKER_VARS: Record<string, string> = {
  start: 'var(--mk-start)',
  stop: 'var(--mk-stop)',
  fatal: 'var(--mk-fatal)',
  exception: 'var(--mk-exception)',
  error: 'var(--mk-error)',
  warning: 'var(--mk-warning)',
};

/** Colours for capture groups in the extractor preview. */
export const CAPTURE_VARS = ['var(--s1)', 'var(--s2)', 'var(--s4)', 'var(--s3)'];
