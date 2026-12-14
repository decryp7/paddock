import { legendKeyStyle, seriesMarkStyle } from '@decryp7/paddock-ui/testing';
import { describe, expect, it } from 'vitest';
import { CANCELLED_DECAL, FAILED_DECAL, failedDecal, outcomeCount, outcomeItemStyle, OUTCOME_SHORT_CUE, PD_OUTCOMES, type PdOutcomeColors } from './outcome';
import { shortCueStyle } from './stack';

const lum = (hex: string): number => {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255).map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4)) as [number, number, number];
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const ratio = (a: string, b: string): number => (Math.max(lum(a), lum(b)) + 0.05) / (Math.min(lum(a), lum(b)) + 0.05);

const colours: PdOutcomeColors = { neutralBar: '#6b7482', neutralBarAlt: '#8a93a1', danger: '#ff6b6b', surface1: '#15171b' };

describe('outcomeItemStyle', () => {
  it('hatches the failed series in the danger colour, so it never relies on colour alone', () => {
    const failed = outcomeItemStyle('failed', colours);
    expect(failed.color).toBe(colours.danger);
    expect(failed.decal).toEqual(failedDecal(colours.surface1));
    expect(failed.decal).toMatchObject(FAILED_DECAL);
    // The stripes reach the bar's edges: an edge in the danger colour keeps the silhouette whole (the top edge of a hatched bar
    // measured 2.3 to 2.8:1 drawn at a device pixel ratio of 1, as Debrief's Other did before its own edge).
    // An edge in its own colour: drawn at a device pixel ratio of 2 without it, the stripes broke the top edge to 1.1 to 2.8:1. In a
    // stack its neighbours' gap borders, drawn inside their own bars, keep 1 px of surface at its joins (withStackGap).
    expect([failed.borderColor, failed.borderWidth]).toEqual([colours.danger, 2]);
  });

  it('draws the hatch of Failed in the surface colour: the stripes are as far from the danger fill as the fill is from the surface (3:1)', () => {
    const stripe = (outcomeItemStyle('failed', colours).decal as { color: string }).color;
    expect(stripe).toBe(colours.surface1);
    expect(ratio(stripe, colours.danger)).toBe(ratio(colours.surface1, colours.danger));
    expect(ratio(stripe, colours.danger)).toBeGreaterThanOrEqual(3);
  });

  it('draws succeeded as the plain neutral bar, never a green next to the red', () => {
    const ok = outcomeItemStyle('succeeded', colours);
    expect(ok.color).toBe(colours.neutralBar);
    expect(ok.decal).toBeUndefined();
    expect(ok.color).not.toBe(outcomeItemStyle('failed', colours).color);
    // A neutral has no hue: its channels are close together, unlike a success green.
    const [r, g, b] = [1, 3, 5].map((i) => parseInt(ok.color.slice(i, i + 2), 16)) as [number, number, number];
    expect(Math.max(r, g, b) - Math.min(r, g, b)).toBeLessThan(40);
  });

  it('tells cancelled from succeeded by colour, by a measured 1.3:1 luminance gap, so a 3 px segment and the legend swatch differ', () => {
    const [ok, cancelled] = [outcomeItemStyle('succeeded', colours), outcomeItemStyle('cancelled', colours)];
    expect(cancelled.color).not.toBe(ok.color);
    expect(ratio(cancelled.color, ok.color)).toBeGreaterThanOrEqual(1.3);
    // And by a pattern, so grey shade is never the only cue (decision 269): sparse surface-coloured dots, unlike Failed's stripes.
    expect(cancelled.decal).toMatchObject({ ...CANCELLED_DECAL, color: colours.surface1 });
    expect(cancelled.decal).not.toMatchObject({ dashArrayY: FAILED_DECAL.dashArrayY });
    // A pattern always has an edge in its own colour (rule NEW-pattern-has-edge).
    expect([cancelled.borderColor, cancelled.borderWidth]).toEqual([cancelled.color, 2]);
  });

  it('draws unknown hollow: the surface inside a neutral outline, never a pale fill', () => {
    const unknown = outcomeItemStyle('unknown', colours);
    expect(unknown.color).toBe(colours.surface1);
    expect(unknown.borderColor).toBe(colours.neutralBar);
    // 2 px: a 1.5 px outline lands across two pixel rows at a device pixel ratio of 1 and drew 2.6:1 there (a 3.9:1 colour).
    expect(unknown.borderWidth).toBe(2);
    expect(ratio(unknown.borderColor!, unknown.color)).toBeGreaterThanOrEqual(3);
  });
});

