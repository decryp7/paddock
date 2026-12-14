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
 * was loaded when text was drawn in it; a view that drew no text is not measured (ER-33). Since user decision 354 every drawn font
 * also starts with the family font: the first family of `--pd-font-sans` or `--pd-font-mono` as the page resolves them, bundled.
 *
 * The page's own text (user decision 354, "every family an app draws with"): {@link readUsedFonts} asks Chromium which platform fonts
 * it rendered each text element's glyphs with (DevTools `CSS.getPlatformFontsForNode`), and {@link usedFontProblems} allows another
 * font only for glyphs the bundled Latin faces lack (their @fontsource `unicode.json` range), never for Latin text.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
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

/** The family fonts as the page resolved its tokens (user decision 354): the first family of `--pd-font-sans` and `--pd-font-mono`. */
export interface FamilyFonts {
  sans: DrawnFamily;
  mono: DrawnFamily;
}

/**
 * The problems of the fonts a view drew (decisions 345 and 354): a family the drawn font reaches before its first generic one that the
 * app does not bundle, a font that does not start with the family font (`family`, when given), text drawn in a bundled face before it
 * loaded (decision 326), and a view that drew no text at all (not measured). Pure.
 */
export function drawnFontProblems(view: string, fonts: readonly DrawnFont[], family?: FamilyFonts): string[] {
  const out: string[] = [];
  if (!fonts.some((f) => f.draws > 0)) return [`${view}: no chart text was drawn, so its fonts were not measured (ER-33)`];
  if (family) out.push(...familyProblems(view, family));
  const unbundled = new Map<string, string>();
  for (const f of fonts) {
    const first = f.families[0]?.name.toLowerCase() ?? '';
    if (family && f.draws > 0 && first !== family.sans.name.toLowerCase() && first !== family.mono.name.toLowerCase())
      out.push(`${view}: draws ${f.via} text in "${f.font}", which does not start with the family font (${family.sans.name} or ${family.mono.name}; user decision 354)`);
    for (const fam of f.families) {
      if (fam.generic) break;
      if (!fam.bundled && !unbundled.has(fam.name)) unbundled.set(fam.name, f.font);
    }
    if (f.unloadedDraws > 0) out.push(`${view}: ${f.unloadedDraws} of ${f.draws} ${f.via} text calls in "${f.font}" ran before its face loaded (decision 326: draw after chartFontReady)`);
  }
  for (const [name, font] of unbundled) out.push(`${view}: draws text in "${name}" (${font}), neither a generic family nor bundled by the app (decision 345: a picture must not depend on the fonts a machine has)`);
  return out;
}

/** The family fonts themselves: each a named family (not a generic one) that the page bundles (user decision 354). Pure. */
function familyProblems(view: string, family: FamilyFonts): string[] {
  const out: string[] = [];
  for (const [token, f] of [['--pd-font-sans', family.sans], ['--pd-font-mono', family.mono]] as const) {
    if (!f.name || f.generic) out.push(`${view}: ${token} starts with "${f.name}", not a bundled family font (user decision 354)`);
    else if (!f.bundled) out.push(`${view}: ${token} names "${f.name}", but the page bundles no face of it (load @decryp7/paddock-ui's css/fonts.css; user decision 354)`);
  }
  return out;
}

/** One text element's rendering, as Chromium reports it: its own text and the platform fonts its glyphs were drawn with. */
export interface UsedText {
  /** A short description of the element, for the message (tag and classes). */
  what: string;
  /**
   * The text Chromium counts for the element: its whole subtree (`CSS.getPlatformFontsForNode` reports the glyphs of its descendants
   * too, Debrief's ✦ in the AI button's child span), with the content of its ::before and ::after.
   */
  text: string;
  fonts: { family: string; glyphs: number }[];
}

/** The code points the family's bundled faces cover: their @fontsource Latin subset, read from the packages' `unicode.json`. */
export function familyCoverage(packages: readonly string[] = ['@fontsource/inter', '@fontsource/jetbrains-mono']): (cp: number) => boolean {
  // Resolved from the working folder (an app or ui; the packages are hoisted to the root): the kit also loads as CommonJS, without import.meta.
  const require = createRequire(join(process.cwd(), 'package.json'));
  const ranges: [number, number][] = [];
  for (const pkg of packages) {
    const meta = JSON.parse(readFileSync(join(dirname(require.resolve(`${pkg}/package.json`)), 'unicode.json'), 'utf8')) as Record<string, string>;
    for (const part of (meta['latin'] ?? '').split(',')) {
      const m = /^U\+([0-9A-F]+)(?:-([0-9A-F]+))?$/i.exec(part.trim());
      if (m) ranges.push([parseInt(m[1]!, 16), parseInt(m[2] ?? m[1]!, 16)]);
    }
  }
  if (ranges.length === 0) throw new Error(`familyCoverage: no Latin range in ${packages.join(', ')}`);
  return (cp) => ranges.some(([a, b]) => cp >= a && cp <= b);
}

/**
 * The problems of the page's own text (user decision 354): a platform font other than the family's used for more glyphs than the
 * element has outside the family's coverage (a fallback is allowed only for a glyph the family lacks), and a page where the family font
 * drew nothing (not measured, ER-33). Pure.
 */
