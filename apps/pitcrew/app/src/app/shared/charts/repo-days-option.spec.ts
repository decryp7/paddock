import type { ChartTokens } from '../../core/theme.service';
import { PATTERN_BAR_PX } from '@decryp7/paddock-ui/chart';
import { daysPerBar, groupDaysToFit, repoDaysOption, SPARK_MIN_PX, SPARK_RADIUS_PX, sparkFailedSolid, sparkLabel } from './repo-days-option';

describe('repoDaysOption', () => {
  it('stacks succeeded under failed jobs per day without axes', () => {
    const t = { muted: '#888', neutralBar: '#868f9d', neutralBarAlt: '#5a6270', surface: '#fff', danger: '#a00', series: ['#00f', '#f80', '#0a0', '#aa0', '#a0a', '#0aa', '#800', '#777'] } as ChartTokens;
    const o = repoDaysOption(
      [
        { start: 1, success: 4, failure: 1 },
        { start: 2, success: 0, failure: 3 },
      ],
      t,
    ) as { series: { data: unknown[]; itemStyle: { color: string; decal?: object } }[]; xAxis: { show: boolean } };
    // A zero is empty data, never a bar of height 0 (the outline would draw it as a line).
    const value = (v: unknown) => (typeof v === 'object' && v !== null ? (v as { value: number | null }).value : v);
    expect(o.series.slice(0, 2).map((s) => s.data.map(value))).toEqual([
      [4, null],
      [1, 3],
    ]);
    const bars = o.series.slice(0, 2);
    expect(bars.map((s) => s.itemStyle.color)).toEqual(['#868f9d', '#a00']);
    // A failure is a status: the danger token hatched, never a palette slot.
    expect(o.series[1]!.itemStyle.decal).toBeDefined();
    for (const x of bars) expect(t.series).not.toContain(x.itemStyle.color);
    expect(o.xAxis.show).toBe(false);
  });

  it('groups the days so every bar is at least 4 px wide on the narrowest sparkline (user decision 272)', () => {
    const days = (n: number) => Array.from({ length: n }, (_, i) => ({ start: i, success: 1, failure: i % 2 }));
    expect([7, 14, 30, 90].map((n) => groupDaysToFit(days(n)).length)).toEqual([7, 7, 10, 10]);
    for (const n of [7, 14, 30, 90]) expect((SPARK_MIN_PX / groupDaysToFit(days(n)).length) * 0.75).toBeGreaterThanOrEqual(PATTERN_BAR_PX);
    // Sums kept, the newest group whole and last, each group named by its first day.
    const g = groupDaysToFit(days(30));
    expect([g.reduce((a, d) => a + d.success, 0), g.reduce((a, d) => a + d.failure, 0)]).toEqual([30, 15]);
    expect(g.at(-1)).toEqual({ start: 27, success: 3, failure: 2 });
    const t = { muted: '#888', neutralBar: '#868f9d', neutralBarAlt: '#5a6270', surface: '#fff', danger: '#a00', series: [] as string[] } as unknown as ChartTokens;
    expect(((repoDaysOption(days(30), t) as { xAxis: { data: unknown[] } }).xAxis.data).length).toBe(10);
  });

  it('names the range\'s totals and the bucket one bar sums, never a per-bucket rate (review of decision 294)', () => {
    expect(sparkLabel('acme/api', 412, 17, 30)).toBe('acme/api: 412 succeeded and 17 failed jobs in 30 days, one bar per 3 days');
    expect(sparkLabel('acme/web', 9, 1, 7)).toBe('acme/web: 9 succeeded and 1 failed job in 7 days, one bar per day');
  });

  it('draws Failed solid where its bars are too narrow for the hatch to show whole (PATTERN_BAR_PX and a margin)', () => {
    // 120 px: 7 bars of 12 px keep the hatch; 10 bars of 9 px (30 days, 3 a bar) are under 9 + 2 and draw Failed solid.
    expect([sparkFailedSolid(7), sparkFailedSolid(10)]).toEqual([false, true]);
    const t = { muted: '#888', neutralBar: '#868f9d', neutralBarAlt: '#5a6270', surface: '#fff', danger: '#a00', series: [] as string[] } as unknown as ChartTokens;
    const days = (n: number) => Array.from({ length: n }, (_, i) => ({ start: i, success: 3, failure: 1 }));
    const failed = (n: number) => (repoDaysOption(days(n), t) as { series: { itemStyle: { decal?: unknown } }[] }).series[1]!.itemStyle;
    expect(failed(30).decal).toBeUndefined();
    expect(failed(7).decal).toBeDefined();
  });

  it('names the days one bar sums: per day, per 2 days, per 3 days (decision 277 review)', () => {
    expect([7, 14, 30, 90].map((n) => daysPerBar(n))).toEqual([1, 2, 3, 9]);
  });

  it('rounds only the top of each day\'s stack, as the jobs chart does', () => {
    const t = { muted: '#888', neutralBar: '#868f9d', neutralBarAlt: '#5a6270', surface: '#fff', danger: '#a00', series: [] as string[] } as unknown as ChartTokens;
    const o = repoDaysOption(
      [
        { start: 1, success: 4, failure: 1 },
        { start: 2, success: 2, failure: 0 },
      ],
      t,
    ) as { series: { data: (number | null | { value: number | null; itemStyle: object })[] }[] };
    const corners = (v: unknown) => (typeof v === 'object' && v !== null ? (v as { itemStyle: { borderRadius?: unknown } }).itemStyle.borderRadius : undefined);
    // Day 1: the failures are on top; day 2 has none, so the successes are. A 2 px radius: 4 px made domes of narrow bars.
    expect(SPARK_RADIUS_PX).toBe(2);
    expect(o.series.slice(0, 2).map((s) => s.data.map(corners))).toEqual([
      [undefined, [2, 2, 0, 0]],
      [[2, 2, 0, 0], undefined],
    ]);
  });
});
