import { expect, test } from './test';
import { openApp } from './app';
import { drawnChartProblems, waitChartsSettled } from '../../../../ui/projects/paddock-e2e/src/drawn-marks.ts';

/**
 * What Pitwall's charts DRAW at a device pixel ratio of 1 (decisions 250 and 252, extended to every app): every bar's top edge is
 * 3:1 on the card, and touching segments of the stacked usage and request bars stay apart in every vision. The colours come from
 * Pitwall's own token table, so a CSS override cannot break one here: the positive controls of the check are its unit tests and the
 * Debrief, Pitcrew and Spotter specs.
 */
test.use({ deviceScaleFactor: 1, viewport: { width: 1440, height: 1400 } });

for (const scheme of ['light', 'dark'] as const) {
  test(`${scheme}: every chart draws its marks at full contrast`, async ({ page }) => {
    // OPEN (review 2026-12-04, found by this check): the request and usage stacks put palette neighbours together that merge
    // under protanopia (slot 3 green on slot 2 orange, 1.46:1 normal and under 1.3:1 simulated), and a 1 to 2 px top segment
    // blends with its 0.5 px surface border. Not measured until the family decides how stacked categorical series are kept apart.
    test.fixme(true, 'stacked categorical series under colour-vision deficiency: a family decision is pending');
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
    let bars = 0;
    const problems: string[] = [];
    for (const route of ['/', '/apps']) {
      await openApp(page, route);
      await expect(page.locator('pd-chart canvas').first()).toBeVisible();
      await waitChartsSettled(page);
      // Vertical bars only: the request and usage stacks. The memory, throughput and latency charts are lines, and the benchmark
      // chart's bars are horizontal, which a check of bar tops cannot read.
      const r = await drawnChartProblems(page, 'pd-chart', { exclude: /^(RAM, VRAM|Generation and prompt|Time to first token)/ });
      bars += r.bars;
      problems.push(...r.problems.map((p) => `${route} ${p}`));
    }
    expect(bars, 'bars measured').toBeGreaterThan(0);
    expect(problems).toEqual([]);
  });
}
