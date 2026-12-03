import type { PaddockChartTokens } from '@decryp7/paddock-ui';

/** The outcome of a job, check or download as a chart series. */
export type PdOutcome = 'succeeded' | 'failed' | 'cancelled' | 'unknown';

/** The colours the outcome series use: a subset of the paddock chart tokens, so a spec can pass plain values. */
export type PdOutcomeColors = Pick<PaddockChartTokens, 'neutralBar' | 'neutralBarAlt' | 'danger' | 'surface1'>;

/**
 * Diagonal hatching for a failure series: failures are told apart from successes by pattern as well as colour, so the pair holds
 * for every colour-vision deficiency. Needs ECharts' aria component (`pd-chart`'s default build has it).
 */
export const FAILED_DECAL = { symbol: 'rect', dashArrayX: [1, 0], dashArrayY: [2, 3], rotation: Math.PI / 4, color: 'rgba(0,0,0,0.45)' } as const;

/** The item style of an outcome series: what a bar and the legend swatch of that series are drawn with. */
export interface PdOutcomeStyle {
  color: string;
  decal?: object;
  borderColor?: string;
  borderWidth?: number;
}

/**
 * The item style of an outcome series (review of Pitcrew's charts). A status never takes a palette slot and is never a green next
 * to a red (that pair fails colour-vision deficiency). Every key is a mark the legend swatch shows too, and holds on a 3 px segment:
 * - succeeded: the neutral bar colour, plain;
 * - failed: the danger colour with a hatch;
 * - cancelled: a second neutral tone (`neutralBarAlt`, 1.3:1 or more from the bar and 3:1 on the surfaces);
 * - unknown: hollow, the surface colour inside a neutral outline.
 * The words in the legend and the tooltip name them as well: a status is never colour alone.
 */
export function outcomeItemStyle(outcome: PdOutcome, c: PdOutcomeColors): PdOutcomeStyle {
  switch (outcome) {
    case 'succeeded':
      return { color: c.neutralBar };
    case 'failed':
      return { color: c.danger, decal: { ...FAILED_DECAL } };
    case 'cancelled':
      return { color: c.neutralBarAlt };
    case 'unknown':
      return { color: c.surface1, borderColor: c.neutralBar, borderWidth: 1.5 };
  }
}

/**
 * One value of an outcome series: a zero count is empty data (`null`), not a bar of height 0. The hollow "unknown" outline and the
 * 1.5 px borders would draw a zero-height bar as a line on a day with no such job; ECharts draws nothing for an empty value.
 */
export function outcomeCount(count: number): number | null {
  return count > 0 ? count : null;
}
