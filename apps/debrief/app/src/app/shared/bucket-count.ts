import { BUCKET_BAR_PX, maxBucketsForWidth, PATTERN_BAR_PX } from '@decryp7/paddock-ui/chart';

/** Pixels each time bucket gets on the timeline's histogram (drawn as SVG paths, not a pd-chart). */
export const PX_PER_BUCKET = 2;
/** Bucket counts are rounded to this step, so a few pixels of resizing never re-query. */
export const BUCKET_STEP = 50;
export const MIN_BUCKETS = 50;
export const MAX_BUCKETS = 2000;
/** A resize (splitter drag, window resize) changes the bucket count once it has settled this long. */
export const RESIZE_SETTLE_MS = 150;

/**
 * The most buckets a chart whose plot is `width` px wide asks for: every bar's share of its slot `BUCKET_BAR_PX`, or `PATTERN_BAR_PX`
 * for a chart that may draw a patterned series (Other's hatch; `maxBucketsForWidth`, user decisions 272 and 278), rounded down to steps
 * of 10 so a few pixels of resizing never re-query. The engine widens a fixed bucket to fit it.
 */
export function chartBucketsForWidth(width: number, patterned = false): number {
  const most = maxBucketsForWidth(width, 0.8, patterned ? PATTERN_BAR_PX : BUCKET_BAR_PX);
  return Math.max(10, Math.floor(most / 10) * 10);
}

/** The bucket count for the timeline's own histogram `width` px wide: about one bucket per `PX_PER_BUCKET` px, in coarse steps, bounded. */
export function bucketsForWidth(width: number): number {
  if (!Number.isFinite(width) || width <= 0) return MIN_BUCKETS;
  const steps = Math.round(width / PX_PER_BUCKET / BUCKET_STEP);
  return Math.min(MAX_BUCKETS, Math.max(MIN_BUCKETS, steps * BUCKET_STEP));
}
