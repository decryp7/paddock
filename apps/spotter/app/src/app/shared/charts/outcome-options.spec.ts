import { gridLayoutProblems, legendKeyStyle, seriesMarkStyle } from '@decryp7/paddock-ui/testing';
import type { Dashboard, WatchNumbers } from '../../core/api.types';
import {
  downloadCounts,
  downloadsOption,
  downloadsSummary,
  downloadTotals,
  reliabilityCounts,
  reliabilityOption,
  reliabilitySummary,
  reliabilityTotals,
  type OutcomeColors,
} from './chart-options';

const colors: OutcomeColors = { neutralBar: '#5e6775', neutralBarAlt: '#8a93a1', surface1: '#15171b', accent: '#2cc4b0', danger: '#ff6b6b', textMuted: '#999999' };
const num = (id: string, checks: number[], failedChecks: number[]): WatchNumbers => ({
  watchId: id,
  averageIntervalMs: null,
  sinceLastMs: null,
  releases: [],
  failedChecks,
  checks,
  sparkline: [],
});
const d: Dashboard = {
  range: '30d',
  bucketsMs: [0, 86_400_000, 172_800_000],
  whatsNew: [],
  watches: [num('a', [3, 3, 3], [0, 1, 0]), num('b', [2, 2], [1, 0])],
  downloads: [
    { count: 0, failed: 0, bytes: 0 },
    { count: 3, failed: 1, bytes: 3 * 1048576 + 52429 },
    { count: 1, failed: 0, bytes: 10 * 1048576 },
  ],
  computeMicros: 1,
};

describe('reliability chart', () => {
  it('splits the checks of every watch into succeeded and failed per bucket', () => {
    expect(reliabilityTotals(d)).toEqual({ succeeded: [4, 4, 3], failed: [1, 1, 0] });
    expect(reliabilityCounts(d)).toEqual({ total: 13, failed: 2 });
    expect(reliabilityCounts({ ...d, watches: [] })).toEqual({ total: 0, failed: 0 });
  });

  it('never goes below zero when more failures than checks are reported', () => {
    expect(reliabilityTotals({ ...d, watches: [num('a', [1], [3])] }).succeeded[0]).toBe(0);
  });

  it('stacks neutral successes under hatched failures, from zero, with a legend and the unit', () => {
    const o = reliabilityOption(d, colors) as {
      legend: { data: (string | { name: string })[] };
      yAxis: { min: number; name: string };
      series: { name: string; type: string; stack: string; data: number[]; itemStyle: { color: string; decal?: { dashArrayY: number[] } } }[];
    };
    expect(o.legend.data).toEqual(['Succeeded', 'Failed']);
    expect(o.yAxis).toMatchObject({ min: 0, name: 'Checks per day' });
    expect(o.series.filter((s) => s.type === 'bar').map((s) => s.name)).toEqual(['Succeeded', 'Failed']);
    expect(new Set(o.series.filter((s) => s.type === 'bar').map((s) => s.stack)).size).toBe(1);
    expect(o.series[0]!.itemStyle).toMatchObject({ color: colors.neutralBar });
    expect(o.series[1]!.itemStyle.color).toBe(colors.danger);
    expect(o.series[1]!.itemStyle.decal, 'failures are told apart by pattern, not only by colour').toBeDefined();
    expect((reliabilityOption({ ...d, range: '1y' }, colors) as { yAxis: { name: string } }).yAxis.name).toBe('Checks per week');
  });

  it('draws no bar, and so no outline, for a day without checks or failures (a zero is empty data)', () => {
    const o = reliabilityOption(d, colors) as { series: { name: string; data: { value: number | null }[] }[] };
    const totals = reliabilityTotals(d);
    const values = (s: number) => o.series[s]!.data.map((v) => v.value);
    expect(values(1)).toEqual(totals.failed.map((n) => (n > 0 ? n : null)));
    expect(values(1)).toContain(null);
    expect([...values(0), ...values(1)].filter((v) => v === 0)).toEqual([]);
  });

  it('the legend swatches repeat the bars (the neutral fill of Succeeded, the hatch of Failed)', () => {
    const o = reliabilityOption(d, colors);
    for (const name of ['Succeeded', 'Failed']) expect(legendKeyStyle(o, name), name).toEqual(seriesMarkStyle(o, name));
    expect(legendKeyStyle(o, 'Failed').decal).toBeDefined();
  });

  it('describes itself in words', () => {
    expect(reliabilitySummary(d)).toBe('Checks per day: 13 in total, 2 failed.');
    expect(reliabilitySummary({ ...d, range: '1y' })).toContain('per week');
  });
});

