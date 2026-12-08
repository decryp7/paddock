import type { PaddockChartTokens } from '@decryp7/paddock-ui';
import { withPatternEdge } from './stack';

/** Every outcome of a job, check or download a chart series can show (the token test measures each pair of them). */
export const PD_OUTCOMES = ['succeeded', 'failed', 'cancelled', 'unknown'] as const;
/** The outcome of a job, check or download as a chart series. */
export type PdOutcome = (typeof PD_OUTCOMES)[number];

/** The colours the outcome series use: a subset of the paddock chart tokens, so a spec can pass plain values. */
export type PdOutcomeColors = Pick<PaddockChartTokens, 'neutralBar' | 'neutralBarAlt' | 'danger' | 'surface1'>;

/**
 * The geometry of the hatch on a failure series: diagonal stripes 2 px in every 5 px. Failures are told apart from successes by pattern
 * as well as colour, so the pair holds for every colour-vision deficiency. The stripes are drawn in the chart surface colour
 * (`failedDecal`): they differ from the danger fill exactly as much as the fill differs from the surface, 3:1 by construction. A
 * translucent black hatch measured only 2.1 to 2.7:1 against the fill.
 */
export const FAILED_DECAL = { symbol: 'rect', dashArrayX: [1, 0], dashArrayY: [2, 3], rotation: Math.PI / 4 } as const;

/**
 * The pattern on a cancelled series: dots 2 px square, 2 in every 6 px both ways, in the chart surface colour. Cancelled differs from
 * succeeded by its grey (1.3:1) and by this pattern, so a grey shade is never the only cue (user decision 269); it is unlike Failed's
 * dense diagonal stripes. 1 px dots blurred to 1.61:1 at a device pixel ratio of 1 (review 2026-12-05); 2 px dots keep a whole device
 * pixel of surface colour. Its 2 px edge in its own colour keeps the dots off its outline (rule NEW-pattern-has-edge).
 */
export const CANCELLED_DECAL = { symbol: 'rect', symbolSize: 1, dashArrayX: [2, 4], dashArrayY: [2, 4], rotation: 0 } as const;

/** The decal of a failure series and its legend key: {@link FAILED_DECAL} in the chart surface colour `surface`. */
export function failedDecal(surface: string): typeof FAILED_DECAL & { color: string } {
  return { ...FAILED_DECAL, color: surface };
}

/** The item style of an outcome series: what a bar and the legend swatch of that series are drawn with. */
export interface PdOutcomeStyle {
  color: string;
  decal?: object;
  borderColor?: string;
  borderWidth?: number;
  /** The fill of a segment too short for its pattern: drawn as a hollow outline in its edge colour (`stackLayoutPatch`). */
  pdShortHollow?: string;
  /** The series' legend key, when it differs from its bars (`stackLayoutPatch` sets it on the legend). */
  pdLegend?: { color: string; borderColor: string; borderWidth: number; decal: object };
}

/**
 * The item style of an outcome series (review of Pitcrew's charts). A status never takes a palette slot and is never a green next
 * to a red (that pair fails colour-vision deficiency). Every key is a mark the legend swatch shows too, and holds on a 3 px segment:
 * - succeeded: the neutral bar colour, plain;
 * - failed: the danger colour with a hatch of surface-coloured stripes, edged in the danger colour so the hatch never breaks its silhouette;
 * - cancelled: a second neutral tone (`neutralBarAlt`, 1.3:1 or more from the bar and 3:1 on the surfaces) with sparse dots; a
 *   segment too short for the dots is a hollow outline in that tone, and the legend key is that outline (user decision 320: a shape,
 *   not a shade);
 * - unknown: hollow, the surface colour inside a neutral outline.
 * The words in the legend and the tooltip name them as well: a status is never colour alone.
 */
export function outcomeItemStyle(outcome: PdOutcome, c: PdOutcomeColors): PdOutcomeStyle {
  switch (outcome) {
    case 'succeeded':
      return { color: c.neutralBar };
    case 'failed':
      // An edge in its own colour: the stripes reach the bar's sides and top, and would break its silhouette there (at a device pixel
      // ratio of 2 its top edge measured 1.1 to 2.8:1 without it).
      return withPatternEdge({ color: c.danger, decal: failedDecal(c.surface1) });
    case 'cancelled':
      return {
        ...withPatternEdge({ color: c.neutralBarAlt, decal: { ...CANCELLED_DECAL, color: c.surface1 } }),
        pdShortHollow: c.surface1,
        // A decal in the key's own fill colour draws nothing (an item decal of 'none' throws in ECharts).
        pdLegend: { color: c.surface1, borderColor: c.neutralBarAlt, borderWidth: 2, decal: { symbol: 'rect', color: c.surface1 } },
      };
    case 'unknown':
      // 2 px: a 1.5 px outline lands across two pixel rows at a device pixel ratio of 1 and drew 2.6:1 there.
      return { color: c.surface1, borderColor: c.neutralBar, borderWidth: 2 };
  }
}

/**
 * One value of an outcome series: a zero count is empty data (`null`), not a bar of height 0. The hollow "unknown" outline and the
 * 2 px borders would draw a zero-height bar as a line on a day with no such job; ECharts draws nothing for an empty value.
 */
export function outcomeCount(count: number): number | null {
  return count > 0 ? count : null;
}
