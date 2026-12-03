import type { ChartTokens } from '../../core/theme.service';
import { repoDaysOption } from './repo-days-option';

describe('repoDaysOption', () => {
  it('stacks succeeded under failed jobs per day without axes', () => {
    const t = { muted: '#888', danger: '#a00', series: ['#00f', '#f80', '#0a0', '#aa0', '#a0a', '#0aa', '#800', '#777'] } as ChartTokens;
    const o = repoDaysOption(
      [
        { start: 1, success: 4, failure: 1 },
        { start: 2, success: 0, failure: 3 },
      ],
      t,
    ) as { series: { data: number[]; itemStyle: { color: string } }[]; xAxis: { show: boolean } };
    expect(o.series.map((s) => s.data)).toEqual([
      [4, 0],
      [1, 3],
    ]);
    expect(o.series.map((s) => s.itemStyle.color)).toEqual(['#888', '#a00']);
    // A failure is a status: the danger token, never a palette slot.
    for (const x of o.series) expect(t.series).not.toContain(x.itemStyle.color);
    expect(o.xAxis.show).toBe(false);
  });
});
