/**
 * The font check of every chart view (user decisions 345 and 350): the fonts the browser actually drew chart text with, read in the
 * page, never from option keys. A recorder installed before the app loads ({@link installFontRecorder}) wraps the 2D canvas text-drawing
 * calls (`fillText`, `strokeText`) and notes `ctx.font` at each call, whether each family in it is in `document.fonts` (an
 * `@font-face` the app bundles) and whether `document.fonts.check(font)` held at that moment (its face loaded, decision 326). SVG text
 * (Pitcrew's charts) is read once drawn, by its computed `font-family`. This reaches what a check of option keys never could: a
 * hand-drawn canvas (Debrief's flame graph), a `font` shorthand (the donut total, the end labels) and a stylesheet whose `@use` of the
 * font was removed (round 11 P1-1).
 *
 * The rule ({@link drawnFontProblems}): every family a drawn font reaches, up to its first generic family, is bundled by the app, and
 * was loaded when text was drawn in it; a view that drew no text is not measured (ER-33).
 */
import type { Page } from '@playwright/test';

/**
 * The CSS generic font families: a registered copy of `GENERIC_FONT_FAMILIES` in @decryp7/paddock-ui (`chart-fonts` in
 * docs/known-copies.toml), checked against it by chart-checks.test.ts.
 */
export const GENERIC_FONT_FAMILIES = ['serif', 'sans-serif', 'monospace', 'cursive', 'fantasy', 'system-ui', 'ui-serif', 'ui-sans-serif', 'ui-monospace', 'ui-rounded', 'emoji', 'math', 'fangsong'] as const;

/** One family of a drawn font: whether it is a CSS generic family and whether the document bundles a face of it. */
export interface DrawnFamily {
  name: string;
  generic: boolean;
  bundled: boolean;
}

/** One font the page drew text with, as the browser held it at the draw. */
export interface DrawnFont {
  /** `ctx.font` as the canvas normalised it, or `font-family` of an SVG text. */
  font: string;
  via: 'canvas' | 'svg';
  families: DrawnFamily[];
  /** Text calls made in this font. */
  draws: number;
  /** Of those, the calls made while `document.fonts.check(font)` was false: its face not loaded yet. */
  unloadedDraws: number;
}

/** The families of a font: the part after the size of a CSS `font` shorthand, or a bare family list; quotes off. Pure. */
export function fontFamiliesOf(font: string): string[] {
  const list = /(?:^|\s)[\d.]+(?:px|pt|em|rem|%)(?:\/\S+)?\s+(.+)$/.exec(font)?.[1] ?? font;
  return (list.match(/"[^"]*"|'[^']*'|[^,]+/g) ?? []).map((f) => f.trim().replace(/^["']|["']$/g, '').trim()).filter(Boolean);
}

/**
 * The problems of the fonts a view drew (decision 345): a family the drawn font reaches before its first generic one that the app does
 * not bundle, text drawn in a bundled face before it loaded (decision 326), and a view that drew no text at all (not measured). Pure.
 */
export function drawnFontProblems(view: string, fonts: readonly DrawnFont[]): string[] {
  const out: string[] = [];
  if (!fonts.some((f) => f.draws > 0)) return [`${view}: no chart text was drawn, so its fonts were not measured (ER-33)`];
  const unbundled = new Map<string, string>();
  for (const f of fonts) {
    for (const fam of f.families) {
      if (fam.generic) break;
      if (!fam.bundled && !unbundled.has(fam.name)) unbundled.set(fam.name, f.font);
    }
    if (f.unloadedDraws > 0) out.push(`${view}: ${f.unloadedDraws} of ${f.draws} ${f.via} text calls in "${f.font}" ran before its face loaded (decision 326: draw after chartFontReady)`);
  }
  for (const [name, font] of unbundled) out.push(`${view}: draws text in "${name}" (${font}), neither a generic family nor bundled by the app (decision 345: a picture must not depend on the fonts a machine has)`);
  return out;
}

/** The recorder's state in the page: by font string. */
interface PageRecord {
  font: string;
  families: DrawnFamily[];
  draws: number;
  unloadedDraws: number;
  ready: boolean;
}

