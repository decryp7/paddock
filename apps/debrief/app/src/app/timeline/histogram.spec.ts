import { HIST_STACK, HIST_VB, histogramPaths, MIN_BOX_OUTLINE_PX } from './histogram';
import { LEVEL_STACK } from '../shared/colors';

/** [Verbose, Debug, Information, Warning, Error, Fatal] */
const b = (info: number, warn = 0, error = 0, fatal = 0): number[] => [0, 0, info, warn, error, fatal];

/** The y extents of a path's bars. */
function bars(d: string): { x: number; y: number; h: number }[] {
  return [...d.matchAll(/M([\d.]+) ([\d.]+)h[\d.]+v([\d.]+)/g)].map((m) => ({ x: Number(m[1]), y: Number(m[2]), h: Number(m[3]) }));
}

describe('histogramPaths', () => {
  it('scales to the busiest bucket and stacks in the one level order: the quiet levels on the baseline, the problems on top', () => {
    const { paths, max } = histogramPaths([b(90, 10), b(0, 0, 5)]);
    expect(max).toBe(100);
    expect(HIST_STACK).toBe(LEVEL_STACK);
    expect(paths.map((p) => p.level)).toEqual(['Information', 'Warning', 'Error']);
    const [warn] = bars(paths.find((p) => p.level === 'Warning')!.d);
    const [info] = bars(paths.find((p) => p.level === 'Information')!.d);
    // Information starts at the baseline, the warnings sit on top of it, the busiest bucket reaches the top padding.
    expect(info!.y + info!.h).toBeCloseTo(HIST_VB);
    expect(warn!.y + warn!.h).toBeCloseTo(info!.y);
    expect(warn!.y).toBeCloseTo(4);
    expect(paths.find((p) => p.level === 'Error')?.color).toBe('var(--hist-error)');
    expect(paths.find((p) => p.level === 'Information')?.color).toBe('var(--hist-info)');
    // The quiet levels carry a 1 px outline (their fills are under 3:1 on the surface); the severe ones need none.
    expect(paths.find((p) => p.level === 'Information')?.line).not.toBe('');
    expect(paths.find((p) => p.level === 'Warning')?.line).toBe('');
    expect(paths.find((p) => p.level === 'Error')?.lineKind).toBeNull();
  });

  it('keeps a single error visible next to a tall bucket', () => {
    const { paths } = histogramPaths([b(10_000), b(0, 0, 1)]);
    const [err] = bars(paths.find((p) => p.level === 'Error')!.d);
    expect(err!.h).toBeGreaterThanOrEqual(3);
    expect(err!.x).toBeGreaterThan(1);
  });

  it('keeps every problem level visible on top of the busiest bucket: the quiet levels give way to their minimums', () => {
    const { paths } = histogramPaths([b(10_000, 1, 1, 1)]);
    for (const level of ['Warning', 'Error', 'Fatal'] as const) {
      const [seg] = bars(paths.find((p) => p.level === level)!.d);
      expect(seg!.h, level).toBeGreaterThanOrEqual(2);
      expect(seg!.y, level).toBeGreaterThanOrEqual(0);
    }
  });

  it('never draws above the top, even with minimum heights', () => {
    const { paths } = histogramPaths([b(0, 1, 1, 1)]);
    for (const p of paths) for (const bar of bars(p.d)) expect(bar.y).toBeGreaterThanOrEqual(0);
  });

  it('is empty without events', () => {
    expect(histogramPaths([])).toEqual({ paths: [], max: 0 });
    expect(histogramPaths([b(0)]).paths).toEqual([]);
    expect(HIST_STACK[0]).toBe('Verbose');
  });
});

