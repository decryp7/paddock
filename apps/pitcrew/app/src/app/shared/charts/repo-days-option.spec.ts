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
    ) as { series: { data: (number | null)[]; itemStyle: { color: string; decal?: object } }[]; xAxis: { show: boolean } };
    // A zero is empty data, never a bar of height 0 (the outline would draw it as a line).
    expect(o.series.map((s) => s.data)).toEqual([
      [4, null],
      [1, 3],
    ]);
    expect(o.series.map((s) => s.itemStyle.color)).toEqual(['#868f9d', '#a00']);
    // A failure is a status: the danger token hatched, never a palette slot.
    expect(o.series[1]!.itemStyle.decal).toBeDefined();
    for (const x of o.series) expect(t.series).not.toContain(x.itemStyle.color);
    expect(o.xAxis.show).toBe(false);
  });
});