/**
 * Installs the recorder before any of the page's scripts run (call it before the view opens). It runs in the page, so it is one
 * self-contained function; the generic families come in as its argument.
 */
export async function installFontRecorder(page: Page): Promise<void> {
  await page.addInitScript((generic: string[]) => {
    const w = window as unknown as { __pdDrawnFonts?: Map<string, PageRecord> };
    const seen = new Map<string, PageRecord>();
    w.__pdDrawnFonts = seen;
    const familiesOf = (font: string) => {
      const list = /(?:^|\s)[\d.]+(?:px|pt|em|rem|%)(?:\/\S+)?\s+(.+)$/.exec(font)?.[1] ?? font;
      return (list.match(/"[^"]*"|'[^']*'|[^,]+/g) ?? []).map((f) => f.trim().replace(/^["']|["']$/g, '').trim()).filter(Boolean);
    };
    const note = (font: string) => {
      let r = seen.get(font);
      if (!r) {
        const bundled = new Set<string>();
        document.fonts.forEach((f) => bundled.add(f.family.replace(/^["']|["']$/g, '').toLowerCase()));
        r = { font, families: familiesOf(font).map((name) => ({ name, generic: generic.includes(name.toLowerCase()), bundled: bundled.has(name.toLowerCase()) })), draws: 0, unloadedDraws: 0, ready: false };
        seen.set(font, r);
      }
      r.draws += 1;
      if (!r.ready) {
        let ok: boolean;
        try {
          ok = document.fonts.check(font);
        } catch {
          ok = true; // a string the browser cannot parse loads no face
        }
        if (ok) r.ready = true;
        else r.unloadedDraws += 1;
      }
    };
    const protos = [globalThis.CanvasRenderingContext2D?.prototype, globalThis.OffscreenCanvasRenderingContext2D?.prototype].filter(Boolean) as object[];
    for (const proto of protos)
      // The drawing calls only: `measureText` also measures DOM text in the page's own font (paddock-ui's middle-ellipsis and path
      // text), and a chart measures in the font it then draws in.
      for (const name of ['fillText', 'strokeText']) {
        const p = proto as Record<string, unknown>;
        const original = p[name] as (this: { font: string }, ...a: unknown[]) => unknown;
        if (typeof original !== 'function') continue;
        p[name] = function (this: { font: string }, ...a: unknown[]) {
          note(this.font);
          return original.apply(this, a);
        };
      }
  }, [...GENERIC_FONT_FAMILIES] as string[]);
}

/**
 * The fonts the page drew text with: the recorder's canvas calls, and the computed font of every SVG text under `selector` (a Playwright
 * selector: the view's hosts).
 */
export async function readDrawnFonts(page: Page, selector: string): Promise<DrawnFont[]> {
  const generic = [...GENERIC_FONT_FAMILIES] as string[];
  const canvas = await page.evaluate(() => {
    const seen = (window as unknown as { __pdDrawnFonts?: Map<string, PageRecord> }).__pdDrawnFonts;
    if (!seen) throw new Error('the font recorder is not installed: call installFontRecorder before the view opens');
    return [...seen.values()].map((r) => ({ font: r.font, via: 'canvas' as const, families: r.families, draws: r.draws, unloadedDraws: r.unloadedDraws }));
  });
  const svg = await page
    .locator(selector)
    .locator('svg text')
    .evaluateAll((texts, generic: string[]) => {
      const bundled = new Set<string>();
      document.fonts.forEach((f) => bundled.add(f.family.replace(/^["']|["']$/g, '').toLowerCase()));
      const count = new Map<string, number>();
      for (const t of texts) if (t.textContent?.trim()) count.set(getComputedStyle(t).fontFamily, (count.get(getComputedStyle(t).fontFamily) ?? 0) + 1);
      return [...count].map(([font, draws]) => {
        const families = (font.match(/"[^"]*"|'[^']*'|[^,]+/g) ?? []).map((f) => f.trim().replace(/^["']|["']$/g, '').trim()).filter(Boolean);
        return { font, via: 'svg' as const, families: families.map((name) => ({ name, generic: generic.includes(name.toLowerCase()), bundled: bundled.has(name.toLowerCase()) })), draws, unloadedDraws: 0 };
      });
    }, generic);
  return [...canvas, ...svg];
}
