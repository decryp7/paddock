import type { Page } from '@playwright/test';
import { expect, test } from './test';
import { chartGround, controlCue, controlProblems, DRAWN_CONTROLS, drawnChartProblems, greyAt, waitChartsSettled } from '../../../../ui/projects/paddock-e2e/src/drawn-marks.ts';

/**
 * What the Spotter charts DRAW (decisions 250, 252, 267 and 269), measured where ECharts laid each bar out (rule
 * NEW-drawn-check-uses-layout), at device pixel ratios 1 and 2: every bar's top edge is 3:1 on the chart surface, every join of a
 * stack shows its gap, and every bar the data holds is measured, per grid (the downloads chart has two).
 */
test.use({ viewport: { width: 1440, height: 1400 } });
const CHARTS = [/^Releases per day/, /^Check reliability/, /^Downloads/];
/** The charts drawn in the neutral bar colour, which the token-table controls repaint (Releases per day is in the accent). */
const NEUTRAL = /^(Check reliability|Downloads)/;

async function open(page: Page, scheme: 'light' | 'dark'): Promise<void> {
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
  await page.goto('/');
  await expect(page.locator('pd-chart canvas, pd-chart svg').first()).toBeVisible();
  await waitChartsSettled(page);
}

for (const dpr of [1, 2]) {
  test.describe(`device pixel ratio ${dpr}`, () => {
    test.use({ deviceScaleFactor: dpr });

    for (const scheme of ['light', 'dark'] as const) {
      test(`${scheme}: every bar draws its top at full contrast and every join its gap`, async ({ page }) => {
        await open(page, scheme);
        const r = await drawnChartProblems(page);
        expect.soft(r.charts.length, `charts measured: ${r.charts.join(' | ')}; left out: ${r.skipped.join(' | ')}`).toBe(CHARTS.length);
        CHARTS.forEach((name, i) => expect.soft(r.charts[i]).toMatch(name));
        expect(r.measured).toBeGreaterThan(0);
        expect(r.problems).toEqual([]);
      });
    }

    // The controls must stay red (rule NEW-drawn-check-uses-layout). The colours go through Spotter's own token table, its CSS custom
    // properties; the gap through the live chart, since a token cannot take the border out.
    for (const ratio of [1.25, 2] as const) {
      test(`control: neutral bars at ${ratio}:1 through the token table fail their top edge`, async ({ page }) => {
        await open(page, 'light');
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
        await open(page, 'light');
        const r = await drawnChartProblems(page);
        expect(r.problems.filter((p) => /top edge is/.test(p)).length, r.problems.join('\n')).toBeGreaterThan(0);
        const neutral = r.charts.filter((n) => NEUTRAL.test(n));
        expect(neutral.length).toBe(2);
        for (const name of neutral) expect(r.problems.some((p) => p.startsWith(name) && /top edge is/.test(p)), `${name} goes red`).toBe(true);
      });
    }

    // Every control through the live charts, light and dark (decision 277): each chart measured and red for the control's own cue.
    for (const scheme of ['light', 'dark'] as const)
      for (const control of DRAWN_CONTROLS)
        test(`control (${scheme}): ${control} turns every chart red`, async ({ page }) => {
          await open(page, scheme);
          const r = await controlProblems(page, 'pd-chart', control);
          expect(r.charts.length, `measured ${r.charts.join(' | ')}`).toBe(CHARTS.length);
          // A gap control turns red every chart with a join wide and tall enough for the gap (Releases per day is one series, no
          // stack). At least one chart must have one.
          // Exemption approved by the user (user decisions 267 and 269: the gap is between touching stacked segments; decision 276: a
          // segment below the stack minimum has no gap): a gap control applies to the charts with a join wide and tall enough for it.
          const gapControl = control === 'no gap' || control === 'gap in fill colour';
          if (gapControl) expect(Object.values(r.gapJoinsByChart).some((n) => n > 0), 'no chart has a gap to take out').toBe(true);
          for (const name of r.charts.filter((n) => !gapControl || (r.gapJoinsByChart[n] ?? 0) > 0))
            expect(r.problems.some((p) => p.startsWith(name) && controlCue(control).test(p)), `${name}: ${r.problems.join('\n')}`).toBe(true);
        });
  });
}
