import type { Page } from '@playwright/test';
import { expect, test } from './test';
import { expectNotMoving } from '../../../../ui/projects/paddock-e2e/src/ready.ts';
import { openApp } from './app';

/**
 * What the timeline histogram DRAWS, not the tokens behind it: at its real bar width the quiet levels (Information) must stay visibly below
 * Warning. A token check passed while the drawn result failed (a 1 px outline over a 3 px bar turned Information as dark as the outline).
 * The bars of each level are sampled from a screenshot of the histogram, and the contrast of the mean drawn colour against the surface
 * is compared. Prominence is the relative luminance of the drawn mean colour away from the surface (not a contrast ratio, which both
 * compress at 1.5 px bars): Information at most Warning's divided by the hierarchy gap (1.3).
 */
const THEMES = ['calm', 'console', 'precision', 'contrast'] as const;
const HIERARCHY_GAP = 1.3;

interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

async function themed(page: Page, theme: string, scheme: 'light' | 'dark'): Promise<void> {
  await page.addInitScript(([t, s]) => localStorage.setItem('debrief.prefs.v1', JSON.stringify({ theme: t, scheme: s })), [theme, scheme]);
  await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
}

for (const theme of THEMES) {
  for (const scheme of ['light', 'dark'] as const) {
    test(`${theme} ${scheme}: the drawn Information bars stay well below Warning`, async ({ page }) => {
      await themed(page, theme, scheme);
      await openApp(page);
      const svg = page.locator('debrief-timeline-panel svg.hist');
      await expect(svg.locator('path[data-level="Information"]')).toBeVisible();
      await expect(svg.locator('path[data-level="Warning"]')).toBeVisible();
      await expectNotMoving(svg, 'the histogram');
      // The bars of each level as pixel boxes inside the svg's own box, and the surface colour behind them.
      const { boxes, barPx, surface } = await svg.evaluate((el) => {
        const svgEl = el as unknown as SVGSVGElement;
        const rect = svgEl.getBoundingClientRect();
        const vb = svgEl.viewBox.baseVal;
        const sx = rect.width / vb.width;
        const sy = rect.height / vb.height;
        const of = (level: string): Box[] =>
          [...(svgEl.querySelector(`path[data-level="${level}"]`)?.getAttribute('d') ?? '').matchAll(/M([\d.]+) ([\d.]+)h([\d.]+)v([\d.]+)/g)]
            .map((m) => ({ x: Number(m[1]) * sx, y: Number(m[2]) * sy, w: Number(m[3]) * sx, h: Number(m[4]) * sy }))
            .slice(0, 60);
        const info = of('Information');
        return { boxes: { Information: info, Warning: of('Warning') }, barPx: info[0]?.w ?? 0, surface: getComputedStyle(document.documentElement).getPropertyValue('--bg-1').trim() };
      });
      expect(boxes.Information.length).toBeGreaterThan(5);
      expect(boxes.Warning.length).toBeGreaterThan(0);
      const png = (await svg.screenshot()).toString('base64');
      const probe = await page.context().newPage();
      const mean = await probe.evaluate(
        async ({ b64, byLevel }) => {
          const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${b64}`)).blob());
          const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
          const ctx = canvas.getContext('2d')!;
          ctx.drawImage(bitmap, 0, 0);
          const scale = bitmap.width / (document.body.clientWidth || bitmap.width) || 1;
          void scale;
          const out: Record<string, [number, number, number]> = {};
          for (const [level, list] of Object.entries(byLevel)) {
            let r = 0, g = 0, b = 0, n = 0;
            for (const box of list) {
              const [x, y, w, h] = [Math.floor(box.x), Math.floor(box.y), Math.max(1, Math.round(box.w)), Math.max(1, Math.round(box.h))];
              const data = ctx.getImageData(Math.max(0, x), Math.max(0, y), w, h).data;
              for (let i = 0; i < data.length; i += 4) {
                r += data[i] ?? 0;
                g += data[i + 1] ?? 0;
                b += data[i + 2] ?? 0;
                n += 1;
              }
            }
            out[level] = [r / n, g / n, b / n];
          }
          return out;
        },
        { b64: png, byLevel: boxes },
      );
      await probe.close();
      const lum = (c: readonly number[]): number => {
        const [r, g, b] = c.map((v) => (v / 255 <= 0.03928 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4)) as [number, number, number];
        return 0.2126 * r + 0.7152 * g + 0.0722 * b;
      };
      const hex = /^#([0-9a-f]{6})$/i.exec(surface)?.[1];
      expect(hex, `--bg-1 is ${surface}`).toBeDefined();
      const bg = [0, 2, 4].map((i) => parseInt(hex!.slice(i, i + 2), 16)) as [number, number, number];
      const prominence = (c: readonly number[]): number => Math.abs(lum(c) - lum(bg));
      const info = prominence(mean['Information']!);
      const warn = prominence(mean['Warning']!);
      expect(info * HIERARCHY_GAP, `Information drawn ${info.toFixed(3)} luminance from the surface, Warning ${warn.toFixed(3)} (bars ${barPx.toFixed(1)} px wide)`).toBeLessThanOrEqual(warn);
    });
  }
}

/**
 * The quiet outline as DRAWN: the 1 px stack-top line (thin bars) or box top (wide bars) of the Information bars must be painted at its
 * token colour, not antialiased across two pixel rows at a share of it (which put most of it under 3:1 at a device pixel ratio of 1).
 * For each bar top, the pixel column around it must hold a pixel within a few levels of `--hist-quiet-edge`; most bars must.
 */
const MIN_FULL_COLOUR_SHARE = 0.9;
for (const scale of [1, 2] as const) {
  test.describe(`at a device pixel ratio of ${scale}`, () => {
    test.use({ deviceScaleFactor: scale });
    for (const theme of ['calm', 'contrast'] as const) {
      for (const scheme of ['light', 'dark'] as const) {
        test(`${theme} ${scheme}: the quiet outline is painted at its full colour`, async ({ page }) => {
          await themed(page, theme, scheme);
          await openApp(page);
          const svg = page.locator('debrief-timeline-panel svg.hist');
          await expect(svg.locator('path[data-level="Information"]')).toBeVisible();
          await expectNotMoving(svg, 'the histogram');
          const { tops, edge } = await svg.evaluate((el) => {
            const svgEl = el as unknown as SVGSVGElement;
            const rect = svgEl.getBoundingClientRect();
            const vb = svgEl.viewBox.baseVal;
            const [sx, sy] = [rect.width / vb.width, rect.height / vb.height];
            const d = svgEl.querySelector('path[data-level="Information"]')?.getAttribute('d') ?? '';
            const tops = [...d.matchAll(/M([\d.]+) ([\d.]+)h([\d.]+)/g)].map((m) => ({ x: (Number(m[1]) + Number(m[3]) / 2) * sx, y: Number(m[2]) * sy }));
            return { tops, edge: getComputedStyle(document.documentElement).getPropertyValue('--hist-quiet-edge').trim() };
          });
          expect(tops.length).toBeGreaterThan(10);
          const png = (await svg.screenshot()).toString('base64');
          const probe = await page.context().newPage();
          const hits = await probe.evaluate(
            async ({ b64, tops, edge, scale }) => {
              const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${b64}`)).blob());
              const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
              const ctx = canvas.getContext('2d')!;
              ctx.drawImage(bitmap, 0, 0);
              const want = [1, 3, 5].map((i) => parseInt(edge.slice(i, i + 2), 16));
              let full = 0;
              for (const t of tops) {
                const x = Math.floor(t.x * scale);
                const y0 = Math.max(0, Math.floor(t.y * scale) - 2 * scale);
                const column = ctx.getImageData(x, y0, 1, 5 * scale).data;
                let found = false;
                for (let i = 0; i < column.length; i += 4) if ([0, 1, 2].every((c) => Math.abs((column[i + c] ?? 0) - (want[c] ?? 0)) <= 4)) found = true;
                if (found) full += 1;
              }
              return full;
            },
            { b64: png, tops, edge, scale },
          );
          await probe.close();
          expect(hits / tops.length, `${hits} of ${tops.length} bar tops painted at ${edge}`).toBeGreaterThanOrEqual(MIN_FULL_COLOUR_SHARE);
        });
      }
    }
  });
}
