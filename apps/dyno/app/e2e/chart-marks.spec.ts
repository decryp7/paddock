import type { Page } from '@playwright/test';
import { expect, test } from './test';
import { defineChartChecks, waitChartsSettled, type ChartView } from '../../../../ui/projects/paddock-e2e/src/chart-checks.ts';

/**
 * Dyno's charts (user decision 318): the layout of its bar charts (the stability score, the boot times: every bar at least MIN_BAR_PX
 * wide, every top at its value, every bar the data holds laid out) and every chart against its reviewed golden, at device pixel ratios
 * 1 and 2, light and dark. The history, counters and recorder are lines, areas and a heatmap, and the dashboard's top apps are
 * horizontal bars (decision 280): goldens only.
 */
test.use({ viewport: { width: 1440, height: 1400 } });

const view = (name: string, route: string, charts: RegExp[]): ChartView => ({
  name,
  charts,
  // Dyno draws no stacks: it has no gap for the no-gap control to take out.
  controls: ['3 px bars', 'inflated tops'],
  async open(page: Page, scheme) {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
    await page.goto(`/?latency=0#${route}`);
    await expect(page.locator('pd-chart canvas').first()).toBeVisible();
    await waitChartsSettled(page);
  },
});

defineChartChecks({ test, expect, views: [view('issues', '/issues', [/stability|score/i]), view('boot', '/extras?tab=boot', [/boot/i])] });
