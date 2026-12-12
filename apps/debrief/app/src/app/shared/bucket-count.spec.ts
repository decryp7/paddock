import { BUCKET_BAR_PX, maxBucketsForWidth, MIN_BAR_PX, PATTERN_BAR_PX } from '@decryp7/paddock-ui/chart';
import { bucketsForWidth, chartBucketsForWidth } from './bucket-count';

describe('bucket counts', () => {
  it('a chart asks for no more buckets than keep every bar 4 px wide, in steps of 10 (user decision 272)', () => {
    for (const width of [300, 480, 1100, 1416]) {
      const n = chartBucketsForWidth(width);
      expect(n).toBeLessThanOrEqual(maxBucketsForWidth(width));
      expect(n % 10).toBe(0);
      expect((width / n) * 0.8).toBeGreaterThanOrEqual(BUCKET_BAR_PX);
      expect(BUCKET_BAR_PX).toBeGreaterThan(MIN_BAR_PX);
      // A chart that may draw Other's hatch keeps room for the pattern inside its 2 px edge.
      expect((width / chartBucketsForWidth(width, true)) * 0.8).toBeGreaterThanOrEqual(PATTERN_BAR_PX);
    }
    expect(chartBucketsForWidth(0)).toBe(10);
  });

  it('the timeline histogram keeps its own resolution (it is drawn as paths, not bars)', () => {
    expect(bucketsForWidth(1000)).toBe(500);
  });
});
