import type { Page } from '@playwright/test';
import { expect, test } from './test';
import { openApp, openView } from './app';
import { flame, openProfiles, runCommand } from './profiling-support';
import { defineChartChecks, LAYOUT_CONTROLS, waitChartsSettled } from '../../../../ui/projects/paddock-e2e/src/chart-checks.ts';

/**
 * Debrief's charts (user decision 318), in its four themes, light and dark, at device pixel ratios 1 and 2: the layout of the level
 * chart, Home's history and the stacks of named series and Other (every bar at least MIN_BAR_PX wide, every join separated, every top
 * at its value, straight sides, edges on whole device pixels), with the layout controls red; and every chart against its reviewed
 * golden. The flame graph and the timeline histogram are not ECharts charts: goldens only (the histogram with decision 319). Unchecked
 * (round 9, P1-2, said plainly): the monitor charts and the field-stats charts have no view yet.
 */
test.use({ viewport: { width: 1500, height: 1000 } });

async function themed(page: Page, theme: string | undefined, scheme: 'light' | 'dark'): Promise<void> {
  await page.addInitScript(([t, s]) => localStorage.setItem('debrief.prefs.v1', JSON.stringify({ theme: t, scheme: s })), [theme ?? 'calm', scheme]);
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
}

/** Adds a stacked metrics chart split by thread: more series than the palette holds, so Other is drawn (hatched, edged). */
async function addOtherChart(page: Page, title: string, bucket: string): Promise<void> {
  await page.getByRole('button', { name: '+ Add chart' }).click();
  const form = page.locator('form').filter({ has: page.getByRole('button', { name: 'Add chart', exact: true }) });
  await form.getByLabel('Title', { exact: true }).fill(title);
  await form.getByLabel('Aggregate').selectOption('count');
  await form.getByLabel('Bucket').selectOption(bucket);
  await form.getByLabel('Split by').selectOption(['ThreadId']);
  await form.locator('label', { hasText: /^Type/ }).locator('select').selectOption('stacked');
  await form.getByRole('button', { name: 'Add chart', exact: true }).click();
  await expect(page.locator('debrief-chart-card').filter({ hasText: title }).locator('canvas').first()).toBeVisible();
}

async function openMetrics(page: Page, theme: string | undefined, scheme: 'light' | 'dark', others: boolean): Promise<void> {
  await themed(page, theme, scheme);
  await openApp(page);
  await openView(page, 'metrics');
  await expect.poll(() => page.locator('debrief-chart-card').count()).toBeGreaterThanOrEqual(2);
  if (others) for (const [title, bucket] of [['ThreadId wide', '1h'], ['ThreadId thin', '30s']] as const) await addOtherChart(page, title, bucket);
  await waitChartsSettled(page, 'debrief-chart-card pd-chart');
}

defineChartChecks({
  test,
  expect,
  // The macOS set only: the app's browser jobs do not run in CI while it is inactive, so no Linux set was made (decision 327).
  goldens: ['darwin'],
  themes: ['calm', 'console', 'precision', 'contrast'],
  views: [
    {
      name: 'levels',
      selector: 'debrief-chart-card:has-text("by level") pd-chart',
      charts: [/by level/],
      // The level chart carries the lifecycle markers: the marks control too (decision 329).
      controls: [...LAYOUT_CONTROLS, 'marks above'],
      open: (page, scheme, theme) => openMetrics(page, theme, scheme, false),
    },
    {
      name: 'home',
      selector: 'debrief-home-view pd-chart',
      charts: [/./],
      async open(page, scheme, theme) {
        await themed(page, theme, scheme);
        await openApp(page);
        await page.locator('debrief-sidebar').getByRole('button', { name: 'Open files' }).click();
        await expect(page.locator('debrief-home-view [data-testid=home-history] canvas').first()).toBeVisible();
        await waitChartsSettled(page, 'debrief-home-view pd-chart');
      },
    },
    {
      name: 'threads',
      selector: 'debrief-chart-card:has-text("ThreadId") pd-chart',
      charts: [/ThreadId wide/, /ThreadId thin/],
      // Exemption approved by the user (decisions 269 and 276): the thin chart is too thin for the gap and the wide chart's thread
      // segments are below the stack minimum, so neither has a gap for the no-gap control to take out.
      controls: ['3 px bars', 'inflated tops', 'sides off the grid', 'one segment narrower', 'one bar hidden'],
      open: (page, scheme, theme) => openMetrics(page, theme, scheme, true),
    },
    {
      name: 'flame',
      selector: 'debrief-flame-view',
      charts: [],
      goldensOnly: 'the flame graph is drawn without ECharts and has no stacked bars to lay out (decision 318: its golden checks it)',
      async open(page, scheme, theme) {
        await themed(page, theme, scheme);
        await openProfiles(page);
        await runCommand(page, 'Profiling: flame graph');
        await expect(flame(page).locator('canvas')).toBeVisible();
        await waitChartsSettled(page, 'debrief-flame-view');
      },
    },
    {
      name: 'histogram',
      selector: 'debrief-timeline-panel',
      charts: [],
      // Exemption approved by the user (decision 319): the timeline histogram is an SVG of its own, not an ECharts chart; its golden
      // checks it (round 9, P1-5: the pixel-share test that stood in for it is gone).
      exempt: 319,
      goldensOnly: 'the timeline histogram is an SVG drawn without ECharts (user decision 319: its golden checks it)',
      drawsNoText: 'the histogram strip has no axis or labels: its times and counts are the panel\'s own DOM text',
      async open(page, scheme, theme) {
        await themed(page, theme, scheme);
        await openApp(page);
        await expect(page.locator('debrief-timeline-panel svg.hist path[data-level]').first()).toBeVisible();
        await waitChartsSettled(page, 'debrief-timeline-panel');
      },
    },
  ],
});
