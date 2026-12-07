import type { Page } from '@playwright/test';
import { expect, test } from './test';
import { chartGround, controlCue, controlProblems, DRAWN_CONTROLS, drawnChartProblems, greyAt, waitChartsSettled, type DrawnChartsReport } from '../../../../ui/projects/paddock-e2e/src/drawn-marks.ts';

/**
 * What the Pitcrew charts DRAW (decisions 250, 252, 267 and 269), measured where ECharts laid each bar out (rule
 * NEW-drawn-check-uses-layout), at device pixel ratios 1 and 2: every bar's top edge is 3:1 on the chart surface, every join of a
 * stack shows its gap (or, in a stack too dense for it, its segments stay apart in every vision), and every bar the data holds is
 * measured. The line and area charts have no bars and are named as left out.
 */
test.use({ viewport: { width: 1440, height: 1400 } });
/** Each route and the bar charts it draws, by accessible name. */
const ROUTES: readonly { route: string; charts: RegExp[] }[] = [
  { route: '/', charts: [/^Jobs per day by outcome/] },
  { route: '/#/activity', charts: [/^Jobs per day by outcome/] },
  // One small stack of succeeded and failed jobs per day for each repository.
  { route: '/#/insights', charts: [/^acme\/storefront: /, /^acme\/payments-api: /, /^acme\/design-system: /, /^acme\/mobile-app: /] },
];

async function open(page: Page, route: string, scheme: 'light' | 'dark'): Promise<void> {
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
  await page.goto(route);
  await expect(page.locator('pd-chart canvas, pd-chart svg').first()).toBeVisible();
  await waitChartsSettled(page);
}

async function measured(page: Page, scheme: 'light' | 'dark'): Promise<{ problems: string[]; charts: string[]; reports: DrawnChartsReport[] }> {
  const out = { problems: [] as string[], charts: [] as string[], reports: [] as DrawnChartsReport[] };
  for (const { route } of ROUTES) {
    await open(page, route, scheme);
    const r = await drawnChartProblems(page);
    out.reports.push(r);
    out.charts.push(...r.charts.map((c) => `${route} ${c}`));
    out.problems.push(...r.problems.map((p) => `${route} ${p}`));
  }
  return out;
}

for (const dpr of [1, 2]) {
  test.describe(`device pixel ratio ${dpr}`, () => {
    test.use({ deviceScaleFactor: dpr });

    for (const scheme of ['light', 'dark'] as const) {
      test(`${scheme}: every bar draws its top at full contrast and every join its gap`, async ({ page }) => {
        const m = await measured(page, scheme);
        ROUTES.forEach(({ route, charts }, i) => {
          const r = m.reports[i]!;
          expect.soft(r.charts.length, `${route}: measured ${r.charts.join(' | ')}; left out ${r.skipped.join(' | ')}`).toBe(charts.length);
          charts.forEach((name, k) => expect.soft(r.charts[k]).toMatch(name));
        });
        expect(m.problems).toEqual([]);
      });
    }

    // The controls must stay red (rule NEW-drawn-check-uses-layout). The colours go through Pitcrew's own token table, its CSS custom
    // properties; the gap through the live chart, since a token cannot take the border out.
    for (const ratio of [1.25, 2] as const) {
      test(`control: neutral bars at ${ratio}:1 through the token table fail their top edge`, async ({ page }) => {
        await open(page, '/', 'light');
        const grey = greyAt(ratio, await chartGround(page));
        await page.addInitScript((c) => {
          const style = () => {
            const s = document.createElement('style');
            s.textContent = `:root, :root * { --pd-chart-neutral-bar: ${c} !important; }`;
            document.head.appendChild(s);
          };
          if (document.head) style();
          else document.addEventListener('DOMContentLoaded', style);
        }, `rgb(${grey.join(', ')})`);
        await open(page, '/', 'light');
        const r = await drawnChartProblems(page);
        expect(r.problems.filter((p) => /top edge is/.test(p)).length, r.problems.join('\n')).toBeGreaterThan(0);
      });
    }

    // Every control on every route with bars (the activity page and the sparklines too), light and dark (decision 277): each chart
    // measured, and each one red for the control's own cue.
    // One test per route, so a test reads one page's pixels (all routes in one ran close to the 30 s limit at a ratio of 2).
    for (const scheme of ['light', 'dark'] as const)
      for (const control of DRAWN_CONTROLS)
        for (const { route, charts } of ROUTES)
        test(`control (${scheme}): ${control} turns every chart on ${route} red`, async ({ page }) => {
          {
            await open(page, route, scheme);
            const r = await controlProblems(page, 'pd-chart', control);
            expect(r.charts.length, `${route}: measured ${r.charts.join(' | ')}`).toBe(charts.length);
            expect(r.measured).toBeGreaterThan(0);
            // A gap control turns red every chart with a join wide and tall enough for the gap; a sparkline whose failures are all
            // below the stack minimum (decision 276) or that has none has no gap to take out. At least one chart must have one.
            // Exemption approved by the user (user decisions 267 and 269: the gap is between touching stacked segments; decision 276: a
            // segment below the stack minimum has no gap): a gap control applies to the charts with a join wide and tall enough for it.
            const gapControl = control === 'no gap' || control === 'gap in fill colour';
            if (gapControl) expect(Object.values(r.gapJoinsByChart).some((n) => n > 0), `${route}: no chart has a gap to take out`).toBe(true);
            for (const name of r.charts.filter((n) => !gapControl || (r.gapJoinsByChart[n] ?? 0) > 0))
              expect(r.problems.some((p) => p.startsWith(name) && controlCue(control).test(p)), `${route} ${name}: ${r.problems.join('\n')}`).toBe(true);
          }
        });
  });
}