describe('the short shape of each outcome (user decision 328)', () => {
  it('differs for every pair of outcomes, and only Succeeded is plain', () => {
    const cues = PD_OUTCOMES.map((o) => OUTCOME_SHORT_CUE[o]);
    expect(new Set(cues).size).toBe(PD_OUTCOMES.length);
    expect(PD_OUTCOMES.filter((o) => OUTCOME_SHORT_CUE[o] === 'solid')).toEqual(['succeeded']);
  });

  it('is carried by each patterned or hollow outcome with the size its look needs: its 2 px edge on both sides and one period (round 10 P2-5: the gap is judged where it is given)', () => {
    expect(outcomeItemStyle('succeeded', colours).pdShort).toBeUndefined();
    expect(outcomeItemStyle('failed', colours).pdShort).toEqual({ cue: 'wide-cuts', fill: colours.danger, surface: colours.surface1, fits: 9 });
    expect(outcomeItemStyle('cancelled', colours).pdShort).toEqual({ cue: 'sparse-cuts', fill: colours.neutralBarAlt, surface: colours.surface1, fits: 10 });
    expect(outcomeItemStyle('unknown', colours).pdShort).toEqual({ cue: 'hollow', fill: colours.neutralBar, surface: colours.surface1, fits: 5 });
    for (const o of PD_OUTCOMES) expect(outcomeItemStyle(o, colours).pdOutcome).toBe(o);
  });

  it('never draws a short Unknown as Succeeded: at every height it is hollow or ticked, never a plain neutral fill (round 9, P1-1)', () => {
    const shape = outcomeItemStyle('unknown', colours).pdShort!;
    for (const dpr of [1, 2])
      for (const h of [0.5, 1, 2, 2.5, 3, 4.9]) {
        const st = shortCueStyle(shape, h, dpr);
        const plain = st['color'] === colours.neutralBar && !(st['pdShortDraw'] as { row?: unknown } | undefined)?.row;
        expect(plain, `${h} px at ${dpr}`).toBe(false);
      }
  });
});

describe('outcomeCount', () => {
  it('turns a zero count into empty data, so no outline is drawn for a day without that outcome, and keeps a positive count', () => {
    expect([0, 1, 5, 0].map(outcomeCount)).toEqual([null, 1, 5, null]);
    expect(outcomeCount(0)).toBeNull();
    expect(outcomeCount(3)).toBe(3);
  });

  it('never gives a negative or NaN count a bar', () => {
    expect(outcomeCount(-2)).toBeNull();
    expect(outcomeCount(Number.NaN)).toBeNull();
  });
});

describe('the legend key repeats the drawn mark (fill, border, decal) of every outcome', () => {
  const option = {
    legend: { data: ['Succeeded', 'Failed', 'Cancelled', 'Unknown'] },
    series: (['succeeded', 'failed', 'cancelled', 'unknown'] as const).map((o, i) => ({
      type: 'bar',
      name: ['Succeeded', 'Failed', 'Cancelled', 'Unknown'][i],
      itemStyle: { borderColor: '#15171b', borderWidth: 1, ...outcomeItemStyle(o, colours) },
    })),
  };
  it.each(['Succeeded', 'Failed', 'Cancelled', 'Unknown'])('%s: the swatch is the bar', (name) => {
    expect(legendKeyStyle(option, name)).toEqual(seriesMarkStyle(option, name));
  });
  it('shows the hatch of Failed and the outline of the hollow Unknown in the swatch', () => {
    expect(legendKeyStyle(option, 'Failed').decal).toEqual(failedDecal(colours.surface1));
    expect(legendKeyStyle(option, 'Unknown')).toMatchObject({ color: colours.surface1, borderColor: colours.neutralBar, borderWidth: 2 });
  });
});
