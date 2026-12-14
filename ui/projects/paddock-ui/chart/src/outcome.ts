import type { PaddockChartTokens } from '@decryp7/paddock-ui';
import { withPatternEdge, type PdShortShape } from './stack';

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

/**
 * The shape a status segment takes when it is too small for its own look (user decision 328): every status keeps a cue that is not
 * colour at any size, and no two statuses share one. Each short shape is its tall look collapsed to a row:
 * - `solid`: Succeeded, plain at every size;
 * - `wide-cuts`: Failed's hatch as one row: fill 3 px, cut 2 px in the surface colour (the hatch's 5 px period);
 * - `sparse-cuts`: Cancelled's dots as one row: fill 2 px, cut 4 px (the dots' 6 px period);
 * - `hollow`: Unknown's outline, 1 px; too short for a hollow (under 1 px of surface between two outline rows) it is fine cuts, fill
 *   1 px, cut 1 px, its own rhythm.
 * A row is as tall as its segment (at least 2 px, round 11 P2-1), so its cuts read as dashes, blocks or ticks by height: the names say
 * the rhythm along the row (round 11 P3-1). The legend draws each status's row beside its name (user decision 351).
 */
export type PdShortCue = 'solid' | PdShortShape['cue'];

/** The short shape of each outcome (decision 328): pairwise different, and none but Succeeded's is solid. */
export const OUTCOME_SHORT_CUE: Readonly<Record<PdOutcome, PdShortCue>> = { succeeded: 'solid', failed: 'wide-cuts', cancelled: 'sparse-cuts', unknown: 'hollow' };

/** The item style of an outcome series: what a bar and the legend swatch of that series are drawn with. */
export interface PdOutcomeStyle {
  color: string;
  decal?: object;
  borderColor?: string;
  borderWidth?: number;
  /** The outcome it draws: the chart check reads which cue each segment must show (decision 328). */
  pdOutcome: PdOutcome;
  /** How a segment too small for the tall look is drawn (`stackLayoutPatch`, decision 328). */
  pdShort?: PdShortShape;
}

/** The hatch's period across its stripes, in CSS pixels: 2 px of stripe in every 5 ({@link FAILED_DECAL}'s `dashArrayY`). */
const HATCH_PERIOD_PX = 5;
/** The dots' period, in CSS pixels: 2 px in every 6 ({@link CANCELLED_DECAL}). */
const DOTS_PERIOD_PX = 6;
/** The edge every pattern has (rule NEW-pattern-has-edge) and the outline of Unknown, in CSS pixels. */
const OUTCOME_EDGE_PX = 2;

/**
 * The item style of an outcome series (review of Pitcrew's charts). A status never takes a palette slot and is never a green next
 * to a red (that pair fails colour-vision deficiency). Every key is a mark the legend swatch shows too:
 * - succeeded: the neutral bar colour, plain;
 * - failed: the danger colour with a hatch of surface-coloured stripes, edged in the danger colour so the hatch never breaks its silhouette;
 * - cancelled: a second neutral tone (`neutralBarAlt`, 1.3:1 or more from the bar and 3:1 on the surfaces) with sparse dots, edged;
 * - unknown: hollow, the surface colour inside a neutral outline.
 * A segment too small for its look takes its short shape ({@link OUTCOME_SHORT_CUE}, decision 328), never a plain fill: the words in the
 * legend and the tooltip name it as well, so a status is never colour alone.
 */
export function outcomeItemStyle(outcome: PdOutcome, c: PdOutcomeColors): PdOutcomeStyle {
  // The look fits where its edge on both sides and one period of its pattern do, in the height it is drawn at: stackLayoutPatch takes
  // off the 1 px gap only where the segment gives one (round 10 P2-5: adding the gap to every size drew an 8 px Failed as a cut row).
  const short = (cue: PdShortShape['cue'], fill: string, period: number): PdShortShape => ({ cue, fill, surface: c.surface1, fits: 2 * OUTCOME_EDGE_PX + period });
  switch (outcome) {
    case 'succeeded':
      return { color: c.neutralBar, pdOutcome: outcome };
    case 'failed':
      // An edge in its own colour: the stripes reach the bar's sides and top, and would break its silhouette there (at a device pixel
      // ratio of 2 its top edge measured 1.1 to 2.8:1 without it).
      return { ...withPatternEdge({ color: c.danger, decal: failedDecal(c.surface1) }), pdOutcome: outcome, pdShort: short('wide-cuts', c.danger, HATCH_PERIOD_PX) };
    case 'cancelled':
      return { ...withPatternEdge({ color: c.neutralBarAlt, decal: { ...CANCELLED_DECAL, color: c.surface1 } }), pdOutcome: outcome, pdShort: short('sparse-cuts', c.neutralBarAlt, DOTS_PERIOD_PX) };
    case 'unknown':
      // 2 px: a 1.5 px outline lands across two pixel rows at a device pixel ratio of 1 and drew 2.6:1 there.
      return { color: c.surface1, borderColor: c.neutralBar, borderWidth: OUTCOME_EDGE_PX, pdOutcome: outcome, pdShort: short('hollow', c.neutralBar, 1) };
  }
}

/**
 * One value of an outcome series: a zero count is empty data (`null`), not a bar of height 0. The hollow "unknown" outline and the
 * 2 px borders would draw a zero-height bar as a line on a day with no such job; ECharts draws nothing for an empty value.
 */
export function outcomeCount(count: number): number | null {
  return count > 0 ? count : null;
}
