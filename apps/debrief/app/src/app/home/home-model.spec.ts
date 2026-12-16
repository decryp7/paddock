import { gridLayoutProblems } from '@decryp7/paddock-ui/testing';
import { HomeSummary } from '../core/api.types';
import { HOME_MARKER_BUILT_IN, HOME_MARKER_SEVERITY } from '../core/generated/home';
import { ChartTokens } from '../metrics/chart-theme';
import type { Breadcrumb } from '../core/activity/types';
import { bucketAt, bucketRange, feedItems, historyOption, historyTicks, sparklinePath } from './home-model';

const TOKENS: ChartTokens = {
  text: '#fff',
  muted: '#aaa',
  faint: '#888',
  grid: '#222',
  border: '#333',
  tooltipBg: '#111',
  accentSoft: 'rgba(0,0,255,.1)',
  accent: '#00f',
  series: ['#1', '#2', '#3', '#4'],
  other: '#o',
  surface: '#bg1',
  quietEdge: '#qe',
  levels: { Verbose: '#v', Debug: '#d', Information: '#i', Warning: '#w', Error: '#e', Fatal: '#f' },
  markers: { start: '#s', stop: '#x' },
  fontSans: 'sans',
  fontMono: 'mono',
};

const labels = { level: (l: string) => `L:${l}`, marker: (k: string) => `M:${k}`, markerLane: 'Markers', anomaly: 'Anomaly' };

function summary(patch: Partial<HomeSummary> = {}): HomeSummary {
  return {
    sources: 1,
    events: 30,
    errors: 3,
    warnings: 4,
    from: 1000,
    to: 4000,
    bucketMs: 1000,
    histogram: [
      [0, 0, 5, 1, 0, 0],
      [0, 0, 6, 2, 2, 0],
      [0, 0, 10, 1, 1, 0],
    ],
    errorTrend: [0, 2, 1],
    warningTrend: [1, 2, 1],
    markers: [
      { kind: 'start', role: 'start', severity: 0, bucket: 0, ts: 1000, count: 1, kinds: [{ kind: 'start', count: 1 }] },
      { kind: 'custom', role: 'other', severity: 2, bucket: 2, ts: 3000, count: 3, kinds: [{ kind: 'custom', count: 3 }] },
    ],
    anomalyCount: 1,
    anomalies: [{ kind: 'errorSpike', from: 2000, to: 3000, message: 'Error spike' }],
    exceptionGroups: 0,
    exceptionEvents: 0,
    coverage: { matched: 30, analysed: 30, limits: [] },
    ...patch,
  } as HomeSummary;
}

describe('sparklinePath', () => {
  it('draws a line scaled to the largest value, and nothing for fewer than two points', () => {
    expect(sparklinePath([])).toBe('');
    expect(sparklinePath([3])).toBe('');
    const d = sparklinePath([0, 4, 2], 100, 24);
    expect(d.startsWith('M0.00 23.00L50.00 1.00L100.00 12.00')).toBe(true);
  });

  it('is flat on all zeros', () => {
    expect(sparklinePath([0, 0])).toBe('M0.00 23.00L100.00 23.00');
  });
});

describe('bucketRange and bucketAt', () => {
  it('maps a bucket to its time range and a time to its bucket', () => {
    const s = summary();
    expect(bucketRange(s, 0)).toEqual({ from: 1000, to: 2000 });
    expect(bucketRange(s, 2)).toEqual({ from: 3000, to: 4000 });
    expect(bucketAt(s, 1000)).toBe(0);
    expect(bucketAt(s, 2500)).toBe(1);
    expect(bucketAt(s, 99_000)).toBe(2);
  });

  it('is empty outside the history', () => {
    const s = summary();
    expect(bucketRange(s, -1)).toBeNull();
    expect(bucketRange(s, 3)).toBeNull();
    expect(bucketRange(s, 0.5)).toBeNull();
    expect(bucketRange(summary({ from: null }), 0)).toBeNull();
    expect(bucketRange(summary({ bucketMs: 0 }), 0)).toBeNull();
    expect(bucketAt(summary({ from: null }), 5)).toBe(-1);
  });
});

