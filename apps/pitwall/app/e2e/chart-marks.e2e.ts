import { expect, test } from './test';
import { openApp } from './app';
import { drawnChartProblems, waitChartsSettled } from '../../../../ui/projects/paddock-e2e/src/drawn-marks.ts';

/**
 * What Pitwall's charts DRAW at a device pixel ratio of 1 (decisions 250 and 252, extended to every app): every bar's top edge is
 * 3:1 on the card, and touching segments of the stacked usage and request bars stay apart in every vision (by their separator
 * gaps, user decision 267). The colours come from
 * Pitwall's own token table, so a CSS override cannot break one here: the positive controls of the check are its unit tests and the
 * Debrief, Pitcrew and Spotter specs.
 */
test.use({ deviceScaleFactor: 1, viewport: { width: 1440, height: 1400 } });

for (const scheme of ['light', 'dark'] as const) {
  test(`${scheme}: every chart draws its marks at full contrast`, async ({ page }) => {
    // Palette neighbours in the request and usage stacks merged under protanopia where they touched (slot 3 green on slot 2 orange);
    // every join now has a 1 px gap in the card colour (stackSeparatorSeries, user decision 267). Red with the gap taken out.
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
