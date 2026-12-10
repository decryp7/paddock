// User decisions 345 and 350: the chart font check reads what the browser drew (chart-fonts.ts), never option keys. These are the unit
// tests of its judgement and its hand-mutant list; each mutant is the drawn record that a real source mutation produced in the browser
// (round 11 P1-1: F1, F4, F6 and the donut total), and each must be red. The browser runs of the mutants are kept as red logs with the
// round (r12-red-font-*.log).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { GENERIC_FONT_FAMILIES } from './chart-fonts.ts';
import { drawnFontProblems, familyCoverage, fontFamiliesOf, usedFontProblems, type DrawnFont, type FamilyFonts, type UsedText } from './chart-fonts.ts';

/** A drawn font as the recorder notes it: families from the string, `bundled` the families the app's document has faces of. */
const drawn = (font: string, bundled: string[], o: Partial<DrawnFont> = {}): DrawnFont => ({
  font,
  via: 'canvas',
  families: fontFamiliesOf(font).map((name) => ({ name, generic: (GENERIC_FONT_FAMILIES as readonly string[]).includes(name.toLowerCase()), bundled: bundled.includes(name.toLowerCase()) })),
  draws: 12,
  unloadedDraws: 0,
  ...o,
});

/** What every app bundles since user decision 354: paddock-ui's css/fonts.css. */
const FAMILY_FACES = ['inter', 'jetbrains mono'];
const DEBRIEF = FAMILY_FACES;
/** The family fonts as an app resolves --pd-font-sans and --pd-font-mono (decision 354). */
const FAMILY: FamilyFonts = { sans: { name: 'Inter', generic: false, bundled: true }, mono: { name: 'JetBrains Mono', generic: false, bundled: true } };

test('decision 350: font strings are read the way the canvas writes them', () => {
  assert.deepEqual(fontFamiliesOf('11px "JetBrains Mono", monospace'), ['JetBrains Mono', 'monospace']);
  assert.deepEqual(fontFamiliesOf('600 14.5px/1.2 system-ui, sans-serif'), ['system-ui', 'sans-serif']);
  assert.deepEqual(fontFamiliesOf('italic bold 10px Inter, "Segoe UI", sans-serif'), ['Inter', 'Segoe UI', 'sans-serif']);
  assert.deepEqual(fontFamiliesOf('Inter, system-ui'), ['Inter', 'system-ui']);
});

test('decisions 350 and 354: the fonts each app draws today pass', () => {
  assert.deepEqual(drawnFontProblems('Debrief flame', [drawn('11px "JetBrains Mono", monospace', DEBRIEF)], FAMILY), []);
  assert.deepEqual(drawnFontProblems('gallery', [drawn('12px Inter, system-ui', FAMILY_FACES), drawn('600 20px Inter, system-ui', FAMILY_FACES)], FAMILY), []);
  assert.deepEqual(drawnFontProblems('Pitwall', [drawn('11px Inter, system-ui', FAMILY_FACES)], FAMILY), []);
  assert.deepEqual(drawnFontProblems('Pitcrew SVG', [drawn('Inter, system-ui', FAMILY_FACES, { via: 'svg' })], FAMILY), []);
  // Without the family (decision 350 alone), a family after the first generic one is never reached.
  assert.deepEqual(drawnFontProblems('x', [drawn('12px monospace, Menlo', [])]), []);
});

