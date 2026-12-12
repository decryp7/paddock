import { BUCKET_BAR_PX } from '@decryp7/paddock-ui/chart';
import type { HistoryPoint, PitwallEvent } from '../../core/api.types';
import { demoHistory, demoUsageSeries } from '../../core/mock-data';
import { THEME_TOKENS } from '../theme-tokens';
import { MAX_BARS, bucketKeyed, bucketRange, bucketSpan, requestBars, requestBucketMs, eventMark, foldKeyed, laneRows, latencyChart, latencyUnit, memoryChart, stackedLegend, stackedRequestsChart, throughputChart, timeLabel, usageChart } from './chart-options';

const t = THEME_TOKENS.dark;
const NOW = new Date(2026, 9, 22, 14, 30).getTime();
const h = demoHistory('1h', NOW);

type Opt = Record<string, unknown> & { series: Record<string, unknown>[] };
const ev = (kind: PitwallEvent['kind'], reason: PitwallEvent['reason'], at = NOW - 1000): PitwallEvent => ({ id: 1, at, kind, severity: 'info', message: 'm <b>', modelId: null, appId: null, reason });

describe('chart options', () => {
  it('does not animate for a user who prefers reduced motion (and so a documentation shot is the same every run)', () => {
    const real = window.matchMedia;
    const stub = (reduce: boolean) =>
      (window.matchMedia = ((q: string) => ({ matches: reduce && q.includes('prefers-reduced-motion'), media: q }) as MediaQueryList) as typeof window.matchMedia);
    try {
      stub(true);
      expect((memoryChart({ points: h.points, events: h.events, range: '1h', stepMs: h.stepMs, zoom: true }, t) as unknown as Opt)['animation']).toBe(false);
      stub(false);
      expect((memoryChart({ points: h.points, events: h.events, range: '1h', stepMs: h.stepMs, zoom: true }, t) as unknown as Opt)['animation']).toBe(true);
    } finally {
      window.matchMedia = real;
    }
  });

  it('labels time by range', () => {
    const at = new Date(2026, 9, 22, 9, 5).getTime();
    expect(timeLabel('1h')(at)).toBe('09:05');
    expect(timeLabel('24h')(at)).toBe('09:05');
    expect(timeLabel('7d')(at)).toBe('22 Oct');
    expect(timeLabel('30d')(at)).toBe('22 Oct');
  });

  it('marks loads, releases by reason and restarts', () => {
    expect(eventMark(ev('modelLoaded', null), t)).toMatchObject({ glyph: '▲', shape: 'triangle', color: t.text2 });
    expect(eventMark(ev('modelUnloaded', 'pressure'), t)).toMatchObject({ shape: 'diamond', color: t.bad });
    expect(eventMark(ev('modelUnloaded', 'failed'), t)!.color).toBe(t.bad);
    expect(eventMark(ev('modelUnloaded', 'manual'), t)).toMatchObject({ shape: 'circle', color: t.text2 });
    expect(eventMark(ev('contextReleased', 'idle'), t)!.color).toBe(t.text2);
    expect(eventMark(ev('contextReleased', 'idle'), t)!.label).toBe('Released (idle)');
    expect(eventMark(ev('modelUnloaded', null), t)!.label).toBe('Released (manual)');
    expect(eventMark(ev('modelUnloaded', 'evicted'), t)!.label).toBe('Released (made room)');
    expect(eventMark(ev('engineRestarted', null), t)).toMatchObject({ glyph: '■', shape: 'rect' });
    expect(eventMark(ev('download', null), t)).toBeNull();
  });

  it('puts lane markers that would touch in a second row, never one over another (round 10 P2-12)', () => {
    // Greedy in time: a marker goes in the first row whose last marker is at least the gap away.
    expect(laneRows([0, 100, 105, 200, 203, 204], 10)).toEqual([0, 0, 1, 0, 1, 0]);
    // Two rows taken: the third goes where the last marker is farthest (overlap only past two at one spot).
    expect(laneRows([0, 1, 2], 10)).toEqual([0, 1, 0]);
    expect(laneRows([], 10)).toEqual([]);
    // In the chart: 13:47's two loads (the review's picture) sit in two rows, and one alone stays centred.
    const near = [ev('modelLoaded', null, NOW - 60_000), ev('modelLoaded', null, NOW - 59_000), ev('modelUnloaded', 'manual', NOW - 30 * 60_000)];
    const o = memoryChart({ points: h.points, events: near, range: '1h', stepMs: h.stepMs }, t) as unknown as Opt;
    const ys = (o.series.at(-1)!['data'] as { value: [number, number] }[]).map((m) => m.value[1]);
    expect(new Set(ys.slice(0, 2)).size).toBe(2);
    expect(ys[2]).toBe(ys[0]);
    const lone = memoryChart({ points: h.points, events: [near[2]!], range: '1h', stepMs: h.stepMs }, t) as unknown as Opt;
    expect((lone.series.at(-1)!['data'] as { value: [number, number] }[])[0]!.value[1]).toBe(0.5);
  });

  it('draws memory with one axis, event marks and an escaping tooltip', () => {
    const o = memoryChart({ points: h.points, events: [...h.events, ev('download', null)], range: '1h', stepMs: h.stepMs, zoom: true }, t) as unknown as Opt;
    expect(o.series.map((s) => s['name'])).toEqual(['RAM used', 'VRAM used', 'Pitwall', 'Events']);
    // The events sit on their own lane (a second grid), not as lines through the data.
    expect(o.series.at(-1)!['name']).toBe('Events');
    expect((o['grid'] as unknown[]).length).toBe(2);
    const marks = o.series.at(-1)!['data'] as { symbol: string; name: string }[];
    expect(marks.length).toBe(h.events.length);
    expect(marks.every((m) => ['triangle', 'circle', 'diamond', 'rect'].includes(m.symbol))).toBe(true);
    const laneTip = (o.series.at(-1)!['tooltip'] as { formatter: (p: { name: string }) => string }).formatter({ name: '<b>x</b>' });
    expect(laneTip).toBe('&lt;b&gt;x&lt;/b&gt;');
    expect(o.series.slice(0, 3).map((s) => (s['lineStyle'] as { color: string }).color)).toEqual([...t.history]);
    expect((o['dataZoom'] as unknown[]).length).toBe(2);
    const tooltip = o['tooltip'] as { formatter: (p: unknown) => string };
    const at = h.events[0]!.at;
    const html = tooltip.formatter([{ marker: '•', seriesName: 'RAM used', value: [at + h.stepMs / 2, 8 * 1024 ** 3] }, { marker: '•', seriesName: 'VRAM used', value: [at, null] }]);
    expect(html).toContain('8.0 GB');
    expect(html).not.toContain('VRAM used');
    const withEvent = memoryChart({ points: h.points, events: [ev('modelLoaded', null, at)], range: '7d', stepMs: h.stepMs }, t) as unknown as Opt;
    expect((withEvent['tooltip'] as { formatter: (p: unknown) => string }).formatter({ marker: '', seriesName: 'RAM used', value: [at, 1] })).toContain('m &lt;b&gt;');
    expect((withEvent['dataZoom'] as unknown[]).length).toBe(1);
    const empty = memoryChart({ points: [], events: [], range: '1h', stepMs: 1 }, t) as unknown as Opt;
    expect(empty.series[0]!['data']).toEqual([]);
    expect((empty['tooltip'] as { formatter: (p: unknown) => string }).formatter([])).toContain('<div');
  });

  it('draws the zoom slider under the family theme (a theme default hid it, review 2026-12-05)', async () => {
    const [core, charts, components, renderers, ui] = await Promise.all([import('echarts/core'), import('echarts/charts'), import('echarts/components'), import('echarts/renderers'), import('@decryp7/paddock-ui')]);
    core.use([charts.LineChart, charts.ScatterChart, components.GridComponent, components.DataZoomComponent, components.TooltipComponent, renderers.SVGRenderer]);
    core.registerTheme('pitwall-slider-spec', ui.createEchartsTheme(ui.readPaddockTokens()));
    const chart = core.init(null, 'pitwall-slider-spec', { renderer: 'svg', ssr: true, width: 700, height: 300 });
    chart.setOption({ ...(memoryChart({ points: h.points, events: [], range: '1h', stepMs: h.stepMs, zoom: true }, t) as object), animation: false });
    const model = (chart as unknown as { getModel(): { findComponents(q: { mainType: string; subType: string }): { get(k: string): unknown }[] } }).getModel();
    const sliders = model.findComponents({ mainType: 'dataZoom', subType: 'slider' });
    chart.dispose();
    expect(sliders.length).toBe(1);
    expect(sliders[0]!.get('show')).toBe(true);
  });

  it('chooses the request bars from the plot width ECharts laid out, at most 48, and names the bucket drawn (decisions 272, 277)', () => {
    expect([requestBars(undefined), requestBars(0), requestBars(300), requestBars(1200)]).toEqual([MAX_BARS, MAX_BARS, 37, MAX_BARS]);
    expect((300 / requestBars(300)) * 0.75).toBeGreaterThanOrEqual(BUCKET_BAR_PX);
    const narrow = stackedRequestsChart(h.points, h.requestsByApp, '1h', t, (k) => k, 300) as unknown as Opt;
    expect((narrow.series[0]!['data'] as unknown[]).length).toBeLessThanOrEqual(requestBars(300));
    // 60 steps of a minute in 37 bars: 2 steps a bar, "per 2 min"; the tooltip heads its rows with the bucket's range.
    const at = Array.from({ length: 60 }, (_, i) => Date.UTC(2026, 0, 1, 14, i));
    expect(bucketSpan(requestBucketMs(at, 300))).toBe('2 min');
    expect([bucketSpan(30_000), bucketSpan(40 * 60_000), bucketSpan(2 * 3_600_000), bucketSpan(86_400_000), bucketSpan(3 * 86_400_000)]).toEqual(['30 s', '40 min', '2 h', '1 day', '3 days']);
    const end = new Date(2026, 0, 1, 14, 40).getTime();
    expect(bucketRange(end, 40 * 60_000)).toBe('14:00–14:40');
    const tip = (narrow['tooltip'] as { formatter: (p: unknown) => string }).formatter([{ marker: '', seriesName: 'a', value: [end, 3] }]);
    expect(tip).toMatch(/^<div style="margin-bottom:4px">\d\d:\d\d–\d\d:\d\d<\/div>/);
  });

  it('formats the zoom slider labels', () => {
    const o = memoryChart({ points: h.points, events: [], range: '1h', stepMs: h.stepMs, zoom: true }, t) as unknown as Opt;
    const slider = (o['dataZoom'] as { labelFormatter?: (v: number) => string }[])[1]!;
    expect(slider.labelFormatter!(new Date(2026, 0, 1, 7, 3).getTime())).toBe('07:03');
    const yLabel = (o['yAxis'] as { axisLabel: { formatter: (v: number) => string } }[])[0]!.axisLabel.formatter(16 * 1024 ** 3);
    expect(yLabel).toBe('16 GB');
  });

  it('splits throughput into two plots with gaps for idle steps', () => {
    const pts: HistoryPoint[] = [{ ...h.points[0]!, genTps: 0, promptTps: 2500 }, h.points[1]!];
    const o = throughputChart(pts, '24h', t) as unknown as Opt;
    expect((o['grid'] as unknown[]).length).toBe(2);
    expect((o.series[0]!['data'] as unknown[][])[0]![1]).toBeNull();
    const fmt = (o['tooltip'] as { formatter: (p: unknown) => string }).formatter([{ marker: '', seriesName: 'Generation', value: [1, 42.66] }]);
    expect(fmt).toContain('42.7 tok/s');
    const yAxes = o['yAxis'] as { axisLabel: { formatter: (v: number) => string } }[];
    expect(yAxes[0]!.axisLabel.formatter(60)).toBe('60');
    expect(yAxes[1]!.axisLabel.formatter(2500)).toBe('2.5k');
    expect(yAxes[1]!.axisLabel.formatter(500)).toBe('500');
  });

  it('shows latency percentiles in one unit per axis', () => {
    const o = latencyChart(h.points, '1h', t) as unknown as Opt;
    expect(o.series.map((s) => s['name'])).toEqual(['p50', 'p95']);
    const y = (o['yAxis'] as { axisLabel: { formatter: (v: number) => string } }).axisLabel.formatter;
    // The demo's p95 passes a second, so every tick is in seconds: never `0 ms` under `1.0 s`.
    expect(y(0)).toBe('0 s');
    expect(y(250)).toBe('0.3 s');
    expect(y(2500)).toBe('2.5 s');
    const fast = latencyChart(h.points.map((p) => ({ ...p, p50Ms: 120, p95Ms: 480 })), '1h', t) as unknown as Opt;
    const yFast = (fast['yAxis'] as { axisLabel: { formatter: (v: number) => string } }).axisLabel.formatter;
    expect(yFast(0)).toBe('0 ms');
    expect(yFast(250)).toBe('250 ms');
  });

  it('picks a latency unit from the largest value', () => {
    expect(latencyUnit([])(0)).toBe('0 ms');
    expect(latencyUnit([200, null, 999])(500)).toBe('500 ms');
    expect(latencyUnit([200, 1000])(1500)).toBe('1.5 s');
  });

  it('folds extra series into Other and buckets dense bars', () => {
    const many = Array.from({ length: 8 }, (_, i) => ({ key: `k${i}`, values: [i, i] }));
    const folded = foldKeyed(many);
    expect(folded.length).toBe(5);
    expect(folded[4]).toEqual({ key: 'Other', values: [0 + 1 + 2 + 3, 0 + 1 + 2 + 3] });
    const three = many.slice(0, 3);
    expect(foldKeyed(three)).toBe(three);
    const at = Array.from({ length: 120 }, (_, i) => i);
    const b = bucketKeyed(at, [{ key: 'a', values: at.map(() => 1) }]);
    expect(b.at.length).toBeLessThanOrEqual(MAX_BARS);
    expect(b.series[0]!.values.reduce((x, y) => x + y, 0)).toBe(120);
    expect(b.at[0]).toBe(2);
    const small = bucketKeyed([1, 2], []);
    expect(small.at).toEqual([1, 2]);
  });

  it('stacks requests per key with names and fixed colours', () => {
    const o = stackedRequestsChart(h.points, h.requestsByApp, '1h', t, (k) => k.toUpperCase()) as unknown as Opt;
    expect(o.series.filter((s) => s['type'] === 'bar').map((s) => s['name'])).toEqual(['DEBRIEF', 'SPOTTER', 'NIGHTLY-REPORT', 'PITCREW', 'DYNO']);
    expect((o.series[0]!['itemStyle'] as { color: string }).color).toBe(t.series[0]);
    expect((o.series[0]!['data'] as unknown[]).length).toBeLessThanOrEqual(MAX_BARS);
    const fmt = (o['tooltip'] as { formatter: (p: unknown) => string }).formatter([{ marker: '', seriesName: 'Debrief', value: [1, 3.4] }]);
    expect(fmt).toContain('<b>3</b>');
    const y = (o['yAxis'] as { axisLabel: { formatter: (v: number) => string } }).axisLabel.formatter;
    expect(y(1500)).toBe('1.5k');
    expect(y(15)).toBe('15');
    const other = stackedRequestsChart([], Array.from({ length: 7 }, (_, i) => ({ key: `m${i}`, values: [i] })), '7d', t) as unknown as Opt;
    expect(other.series[4]!['name']).toBe('Other');
    // The legend is the card's, so it wraps instead of running into the time axis.
    expect((o['legend'] as { show: boolean }).show).toBe(false);
  });

  it('rounds only the top of each stack (the family rule, stackCorners): where the last series is empty, the one under it', () => {
    const pts = [{ ...h.points[0]!, at: 1 }, { ...h.points[0]!, at: 2 }];
    const o = stackedRequestsChart(pts, [{ key: 'a', values: [1, 1] }, { key: 'b', values: [2, 0] }], '1h', t) as unknown as Opt;
    const corners = (s: number) => (o.series[s]!['data'] as { itemStyle?: { borderRadius?: unknown } }[]).map((d) => d.itemStyle?.borderRadius);
    expect(corners(0)).toEqual([0, [2, 2, 0, 0]]);
    expect(corners(1)).toEqual([[2, 2, 0, 0], 0]);
    expect((o.series[1]!['itemStyle'] as { borderRadius?: unknown }).borderRadius, 'no corner on the whole series').toBeUndefined();
  });

  it('separates the stacked request bars with a 1 px border in the card colour, ECharts\' own (user decisions 267 and 269)', () => {
    const pts = [{ ...h.points[0]!, at: 1 }, { ...h.points[0]!, at: 2 }];
    const o = stackedRequestsChart(pts, [{ key: 'a', values: [3, 1] }, { key: 'b', values: [2, 0] }], '1h', t) as unknown as Opt;
    for (const s of o.series) expect(s['itemStyle']).toMatchObject({ borderColor: t.surface, borderWidth: 1 });
    expect(o.series.some((s) => s['type'] === 'custom')).toBe(false);
  });

  it('gives the card a legend in the order and colours of the chart', () => {
    const entries = stackedLegend(h.requestsByApp, t, (k) => k.toUpperCase());
    expect(entries.map((e) => e.name)).toEqual(['DEBRIEF', 'SPOTTER', 'NIGHTLY-REPORT', 'PITCREW', 'DYNO']);
    expect(entries[0]!.color).toBe(t.series[0]);
    const folded = stackedLegend(Array.from({ length: 7 }, (_, i) => ({ key: `m${i}`, values: [i] })), t);
    expect(folded.length).toBe(5);
    expect(folded[4]!.name).toBe('Other');
  });

  describe('usageChart', () => {
    const NOW2 = new Date(2026, 9, 22, 14, 30).getTime();
    const series = demoUsageSeries('24h', NOW2, null);
    const one = demoUsageSeries('7d', NOW2, 'spotter');
    /** The names of the drawn series. */
const names = (o: Opt) => o.series.map((x) => x['name']);

    it('stacks tokens per app, one fixed colour each, with a readable legend', () => {
      const o = usageChart(series, 'tokens', 'app', t, (k) => k.toUpperCase()) as unknown as Opt;
      expect(names(o)).toEqual(series.apps.map((a) => a.appId.toUpperCase()));
      const bars = o.series;
      expect(bars.every((x) => x['type'] === 'bar' && x['stack'] === 'tokens')).toBe(true);
      expect(bars.map((x) => (x['itemStyle'] as { color: string }).color)).toEqual(series.apps.map((_, i) => t.series[Math.min(i, t.series.length - 1)]));
      expect((o.series[0]!['data'] as unknown[]).length).toBe(24);
      const tip = (o['tooltip'] as { formatter: (p: unknown) => string }).formatter;
      expect(tip([{ marker: '', seriesName: 'A', value: [0, 12_345] }])).toContain('12k tokens');
    });

    it('folds the apps beyond the busiest into Other', () => {
      const withOther = { ...series, apps: [...series.apps, { ...series.apps[0]!, appId: 'other' }] };
      expect(names(usageChart(withOther, 'requests', 'app', t) as unknown as Opt)).toContain('Other');
    });

    it('splits one app into prompt and completion tokens', () => {
      const o = usageChart(one, 'tokens', 'kind', t) as unknown as Opt;
      expect(names(o)).toEqual(['Prompt', 'Completion']);
      expect((o.series[0]!['data'] as unknown[]).length).toBe(168);
    });

    it('splits requests into successful and failed ones, errors in the status colour and named in words', () => {
      const o = usageChart(one, 'requests', 'kind', t) as unknown as Opt;
      expect(names(o)).toEqual(['Successful', 'Errors']);
      // Outcomes, not a palette pair: Errors over Successful was blue under red at 1.06:1 (light) and 1.16:1 (dark) in luminance.
      expect((o.series[0]!['itemStyle'] as { color: string }).color, 'Successful is the neutral bar').toBe(t.neutralBar);
      expect((o.series[1]!['itemStyle'] as { color: string; decal?: { color?: string } }).color).toBe(t.bad);
      expect((o.series[1]!['itemStyle'] as { decal?: { color?: string } }).decal, 'Errors carry the failure hatch, in the card colour').toMatchObject({ color: t.surface });
      const first = (o.series[0]!['data'] as { value: [number, number] }[])[0]!.value[1];
      expect(first).toBe(one.total[0]!.requests - one.total[0]!.errors);
      const tip = (o['tooltip'] as { formatter: (p: unknown) => string }).formatter;
      expect(tip([{ marker: '', seriesName: 'Errors', value: [0, 3] }])).toContain('3 requests');
    });

    it('draws peak memory as a level, not a sum, in bytes', () => {
      const o = usageChart(one, 'memory', 'kind', t) as unknown as Opt;
      expect(names(o)).toEqual(['Peak memory']);
      expect(o.series[0]!['type']).toBe('line');
      expect(o.series[0]!['step']).toBe('end');
      expect(o.series[0]).toHaveProperty('areaStyle');
      const multi = usageChart(series, 'memory', 'app', t) as unknown as Opt;
      expect(multi.series.every((x) => x['type'] === 'line' && !('areaStyle' in x))).toBe(true);
      const tip = (multi['tooltip'] as { formatter: (p: unknown) => string }).formatter;
      expect(tip([{ marker: '', seriesName: 'A', value: [0, 3 * 1024 ** 3] }])).toContain('3.0 GB');
      const axis = o['yAxis'] as { axisLabel: { formatter: (v: number) => string } };
      expect(axis.axisLabel.formatter(2 * 1024 ** 3)).toBe('2 GB');
    });

    it('labels daily buckets by date; by app the card names the colours, by kind the chart has its legend', () => {
      const month = demoUsageSeries('30d', NOW2, null);
      const o = usageChart(month, 'tokens', 'app', t) as unknown as Opt;
      expect((o['xAxis'] as { axisLabel: { formatter: (v: number) => string } }).axisLabel.formatter(NOW2)).toBe('22 Oct');
      expect((o['legend'] as { show: boolean }).show).toBe(false);
      expect((o['grid'] as { bottom: number }).bottom).toBe(4);
      expect((usageChart(one, 'tokens', 'kind', t) as unknown as { legend: { show: boolean } }).legend.show).toBe(true);
      expect((usageChart(one, 'tokens', 'kind', t) as unknown as { grid: { bottom: number } }).grid.bottom).toBe(44);
    });
  });
});
