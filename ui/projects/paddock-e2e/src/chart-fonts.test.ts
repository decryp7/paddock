// User decisions 345 and 350: the chart font check reads what the browser drew (chart-fonts.ts), never option keys. These are the unit
// tests of its judgement and its hand-mutant list; each mutant is the drawn record that a real source mutation produced in the browser
// (round 11 P1-1: F1, F4, F6 and the donut total), and each must be red. The browser runs of the mutants are kept as red logs with the
// round (r12-red-font-*.log).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { GENERIC_FONT_FAMILIES } from './chart-fonts.ts';
import { drawnFontProblems, fontFamiliesOf, type DrawnFont } from './chart-fonts.ts';

/** A drawn font as the recorder notes it: families from the string, `bundled` the families the app's document has faces of. */
const drawn = (font: string, bundled: string[], o: Partial<DrawnFont> = {}): DrawnFont => ({
  font,
  via: 'canvas',
  families: fontFamiliesOf(font).map((name) => ({ name, generic: (GENERIC_FONT_FAMILIES as readonly string[]).includes(name.toLowerCase()), bundled: bundled.includes(name.toLowerCase()) })),
  draws: 12,
  unloadedDraws: 0,
  ...o,
});

const DEBRIEF = ['jetbrains mono', 'inter', 'geist', 'geist mono', 'ibm plex sans', 'ibm plex mono'];

test('decision 350: font strings are read the way the canvas writes them', () => {
  assert.deepEqual(fontFamiliesOf('11px "JetBrains Mono", monospace'), ['JetBrains Mono', 'monospace']);
  assert.deepEqual(fontFamiliesOf('600 14.5px/1.2 system-ui, sans-serif'), ['system-ui', 'sans-serif']);
  assert.deepEqual(fontFamiliesOf('italic bold 10px Inter, "Segoe UI", sans-serif'), ['Inter', 'Segoe UI', 'sans-serif']);
  assert.deepEqual(fontFamiliesOf('Inter, system-ui'), ['Inter', 'system-ui']);
});

test('decision 350: the fonts each app draws today pass', () => {
  assert.deepEqual(drawnFontProblems('Debrief flame', [drawn('11px "JetBrains Mono", monospace', DEBRIEF)]), []);
  assert.deepEqual(drawnFontProblems('gallery', [drawn('12px system-ui', []), drawn('600 20px system-ui', [])]), []);
  assert.deepEqual(drawnFontProblems('Pitwall', [drawn('11px system-ui', []), drawn('600 11px system-ui', [])]), []);
  // A family after the first generic one is never reached.
  assert.deepEqual(drawnFontProblems('x', [drawn('12px monospace, Menlo', [])]), []);
});

/**
 * The hand mutants of the font check (decision 350; round 11 P1-1, the reviewer's F1, F4 and F6, and the donut total's shorthand): the
 * record each mutation draws, which must be red.
 */
const FONT_MUTANTS: { name: string; fonts: DrawnFont[]; why: RegExp }[] = [
  { name: 'F1: Debrief FLAME_FONT changed to "Menlo", monospace (a plain canvas, ctx.font)', fonts: [drawn('11px Menlo, monospace', DEBRIEF)], why: /"Menlo"/ },
  // F4 (user decision 353): Pitwall's charts use the system font and Pitwall imports no Inter, so a chart that names Inter again draws
  // it unbundled. Before the decision they already drew every text in the theme's system-ui (the paddock theme sets each component's
  // fontFamily, which wins over an option's top-level textStyle), so the review's mutant (an import removed) drew nothing different
  // (r12-font-F4-pitwall-drawn-fonts.log). This record is what a chart that draws in Inter shows.
  { name: 'F4: a Pitwall chart that names Inter, which Pitwall does not bundle (decision 353)', fonts: [drawn('11px Inter, system-ui, -apple-system, "Segoe UI", sans-serif', [])], why: /"Inter"/ },
  { name: 'F6: Debrief end labels drawn in Menlo (a font shorthand of a graphic text)', fonts: [drawn('11px "JetBrains Mono", monospace', DEBRIEF), drawn('10.5px Menlo', DEBRIEF)], why: /"Menlo"/ },
  { name: "the paddock-ui donut total's shorthand changed to 600 …px Menlo", fonts: [drawn('12px system-ui', []), drawn('600 20px Menlo', [])], why: /"Menlo"/ },
  { name: 'a vendor family before the first generic one (round 10: -apple-system)', fonts: [drawn('12px -apple-system, system-ui', [])], why: /"-apple-system"/ },
  { name: 'SVG text in an unbundled family (Pitcrew renders SVG)', fonts: [drawn('"Segoe UI", sans-serif', [], { via: 'svg' })], why: /"Segoe UI"/ },
  { name: 'text drawn before its bundled face loaded (decision 326)', fonts: [drawn('11px "JetBrains Mono", monospace', DEBRIEF, { unloadedDraws: 3 })], why: /3 of 12 canvas text calls .* before its face loaded/ },
  { name: 'a view that drew no text (the recorder saw nothing)', fonts: [], why: /no chart text was drawn.*not measured/ },
  { name: 'fonts noted but no call made', fonts: [drawn('12px system-ui', [], { draws: 0 })], why: /not measured/ },
];

for (const m of FONT_MUTANTS)
  test(`decision 350 hand mutant, the font check is red: ${m.name}`, () => {
    const p = drawnFontProblems('view', m.fonts);
    assert.ok(p.length > 0, 'no problem found');
    assert.match(p.join('\n'), m.why);
  });
