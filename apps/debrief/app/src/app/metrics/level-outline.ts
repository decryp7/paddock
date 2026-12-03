import type { EChartsCoreOption } from 'echarts/core';
import { MIN_BOX_OUTLINE_PX } from '../timeline/histogram';

/** Bars use about this share of their slot (ECharts' default 20% gap between categories). */
const BAR_SHARE = 0.8;

interface Point {
  x: unknown;
  y: number | null;
}

interface SeriesLike {
  type?: string;
  name?: string;
  stack?: string;
  data?: unknown[];
  itemStyle?: Record<string, unknown>;
  /** Set by the option builders on a quiet level's bars (the outline colour, `--hist-quiet-edge`) and on Other's (its own fill). Removed here, ECharts never sees it. */
  debriefOutline?: string;
  [key: string]: unknown;
}

const pointOf = (d: unknown): Point => {
  if (Array.isArray(d)) return { x: d[0], y: typeof d[1] === 'number' ? d[1] : null };
  if (typeof d === 'number') return { x: undefined, y: d };
  return { x: undefined, y: null };
};

/**
 * Turns the outline flag into what is drawn at this width (the quiet levels' fills are pale and under 3:1, so each is outlined; Other is
 * edged in its own colour so its hatch never breaks its outline; and a 1 px outline on a 3 px bar would cover the whole fill):
 * - a bar `MIN_BOX_OUTLINE_PX` wide or more gets a 1 px box outline;
 * - a thinner bar gets none, and the level gets one stack-top line instead (a line series through the tops of that level's segments,
 *   the usual area-chart practice): the line carries the 3:1 and the pale fill stays.
 * The added line series are silent, out of the tooltip and out of the legend (the legend lists the bar series only).
 */
export function applyLevelOutlines(option: EChartsCoreOption, plotPx: number): EChartsCoreOption {
  const list = (option as { series?: unknown }).series;
  if (!Array.isArray(list) || !list.some((s) => (s as SeriesLike).debriefOutline)) return option;
  const totals = new Map<string, number[]>();
  const out: SeriesLike[] = [];
  const edges: SeriesLike[] = [];
  const names: string[] = [];
  /** Legend entries of outlined series: the swatch shows the same outline as the bar, whichever way the bar draws it. */
  const outlines = new Map<string, string>();
  for (const raw of list as SeriesLike[]) {
    const { debriefOutline, ...series } = raw;
    out.push(series);
    if (series.name) names.push(series.name);
    if (series.type !== 'bar' || !Array.isArray(series.data)) continue;
    const points = series.data.map(pointOf);
    const sums = totals.get(series.stack ?? series.name ?? '') ?? points.map(() => 0);
    points.forEach((p, i) => (sums[i] = (sums[i] ?? 0) + (p.y ?? 0)));
    totals.set(series.stack ?? series.name ?? '', sums);
    if (!debriefOutline) continue;
    if (series.name) outlines.set(series.name, debriefOutline);
    const barPx = (plotPx / Math.max(1, points.length)) * BAR_SHARE;
    if (barPx >= MIN_BOX_OUTLINE_PX) {
      series.itemStyle = { ...series.itemStyle, borderColor: debriefOutline, borderWidth: 1 };
    } else {
      edges.push({
        type: 'line',
        name: `${series.name ?? ''} (top edge)`,
        step: 'middle',
        showSymbol: false,
        silent: true,
        animation: false,
        legendHoverLink: false,
        tooltip: { show: false },
        lineStyle: { color: debriefOutline, width: 1 },
        itemStyle: { color: debriefOutline },
        z: 4,
        // Where this level has no segment there is no edge (a gap, not a line along the stack below).
        data: points.map((p, i) => [p.x, (p.y ?? 0) > 0 ? sums[i] : null]),
      });
    }
  }
  const legend = (option as { legend?: Record<string, unknown> }).legend;
  if (!legend) return { ...option, series: [...out, ...edges] } as EChartsCoreOption;
  const entries = ((legend['data'] as unknown[] | undefined) ?? names).map((e) => (typeof e === 'string' ? { name: e } : (e as { name: string })));
  const data = entries.map((e) => {
    const outline = outlines.get(e.name);
    return outline ? { ...e, itemStyle: { ...(e as { itemStyle?: object }).itemStyle, borderColor: outline, borderWidth: 1 } } : e;
  });
  return { ...option, series: [...out, ...edges], legend: { ...legend, data } } as EChartsCoreOption;
}
