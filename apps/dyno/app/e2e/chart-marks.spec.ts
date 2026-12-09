import type { Page } from '@playwright/test';
import { expect, test } from './test';
import { defineChartChecks, waitChartsSettled, type ChartView } from '../../../../ui/projects/paddock-e2e/src/chart-checks.ts';

/**
 * Dyno's charts (user decision 318): the layout of its bar charts (the stability score, the boot times: every bar at least MIN_BAR_PX
 * wide, every top at its value, every bar the data holds laid out) and every chart against its reviewed golden, at device pixel ratios
 * 1 and 2, light and dark. The dashboard (its history lines and areas, and its top apps, horizontal bars: decision 280) and the counters
 * page are goldens only. Unchecked (round 9, P1-2, said plainly): the flight recorder's timeline, which needs a recording the mock
 * does not make.
 */
test.use({ viewport: { width: 1440, height: 1400 } });

const view = (name: string, route: string, charts: RegExp[], goldensOnly?: string): ChartView => ({
  name,
  charts,
  goldensOnly,
  // Dyno draws no stacks: it has no gap to take out and no stack's sides to move.
  controls: ['3 px bars', 'inflated tops', 'one bar hidden'],
  async open(page: Page, scheme) {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
    await page.goto(`/?latency=0#${route}`);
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
    view('issues', '/issues', [/stability|score/i]),
    view('boot', '/extras?tab=boot', [/boot/i]),
    view('dashboard', '/', [], 'lines, areas and horizontal bars (decision 280): no vertical bar to lay out (decision 318: its goldens check it)'),
    view('counters', '/counters', [], 'lines only: no bar to lay out (decision 318: its goldens check it)'),
  ],
});
