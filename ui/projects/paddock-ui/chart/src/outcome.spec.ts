import { describe, expect, it } from 'vitest';
import { CANCELLED_DECAL, FAILED_DECAL, outcomeItemStyle } from './outcome';

const colours = { neutralBar: '#868f9d', danger: '#c42b2b' };

describe('outcomeItemStyle', () => {
  it('hatches the failed series in the danger colour, so it never relies on colour alone', () => {
    const failed = outcomeItemStyle('failed', colours);
    expect(failed.color).toBe(colours.danger);
    expect(failed.decal).toEqual(FAILED_DECAL);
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

  it('dots cancelled in the same neutral, a pattern apart from succeeded and failed', () => {
    const cancelled = outcomeItemStyle('cancelled', colours);
    expect(cancelled.color).toBe(colours.neutralBar);
    expect(cancelled.decal).toEqual(CANCELLED_DECAL);
    expect(cancelled.decal).not.toEqual(outcomeItemStyle('failed', colours).decal);
  });
});