describe('historyTicks', () => {
  it('gives the short history plot 2 or 3 intervals on a nice whole step (review of ea05e5867, P2-2)', () => {
    expect([0, 1, 4, 7, 10, 11, 38, 120, 999, 12345].map(historyTicks)).toEqual([
      { interval: 1, max: 1 },
      { interval: 1, max: 1 },
      { interval: 2, max: 4 },
      { interval: 5, max: 10 },
      { interval: 5, max: 10 },
      { interval: 5, max: 15 },
      { interval: 20, max: 40 },
      { interval: 50, max: 150 },
      { interval: 500, max: 1000 },
      { interval: 5000, max: 15000 },
    ]);
    for (let peak = 1; peak <= 5000; peak += 7) {
      const { interval, max } = historyTicks(peak);
      expect(max / interval, `${peak}`).toBeLessThanOrEqual(3);
      expect(max, `${peak}`).toBeGreaterThanOrEqual(peak);
    }
  });
});

describe('historyOption', () => {
  it('stacks the levels present in the one level order (quiet at the baseline), with anomalies and markers on their own lane', () => {
    const option = historyOption(summary(), TOKENS, 'utc', labels) as unknown as {
      series: { name: string; stack?: string; type: string; markLine?: unknown; markArea?: { data: unknown[] }; data: unknown[] }[];
      xAxis: { min: number; max: number }[];
    };
    const bars = option.series.filter((x) => x.type === 'bar');
    expect(bars.map((x) => x.name)).toEqual(['L:Information', 'L:Warning', 'L:Error']);
    expect(new Set(bars.map((x) => x.stack))).toEqual(new Set(['events']));
    expect(option.xAxis[0]).toMatchObject({ min: 1000, max: 4000 });
    // Markers are shapes on a lane under the plot, never rules through the bars.
    expect(option.series.some((x) => x.markLine)).toBe(false);
    const lanes = option.series.filter((x) => x.type === 'scatter');
    expect(lanes.reduce((n, x) => n + x.data.length, 0)).toBe(2);
    // The anomaly band is on the lane, never a tint behind the bars (a bar on it lost its 3:1): on its first series, once.
    expect(lanes.flatMap((x) => (x as { markArea?: { data: unknown[] } }).markArea?.data ?? [])).toHaveLength(1);
    expect(bars.some((x) => x.markArea)).toBe(false);
    // Bucket centres on the x axis.
    // A zero is empty data: the outline of a quiet level would draw a zero-height bar as a line.
    expect(bars.find((x) => x.name === 'L:Error')?.data[0]).toMatchObject({ value: [1500, null] });
  });

  it('rounds only the top of each bucket\'s stack (the family rule, stackCorners): Warning where no Error sits on it', () => {
    const option = historyOption(summary(), TOKENS, 'utc', labels) as unknown as { series: { name: string; type: string; itemStyle?: { borderRadius?: unknown }; data: unknown[] }[] };
    const corners = (name: string) => option.series.find((x) => x.name === name)!.data.map((d) => (d as { itemStyle?: { borderRadius?: unknown } }).itemStyle?.borderRadius);
    expect(corners('L:Information')).toEqual([0, 0, 0]);
    expect(corners('L:Warning')).toEqual([[2, 2, 0, 0], 0, 0]);
    expect(corners('L:Error')).toEqual([0, [2, 2, 0, 0], [2, 2, 0, 0]]);
    expect(option.series.find((x) => x.name === 'L:Error')!.itemStyle?.borderRadius, 'no corner on the whole series').toBeUndefined();
  });

  it('lines the history plot and its markers lane up under one time axis, with no containLabel (design guide, section 7)', () => {
    for (const width of [480, 1100]) expect(gridLayoutProblems(historyOption(summary(), TOKENS, 'utc', labels)!, { width, height: 220 })).toEqual([]);
  });

  it('edges the markers on their lane in the chart surface, so a marker never merges with a bar of its colour', () => {
    const option = historyOption(summary(), TOKENS, 'utc', labels) as unknown as { series: { type: string; itemStyle?: { borderColor?: string; borderWidth?: number } }[] };
    for (const lane of option.series.filter((x) => x.type === 'scatter')) expect(lane.itemStyle).toMatchObject({ borderColor: TOKENS.surface, borderWidth: 1 });
  });

  it('separates the level segments with a 1 px border in the chart surface, ECharts\' own (user decisions 267 and 269)', () => {
    const option = historyOption(summary(), TOKENS, 'utc', labels) as unknown as { series: { type: string; stack?: string; itemStyle?: { borderColor?: string; borderWidth?: number } }[] };
    const levels = option.series.filter((x) => x.type === 'bar');
    expect(levels.length).toBeGreaterThan(1);
    // The quiet levels' border is their edge in the quiet edge colour; pd-chart keeps the gap beside an edged segment.
    for (const s of levels) expect(s.itemStyle).toMatchObject({ borderColor: (s as { name?: string }).name === 'L:Information' ? TOKENS.quietEdge : TOKENS.surface, borderWidth: 1 });
    expect(option.series.some((x) => x.type === 'custom'), 'no custom series').toBe(false);
  });

  it('edges the quiet levels (Information) in the quiet edge colour, as ECharts\' own border, and gives Error and Warning the gap', () => {
    const option = historyOption(summary(), TOKENS, 'utc', labels) as unknown as { series: { name: string; type: string; itemStyle?: { borderColor?: string } }[] };
    const edge = (name: string) => option.series.find((x) => x.name === name)?.itemStyle?.borderColor;
    expect(edge('L:Information')).toBe(TOKENS.quietEdge);
    expect(edge('L:Warning')).toBe(TOKENS.surface);
    expect(edge('L:Error')).toBe(TOKENS.surface);
    expect(option.series.some((x) => x.type === 'custom'), 'no outline series').toBe(false);
  });

  it('has nothing to draw without timestamps or events', () => {
    expect(historyOption(summary({ from: null, to: null }), TOKENS, 'utc', labels)).toBeNull();
    expect(historyOption(summary({ histogram: [] }), TOKENS, 'utc', labels)).toBeNull();
  });
});