export function usedFontProblems(view: string, used: readonly UsedText[], family: FamilyFonts, covered: (cp: number) => boolean): string[] {
  // Chromium names a web font by its full name ("Inter SemiBold", "JetBrains Mono Medium"): the family, then a style.
  const families = [family.sans.name.toLowerCase(), family.mono.name.toLowerCase()].filter(Boolean);
  const isFamily = (name: string) => families.some((f) => name.toLowerCase() === f || name.toLowerCase().startsWith(`${f} `));
  const names = { has: isFamily };
  if (!used.some((u) => u.fonts.some((f) => names.has(f.family) && f.glyphs > 0)))
    return [`${view}: no page text was drawn in the family font (${family.sans.name} or ${family.mono.name}), so the page's fonts were not measured (ER-33)`];
  const problems = new Map<string, string>();
  for (const u of used) {
    // A glyph the family lacks, and a space next to one: Chromium draws the space in the fallback font of its neighbour.
    const chars = [...u.text];
    const out1 = (i: number) => i >= 0 && i < chars.length && !/\s/.test(chars[i]!) && !covered(chars[i]!.codePointAt(0)!);
    const outside = chars.filter((c, i) => out1(i) || (/\s/.test(c) && (out1(i - 1) || out1(i + 1)))).length;
    const other = u.fonts.filter((f) => !names.has(f.family)).reduce((n, f) => n + f.glyphs, 0);
    if (other > outside) {
      const key = u.fonts.filter((f) => !names.has(f.family)).map((f) => f.family).join(', ');
      if (!problems.has(key)) problems.set(key, `${view}: ${u.what} draws ${other} glyphs of "${u.text.trim().slice(0, 40)}" in ${key}, not the family font (only ${outside} lie outside it; user decision 354)`);
    }
  }
  return [...problems.values()];
}

/** The family fonts as the page resolves `--pd-font-sans` and `--pd-font-mono`, with whether a face of each is bundled. */
export async function readFamilyFonts(page: Page): Promise<FamilyFonts> {
  return page.evaluate((generic: string[]) => {
    const style = getComputedStyle(document.documentElement);
    const bundled = new Set<string>();
    document.fonts.forEach((f) => bundled.add(f.family.replace(/^["']|["']$/g, '').toLowerCase()));
    const first = (token: string) => {
      const name = (style.getPropertyValue(token).match(/"[^"]*"|'[^']*'|[^,]+/g) ?? [''])[0]!.trim().replace(/^["']|["']$/g, '').trim();
      return { name, generic: generic.includes(name.toLowerCase()), bundled: bundled.has(name.toLowerCase()) };
    };
    return { sans: first('--pd-font-sans'), mono: first('--pd-font-mono') };
  }, [...GENERIC_FONT_FAMILIES] as string[]);
}

/**
 * The platform fonts Chromium drew the page's text with: every visible element with text of its own (at most `limit`), through the
 * DevTools protocol (`CSS.getPlatformFontsForNode`, Chromium only; another engine is not measured and returns null).
 */
export async function readUsedFonts(page: Page, limit = 400): Promise<UsedText[] | null> {
  let cdp;
  try {
    cdp = await page.context().newCDPSession(page);
  } catch {
    return null;
  }
  try {
    const texts = await page.evaluate((max: number) => {
      const out: { what: string; text: string }[] = [];
      for (const el of document.querySelectorAll('body *')) {
        if (out.length >= max) break;
        const own = [...el.childNodes].filter((n) => n.nodeType === Node.TEXT_NODE).map((n) => n.textContent ?? '').join('');
        if (!own.trim() || !(el as HTMLElement).checkVisibility?.()) continue;
        // Chromium counts the glyphs of the element's ::before and ::after content (an icon symbol, a separator) with its own text.
        const pseudo = (['::before', '::after'] as const)
          .map((p) => /^(["'])(.*)\1$/.exec(getComputedStyle(el, p).content)?.[2] ?? '')
          .join('');
        el.setAttribute('data-pd-font-probe', String(out.length));
        out.push({ what: `<${el.tagName.toLowerCase()}${el.classList.length ? `.${[...el.classList].slice(0, 2).join('.')}` : ''}>`, text: (el.textContent ?? '') + pseudo });
      }
      return out;
    }, limit);
    await cdp.send('DOM.enable');
    await cdp.send('CSS.enable');
    const { root } = await cdp.send('DOM.getDocument', { depth: 0 });
    const { nodeIds } = await cdp.send('DOM.querySelectorAll', { nodeId: root.nodeId, selector: '[data-pd-font-probe]' });
    // The protocol answers one node per call; every call is sent at once and the session pipelines them (one round, not 2 x nodes).
    const answers = await Promise.all(
      nodeIds.map((nodeId) => Promise.all([cdp.send('DOM.getAttributes', { nodeId }), cdp.send('CSS.getPlatformFontsForNode', { nodeId })])),
    );
    const used: UsedText[] = [];
    for (const [{ attributes }, { fonts }] of answers) {
      const t = texts[Number(attributes[attributes.indexOf('data-pd-font-probe') + 1])];
      if (t) used.push({ ...t, fonts: fonts.map((f) => ({ family: f.familyName, glyphs: f.glyphCount })) });
    }
    await page.evaluate(() => document.querySelectorAll('[data-pd-font-probe]').forEach((el) => el.removeAttribute('data-pd-font-probe')));
    return used;
  } finally {
    await cdp.detach().catch(() => undefined);
  }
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
