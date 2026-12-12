import type { Page } from '@playwright/test';
import { expect, test } from './test';
import { openApp } from './app';
import { defineChartChecks, waitChartsSettled, type ChartView } from '../../../../ui/projects/paddock-e2e/src/chart-checks.ts';

/**
 * Pitwall's charts (user decision 318): the layout of the request and usage stacks (every bar at least MIN_BAR_PX wide, every join
 * separated, every top at its value, straight sides, edges on whole device pixels) and every chart against its reviewed golden, at
 * device pixel ratios 1 and 2, light and dark, with the layout controls red. The overview's memory, throughput and latency lines are
 * goldens only. Unchecked (round 9, P1-2, said plainly): the benchmark's horizontal bars (decision 280) have no view and no golden; a
 * benchmark needs a run the mock does not make.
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
  // The macOS set only: the app's browser jobs do not run in CI while it is inactive, so no Linux set was made (decision 327).
  goldens: ['darwin'],
  views: [
    view('overview', '/', [/^Requests per \d.* by app/, /^Requests per \d.* by model/, /^Tokens per app over the last 24 hours/]),
    view('apps', '/apps', [/^Prompt and completion tokens of /]),
  ],
});
