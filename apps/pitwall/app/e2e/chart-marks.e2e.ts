import type { Page } from '@playwright/test';
import { expect, test } from './test';
import { openApp } from './app';
import { defineChartChecks, waitChartsSettled, type ChartView } from '../../../../ui/projects/paddock-e2e/src/chart-checks.ts';

/**
 * Pitwall's charts (user decision 318): the layout of the request and usage stacks (every bar at least MIN_BAR_PX wide, every join
 * separated, every top at its value, straight sides, edges on whole device pixels) and every chart against its reviewed golden, at
 * device pixel ratios 1 and 2, light and dark, with the layout controls red. The memory, throughput and latency charts are lines and
 * the benchmark's bars are horizontal (decision 280): goldens only.
 */
test.use({ viewport: { width: 1440, height: 1400 } });

const view = (name: string, route: string, charts: RegExp[]): ChartView => ({
  name,
  charts,
  async open(page: Page, scheme) {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
    await openApp(page, route);
    await expect(page.locator('pd-chart canvas').first()).toBeVisible();
    await waitChartsSettled(page);
  },
});

defineChartChecks({
  test,
  expect,
  views: [
    view('overview', '/', [/^Requests per \d.* by app/, /^Requests per \d.* by model/, /^Tokens per app over the last 24 hours/]),
    view('apps', '/apps', [/^Prompt and completion tokens of /]),
  ],
});
