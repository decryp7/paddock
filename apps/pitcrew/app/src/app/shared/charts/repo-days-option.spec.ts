import type { ChartTokens } from '../../core/theme.service';
import { repoDaysOption } from './repo-days-option';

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

  it('draws a failure at least 4 px tall (3 px of fill inside its gap), so its hatch shows on a short sparkline', () => {
    const t = { muted: '#888', neutralBar: '#868f9d', neutralBarAlt: '#5a6270', surface: '#fff', danger: '#a00', series: [] as string[] } as unknown as ChartTokens;
    const o = repoDaysOption([{ start: 1, success: 400, failure: 1 }], t) as { series: { barMinHeight?: number }[] };
    expect(o.series[1]!.barMinHeight).toBe(4);
    expect(o.series[0]!.barMinHeight).toBeUndefined();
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
    // Day 1: the failures are on top; day 2 has none, so the successes are.
    expect(o.series.slice(0, 2).map((s) => s.data.map(corners))).toEqual([
      [undefined, [4, 4, 0, 0]],
      [[4, 4, 0, 0], undefined],
    ]);
  });
});
