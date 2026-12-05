import type { Page } from '@playwright/test';
import { expect, test } from './test';
import { openApp, openView } from './app';
import { flame, openProfiles, runCommand } from './profiling-support';
import { controlProblems, drawnChartProblems, greyAt, waitChartsSettled, type DrawnChartsReport } from '../../../../ui/projects/paddock-e2e/src/drawn-marks.ts';

/**
 * What Debrief's charts DRAW (decisions 250, 252, 267 and 269), measured where each mark was laid out (rule
 * NEW-drawn-check-uses-layout: ECharts' layout for the metrics charts and Home's history, the flame graph's own frame layout), at
 * device pixel ratios 1 and 2: every bar's top edge is 3:1 on the surface (4.5:1 in the high contrast theme), every join of a stack
 * shows its gap (or, too dense for one, its segments stay apart in every vision), and every bar the data holds is measured.
 */
const THEMES = ['calm', 'console', 'precision', 'contrast'] as const;
test.use({ viewport: { width: 1500, height: 1000 } });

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
async function metricsReport(page: Page, minMark: number, others = false): Promise<DrawnChartsReport> {
  await openView(page, 'metrics');
  await expect.poll(() => page.locator('debrief-chart-card').count()).toBeGreaterThanOrEqual(2);
  if (others) for (const [title, bucket] of [['ThreadId wide', '1h'], ['ThreadId thin', '30s']] as const) await addOtherChart(page, title, bucket);
  // Bar charts only (the default line charts have no bar tops to measure).
  const bars = others ? 'debrief-chart-card:has-text("ThreadId") pd-chart' : 'debrief-chart-card:has-text("by level") pd-chart';
  await waitChartsSettled(page, 'debrief-chart-card pd-chart');
  return drawnChartProblems(page, bars, { minMark });
}

async function openHome(page: Page): Promise<void> {
  await page.locator('debrief-sidebar').getByRole('button', { name: 'Open files' }).click();
  await expect(page.locator('debrief-home-view [data-testid=home-history] canvas').first()).toBeVisible();
  await waitChartsSettled(page, 'debrief-home-view pd-chart');
}

async function openFlame(page: Page): Promise<void> {
  await openProfiles(page);
  await runCommand(page, 'Profiling: flame graph');
  await expect(flame(page).locator('canvas')).toBeVisible();
  await waitChartsSettled(page, 'debrief-flame-view');
}

for (const dpr of [1, 2]) {
  test.describe(`device pixel ratio ${dpr}`, () => {
    test.use({ deviceScaleFactor: dpr });

    for (const theme of THEMES) {
      for (const scheme of ['light', 'dark'] as const) {
        const minMark = theme === 'contrast' ? 4.5 : 3;
        test(`${theme} ${scheme}: the level chart and Home's history draw their bar tops at full contrast, every join its gap`, async ({ page }) => {
          await themed(page, theme, scheme);
          await openApp(page);
          const metrics = await metricsReport(page, minMark);
          await openHome(page);
          const home = await drawnChartProblems(page, 'debrief-home-view pd-chart', { minMark });
          expect(metrics.charts.length, `level charts: ${metrics.charts.join(' | ')}`).toBe(1);
          expect(home.charts.length, `Home charts: ${home.charts.join(' | ')}; left out ${home.skipped.join(' | ')}`).toBe(1);
          expect([...metrics.problems, ...home.problems]).toEqual([]);
        });

        test(`${theme} ${scheme}: the stacks of named series and Other draw every join's gap`, async ({ page }) => {
          await themed(page, theme, scheme);
          await openApp(page);
          const r = await metricsReport(page, minMark, true);
          expect(r.charts.length, `charts: ${r.charts.join(' | ')}`).toBe(2);
          expect(r.problems).toEqual([]);
        });

        test(`${theme} ${scheme}: the flame graph draws its frames at full contrast`, async ({ page }) => {
          await themed(page, theme, scheme);
          await openFlame(page);
          const r = await drawnChartProblems(page, 'debrief-flame-view', { minMark });
          expect(r.charts, 'the flame graph states its layout').toEqual(['Flame graph']);
          expect(r.problems).toEqual([]);
        });
      }
    }

    // The controls must stay red (rule NEW-drawn-check-uses-layout). The metrics and Home charts take their colours from the theme's
    // compiled TypeScript token set, which nothing changes at run time, so their controls paint the live charts (repaintBars). The
    // flame graph reads its palette from CSS custom properties, so its control goes through those.
    for (const control of ['1.25:1 bars', '2:1 bars'] as const) {
      test(`control: ${control} turns the level chart and Home's history red`, async ({ page }) => {
        await themed(page, 'calm', 'light');
        await openApp(page);
        await metricsReport(page, 3);
        const metrics = await controlProblems(page, 'debrief-chart-card:has-text("by level") pd-chart', control);
        expect(metrics.problems.some((p) => /top edge is/.test(p)), metrics.problems.join('\n')).toBe(true);
        await openHome(page);
        const home = await controlProblems(page, 'debrief-home-view pd-chart', control);
        expect(home.problems.some((p) => /top edge is/.test(p)), home.problems.join('\n')).toBe(true);
      });
    }

    // The gap control on a stack whose bars and segments are tall and wide enough for the gap at ratio 1 too: the level chart, whose
    // buckets keep every bar 4 px wide and whose segments pd-chart draws at least 3 device pixels of fill tall (decision 272).
    test('control: the level chart without its gap fails at its joins', async ({ page }) => {
      await themed(page, 'calm', 'light');
      await openApp(page);
      await metricsReport(page, 3);
      const r = await controlProblems(page, 'debrief-chart-card:has-text("by level") pd-chart', 'no gap');
      expect(r.problems.some((p) => /touch with no gap drawn/.test(p)), r.problems.join('\n')).toBe(true);
    });

    test('control: flame frames at 2:1 through the palette tokens fail their top edge', async ({ page }) => {
      await themed(page, 'calm', 'light');
      const grey = greyAt(2, [255, 255, 255]);
      await page.addInitScript((c) => {
        const style = () => {
          const s = document.createElement('style');
          s.textContent = `:root, :root * { --s1: ${c} !important; --s2: ${c} !important; --s3: ${c} !important; --s4: ${c} !important; --s-other: ${c} !important; }`;
          document.head.appendChild(s);
        };
        if (document.head) style();
        else document.addEventListener('DOMContentLoaded', style);
      }, `rgb(${grey.join(', ')})`);
      await openFlame(page);
      const r = await drawnChartProblems(page, 'debrief-flame-view', { minMark: 3 });
      expect(r.problems.filter((p) => /top edge is/.test(p)).length, r.problems.join('\n')).toBeGreaterThan(0);
    });
  });
}
