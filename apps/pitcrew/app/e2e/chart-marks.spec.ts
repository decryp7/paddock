import type { Page } from '@playwright/test';
import { expect, test } from './test';
import { defineChartChecks, waitChartsSettled, type ChartView } from '../../../../ui/projects/paddock-e2e/src/chart-checks.ts';

/**
 * Pitcrew's charts (user decision 318): the layout of the jobs-per-day stacks and the Insights sparklines (every bar at least
 * MIN_BAR_PX wide, every join separated, every top at its value, straight sides, edges on whole device pixels) and every chart against
 * its reviewed golden, at device pixel ratios 1 and 2, light and dark, with the layout controls red. The line and area charts are
 * goldens only.
 */
test.use({ viewport: { width: 1440, height: 1400 } });

const view = (name: string, route: string, charts: RegExp[]): ChartView => ({
  name,
  charts,
  async open(page: Page, scheme) {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
    await page.goto(route);
    await expect(page.locator('pd-chart canvas, pd-chart svg').first()).toBeVisible();
    await waitChartsSettled(page);
  },
});

defineChartChecks({
  test,
  expect,
  views: [
    view('home', '/', [/^Jobs per day by outcome/]),
    view('activity', '/#/activity', [/^Jobs per day by outcome/]),
    view('insights', '/#/insights', [/^acme\/storefront: /, /^acme\/payments-api: /, /^acme\/design-system: /, /^acme\/mobile-app: /]),
  ],
});
