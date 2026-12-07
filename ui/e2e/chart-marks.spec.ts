import { expect, test } from './test';
import type { Page } from '@playwright/test';
import { controlCue, controlProblems, DRAWN_CONTROLS, drawnChartProblems, waitChartsSettled } from '../projects/paddock-e2e/src/drawn-marks.ts';

/**
 * What the gallery's bar charts DRAW (decisions 250 to 295), measured from the pixels where ECharts laid each bar out (rules
 * NEW-drawn-check-uses-layout and NEW-pixel-promise-from-pixels), at device pixel ratios 1 and 2, light and dark: every bar's top edge
 * at 3:1, every stack's top within a device pixel of its value, its sides straight, every join's gap, every bar at least MIN_BAR_PX
 * wide. Every control turns every chart it applies to red.
 */
async function open(page: Page, theme: 'light' | 'dark'): Promise<void> {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto(`/?theme=${theme}&accent=debrief`);
  await page.locator('pd-chart canvas, pd-chart svg').first().waitFor();
  await waitChartsSettled(page);
}

for (const dpr of [1, 2]) {
  test.describe(`device pixel ratio ${dpr}`, () => {
    test.use({ deviceScaleFactor: dpr });

    for (const theme of ['light', 'dark'] as const) {
      test(`${theme}: every bar chart draws what it promises`, async ({ page }) => {
        await open(page, theme);
        const r = await drawnChartProblems(page);
        expect(r.charts.length, `left out: ${r.skipped.join(' | ')}`).toBeGreaterThan(0);
        expect(r.measured).toBeGreaterThan(0);
        expect(r.problems).toEqual([]);
      });

      for (const control of DRAWN_CONTROLS)
        test(`control (${theme}): ${control} turns every chart red`, async ({ page }) => {
          await open(page, theme);
          const r = await controlProblems(page, 'pd-chart', control);
          expect(r.measured).toBeGreaterThan(0);
          const gapControl = control === 'no gap' || control === 'gap in fill colour';
          // Exemption approved by the user (user decisions 267 and 269: the gap is between touching stacked segments; decision 276: a
          // segment below the stack minimum has no gap): a gap control applies to the charts with a join wide and tall enough for it.
          if (gapControl) expect(Object.values(r.gapJoinsByChart).some((n) => n > 0), 'no chart has a gap to take out').toBe(true);
          for (const name of r.charts.filter((n) => !gapControl || (r.gapJoinsByChart[n] ?? 0) > 0))
            expect(r.problems.some((p) => p.startsWith(name) && controlCue(control).test(p)), `${name}: ${r.problems.join('\n')}`).toBe(true);
        });
    }
  });
}
