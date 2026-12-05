import type { Page } from '@playwright/test';
import { expect, test } from './test';
import { openApp } from './app';
import { controlProblems, drawnChartProblems, waitChartsSettled, type DrawnChartsReport } from '../../../../ui/projects/paddock-e2e/src/drawn-marks.ts';

/**
 * What Pitwall's charts DRAW (decisions 250, 252, 267 and 269), measured where ECharts laid each bar out (rule
 * NEW-drawn-check-uses-layout), at device pixel ratios 1 and 2: every bar's top edge is 3:1 on the card, every join of the request
 * and usage stacks shows its gap, and every bar the data holds is measured. The memory, throughput and latency charts are lines and
 * the benchmark's bars are horizontal: named as left out.
 */
test.use({ viewport: { width: 1440, height: 1400 } });
const ROUTES: readonly { route: string; charts: RegExp[] }[] = [
  { route: '/', charts: [/^Requests per interval by app/, /^Requests per interval by model/, /^Tokens per app over the last 24 hours/] },
  { route: '/apps', charts: [/^Prompt and completion tokens of /] },
];

async function open(page: Page, route: string, scheme: 'light' | 'dark'): Promise<void> {
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
  await openApp(page, route);
  await expect(page.locator('pd-chart canvas').first()).toBeVisible();
  await waitChartsSettled(page);
}

for (const dpr of [1, 2]) {
  test.describe(`device pixel ratio ${dpr}`, () => {
    test.use({ deviceScaleFactor: dpr });

    for (const scheme of ['light', 'dark'] as const) {
      test(`${scheme}: every bar draws its top at full contrast and every join its gap`, async ({ page }) => {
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

    // The controls must stay red (rule NEW-drawn-check-uses-layout). Pitwall's chart colours are a compiled TypeScript token table
    // (theme-tokens.ts) with no way in at run time, so the controls paint the live charts (repaintBars).
    for (const control of ['no gap', '1.25:1 bars', '2:1 bars'] as const) {
      test(`control: ${control} turns every measured chart red`, async ({ page }) => {
        for (const { route, charts } of ROUTES) {
          await open(page, route, 'light');
          const r = await controlProblems(page, 'pd-chart', control);
          // Every named chart measured first: a control that measured nothing would pass (review 2026-12-05).
          expect(r.charts.length, `${route}: measured ${r.charts.join(' | ')}`).toBe(charts.length);
          expect(r.measured).toBeGreaterThan(0);
          const cue = control === 'no gap' ? /touch with no gap drawn/ : /top edge is/;
          for (const name of r.charts) expect(r.problems.some((p) => p.startsWith(name) && cue.test(p)), `${route} ${name}: ${r.problems.join('\n')}`).toBe(true);
        }
      });
    }
  });
}
