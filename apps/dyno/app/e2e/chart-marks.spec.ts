import type { Page } from '@playwright/test';
import { expect, test } from './test';
import { controlCue, controlProblems, drawnChartProblems, waitChartsSettled, type DrawnChartsReport } from '../../../../ui/projects/paddock-e2e/src/drawn-marks.ts';

/**
 * What Dyno's charts DRAW (decisions 250, 252 and 269), measured where ECharts laid each bar out (rule NEW-drawn-check-uses-layout),
 * at device pixel ratios 1 and 2: every bar's top edge is 3:1 on the card (the stability score, the boot times) and every bar the data
 * holds is measured. Dyno draws no stacks, so it has no gap to check. The history, counters and recorder are lines, areas and a
 * heatmap, and the dashboard's top apps are horizontal bars: named as left out.
 */
test.use({ viewport: { width: 1440, height: 1400 } });
const ROUTES: readonly { route: string; charts: RegExp[] }[] = [
  { route: '/issues', charts: [/stability|score/i] },
  { route: '/extras?tab=boot', charts: [/boot/i] },
];

async function open(page: Page, route: string, scheme: 'light' | 'dark'): Promise<void> {
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
  await page.goto(`/?latency=0#${route}`);
  await expect(page.locator('pd-chart canvas').first()).toBeVisible();
  await waitChartsSettled(page);
}

for (const dpr of [1, 2]) {
  test.describe(`device pixel ratio ${dpr}`, () => {
    test.use({ deviceScaleFactor: dpr });

    for (const scheme of ['light', 'dark'] as const) {
      test(`${scheme}: every bar draws its top at full contrast`, async ({ page }) => {
        const problems: string[] = [];
        for (const { route, charts } of ROUTES) {
          await open(page, route, scheme);
          const r: DrawnChartsReport = await drawnChartProblems(page);
          expect.soft(r.charts.length, `${route}: measured ${r.charts.join(' | ')}; left out ${r.skipped.join(' | ')}`).toBe(charts.length);
          charts.forEach((name, k) => expect.soft(r.charts[k]).toMatch(name));
          problems.push(...r.problems.map((p) => `${route} ${p}`));
        }
        expect(problems).toEqual([]);
      });
    }

    // The controls must stay red (rule NEW-drawn-check-uses-layout). Dyno's chart colours are a compiled TypeScript token table
    // (shared/tokens.ts) with no way in at run time, so the controls paint the live charts (repaintBars).
    // Dyno draws no stacks, so the gap controls do not apply; every other control, light and dark (decision 277).
    for (const scheme of ['light', 'dark'] as const)
    for (const control of ['1.25:1 bars', '2:1 bars', '3 px bars', 'inflated tops'] as const) {
      test(`control (${scheme}): ${control} turns every chart red`, async ({ page }) => {
        for (const { route, charts } of ROUTES) {
          await open(page, route, scheme);
          const r = await controlProblems(page, 'pd-chart', control);
          // Every named chart measured first: a control that measured nothing would pass (review 2026-12-05).
          expect(r.charts.length, `${route}: measured ${r.charts.join(' | ')}`).toBe(charts.length);
          expect(r.measured).toBeGreaterThan(0);
          for (const name of r.charts) expect(r.problems.some((p) => p.startsWith(name) && controlCue(control).test(p)), `${route} ${name}: ${r.problems.join('\n')}`).toBe(true);
        }
      });
    }
  });
}
