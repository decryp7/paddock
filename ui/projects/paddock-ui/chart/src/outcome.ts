import type { PaddockChartTokens } from '@decryp7/paddock-ui';

/** The outcome of a job, check or download as a chart series. */
export type PdOutcome = 'succeeded' | 'failed' | 'cancelled';

/** The colours the outcome series use: a subset of the paddock chart tokens, so a spec can pass plain values. */
export type PdOutcomeColors = Pick<PaddockChartTokens, 'neutralBar' | 'danger'>;

/**
 * Diagonal hatching for a failure series: failures are told apart from successes by pattern as well as colour, so the pair holds
 * for every colour-vision deficiency. Needs ECharts' aria component (`pd-chart`'s default build has it).
 */
export const FAILED_DECAL = { symbol: 'rect', dashArrayX: [1, 0], dashArrayY: [2, 3], rotation: Math.PI / 4, color: 'rgba(0,0,0,0.45)' } as const;

/** Dots for a cancelled series: the same neutral colour as a success, told apart by pattern. */
export const CANCELLED_DECAL = { symbol: 'circle', symbolSize: 1.2, dashArrayX: [1, 0], dashArrayY: [3, 4], color: 'rgba(0,0,0,0.45)' } as const;

/**
 * The item style of an outcome series (user decision, review of Pitcrew's charts): a succeeded series is the neutral bar colour,
 * a failed one the danger colour hatched, a cancelled one the neutral colour dotted. A status never takes a palette slot, and
 * success is never a green next to a red (that pair fails colour-vision deficiency); words in the legend and tooltip name them too.
 */
export function outcomeItemStyle(outcome: PdOutcome, c: PdOutcomeColors): { color: string; decal?: object } {
  switch (outcome) {
    case 'succeeded':
      return { color: c.neutralBar };
    case 'failed':
      return { color: c.danger, decal: { ...FAILED_DECAL } };
    case 'cancelled':
      return { color: c.neutralBar, decal: { ...CANCELLED_DECAL } };
  }
}
