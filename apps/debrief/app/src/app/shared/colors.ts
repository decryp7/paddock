import { Level } from '../core/api.types';

/** Validated categorical slots; anything beyond folds into "Other". Never cycle. */
export const SERIES_VARS = ['var(--s1)', 'var(--s2)', 'var(--s3)', 'var(--s4)'];
export const OTHER_VAR = 'var(--s-other)';

/** The token of the surface charts are drawn on (`--bg-1`): the stripes of Other's hatch and the casings of named lines are this colour. */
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

/** Chart fill per level: the quiet levels are pale so the problems (Warning, Error, Fatal) stand out. */
export const HIST_VARS: Record<Level, string> = { ...LEVEL_VARS, Verbose: 'var(--hist-verbose)', Debug: 'var(--hist-debug)', Information: 'var(--hist-info)' };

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
