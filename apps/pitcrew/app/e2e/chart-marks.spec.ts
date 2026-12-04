import { expect, test } from './test';
import { drawnChartProblems, waitChartsSettled } from '../../../../ui/projects/paddock-e2e/src/drawn-marks.ts';

/**
 * What the Pitcrew charts DRAW at a device pixel ratio of 1 (decisions 250 and 252, extended to every app): every bar's top edge is
 * 3:1 on the chart surface, and touching segments stay apart in every vision or rest on a cue that is not colour (the Failed
 * hatch). The token test measures the tokens; this measures their pixels.
 */
test.use({ deviceScaleFactor: 1, viewport: { width: 1440, height: 1400 } });
/** Pitcrew's line and area charts, left out of a check of bar tops and stack joins. */
const LINES = /^(Average |CPU use|Memory use|Size of each)/;
const ROUTES: readonly string[] = ['/', '/#/activity', '/#/insights'];

for (const scheme of ['light', 'dark'] as const) {
  test(`${scheme}: every chart draws its marks at full contrast`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
    let bars = 0;
    const problems: string[] = [];
    for (const route of ROUTES) {
      await page.goto(route);
      await expect(page.locator('pd-chart canvas, pd-chart svg').first()).toBeVisible();
      await waitChartsSettled(page);
      // Vertical bars only (the jobs chart and the Insights sparklines): the line and area charts have no bar tops to measure.
      const r = await drawnChartProblems(page, 'pd-chart', { exclude: LINES });
      bars += r.bars;
      problems.push(...r.problems.map((p) => `${route} ${p}`));
    }
    expect(bars, 'bars measured').toBeGreaterThan(0);
    expect(problems).toEqual([]);
  });
}

test('positive control: with the neutral bar a pale grey (1.7:1), the drawn check goes red', async ({ page }) => {
  await page.emulateMedia({ colorScheme: 'light', reducedMotion: 'reduce' });
  await page.addInitScript(() => {
    const style = () => {
      const s = document.createElement('style');
      s.textContent = ':root, :root * { --pd-chart-neutral-bar: #c8c8c8 !important; }';
      document.head.appendChild(s);
    };
    if (document.head) style();
    else document.addEventListener('DOMContentLoaded', style);
  });
  await page.goto(ROUTES[0]!);
  await expect(page.locator('pd-chart canvas, pd-chart svg').first()).toBeVisible();
  await waitChartsSettled(page);
  const r = await drawnChartProblems(page, 'pd-chart', { exclude: LINES });
  expect(r.bars).toBeGreaterThan(0);
  expect(r.problems.length, 'the check sees bars drawn in a pale grey').toBeGreaterThan(0);
});