describe('feedItems', () => {
  const crumb = (operation: string, outcome: 'ok' | 'error' = 'ok', i = 0): Breadcrumb => ({ time: `2026-01-01T00:00:0${i}Z`, operation, trigger: 'menu', operationId: `op${i}`, outcome, window: 'main' });

  it('lists the latest user actions newest first, leaving out bookkeeping, and marks failures', () => {
    const crumbs = [crumb('file.openFiles', 'ok', 1), crumb('selection.change', 'ok', 2), crumb('timeRange.set', 'ok', 3), crumb('export.run', 'error', 4)];
    const items = feedItems(crumbs, (c) => `T:${c.operation}`);
    expect(items.map((i) => i.label)).toEqual(['T:export.run', 'T:file.openFiles']);
    expect(items.map((i) => i.failed)).toEqual([true, false]);
  });

  it('shows at most n entries', () => {
    const crumbs = Array.from({ length: 20 }, (_, i) => crumb('a.b', 'ok', i % 10));
    expect(feedItems(crumbs, (c) => c.operation)).toHaveLength(8);
    expect(feedItems(crumbs, (c) => c.operation, 3)).toHaveLength(3);
  });
});

/** The first bucket starts at the summary's `from`; a marker's time is late in its bucket, so it is never at the bucket's centre. */
const BUCKET_MS = 1000;
const FROM = 1000;

/** A bucket's marker as the engine sends it (role and severity from the generated table, the list of kinds most severe first); `others` are the lesser kinds in the bucket. */
function marker(kind: string, bucket: number, others: [string, number][] = [], count = 1): HomeSummary['markers'][number] {
  const role = HOME_MARKER_BUILT_IN[kind] ?? 'other';
  return { kind, role, severity: HOME_MARKER_SEVERITY[role], bucket, ts: FROM + bucket * BUCKET_MS + 900, count, kinds: [{ kind, count }, ...others.map(([k, n]) => ({ kind: k, count: n }))] };
}

