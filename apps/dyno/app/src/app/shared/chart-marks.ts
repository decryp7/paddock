import type { ThemeTokens } from './tokens';

/*
 * The series look Dyno's charts used to take from the paddock ECharts theme, stated here: the theme carries look only (fonts,
 * ink, split lines, the tooltip and legend text) since a theme default overrode an app's own value three times (user decision
 * 254). Spread a constant first, so a series' own keys still win.
 */

/** A line: a 4 px circle on hover, sampled, gaps left open, straight, and the hovered series in front with a 2 px stroke. */
export const LINE = { symbol: 'circle', symbolSize: 4, sampling: 'lttb', connectNulls: false, smooth: false, emphasis: { focus: 'series', lineStyle: { width: 2 } } } as const;

/** A bar: a 25% gap between categories, and a little fade on hover. */
export const BAR = { barCategoryGap: '25%', emphasis: { itemStyle: { opacity: 0.85 } } } as const;

/**
 * An event marker: a 1 px edge in the card surface (Dyno's surface 2, which is paddock's surface 1), so touching markers stay apart,
 * drawn at full colour: ECharts draws a scatter at 0.8 opacity by default, which washed the olive ring to 2.83:1 (round 10 P2-11;
 * WCAG 1.4.11 needs 3:1, and the event colours reach it only as they are).
 */
export function markerEdge(t: Pick<ThemeTokens, 'surface2'>): { borderColor: string; borderWidth: number; opacity: number } {
  return { borderColor: t.surface2, borderWidth: 1, opacity: 1 };
}
