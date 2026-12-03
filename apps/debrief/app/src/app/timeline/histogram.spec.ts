import { HIST_STACK, HIST_VB, histogramPaths, MIN_BOX_OUTLINE_PX } from './histogram';

/** [Verbose, Debug, Information, Warning, Error, Fatal] */
const b = (info: number, warn = 0, error = 0, fatal = 0): number[] => [0, 0, info, warn, error, fatal];

/** The y extents of a path's bars. */
function bars(d: string): { x: number; y: number; h: number }[] {
  return [...d.matchAll(/M([\d.]+) ([\d.]+)h[\d.]+v([\d.]+)/g)].map((m) => ({ x: Number(m[1]), y: Number(m[2]), h: Number(m[3]) }));
}

describe('histogramPaths', () => {
  it('scales to the busiest bucket and stacks the most severe level on the baseline', () => {
    const { paths, max } = histogramPaths([b(90, 10), b(0, 0, 5)]);
    expect(max).toBe(100);
    expect(paths.map((p) => p.level)).toEqual(['Error', 'Warning', 'Information']);
    const [warn] = bars(paths.find((p) => p.level === 'Warning')!.d);
    const [info] = bars(paths.find((p) => p.level === 'Information')!.d);
    // Warnings start at the baseline, info sits on top of them, the busiest bucket reaches the top padding.
    expect(warn!.y + warn!.h).toBeCloseTo(HIST_VB);
    expect(info!.y + info!.h).toBeCloseTo(warn!.y);
    expect(info!.y).toBeCloseTo(4);
    expect(paths[0]?.color).toBe('var(--lvl-error)');
    expect(paths.find((p) => p.level === 'Information')?.color).toBe('var(--hist-info)');
    // The quiet levels carry a 1 px outline (their fills are under 3:1 on the surface); the severe ones need none.
    expect(paths.find((p) => p.level === 'Information')?.outline).toBe('var(--hist-quiet-edge)');
    expect(paths.find((p) => p.level === 'Warning')?.outline).toBeNull();
    expect(paths.find((p) => p.level === 'Error')?.outline).toBeNull();
  });

  it('keeps a single error visible next to a tall bucket', () => {
    const { paths } = histogramPaths([b(10_000), b(0, 0, 1)]);
    const [err] = bars(paths.find((p) => p.level === 'Error')!.d);
    expect(err!.h).toBeGreaterThanOrEqual(3);
    expect(err!.x).toBeGreaterThan(1);
  });

  it('never draws above the top, even with minimum heights', () => {
    const { paths } = histogramPaths([b(0, 1, 1, 1)]);
    for (const p of paths) for (const bar of bars(p.d)) expect(bar.y).toBeGreaterThanOrEqual(0);
  });

  it('is empty without events', () => {
    expect(histogramPaths([])).toEqual({ paths: [], max: 0 });
    expect(histogramPaths([b(0)]).paths).toEqual([]);
    expect(HIST_STACK[0]).toBe('Fatal');
  });
});

describe('histogram outlines at the drawn bar width', () => {
  it('breaks the step line where a level has no segment, and starts it again', () => {
    const gap = [b(5, 0), b(0, 3), b(4, 0)];
    const info = histogramPaths(gap, 10).paths.find((p) => p.level === 'Information')!;
    expect(info.edge.match(/M/g)).toHaveLength(2);
  });

  const buckets = Array.from({ length: 300 }, (_, i) => b(5 + (i % 7), i % 11 === 0 ? 2 : 0));

  it('draws no box stroke on dense bars (about 3 px at 1000 px for 300 buckets) and one stack-top step line per quiet level instead', () => {
    const { paths } = histogramPaths(buckets, 1000);
    expect((1000 / 300) * 0.76).toBeLessThan(MIN_BOX_OUTLINE_PX);
    const info = paths.find((p) => p.level === 'Information')!;
    expect(info.outline, 'a box stroke would cover a 3 px fill').toBeNull();
    // One continuous step line along the bar tops (every bucket has Information here): a level at each bar's top height, across the
    // whole bucket, so a bar under a pixel wide still gets a whole pixel of line.
    expect(info.edge.match(/M/g)).toHaveLength(1);
    const levels = [...info.edge.matchAll(/(?:M\d+ |V)([\d.]+)H(\d+)/g)].map((m) => ({ y: Number(m[1]), to: Number(m[2]) }));
    const barTops = bars(info.d);
    expect(levels).toHaveLength(barTops.length);
    expect(levels.map((t) => t.y)).toEqual(barTops.map((t) => t.y));
    expect(levels.map((t) => t.to)).toEqual(barTops.map((_, i) => i + 1));
    // The severe levels need neither.
    for (const level of ['Warning', 'Error'] as const) {
      const p = paths.find((x) => x.level === level);
      if (p) expect([p.outline, p.edge]).toEqual([null, '']);
    }
  });

  it('draws the box outline and no edge line on wide bars (6 px or more)', () => {
    const { paths } = histogramPaths(buckets.slice(0, 40), 1000);
    expect((1000 / 40) * 0.76).toBeGreaterThanOrEqual(MIN_BOX_OUTLINE_PX);
    const info = paths.find((p) => p.level === 'Information')!;
    expect(info.outline).toBe('var(--hist-quiet-edge)');
    expect(info.edge).toBe('');
  });

  it('switches at the threshold: the same buckets are boxed when the plot is wide enough and edged when it is narrow', () => {
    const wide = histogramPaths(buckets, 300 * (MIN_BOX_OUTLINE_PX / 0.76) + 1).paths.find((p) => p.level === 'Information')!;
    const narrow = histogramPaths(buckets, 300 * (MIN_BOX_OUTLINE_PX / 0.76) - 5).paths.find((p) => p.level === 'Information')!;
    expect([wide.outline !== null, wide.edge === '']).toEqual([true, true]);
    expect([narrow.outline === null, narrow.edge !== '']).toEqual([true, true]);
  });
});
