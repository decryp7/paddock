/**
 * Marks drawn beneath the data (user decision 329): a reference line, an event marker or a band (ECharts' `markLine` and `markArea`)
 * sits under the series it belongs to, as Highcharts' plot lines and bands and Grafana's thresholds and annotations do, and never
 * casts a halo. A halo in the surface colour over bars washed out the bars it crossed (Debrief's event markers over Error and Warning,
 * round 9; Dyno's reference line before decision 277).
 */

/** The `z` of a mark: below a series' own 2 (ECharts' default for bars and lines), above the axes' split lines (0). */
export const MARK_Z = 1;

/** The mark kinds that draw beneath the data: lines and bands. A `markPoint` (a dot on a line) stays with its line. */
const BENEATH = ['markLine', 'markArea'] as const;

type Obj = Record<string, unknown>;
const isObj = (v: unknown): v is Obj => !!v && typeof v === 'object' && !Array.isArray(v);

/** A line or item style without its shadow (the halo): `shadowBlur` and `shadowColor` taken out, the rest kept. */
function noHalo(style: unknown): unknown {
  if (!isObj(style) || !('shadowBlur' in style || 'shadowColor' in style)) return style;
  const { shadowBlur: _b, shadowColor: _c, shadowOffsetX: _x, shadowOffsetY: _y, ...rest } = style;
  return rest;
}

/** One mark component with `z` {@link MARK_Z} and no halo on it or on any of its data items. */
function beneath(mark: Obj): Obj {
  const data = Array.isArray(mark['data'])
    ? mark['data'].map((d) => (Array.isArray(d) ? d.map((e) => (isObj(e) ? { ...e, lineStyle: noHalo(e['lineStyle']), itemStyle: noHalo(e['itemStyle']) } : e)) : isObj(d) ? { ...d, lineStyle: noHalo(d['lineStyle']), itemStyle: noHalo(d['itemStyle']) } : d))
    : mark['data'];
  const out: Obj = { ...mark, z: MARK_Z, lineStyle: noHalo(mark['lineStyle']), itemStyle: noHalo(mark['itemStyle']) };
  if (data !== undefined) out['data'] = data;
  // Keys the mark did not have stay absent (an undefined style would be merged as "none" by nothing, but keeps the option small).
  for (const k of ['lineStyle', 'itemStyle'] as const) if (out[k] === undefined) delete out[k];
  return out;
}

/**
 * The option with every series' `markLine` and `markArea` drawn beneath the data and without a halo (decision 329). pd-chart applies it
 * to every option it draws, a spec's and an app's own; an export applies it too. Series without marks, and the rest of the option, are
 * returned as they are. Pure.
 */
export function marksBeneath<T extends object>(option: T): T {
  const series = (option as Obj)['series'];
  const list = Array.isArray(series) ? series : isObj(series) ? [series] : null;
  if (!list || !list.some((s) => isObj(s) && BENEATH.some((k) => isObj(s[k])))) return option;
  const next = list.map((s) => {
    if (!isObj(s) || !BENEATH.some((k) => isObj(s[k]))) return s;
    const out: Obj = { ...s };
    for (const k of BENEATH) if (isObj(s[k])) out[k] = beneath(s[k]);
    return out;
  });
  return { ...option, series: Array.isArray(series) ? next : next[0] } as T;
}