/** A history of 40 buckets, so every marker's bucket is inside the plot. */
const WIDE = { to: FROM + 40 * BUCKET_MS, histogram: Array.from({ length: 40 }, () => [0, 0, 1, 0, 0, 0]) } as Partial<HomeSummary>;

const MARKER_COLOURS = { fatal: '#f', error: '#e', exception: '#x', warning: '#w', start: '#s', stop: '#o' };

describe('one marker per bucket: the most severe kind, every kind in its tooltip (user decision 428)', () => {
  type Lane = { id: string; type: string; symbol?: string; data: { value: number[]; tooltip?: { formatter: string }; itemStyle?: { color?: string } }[] };
  const lanes = (m: HomeSummary['markers']) =>
    (historyOption(summary({ ...WIDE, markers: m, anomalies: [] }), { ...TOKENS, markers: MARKER_COLOURS }, 'utc', labels) as unknown as { series: Lane[] }).series.filter((x) => x.type === 'scatter');

  it('shows Error for a bucket with Error and Warning, and lists both with their counts in its tooltip', () => {
    const shown = lanes([marker('error', 1, [['warning', 4]], 2)]).flatMap((l) => l.data);
    expect(shown).toHaveLength(1);
    expect(shown[0]!.itemStyle?.color).toBe('#e');
    expect(shown[0]!.tooltip?.formatter).toContain('M:error');
    expect(shown[0]!.tooltip?.formatter).toContain('×2');
    expect(shown[0]!.tooltip?.formatter).toContain('M:warning');
    expect(shown[0]!.tooltip?.formatter).toContain('×4');
  });

  it('draws the roles in the severity order, the most severe last so it ends on top: fatal, error, exception, warning, other, stop, start', () => {
    const order = ['fatal', 'error', 'exception', 'warning', 'custom', 'stop', 'start'];
    const markers = order.map((k, i) => marker(k, i));
    // Handed in the opposite order, drawn in the same one.
    const drawn = lanes([...markers].reverse())
      .filter((l) => l.data.length)
      .map((l) => l.data.map((d) => d.itemStyle?.color));
    expect(drawn.flat()).toEqual(['#s', '#o', TOKENS.muted, '#w', '#x', '#e', '#f']);
  });

  it('draws each role with a symbol of its own (Fatal included), from the role the engine sends and never from the kind name, one series per role with an id', () => {
    const drawn = lanes([marker('fatal', 0), marker('exception', 1), marker('error', 2), marker('warning', 3), marker('custom', 4), marker('stop', 5), marker('start', 6)]).filter((l) => l.data.length);
    const ids = drawn.map((l) => l.id);
    expect(new Set(ids).size).toBe(ids.length);
    const symbols = new Map(drawn.map((l) => [l.id, l.symbol]));
    expect(symbols.get('marker-fatal')).toBe('pin');
    expect(symbols.get('marker-error')).toBe('circle');
    expect(symbols.get('marker-exception')).toBe('diamond');
    expect(symbols.get('marker-warning')).toBe('triangle');
    expect(symbols.get('marker-other')).toBe('arrow');
    // The roles that must differ by shape alone (WCAG 1.4.1): every problem kind has its own symbol.
    expect(new Set(['fatal', 'error', 'exception', 'warning', 'other'].map((r) => symbols.get(`marker-${r}`))).size).toBe(5);
    // A kind named like a built-in one but with another role follows its role: `crash` is `other`, drawn as `other`.
    const named = lanes([{ ...marker('crash', 0), role: 'other' }]).find((l) => l.data.length);
    expect(named?.symbol).toBe('arrow');
  });

  it('draws a marker at the centre of its bucket, one bucket from its neighbour, whatever time its first event has', () => {
    // Buckets 0 and 1: the first marker's event is at the end of its bucket, the second's at the start of the next (2 ms apart).
    const early = { ...marker('error', 0), ts: FROM + BUCKET_MS - 1 };
    const late = { ...marker('exception', 1), ts: FROM + BUCKET_MS + 1 };
    const [a, b] = lanes([early, late]).flatMap((l) => l.data).map((d) => d.value[0]!).sort((x, y) => x - y);
    expect(b! - a!).toBe(BUCKET_MS);
    expect(a).toBe(FROM + BUCKET_MS / 2);
    // The bars sit at the same centres.
    const option = historyOption(summary({ ...WIDE, markers: [early], anomalies: [] }), TOKENS, 'utc', labels) as unknown as { series: { type: string; data: { value: number[] }[] }[] };
    expect(option.series.find((x) => x.type === 'bar')!.data[0]!.value[0]).toBe(a);
  });
});

