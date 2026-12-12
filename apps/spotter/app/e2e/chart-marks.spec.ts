import type { Page } from '@playwright/test';
import { expect, test } from './test';
import { defineChartChecks, waitChartsSettled } from '../../../../ui/projects/paddock-e2e/src/chart-checks.ts';

/**
 * Spotter's charts (user decision 318): the layout of its bar charts, per grid (the downloads chart has two): every bar at least
 * MIN_BAR_PX wide, every join separated, every top at its value, straight sides, edges on whole device pixels; and every chart against
 * its reviewed golden, at device pixel ratios 1 and 2, light and dark, with the layout controls red.
 */
test.use({ viewport: { width: 1440, height: 1400 } });

defineChartChecks({
  test,
  expect,
  // The macOS set only: the app's browser jobs do not run in CI while it is inactive, so no Linux set was made (decision 327).
  goldens: ['darwin'],
  views: [
    {
      name: 'dashboard',
      charts: [/^Releases per day/, /^Check reliability/, /^Downloads/],
      async open(page: Page, scheme) {
        await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
        await page.goto('/');
        await expect(page.locator('pd-chart canvas, pd-chart svg').first()).toBeVisible();
        await waitChartsSettled(page);
      },
    },
  ],
});
