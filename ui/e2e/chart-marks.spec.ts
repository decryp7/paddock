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

// Positive control (ER-33): a chart that has not drawn is not settled, however many quiet frames pass: first while its library loads
// (no instance), then while its instance exists with no option applied (a blank canvas). It settles once an option is applied. Without
// this, a golden is read while the chart is still to draw and animate (Debrief loads ECharts on demand, decision 416).
test('the settle wait holds for a chart that has not drawn yet and ends once it has', async ({ page }) => {
  await page.setContent('<pd-chart><div class="pd-surface" role="img"></div></pd-chart>');
  let done = false;
  const waiting = waitChartsSettled(page).then(() => {
    done = true;
  });
  // The wait's own count of evaluations (not a number of frames or a time): it has looked 30 more times and is still waiting.
  const looked = async () => {
    const from = await page.evaluate(() => (window as unknown as { __pdSettle: { looks: number } }).__pdSettle.looks);
    await page.waitForFunction((n) => (window as unknown as { __pdSettle: { looks: number } }).__pdSettle.looks >= n, from + 30);
  };
  await looked();
  expect(done, 'no instance yet: the library is still loading').toBe(false);
  await page.evaluate(() => {
    const surface = document.querySelector('.pd-surface');
    surface?.append(document.createElement('canvas'));
    Object.defineProperty(surface, 'pdEcharts', { value: { getOption: () => undefined }, configurable: true });
  });
  await looked();
  expect(done, 'an instance with no option applied is a blank canvas, not a settled chart').toBe(false);
  await page.evaluate(() => {
    Object.defineProperty(document.querySelector('.pd-surface'), 'pdEcharts', { value: { getOption: () => ({ series: [] }) }, configurable: true });
  });
  await waiting;
  expect(done).toBe(true);
});
