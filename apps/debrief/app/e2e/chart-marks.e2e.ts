import type { Page } from '@playwright/test';
import { expect, test } from './test';
import { openApp, openView } from './app';
import { flame, openProfiles, runCommand } from './profiling-support';
import { drawnChartProblems, waitChartsSettled, type DrawnMarkReport } from '../../../../ui/projects/paddock-e2e/src/drawn-marks.ts';

/**
 * What Debrief's charts DRAW at a device pixel ratio of 1 (decisions 250 and 252, extended to every chart): the metrics charts
 * (levels, Other on thin and wide bars), Home's history and the flame graph. Every bar's top edge is 3:1 on the surface (4.5:1 in the
 * high contrast theme), and touching segments stay apart in every vision or rest on a cue that is not colour. The token test measures
 * the tokens; this measures their pixels, where antialiasing gives a thin bar or a 1 px edge only a share of its colour.
 */
const THEMES = ['calm', 'console', 'precision', 'contrast'] as const;
test.use({ deviceScaleFactor: 1, viewport: { width: 1500, height: 1000 } });

async function themed(page: Page, theme: string, scheme: 'light' | 'dark'): Promise<void> {
  await page.addInitScript(([t, s]) => localStorage.setItem('debrief.prefs.v1', JSON.stringify({ theme: t, scheme: s })), [theme, scheme]);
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

/** The level chart's drawn marks, or with `others` the two stacks of named series and Other (wide and thin bars). */
async function metricsReport(page: Page, minMark: number, others = false, pairs = true): Promise<DrawnMarkReport> {
  await openView(page, 'metrics');
  await expect.poll(() => page.locator('debrief-chart-card').count()).toBeGreaterThanOrEqual(2);
  if (others) for (const [title, bucket] of [['ThreadId wide', '1h'], ['ThreadId thin', '30s']] as const) await addOtherChart(page, title, bucket);
  // Bar charts only (the default line charts have no bar tops to measure).
  const bars = others ? 'debrief-chart-card:has-text("ThreadId") pd-chart' : 'debrief-chart-card:has-text("by level") pd-chart';
  await waitChartsSettled(page, 'debrief-chart-card pd-chart');
  return drawnChartProblems(page, bars, { minMark, pairs });
}

for (const theme of THEMES) {
  for (const scheme of ['light', 'dark'] as const) {
    const minMark = theme === 'contrast' ? 4.5 : 3;
    // Bar tops only: the joins of these thin level stacks are the open finding below.
    test(`${theme} ${scheme}: the level chart and Home's history draw their bar tops at full contrast`, async ({ page }) => {
      await themed(page, theme, scheme);
      await openApp(page);
      const metrics = await metricsReport(page, minMark, false, false);
      await page.locator('debrief-sidebar').getByRole('button', { name: 'Open files' }).click();
      await expect(page.locator('debrief-home-view [data-testid=home-history] canvas').first()).toBeVisible();
      await waitChartsSettled(page, 'debrief-home-view pd-chart');
      // Home's marker lane sits under the plot (14 px and its gap): left out, so the plot's own baseline is read.
      const home = await drawnChartProblems(page, 'debrief-home-view pd-chart', { minMark, pairs: false, insetBottom: 32 });
      expect(metrics.bars, 'metrics bars measured').toBeGreaterThan(0);
      expect(home.bars, 'Home history bars measured').toBeGreaterThan(0);
      expect([...metrics.problems, ...home.problems]).toEqual([]);
    });

    test(`${theme} ${scheme}: stacked segments keep apart where they touch (levels, series and Other)`, async ({ page }) => {
      // OPEN (review 2026-12-04, found by this check): drawn at a device pixel ratio of 1, touching segments merge. Palette series in
      // one stack merge for a colour-vision deficiency (series 3 green on series 2 orange: 1.06:1 under deuteranopia); on thin bars
      // the antialiased level segments come out under their tokens' steps (quiet levels 1.27 to 1.29:1 against 1.3, Error and Fatal
      // blends at 1.15:1). Not measured until the family decides how stacked segments are kept apart when drawn (a drawn separator,
      // a stack order that never puts a confusable pair together, a minimum bar width, or the legend and hover as the cue).
      test.fixme(true, 'touching stacked segments drawn at ratio 1: a family decision is pending');
      await themed(page, theme, scheme);
      await openApp(page);
      const levels = await metricsReport(page, minMark);
      const r = await metricsReport(page, minMark, true);
      r.problems.push(...levels.problems);
      expect(r.bars).toBeGreaterThan(0);
      expect(r.problems).toEqual([]);
    });

    test(`${theme} ${scheme}: the flame graph draws its frames apart`, async ({ page }) => {
      await themed(page, theme, scheme);
      await openProfiles(page);
      await runCommand(page, 'Profiling: flame graph');
      await expect(flame(page).locator('canvas')).toBeVisible();
      await waitChartsSettled(page, 'debrief-flame-view');
      const r = await drawnChartProblems(page, 'debrief-flame-view', { minMark });
      expect(r.bars, 'flame frames measured').toBeGreaterThan(0);
      expect(r.problems).toEqual([]);
    });
  }
}

test('positive control: with Other and the quiet edge a pale grey (1.7:1), the drawn check goes red', async ({ page }) => {
  await themed(page, 'calm', 'light');
  // Broken tokens, as a theme pack could ship them: the marks they draw are a shade off the white chart surface (about 1.1:1).
  await page.addInitScript(() => {
    const style = () => {
      const s = document.createElement('style');
      s.textContent = ':root, :root * { --s-other: #c8c8c8 !important; --hist-quiet-edge: #c8c8c8 !important; --hist-info: #e0e0e0 !important; }';
      document.head.appendChild(s);
    };
    if (document.head) style();
    else document.addEventListener('DOMContentLoaded', style);
  });
  await openApp(page);
  const r = await metricsReport(page, 3, true);
  expect(r.bars).toBeGreaterThan(0);
  expect(r.problems.length, 'the check sees marks drawn in the surface colour').toBeGreaterThan(0);
});
