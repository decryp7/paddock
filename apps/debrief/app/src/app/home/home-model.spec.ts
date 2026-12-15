import { gridLayoutProblems } from '@decryp7/paddock-ui/testing';
import { HomeSummary } from '../core/api.types';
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
      { kind: 'start', ts: 1000, count: 1 },
      { kind: 'custom', ts: 3000, count: 3 },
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

  // ECharts keeps an updated symbol where it was in its group and adds a re-made one (its shape changed) at the end, so with every
  // symbol at the same z2 the overlap of neighbours followed the history: a chart drawn after the placeholder (or after another time
  // range) stacked its markers differently from the same data drawn first. 2026-12-15, Debrief home goldens under lazy ECharts.
  it('draws markers over each other in one order, drawn first or after other data', async () => {
    const kinds = ['start', 'warn', 'crash', 'other'];
    const markers = (n: number, shift: number) => Array.from({ length: n }, (_, i) => ({ kind: kinds[(i + shift) % kinds.length]!, ts: 1000 + i * 40, count: 1 }));
    const colours = { ...TOKENS, markers: { start: '#s', warn: '#w', crash: '#c' } };
    const draw = (m: HomeSummary['markers']) => historyOption(summary({ markers: m, anomalies: [] }), colours, 'utc', labels) as Record<string, unknown>;
    const fresh = await stackAfter([draw(markers(24, 0))]);
    // Before: the same markers but every third one of another shape, so some symbols are kept and some are made again.
    const before = markers(30, 0).map((m, i) => (i % 3 === 0 ? { ...m, kind: 'crash' } : m));
    const afterOther = await stackAfter([draw(before), draw(markers(24, 0))]);
    expect(fresh.length).toBeGreaterThan(0);
    expect(afterOther).toEqual(fresh);
  });
});