test('decision 354: the page text check allows another font only for glyphs the family lacks', () => {
  const covered = familyCoverage();
  assert.equal(covered('A'.codePointAt(0)!), true);
  assert.equal(covered('\u2212'.codePointAt(0)!), true);
  assert.equal(covered('\u2713'.codePointAt(0)!), false);
  const ok: UsedText[] = [
    { what: '<span.title>', text: 'Runners', fonts: [{ family: 'Inter', glyphs: 7 }] },
    // Chromium reports a web font by its full name: the family and a style.
    { what: '<h1>', text: 'Pitwall', fonts: [{ family: 'Inter SemiBold', glyphs: 7 }] },
    { what: '<span.digits>', text: '482 913', fonts: [{ family: 'JetBrains Mono Medium', glyphs: 7 }] },
    { what: '<td.mono>', text: 'a1b2', fonts: [{ family: 'JetBrains Mono', glyphs: 4 }] },
    // A check mark the Latin faces lack falls back to a system font: allowed, one glyph for one uncovered character.
    { what: '<span.ok>', text: 'Done \u2713', fonts: [{ family: 'Inter', glyphs: 4 }, { family: 'Apple Symbols', glyphs: 1 }] },
    // An arrow the Latin subset lacks (U+2192), and the space beside it drawn in the same fallback (Pitcrew's upgrade detail).
    { what: '<span.detail>', text: '5.1.1 \u2192 5.2.0', fonts: [{ family: 'Inter', glyphs: 10 }, { family: '.SF NS', glyphs: 2 }] },
    // A symbol in a child element: Chromium counts it for the parent too, so the parent's text is its whole subtree (Debrief's AI button).
    { what: '<button.ai-btn>', text: '\u2726Root causes', fonts: [{ family: 'Inter Medium', glyphs: 10 }, { family: 'Zapf Dingbats', glyphs: 1 }] },
  ];
  assert.deepEqual(usedFontProblems('app', ok, FAMILY, covered), []);
});


/**
 * The hand mutants of the font check (decision 350; round 11 P1-1, the reviewer's F1, F4 and F6, and the donut total's shorthand): the
 * record each mutation draws, which must be red.
 */
const FONT_MUTANTS: { name: string; fonts: DrawnFont[]; why: RegExp }[] = [
  { name: 'F1: Debrief FLAME_FONT changed to "Menlo", monospace (a plain canvas, ctx.font)', fonts: [drawn('11px Menlo, monospace', DEBRIEF)], why: /"Menlo"/ },
  // F4 since user decision 354: Pitwall draws Inter through the theme's --pd-font-sans; with the shared fonts.css missing, Inter has no
  // face and the drawn font names an unbundled family.
  { name: "F4: Pitwall's Inter face missing (the fonts.css line dropped from angular.json)", fonts: [drawn('11px Inter, system-ui, -apple-system, "Segoe UI", sans-serif', [])], why: /"Inter"/ },
  { name: 'F6: Debrief end labels drawn in Menlo (a font shorthand of a graphic text)', fonts: [drawn('11px "JetBrains Mono", monospace', DEBRIEF), drawn('10.5px Menlo', DEBRIEF)], why: /"Menlo"/ },
  { name: "the paddock-ui donut total's shorthand changed to 600 …px Menlo", fonts: [drawn('12px system-ui', []), drawn('600 20px Menlo', [])], why: /"Menlo"/ },
  { name: 'a vendor family before the first generic one (round 10: -apple-system)', fonts: [drawn('12px -apple-system, system-ui', [])], why: /"-apple-system"/ },
  { name: 'SVG text in an unbundled family (Pitcrew renders SVG)', fonts: [drawn('"Segoe UI", sans-serif', [], { via: 'svg' })], why: /"Segoe UI"/ },
  { name: 'text drawn before its bundled face loaded (decision 326)', fonts: [drawn('11px "JetBrains Mono", monospace', DEBRIEF, { unloadedDraws: 3 })], why: /3 of 12 canvas text calls .* before its face loaded/ },
  // Round 12 P2-2: F2 (`unloadedDraws > 1`) and F3 (stop at the first bundled family) survived the list above.
  { name: 'F2: one draw before its face loaded (a donut total drawn once with a cold font cache)', fonts: [drawn('600 20px Inter', DEBRIEF, { draws: 1, unloadedDraws: 1 })], why: /1 of 1 canvas text calls .* before its face loaded/ },
  { name: 'F3: an unbundled family after a bundled one ("Inter", "Menlo", monospace)', fonts: [drawn('11px Inter, Menlo, monospace', DEBRIEF)], why: /"Menlo"/ },
  { name: 'a view that drew no text (the recorder saw nothing)', fonts: [], why: /no chart text was drawn.*not measured/ },
  { name: 'fonts noted but no call made', fonts: [drawn('12px system-ui', [], { draws: 0 })], why: /not measured/ },
];