describe('stacked bars round only the top of each stack (the family rule, stackCorners)', () => {
  type Bars = { series: { data: (number | null | { value: number | null; itemStyle?: { borderRadius?: unknown } })[]; itemStyle: { borderRadius?: unknown } }[] };
  const corners = (o: Bars, s: number) => o.series[s]!.data.map((v) => (typeof v === 'object' && v !== null ? v.itemStyle?.borderRadius : undefined));
  it('reliability: the failed segment is rounded where it is on top, the succeeded one only where nothing failed', () => {
    const o = reliabilityOption(d, colors) as Bars;
    expect(o.series.every((s) => s.itemStyle?.borderRadius === undefined), 'no corner on every segment').toBe(true);
    expect(corners(o, 0)).toEqual([0, 0, [4, 4, 0, 0]]);
    expect(corners(o, 1)).toEqual([[4, 4, 0, 0], [4, 4, 0, 0], 0]);
  });
  it('downloads: the same rule', () => {
    const o = downloadsOption(d, colors) as Bars;
    expect(corners(o, 0)).toEqual([0, 0, [4, 4, 0, 0]]);
    expect(corners(o, 1)).toEqual([0, [4, 4, 0, 0], 0]);
  });
});

describe('the stack gap (user decisions 267 and 269)', () => {
  it('both stacks draw a 1 px border in the card colour on every plain segment, ECharts\' own, with no custom series', () => {
    for (const o of [reliabilityOption(d, colors), downloadsOption(d, colors)] as { series: { name: string; type: string; stack?: string; itemStyle?: object }[] }[]) {
      const stacked = o.series.filter((s) => s.type === 'bar' && s.stack);
      expect(stacked.length).toBeGreaterThan(1);
      // Failed keeps its own danger edge (its hatch never breaks its silhouette); its neighbours' gaps keep it apart.
      for (const s of stacked) expect(s.itemStyle).toMatchObject(s.name === 'Failed' ? { borderColor: colors.danger, borderWidth: 2 } : { borderColor: colors.surface1, borderWidth: 1 });
      expect(o.series.some((s) => s.type === 'custom')).toBe(false);
    }
  });
});

describe('downloads chart', () => {
  it('keys Downloaded as a line, not a square beside Completed\'s grey one (round 9, P2-13: told apart by shade alone)', () => {
    const o = downloadsOption(d, colors) as { legend: { data: (string | { name: string; icon?: string })[] } };
    const key = o.legend.data.find((e): e is { name: string; icon?: string } => typeof e === 'object' && e.name === 'Downloaded');
    expect(key?.icon).toMatch(/^path:\/\//);
    expect(o.legend.data.filter((e) => typeof e === 'string')).toEqual(['Completed', 'Failed']);
  });
  it('counts completed and failed downloads and converts bytes to MiB', () => {
    expect(downloadTotals(d)).toEqual({ completed: [0, 2, 1], failed: [0, 1, 0], mebibytes: [0, 3.1, 10] });
    expect(downloadCounts(d)).toEqual({ total: 4, failed: 1 });
    expect(downloadCounts({ ...d, downloads: [] })).toEqual({ total: 0, failed: 0 });
  });

  it('draws two panels on one time axis: counts as stacked bars above, MiB as a line below', () => {
    const o = downloadsOption(d, colors) as {
      grid: { top: number; height: number }[];
      xAxis: { gridIndex: number; axisLabel?: { show: boolean } }[];
      yAxis: { gridIndex: number; name: string; min: number }[];
      series: { name: string; type: string; stack?: string; xAxisIndex: number; itemStyle: { color: string; decal?: unknown } }[];
      legend: { data: (string | { name: string })[] };
      tooltip: { axisPointer: { link: unknown[] } };
    };
    expect(o.grid).toHaveLength(2);
    const [g0, g1] = o.grid as [{ top: number; height: number }, { top: number; height: number }];
    expect(g0.top + g0.height, 'the panels do not overlap').toBeLessThan(g1.top);
    expect(o.xAxis[0]!.axisLabel).toEqual({ show: false });
    expect(o.yAxis.map((a) => a.name)).toEqual(['Downloads per day', 'Downloaded (MiB)']);
    expect(o.yAxis.every((a) => a.min === 0)).toBe(true);
    expect(o.series.map((s) => [s.name, s.type, s.xAxisIndex])).toEqual([
      ['Completed', 'bar', 0],
      ['Failed', 'bar', 0],
      ['Downloaded', 'line', 1],
    ]);
    expect(o.series[0]!.itemStyle.color, 'Completed is an outcome (succeeded): the neutral bar, never a hue beside red Failed').toBe(colors.neutralBar);
    expect(o.series[0]!.itemStyle.decal).toBeUndefined();
    expect(o.series[1]!.itemStyle.color).toBe(colors.danger);
    expect(o.series[1]!.itemStyle.decal).toBeDefined();
    expect(o.legend.data.map((e) => (typeof e === 'string' ? e : e.name))).toEqual(['Completed', 'Failed', 'Downloaded']);
    expect(o.tooltip.axisPointer.link).toHaveLength(1);
    expect((downloadsOption({ ...d, range: '1y' }, colors) as { yAxis: { name: string }[] }).yAxis[0]!.name).toBe('Downloads per week');
  });

  it('lays its two panels out by the family grid rule: no containLabel, one left and right edge for the shared axis', () => {
    expect(gridLayoutProblems(downloadsOption(d, colors), { width: 1142, height: 340 })).toEqual([]);
  });

  it('describes itself in words', () => {
    expect(downloadsSummary(d)).toBe('Downloads: 4 in total, 1 failed, 13 MiB.');
  });
});
