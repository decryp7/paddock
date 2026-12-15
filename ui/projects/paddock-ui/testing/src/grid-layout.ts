import * as echarts from 'echarts';

/** A plot box ECharts laid out for one grid, in pixels. */
export interface PlotBox {
  grid: number;
  x: number;
  y: number;
  width: number;
  height: number;
}

/** Where to lay an option out: the chart's size in pixels and the theme registered under `theme`, if any. */
export interface GridLayoutOptions {
  width?: number;
  height?: number;
  theme?: string;
}

// An ECharts option and model are loose nested objects, walked here by key.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Loose = any;

const list = (v: unknown): Loose[] => (Array.isArray(v) ? v : v == null ? [] : [v]);

/** Lays `option` out with the real ECharts (server-side rendering, no canvas) and returns each grid's plot box. */
export function plotBoxes(option: object, o: GridLayoutOptions = {}): PlotBox[] {
  // canvas-font: a unit-test helper laying out plot boxes without a page; it shows no text
  const chart = echarts.init(null, o.theme, { renderer: 'svg', ssr: true, width: o.width ?? 800, height: o.height ?? 400 });
  try {
    chart.setOption(option as echarts.EChartsOption);
    const model = (chart as Loose).getModel();
    return list((option as Loose).grid).map((_, grid) => {
      const r = model.getComponent('grid', grid)?.coordinateSystem?.getRect() ?? { x: 0, y: 0, width: 0, height: 0 };
      return { grid, x: r.x, y: r.y, width: r.width, height: r.height };
    });
  } finally {
    chart.dispose();
  }
}

/**
 * The x axes drawn as one: every group a `dataZoom` moves together or an axis-pointer link ties (the chart's or the tooltip's), and
 * axes that show the same scale (category axes with the same categories, time or value axes with the same fixed ends).
 */
function sharedXAxes(option: Loose): number[][] {
  const xAxes = list(option.xAxis);
  const all = xAxes.map((_, i) => i);
  const groups: number[][] = [];
  for (const z of list(option.dataZoom)) if (Array.isArray(z.xAxisIndex) && z.xAxisIndex.length > 1) groups.push(z.xAxisIndex);
  for (const l of [...list(option.axisPointer?.link), ...list(option.tooltip?.axisPointer?.link)]) {
    const ix = l?.xAxisIndex;
    if (ix === 'all') groups.push(all);
    else if (Array.isArray(ix) && ix.length > 1) groups.push(ix);
  }
  const scale = (a: Loose): string | null =>
    a?.type === 'category' && Array.isArray(a.data) ? `c:${JSON.stringify(a.data)}` : a?.min != null && a?.max != null && typeof a.min !== 'function' ? `v:${a.min}:${a.max}` : null;
  const byScale = new Map<string, number[]>();
  xAxes.forEach((a, i) => {
    const key = scale(a);
    if (key) byScale.set(key, [...(byScale.get(key) ?? []), i]);
  });
  for (const ix of byScale.values()) if (ix.length > 1) groups.push(ix);
  // One group per set of axes, however many links name it.
  const seen = new Set<string>();
  return groups.filter((g) => {
    const key = [...new Set(g)].sort((a, b) => a - b).join(',');
    return seen.has(key) ? false : (seen.add(key), true);
  });
}

/**
 * What is wrong with the layout of a chart option (the family's grid rule, design guide section 7): an empty list when it is right.
 *
 * - Every plot is wider and taller than zero.
 * - A chart with several grids states each grid's insets and sets no `containLabel: true`: with it, each grid's labels move its own
 *   plot, so plots that share an axis no longer line up and a narrow grid can lose its plot to its labels (Dyno's recorder panels
 *   12 px apart, Pitwall's benchmark plot 0 px wide, Debrief's monitor plot shrinking: three times).
 * - Grids whose x axes are drawn as one (a shared `dataZoom`, a linked axis pointer, or the same scale) start and end at the same x.
 */
export function gridLayoutProblems(option: object, o: GridLayoutOptions = {}): string[] {
  const problems: string[] = [];
  const grids = list((option as Loose).grid);
  const boxes = plotBoxes(option, o);
  for (const b of boxes) {
    if (!(b.width >= 1 && b.height >= 1)) problems.push(`grid ${b.grid}: the plot is ${Math.round(b.width)} x ${Math.round(b.height)} px`);
  }
  if (grids.length > 1) {
    grids.forEach((g, i) => {
      if (g?.containLabel === true) problems.push(`grid ${i}: containLabel in a chart of ${grids.length} grids; state the insets instead`);
    });
  }
  const xAxes = list((option as Loose).xAxis);
  for (const group of sharedXAxes(option)) {
    const inGroup = [...new Set(group.map((a) => Number(xAxes[a]?.gridIndex ?? 0)))];
    const first = boxes[inGroup[0] ?? 0];
    for (const g of inGroup.slice(1)) {
      const b = boxes[g];
      if (!first || !b) continue;
      if (Math.abs(b.x - first.x) > 0.5 || Math.abs(b.x + b.width - (first.x + first.width)) > 0.5) {
        problems.push(`grids ${first.grid} and ${g} share an x axis, but their plots span x ${Math.round(first.x)}-${Math.round(first.x + first.width)} and ${Math.round(b.x)}-${Math.round(b.x + b.width)}`);
      }
    }
  }
  return problems;
}
