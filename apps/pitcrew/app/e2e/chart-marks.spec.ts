import type { Page } from '@playwright/test';
import { expect, test } from './test';
import { defineChartChecks, LAYOUT_CONTROLS, waitChartsSettled, type ChartView } from '../../../../ui/projects/paddock-e2e/src/chart-checks.ts';

/**
 * Pitcrew's charts (user decision 318): the layout of the jobs-per-day stacks and the Insights sparklines (every bar at least
 * MIN_BAR_PX wide, every join separated, every top at its value, straight sides, edges on whole device pixels) and every chart against
 * its reviewed golden, at device pixel ratios 1 and 2, light and dark, with the layout controls red. The line and area charts are
 * goldens only.
 */
test.use({ viewport: { width: 1440, height: 1400 } });

const view = (name: string, route: string, charts: RegExp[], drawsNoText?: string): ChartView => ({
  name,
  charts,
  ...(drawsNoText ? { drawsNoText } : {}),
  // Every view draws status series (Failed, Cancelled, Unknown): the status cue control too (decision 328).
  controls: [...LAYOUT_CONTROLS, 'status cues lost'],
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
  // The macOS set only: the app's browser jobs do not run in CI while it is inactive, so no Linux set was made (decision 327).
  goldens: ['darwin'],
  views: [
    view('home', '/', [/^Jobs per day by outcome/]),
    view('activity', '/#/activity', [/^Jobs per day by outcome/]),
    view('insights', '/#/insights', [/^acme\/storefront: /, /^acme\/payments-api: /, /^acme\/design-system: /, /^acme\/mobile-app: /], 'the per-repository day bars have no axes or labels: the card around each names it in the DOM'),
  ],
});