for (const m of FONT_MUTANTS)
  test(`decision 350 hand mutant, the font check is red: ${m.name}`, () => {
    const p = drawnFontProblems('view', m.fonts);
    assert.ok(p.length > 0, 'no problem found');
    assert.match(p.join('\n'), m.why);
  });

/** Decision 354's mutants: each a record a real mutation would draw, red with the family given. */
const FAMILY_MUTANTS: { name: string; fonts: DrawnFont[]; family?: FamilyFonts; why: RegExp }[] = [
  { name: "an app's chart font left on the system font (Pitwall before 354, Dyno's old FONT constants)", fonts: [drawn('11px system-ui', FAMILY_FACES)], why: /"11px system-ui".*does not start with the family font/ },
  { name: 'Debrief Console theme mono kept (Geist Mono bundled again)', fonts: [drawn('11px "Geist Mono", monospace', [...FAMILY_FACES, 'geist mono'])], why: /does not start with the family font/ },
  { name: 'SVG text in the system font (Pitcrew before 354)', fonts: [drawn('system-ui, sans-serif', FAMILY_FACES, { via: 'svg' })], why: /svg text in "system-ui, sans-serif"/ },
  { name: '--pd-font-sans back to system-ui (the token not changed)', fonts: [drawn('12px system-ui', [])], family: { ...FAMILY, sans: { name: 'system-ui', generic: true, bundled: false } }, why: /--pd-font-sans starts with "system-ui"/ },
  { name: "fonts.css not loaded by the app (angular.json line dropped)", fonts: [drawn('12px Inter, system-ui', [])], family: { sans: { name: 'Inter', generic: false, bundled: false }, mono: { name: 'JetBrains Mono', generic: false, bundled: false } }, why: /bundles no face of it/ },
];

for (const m of FAMILY_MUTANTS)
  test(`decision 354 hand mutant, the font check is red: ${m.name}`, () => {
    const p = drawnFontProblems('view', m.fonts, m.family ?? FAMILY);
    assert.ok(p.length > 0, 'no problem found');
    assert.match(p.join('\n'), m.why);
  });

const USED_MUTANTS: { name: string; used: UsedText[]; why: RegExp }[] = [
  { name: "an app's own body font (Pitcrew's Segoe UI stack): Latin text drawn in a system font", used: [{ what: '<h1>', text: 'Runners', fonts: [{ family: 'Inter', glyphs: 0 }, { family: '.AppleSystemUIFont', glyphs: 7 }] }, { what: '<p>', text: 'ok', fonts: [{ family: 'Inter', glyphs: 2 }] }], why: /<h1> draws 7 glyphs .* in \.AppleSystemUIFont/ },
  { name: 'a face whose name only starts like the family (Interstate is not Inter)', used: [{ what: '<p>', text: 'x', fonts: [{ family: 'Inter', glyphs: 1 }] }, { what: '<h2>', text: 'Fleet', fonts: [{ family: 'Interstate Bold', glyphs: 5 }] }], why: /in Interstate Bold/ },
  { name: 'a fallback font for more than the glyphs the family lacks and their neighbouring spaces', used: [{ what: '<p>', text: 'x', fonts: [{ family: 'Inter', glyphs: 1 }] }, { what: '<span>', text: 'a \u2192 b', fonts: [{ family: 'Inter', glyphs: 1 }, { family: '.SF NS', glyphs: 4 }] }], why: /draws 4 glyphs .*only 3 lie outside/ },
  { name: 'a mono cell in Menlo', used: [{ what: '<p>', text: 'x', fonts: [{ family: 'Inter', glyphs: 1 }] }, { what: '<td.mono>', text: 'a1b2', fonts: [{ family: 'Menlo', glyphs: 4 }] }], why: /in Menlo/ },
  { name: 'no page text drawn in the family font at all', used: [{ what: '<p>', text: 'x', fonts: [{ family: 'Helvetica', glyphs: 1 }] }], why: /not measured/ },
];

for (const m of USED_MUTANTS)
  test(`decision 354 hand mutant, the page font check is red: ${m.name}`, () => {
    const p = usedFontProblems('app', m.used, FAMILY, familyCoverage());
    assert.ok(p.length > 0, 'no problem found');
    assert.match(p.join('\n'), m.why);
  });