describe('the markers lane draws the same stack whatever was drawn before', () => {
  /** Draws `options` in turn on one ECharts instance (server-side SVG: no DOM) and reads the marker symbols' stacking order, bottom first. */
  async function stackAfter(options: Record<string, unknown>[]): Promise<string[]> {
    const core = await import('echarts/core');
    const [charts, components, renderers] = await Promise.all([import('echarts/charts'), import('echarts/components'), import('echarts/renderers')]);
    core.use([charts.BarChart, charts.ScatterChart, components.GridComponent, renderers.SVGRenderer]);
    const chart = core.init(null, undefined, { renderer: 'svg', ssr: true, width: 600, height: 240 });
    try {
      for (const option of options) chart.setOption(option, { notMerge: true });
      const shapes = (chart.getZr().storage.getDisplayList(true) as { z: number; type: string; style?: { fill?: string } }[]).filter((e) => e.z === 4);
      return shapes.filter((e) => e.type === 'path').map((e) => e.style?.fill ?? '');
    } finally {
      chart.dispose();
    }
  }

  const colours = { ...TOKENS, markers: MARKER_COLOURS };
  const draw = (m: HomeSummary['markers']) => historyOption(summary({ ...WIDE, markers: m, anomalies: [] }), colours, 'utc', labels) as Record<string, unknown>;

  // Fatal over Error over Exception, as rendered: the SVG's paint order, not the option's series order.
  it('paints Fatal over Error over Exception over Warning over the lifecycle kinds, whatever order the markers come in', async () => {
    const order = ['fatal', 'error', 'exception', 'warning', 'stop', 'start'];
    const markers = order.map((k, i) => marker(k, i));
    const expected = ['#s', '#o', '#w', '#x', '#e', '#f'];
    // Only the marker symbols' fills: the stacked bars share the z of the lane's first series.
    const painted = async (m: HomeSummary['markers']) => (await stackAfter([draw(m)])).filter((fill) => expected.includes(fill));
    expect(await painted(markers)).toEqual(expected);
    expect(await painted([...markers].reverse())).toEqual(expected);
  });

  // ECharts keeps an updated symbol where it was in its group and adds a re-made one (its shape changed) at the end, so with every
  // symbol at the same z2 the overlap of neighbours followed the history: a chart drawn after the placeholder (or after another time
  // range) stacked its markers differently from the same data drawn first. 2026-12-15, Debrief home goldens under lazy ECharts.
  it('draws markers over each other in one order, drawn first or after other data', async () => {
    const kinds = ['start', 'warning', 'fatal', 'error', 'exception'];
    const markers = (n: number, shift: number) => Array.from({ length: n }, (_, i) => marker(kinds[(i + shift) % kinds.length]!, i));
    const fresh = await stackAfter([draw(markers(24, 0))]);
    // Before: the same markers but every third one of another role, so some symbols are kept and some are made again.
    const before = markers(30, 0).map((m, i) => (i % 3 === 0 ? marker('fatal', i) : m));
    const afterOther = await stackAfter([draw(before), draw(markers(24, 0))]);
    expect(fresh.length).toBeGreaterThan(0);
    expect(afterOther).toEqual(fresh);
  });
});
