import { expect, test } from './test';
import { defineChartChecks, LAYOUT_CONTROLS, waitChartsSettled } from '../projects/paddock-e2e/src/chart-checks.ts';

/**
 * The gallery's charts (user decision 318): the layout of its bar charts (every bar at least MIN_BAR_PX wide, every join separated,
 * every stack's top at its value, straight sides, edges on whole device pixels) and every chart against its reviewed golden, at
 * device pixel ratios 1 and 2, light and dark, with the layout controls red. Its two bar charts are named, so a chart that is not
 * read, or one more than these, fails (review of ea05e5867, P2-3).
 */
defineChartChecks({
  test,
  expect,
  views: [
    {
      name: 'gallery',
      charts: [/^Outcome per day, last 7 days/, /^Failures by area/],
      // The outcome chart draws status series: the status cue control too (decision 328).
      controls: [...LAYOUT_CONTROLS, 'status cues lost'],
      async open(page, scheme) {
        await page.setViewportSize({ width: 1280, height: 900 });
        await page.emulateMedia({ reducedMotion: 'reduce' });
        await page.goto(`/?theme=${scheme}&accent=debrief`);
        await page.locator('pd-chart canvas, pd-chart svg').first().waitFor();
        await waitChartsSettled(page);
      },
    },
  ],
});
