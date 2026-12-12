/** The parts of a series' look that a legend swatch has to repeat: the fill, the border and the decal. */
export interface KeyStyle {
  color?: unknown;
  borderColor?: unknown;
  borderWidth?: unknown;
  decal?: unknown;
}

interface SeriesLike {
  name?: string;
  itemStyle?: KeyStyle;
}
interface LegendLike {
  itemStyle?: KeyStyle;
  data?: (string | { name: string; itemStyle?: KeyStyle })[];
}

const pick = (s: KeyStyle | undefined): KeyStyle => ({ color: s?.color, borderColor: s?.borderColor, borderWidth: s?.borderWidth, decal: s?.decal });
const defined = (s: KeyStyle): KeyStyle => Object.fromEntries(Object.entries(s).filter(([, v]) => v !== undefined));

/** The look of a series' bar as its `itemStyle` draws it: fill, border and decal. */
export function seriesMarkStyle(option: unknown, name: string): KeyStyle {
  const series = ((option as { series?: SeriesLike[] }).series ?? []).find((s) => s.name === name);
  if (!series) throw new Error(`no series named ${name}`);
  return defined(pick(series.itemStyle));
}

/**
 * The look of a series' legend swatch, as ECharts builds it: the series' own style, then `legend.itemStyle`, then the legend entry's
 * own `itemStyle` (an entry of `legend.data` given as an object). A swatch that must show something the bar draws another way (an outline
 * carried by a separate line series) has to say so in its entry, and a spec compares this with the mark.
 */
export function legendKeyStyle(option: unknown, name: string): KeyStyle {
  const legend = (option as { legend?: LegendLike }).legend;
  const entry = (legend?.data ?? []).find((e) => (typeof e === 'string' ? e : e.name) === name);
  const own = typeof entry === 'object' ? entry.itemStyle : undefined;
  return defined(pick({ ...pick(legend?.itemStyle ? { ...legend.itemStyle } : undefined), ...(seriesMarkStyle(option, name) as KeyStyle), ...(own ?? {}) }));
}