describe('histogram outlines at the drawn bar width, on whole pixels', () => {
  /** The rectangles of a line path: x, y, width, height. */
  const rects = (d: string) => [...d.matchAll(/M(-?[\d.]+) (-?[\d.]+)h(-?[\d.]+)v(-?[\d.]+)h-?[\d.]+z/g)].map((m) => m.slice(1, 5).map(Number) as [number, number, number, number]);
  const buckets = Array.from({ length: 300 }, (_, i) => b(5 + (i % 7), i % 11 === 0 ? 2 : 0));

  it('lays every rectangle of the outline on whole pixels, one pixel thick, for any plot size (no scaled 1 px stroke)', () => {
    for (const [w, h] of [[391, 46], [375, 48], [411, 52], [1000, 46]] as const) {
      const info = histogramPaths(buckets, w, h).paths.find((p) => p.level === 'Information')!;
      const all = rects(info.line);
      expect(all.length).toBeGreaterThan(0);
      for (const [x, y, rw, rh] of all) {
        for (const v of [x, y, rw, rh]) expect(Number.isInteger(v), `${v} in ${w}x${h}`).toBe(true);
        expect(Math.min(rw, rh), 'a line is one pixel thick').toBe(1);
        expect(y).toBeGreaterThanOrEqual(0);
        expect(y).toBeLessThan(h);
      }
    }
  });

  it('draws one stack-top step line on dense bars: a pixel row per bucket, whole buckets wide, risers where the top moves', () => {
    const { paths } = histogramPaths(buckets, 1000, 50);
    expect((1000 / 300) * 0.76).toBeLessThan(MIN_BOX_OUTLINE_PX);
    const info = paths.find((p) => p.level === 'Information')!;
    expect(info.lineKind).toBe('edge');
    const tops = rects(info.line).filter((r) => r[3] === 1);
    // Every bucket has Information here: the tops cover the plot from 0 to its width without a gap.
    const covered = tops.map(([x, , w]) => [x, x + w]).sort((p, q) => p[0]! - q[0]!);
    expect(covered[0]![0]).toBe(0);
    expect(covered.at(-1)![1]).toBe(1000);
    for (let i = 1; i < covered.length; i++) expect(covered[i]![0]).toBeLessThanOrEqual(covered[i - 1]![1]!);
    // Each top sits on the row of its bar's top (the bar's view-box top scaled to 50 px; the path holds it to two decimals).
    const barTops = bars(info.d).map((t) => t.y * 0.5);
    expect(tops).toHaveLength(barTops.length);
    tops.forEach((t, i) => expect(Math.abs(t[1] - Math.floor(barTops[i]!)), `bucket ${i}`).toBeLessThanOrEqual(1));
    for (const level of ['Warning', 'Error'] as const) {
      const p = paths.find((x) => x.level === level);
      if (p) expect([p.line, p.lineKind]).toEqual(['', null]);
    }
  });

  it('breaks the step line where a level has no segment', () => {
    const info = histogramPaths([b(5, 0), b(0, 3), b(4, 0)], 9, 50).paths.find((p) => p.level === 'Information')!;
    const tops = rects(info.line).filter((r) => r[3] === 1);
    // Buckets 0 and 2 only: nothing over bucket 1 (x 3 to 6), and no riser joins them.
    expect(tops.map((t) => t[0])).toEqual([0, 6]);
    expect(rects(info.line).filter((r) => r[3] > 1)).toEqual([]);
  });

  it('draws a 1 px ring on each bar 6 px wide or more', () => {
    const { paths } = histogramPaths(buckets.slice(0, 40), 1000, 50);
    expect((1000 / 40) * 0.76).toBeGreaterThanOrEqual(MIN_BOX_OUTLINE_PX);
    const info = paths.find((p) => p.level === 'Information')!;
    expect(info.lineKind).toBe('box');
    // Four sides a bar: two rows and two columns.
    expect(rects(info.line)).toHaveLength(40 * 4);
  });

  it('switches at the threshold: the same buckets are boxed when the plot is wide enough and edged when it is narrow', () => {
    const wide = histogramPaths(buckets, 300 * (MIN_BOX_OUTLINE_PX / 0.76) + 1).paths.find((p) => p.level === 'Information')!;
    const narrow = histogramPaths(buckets, 300 * (MIN_BOX_OUTLINE_PX / 0.76) - 5).paths.find((p) => p.level === 'Information')!;
    expect([wide.lineKind, narrow.lineKind]).toEqual(['box', 'edge']);
  });
});
