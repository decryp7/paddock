import type { Page } from '@playwright/test';
import { expect, test } from './test';
import { drawnChartProblems, waitChartsSettled } from '../../../../ui/projects/paddock-e2e/src/drawn-marks.ts';

/**
 * What Dyno's charts DRAW at a device pixel ratio of 1 (decisions 250 and 252, extended to every app): every bar's top edge is 3:1
 * on the card (the issues score, the boot times), and touching segments stay apart in every vision. The colours come from Dyno's
 * own token table, so a CSS override cannot break one here: the positive controls of the check are its unit tests and the Debrief,
 * Pitcrew and Spotter specs.
 */
test.use({ deviceScaleFactor: 1, viewport: { width: 1440, height: 1400 } });

async function open(page: Page, route: string): Promise<void> {
  await page.goto(`/?latency=0#${route}`);
  if (route === '/counters') {
    await page.getByRole('button', { name: /Sets/ }).click();
    await page.getByRole('menuitem', { name: /^Disk and network \d/ }).click();
  }
  await expect(page.locator('pd-chart canvas').first()).toBeVisible();
  // The recorder and the counters draw live samples and never settle: they are measured as they are.
  await waitChartsSettled(page).catch(() => undefined);
}

for (const scheme of ['light', 'dark'] as const) {
  test(`${scheme}: every chart draws its marks at full contrast`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
    let bars = 0;
    const problems: string[] = [];
    // Vertical bars only: the stability score and the boot times. The history, counters and recorder are lines, areas and a
    // heatmap, and the dashboard's top apps are horizontal bars, which a check of bar tops cannot read.
    for (const route of ['/issues', '/extras?tab=boot']) {
      await open(page, route);
      const r = await drawnChartProblems(page);
      bars += r.bars;
      problems.push(...r.problems.map((p) => `${route} ${p}`));
    }
    expect(bars, 'bars measured').toBeGreaterThan(0);
    expect(problems).toEqual([]);
  });
}
