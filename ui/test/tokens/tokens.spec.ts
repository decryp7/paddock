import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { compile } from 'sass';
import { cssRules } from '../../projects/paddock-ui/shell/src/theme/token-check';
import { BUILT_IN_THEMES } from '../../../apps/debrief/app/src/app/theme/themes';
import { resolveTokens } from '../../../apps/debrief/app/src/app/theme/theme-tokens';
import { inkFor as glyphInk } from '../../../apps/debrief/app/src/app/markers/glyph-model';
import { CHART_SURFACE_TOKEN, HIST_VARS, LEVEL_STACK, OTHER_HATCH, otherDecal, OUTLINED_LEVELS } from '../../../apps/debrief/app/src/app/shared/colors';
import { outcomeItemStyle, OUTCOME_SHORT_CUE, PD_OUTCOMES, type PdOutcomeColors } from '../../projects/paddock-ui/chart/src/outcome';
import { SHORT_RHYTHM, shortCueStyle } from '../../projects/paddock-ui/chart/src/stack';
import { DARK as DYNO_DARK, LIGHT as DYNO_LIGHT } from '../../../apps/dyno/app/src/app/shared/tokens';
import { THEME_TOKENS as PITWALL_TOKENS } from '../../../apps/pitwall/app/src/app/shared/theme-tokens';
import { describe, expect, it } from 'vitest';
import { contrast, deltaE, deltaE2000, lab, parseColor, simulate, type Cvd, type Rgba } from './color';
import { ACCENTS, readRules, resolve, type Contrast, type Scheme, type Vars } from './css';

const rules = readRules();
const SCHEMES: Scheme[] = ['dark', 'light'];
const CONTRASTS: Contrast[] = ['standard', 'more'];
const MODES = SCHEMES.flatMap((s) => CONTRASTS.map((c) => [s, c] as const));
const SURFACES = ['--pd-bg', '--pd-surface-1', '--pd-surface-2', '--pd-surface-3'] as const;
const STATUS = ['success', 'warning', 'danger', 'info'] as const;
const CVDS: Cvd[] = ['deuteranopia', 'protanopia', 'tritanopia'];

const col = (v: Vars, name: string): Rgba => {
  const value = v[name];
  if (!value) throw new Error(`token ${name} is missing`);
  return parseColor(value);
};
/** Colour of a (possibly translucent) token as it appears on `surface`. */
const on = (v: Vars, name: string, surface: string): Rgba => {
  const bg = col(v, surface);
  const fg = col(v, name);
  return {
    r: fg.r * fg.a + bg.r * (1 - fg.a),
    g: fg.g * fg.a + bg.g * (1 - fg.a),
    b: fg.b * fg.a + bg.b * (1 - fg.a),
    a: 1,
  };
};
const ratio = (v: Vars, fg: string, bg: string): number => contrast(col(v, fg), on(v, bg, '--pd-surface-1'));

describe.each(MODES)('contrast, %s, %s contrast', (scheme, mode) => {
  const v = resolve(rules, scheme, 'debrief', mode);

  it('the resting "..." button of a table row is 3:1 on a plain row, and the full subtle text is 3:1 on the selected tint and on surface-2', () => {
    const mix = (a: Rgba, b: Rgba, k: number): Rgba => ({ r: a.r * k + b.r * (1 - k), g: a.g * k + b.g * (1 - k), b: a.b * k + b.b * (1 - k), a: 1 });
    const [subtle, s1, s2, accent] = [col(v, '--pd-text-subtle'), col(v, '--pd-surface-1'), col(v, '--pd-surface-2'), col(v, '--pd-accent')];
    // --pd-row-action-rest: subtle at 75 % mixed into surface-1; a selected row (the accent tint, about 14 %) shows the full subtle text instead.
    const rest = mix(subtle, s1, 0.75);
    expect(contrast(rest, s1)).toBeGreaterThanOrEqual(3);
    // Rows that sit on surface-2 (the group band, hover) show the button in the text colour, never in the rest mix.
    expect(contrast(rest, s2), 'rest on surface-2 (information only)').toBeGreaterThan(2.5);
    const selected = mix(accent, s1, 0.14);
    expect(contrast(subtle, selected), 'full subtle on the selected tint').toBeGreaterThanOrEqual(3);
    expect(contrast(subtle, s2), 'full subtle on surface-2').toBeGreaterThanOrEqual(3);
    expect(v['--pd-row-action-rest'] ?? '').toContain('75%');
  });

  it('the code surface differs from the pane and keeps text at 4.5:1 or better', () => {
    expect(col(v, '--pd-surface-code')).not.toEqual(col(v, '--pd-surface-1'));
    expect(contrast(col(v, '--pd-text'), col(v, '--pd-surface-code'))).toBeGreaterThanOrEqual(7);
    expect(contrast(col(v, '--pd-text-muted'), col(v, '--pd-surface-code'))).toBeGreaterThanOrEqual(4.5);
  });

  it.each(SURFACES)('text on %s is AAA (7:1)', (s) => {
    expect(contrast(col(v, '--pd-text'), col(v, s))).toBeGreaterThanOrEqual(7);
  });

  it.each(SURFACES)('muted text on %s is AA (4.5:1)', (s) => {
    expect(contrast(col(v, '--pd-text-muted'), col(v, s))).toBeGreaterThanOrEqual(4.5);
  });

  it('muted text on surface-1 and surface-2 is >= 6.5:1 (the guide quotes 7.4 dark, 6.6 light)', () => {
    for (const s of ['--pd-surface-1', '--pd-surface-2']) {
      expect(contrast(col(v, '--pd-text-muted'), col(v, s))).toBeGreaterThanOrEqual(6.5);
    }
  });

  it.each(SURFACES)('subtle text (non-essential) on %s is AA (4.5:1)', (s) => {
    expect(contrast(col(v, '--pd-text-subtle'), col(v, s))).toBeGreaterThanOrEqual(4.5);
  });

  it.each(STATUS)('%s text is AA on every surface and on its own tint', (name) => {
    for (const s of SURFACES) expect(contrast(col(v, `--pd-${name}`), col(v, s))).toBeGreaterThanOrEqual(4.5);
    expect(contrast(col(v, `--pd-${name}`), on(v, `--pd-${name}-tint`, '--pd-surface-1'))).toBeGreaterThanOrEqual(4.5);
  });

  it('neutral status text is AA on surface-1 and its tint', () => {
    expect(ratio(v, '--pd-neutral', '--pd-surface-1')).toBeGreaterThanOrEqual(4.5);
    expect(contrast(col(v, '--pd-neutral'), on(v, '--pd-neutral-tint', '--pd-surface-1'))).toBeGreaterThanOrEqual(4.5);
  });

  it('input and control boundaries are 3:1 against surface-1 and surface-2 (WCAG 1.4.11)', () => {
    expect(ratio(v, '--pd-border-control', '--pd-surface-1')).toBeGreaterThanOrEqual(3);
    expect(contrast(col(v, '--pd-border-control'), col(v, '--pd-surface-2'))).toBeGreaterThanOrEqual(3);
  });

  it('the widget grid\'s grips, snapping guides and placeholder are 3:1 (WCAG 1.4.11, ADR 0044)', () => {
    // Grips: --pd-text-muted on the widget surface.
    expect(contrast(col(v, '--pd-text-muted'), col(v, '--pd-surface-1'))).toBeGreaterThanOrEqual(3);
    expect(contrast(col(v, '--pd-text-muted'), col(v, '--pd-surface-2'))).toBeGreaterThanOrEqual(3);
    // Snapping guides (--pd-snap-guide: the accent at 70 %) meet the window background, behind the widgets.
    expect(v['--pd-snap-guide'] ?? '').toContain('70%');
    const a = col(v, '--pd-accent');
    const bg = col(v, '--pd-bg');
    const guide: Rgba = { r: a.r * 0.7 + bg.r * 0.3, g: a.g * 0.7 + bg.g * 0.3, b: a.b * 0.7 + bg.b * 0.3, a: 1 };
    expect(contrast(guide, bg)).toBeGreaterThanOrEqual(3);
    // The placeholder's dashed outline (the accent) on the background and on its own tint.
    expect(contrast(a, bg)).toBeGreaterThanOrEqual(3);
    const tint: Rgba = { r: a.r * 0.14 + bg.r * 0.86, g: a.g * 0.14 + bg.g * 0.86, b: a.b * 0.14 + bg.b * 0.86, a: 1 };
    expect(contrast(a, tint)).toBeGreaterThanOrEqual(3);
    // The focus ring on the widget surface.
    expect(contrast(col(v, '--pd-focus-ring'), col(v, '--pd-surface-1'))).toBeGreaterThanOrEqual(3);
  });

  it('white on the danger fill is AA', () => {
    expect(contrast(col(v, '--pd-on-danger'), col(v, '--pd-danger-fill'))).toBeGreaterThanOrEqual(4.5);
  });

  it.each([1, 2, 3, 4, 5, 6, 7, 8])('chart colour %i is 3:1 against surface-1 and surface-2 (marks)', (i) => {
    expect(ratio(v, `--pd-chart-${i}`, '--pd-surface-1')).toBeGreaterThanOrEqual(3);
    expect(contrast(col(v, `--pd-chart-${i}`), col(v, '--pd-surface-2'))).toBeGreaterThanOrEqual(3);
  });

  it('diverging ends are 3:1 against surface-1', () => {
    for (const n of ['--pd-diverging-neg', '--pd-diverging-pos']) expect(ratio(v, n, '--pd-surface-1')).toBeGreaterThanOrEqual(3);
  });

  it('the chart neutral marks (the bar, and the alt tone of a cancelled series) are 3:1 on every shared surface a chart is drawn on', () => {
    for (const mark of ['--pd-chart-neutral-bar', '--pd-chart-neutral-bar-alt']) {
      for (const s of ['--pd-surface-1', '--pd-surface-2', '--pd-surface-3']) expect(contrast(col(v, mark), col(v, s)), `${mark} on ${s}`).toBeGreaterThanOrEqual(3);
    }
  });

  it('the alt neutral differs from the neutral bar by 1.3:1 or more, so a cancelled segment and its legend swatch read apart from a succeeded one', () => {
    expect(contrast(col(v, '--pd-chart-neutral-bar-alt'), col(v, '--pd-chart-neutral-bar'))).toBeGreaterThanOrEqual(1.3);
  });

  it('the meter neutral fill is 3:1 on every surface a meter sits on (ADR 0035)', () => {
    for (const s of ['--pd-surface-1', '--pd-surface-2', '--pd-surface-3']) expect(contrast(col(v, '--pd-meter-neutral'), col(v, s))).toBeGreaterThanOrEqual(3);
  });

  it('the meter neutral fill is 3:1 against its track (the chart grid over surface-2 and surface-3)', () => {
    for (const s of ['--pd-surface-2', '--pd-surface-3']) expect(contrast(col(v, '--pd-meter-neutral'), on(v, '--pd-chart-grid', s))).toBeGreaterThanOrEqual(3);
  });

  it('the raised skeleton shows on a surface-2 fill and its shine is a step apart (ADR 0035)', () => {
    expect(contrast(col(v, '--pd-skeleton-raised'), col(v, '--pd-surface-2'))).toBeGreaterThanOrEqual(1.2);
    expect(contrast(col(v, '--pd-skeleton-raised'), col(v, '--pd-skeleton-raised-shine'))).toBeGreaterThan(1.05);
  });

  it('surfaces are told apart: each step differs from the next', () => {
    const l = (n: string): number => contrast(col(v, n), { r: 0, g: 0, b: 0, a: 1 });
    expect(l('--pd-bg')).not.toBeCloseTo(l('--pd-surface-1'), 3);
    expect(l('--pd-surface-1')).not.toBeCloseTo(l('--pd-surface-2'), 3);
  });
});

describe.each(MODES.flatMap(([s, c]) => ACCENTS.map((a) => [s, c, a] as const)))('accent, %s, %s contrast, %s', (scheme, mode, accent) => {
  const v = resolve(rules, scheme, accent, mode);

  it('accent text (links, selected icon) is AA on every surface', () => {
    for (const s of SURFACES) expect(contrast(col(v, '--pd-accent'), col(v, s))).toBeGreaterThanOrEqual(4.5);
  });

  it('focus ring (the accent) is 3:1 against every surface (WCAG 2.4.11)', () => {
    for (const s of SURFACES) expect(contrast(col(v, '--pd-focus-ring'), col(v, s))).toBeGreaterThanOrEqual(3);
  });

  it('white text on the accent fill is AA', () => {
    expect(contrast(col(v, '--pd-on-accent'), col(v, '--pd-accent-fill'))).toBeGreaterThanOrEqual(4.5);
  });

  it('the accent fill (button) is 3:1 against surface-1', () => {
    expect(contrast(col(v, '--pd-accent-fill'), col(v, '--pd-surface-1'))).toBeGreaterThanOrEqual(3);
  });
});

describe('accent hue is not a status hue', () => {
  const hue = (c: Rgba): number => {
    const [r, g, b] = [c.r / 255, c.g / 255, c.b / 255];
    const max = Math.max(r, g, b);
    const d = max - Math.min(r, g, b);
    if (d === 0) return 0;
    const h = max === r ? ((g - b) / d) % 6 : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
    return (h * 60 + 360) % 360;
  };
  const dist = (a: number, b: number): number => Math.min(Math.abs(a - b), 360 - Math.abs(a - b));
  it.each(ACCENTS)('%s fill stays 20 degrees away from the warning hue', (accent) => {
    const v = resolve(rules, 'dark', accent);
    expect(dist(hue(col(v, '--pd-accent-fill')), hue(col(v, '--pd-warning')))).toBeGreaterThanOrEqual(20);
  });
});

describe.each(SCHEMES)('chart palette under colour-vision deficiency, %s', (scheme) => {
  const v = resolve(rules, scheme, 'debrief');
  const palette = [1, 2, 3, 4, 5, 6, 7, 8].map((i) => col(v, `--pd-chart-${i}`));
  const SURFACE_1 = col(v, '--pd-surface-1');

  it.each(CVDS)('adjacent series stay apart under %s (CIE76 dE >= 20)', (kind) => {
    for (let i = 0; i + 1 < palette.length; i++) {
      const d = deltaE(simulate(palette[i] as Rgba, kind), simulate(palette[i + 1] as Rgba, kind));
      expect(d, `series ${i + 1} vs ${i + 2} under ${kind}`).toBeGreaterThanOrEqual(20);
    }
  });

  it.each(CVDS)("the first five (recommended) series are all pairwise >= 14 apart under %s", (kind) => {
    const sim = palette.slice(0, 5).map((c) => simulate(c, kind));
    for (let i = 0; i < sim.length; i++)
      for (let j = i + 1; j < sim.length; j++) {
        expect(deltaE(sim[i] as Rgba, sim[j] as Rgba), `${i + 1} vs ${j + 1} under ${kind}`).toBeGreaterThanOrEqual(14);
      }
  });

  // Slot 6 is the one the review found too close to slot 1 (both blues); it keeps clear of every other slot. Other weak pairs exist
  // in any 8-colour palette (1 and 4, 2 and 5): that is why a chart with 5 or more series must also be keyed without colour.
  it.each(['protanopia', 'deuteranopia'] as Cvd[])('slot 6 is >= 20 apart from every other slot under %s', (kind) => {
    const sim = palette.map((c) => simulate(c, kind));
    for (let i = 0; i < sim.length; i++) {
      if (i === 5) continue;
      expect(deltaE(sim[i] as Rgba, sim[5] as Rgba), `${i + 1} vs 6 under ${kind}`).toBeGreaterThanOrEqual(20);
    }
  });

  it('normal vision: every pair of the 8 colours is >= 20 apart', () => {
    for (let i = 0; i < 8; i++)
      for (let j = i + 1; j < 8; j++) expect(deltaE(palette[i] as Rgba, palette[j] as Rgba)).toBeGreaterThanOrEqual(20);
  });

  it('the diverging ends are far apart under every deficiency (never red/green)', () => {
    for (const kind of CVDS) {
      const d = deltaE(simulate(col(v, '--pd-diverging-neg'), kind), simulate(col(v, '--pd-diverging-pos'), kind));
      expect(d, kind).toBeGreaterThanOrEqual(30);
    }
  });

  it('status hues without their icons: success vs danger stay apart under red-green deficiency (dE >= 10; icon and word carry the meaning)', () => {
    for (const kind of ['deuteranopia', 'protanopia'] as Cvd[]) {
      const d = deltaE(simulate(col(v, '--pd-success'), kind), simulate(col(v, '--pd-danger'), kind));
      expect(d, kind).toBeGreaterThanOrEqual(10);
    }
  });

  it('simulation leaves greys unchanged', () => {
    const g = simulate({ r: 128, g: 128, b: 128, a: 1 }, 'deuteranopia');
    expect(Math.abs(g.r - 128)).toBeLessThan(3);
    expect(SURFACE_1.a).toBe(1);
  });
});

describe('seven app accents and the demos\' graphite (one per app, ADR 0012 §5)', () => {
  it('every app of the family has an accent, Pacenotes and Sighter included, and the demo apps have graphite', () => {
    expect([...ACCENTS].sort()).toEqual(['debrief', 'dyno', 'graphite', 'pacenotes', 'pitcrew', 'pitwall', 'sighter', 'spotter']);
  });

  it.each(ACCENTS)('%s has its own rule for each scheme', (accent) => {
    for (const scheme of SCHEMES) expect(rules.get(`:root[data-theme=${scheme}][data-accent=${accent}]`)?.['--pd-accent']).toBeTruthy();
  });

  it('accent fills are told apart from each other (normal vision dE >= 15)', () => {
    const fills = ACCENTS.map((a) => [a, col(resolve(rules, 'dark', a), '--pd-accent-fill')] as const);
    for (let i = 0; i < fills.length; i++)
      for (let j = i + 1; j < fills.length; j++) {
        const [a, x] = fills[i] as (typeof fills)[number];
        const [b, y] = fills[j] as (typeof fills)[number];
        expect(deltaE(x, y), `${a} vs ${b}`).toBeGreaterThanOrEqual(15);
      }
  });
});

describe('Pacenotes, Sighter and graphite accents (chosen 2026-10-24 by CIEDE2000, design guide §4)', () => {
  const text = (accent: (typeof ACCENTS)[number], scheme: Scheme): Rgba => col(resolve(rules, scheme, accent), '--pd-accent');
  const status = (name: string, scheme: Scheme): Rgba => col(resolve(rules, scheme, 'debrief'), `--pd-${name}`);
  const known = { reference: deltaE2000(parseColor('#50a0a0'), parseColor('#50a0a0')), sharma: deltaE2000({ r: 0, g: 0, b: 0, a: 1 }, { r: 255, g: 255, b: 255, a: 1 }) };

  it('CIEDE2000 is the published formula (identical colours 0, black to white 100)', () => {
    expect(known.reference).toBe(0);
    expect(known.sharma).toBeCloseTo(100, 0);
  });

  it.each(['pacenotes', 'sighter', 'graphite'] as const)('%s never reads as a status: CIEDE2000 >= 15 from success, warning, danger and info (normal vision)', (accent) => {
    for (const scheme of SCHEMES)
      for (const name of STATUS) expect(deltaE2000(text(accent, scheme), status(name, scheme)), `${scheme} ${name}`).toBeGreaterThanOrEqual(15);
  });

  it.each(['pacenotes', 'sighter', 'graphite'] as const)('%s is its own colour in the family: CIEDE2000 >= 12 from every other accent (normal vision)', (accent) => {
    for (const scheme of SCHEMES)
      for (const other of ACCENTS.filter((a) => a !== accent))
        expect(deltaE2000(text(accent, scheme), text(other, scheme)), `${scheme} ${other}`).toBeGreaterThanOrEqual(12);
  });
});

describe.each(SCHEMES)('high contrast, %s', (scheme) => {
  const v = resolve(rules, scheme, 'debrief', 'more');
  const standard = resolve(rules, scheme, 'debrief');

  it('hairlines become boundaries of 3:1 against surface-1 (they are translucent and faint otherwise)', () => {
    expect(ratio(standard, '--pd-hairline', '--pd-surface-1')).toBeLessThan(3);
    expect(ratio(v, '--pd-hairline', '--pd-surface-1')).toBeGreaterThanOrEqual(3);
  });

  it('removes translucency: opaque hairlines, popovers on surface-1, no soft shadows', () => {
    expect(col(v, '--pd-hairline').a).toBe(1);
    expect(v['--pd-surface-3']).toBe(v['--pd-surface-1']);
    expect(v['--pd-shadow-1']).toBe('none');
    expect(v['--pd-shadow-2']).toContain('var(--pd-border-control)');
  });

  it('subtle text is as strong as muted text (>= 6.5:1 on surface-1)', () => {
    expect(contrast(col(v, '--pd-text-subtle'), col(v, '--pd-surface-1'))).toBeGreaterThanOrEqual(6.5);
  });

  it('the scrim is darker than in standard contrast', () => {
    expect(col(v, '--pd-scrim').a).toBeGreaterThan(col(standard, '--pd-scrim').a);
  });

  it('the strong border is a 3:1 boundary on the fills a widget frame sits on (the frame outline, ADR 0035)', () => {
    for (const surface of ['--pd-surface-2', '--pd-surface-3']) expect(contrast(on(v, '--pd-border-strong', surface), col(v, surface)), surface).toBeGreaterThanOrEqual(3);
  });

  it('applies by the OS preference too, unless the app turned it off', () => {
    const os = rules.get('@media (prefers-contrast: more) | :root:not([data-contrast=off])');
    expect(os?.['--pd-hairline']).toBe(rules.get(':root[data-contrast=more]')?.['--pd-hairline']);
  });
});

describe.each(MODES)('short status shapes (user decision 328), %s, %s contrast', (scheme, mode) => {
  const v = resolve(rules, scheme, 'debrief', mode);
  const tokens: PdOutcomeColors = { neutralBar: v['--pd-chart-neutral-bar']!, neutralBarAlt: v['--pd-chart-neutral-bar-alt']!, danger: v['--pd-danger']!, surface1: v['--pd-surface-1']! };
  /** Each status's short shape as pd-chart draws it at 1 and 3 CSS px tall, ratio 2: its fill, its cuts and their rhythm. */
  const drawn = (o: (typeof PD_OUTCOMES)[number], h: number) => {
    const shape = outcomeItemStyle(o, tokens).pdShort;
    if (!shape) return { cue: 'solid', fill: outcomeItemStyle(o, tokens).color, cut: undefined, rhythm: '' };
    // A short row is drawn by crispStacks from `pdShortDraw.row` (decision 344): its ink, its cuts in the surface and their rhythm.
    const st = shortCueStyle(shape, h, 2) as { color: string; borderColor?: string; borderWidth: number; pdShortDraw: { row?: { fill: number; cut: number; ink: string; surface: string } } };
    const hollow = st.borderWidth > 0;
    const row = st.pdShortDraw.row;
    return { cue: hollow ? 'hollow' : shape.cue, fill: hollow ? st.borderColor! : row!.ink, cut: hollow ? st.color : row!.surface, rhythm: hollow ? 'outline' : `${row!.fill}/${row!.cut}` };
  };

  it.each([1, 3])('no two statuses share a short shape, at %i px: the shape differs, never only the shade', (h) => {
    const shapes = PD_OUTCOMES.map((o) => `${drawn(o, h).cue}:${drawn(o, h).rhythm}`);
    expect(new Set(shapes).size, shapes.join(' | ')).toBe(PD_OUTCOMES.length);
    expect(new Set(PD_OUTCOMES.map((o) => OUTCOME_SHORT_CUE[o])).size).toBe(PD_OUTCOMES.length);
  });

  it.each([1, 3])('every short status shape but Succeeded is cut by the surface, and the cuts read at 3:1 against its fill, at %i px', (h) => {
    for (const o of PD_OUTCOMES.filter((x) => x !== 'succeeded')) {
      const d = drawn(o, h);
      expect(d.cut, `${o} has cuts`).toBeDefined();
      expect(contrast(parseColor(d.fill), parseColor(d.cut!)), `${o}: ${d.fill} against ${d.cut}`).toBeGreaterThanOrEqual(3);
    }
  });

  it('round 9, P1-1: no short status is drawn solid in Succeeded\'s fill', () => {
    const succeeded = outcomeItemStyle('succeeded', tokens).color;
    for (const o of PD_OUTCOMES.filter((x) => x !== 'succeeded')) for (const h of [0.5, 1, 2, 3, 4]) expect(drawn(o, h).cue, `${o} at ${h}`).not.toBe('solid');
    // A row of cuts at its rhythm: Failed's wide cuts are longer than Cancelled's sparse cuts, and Unknown's fine cuts finer than both.
    expect(SHORT_RHYTHM.wide.fill).toBeGreaterThan(SHORT_RHYTHM.sparse.fill);
    expect(SHORT_RHYTHM.fine.fill).toBeLessThan(SHORT_RHYTHM.sparse.fill);
    expect(succeeded).toBe(tokens.neutralBar);
  });
});

describe('reduced motion', () => {
  const reduced = rules.get(':root[data-motion=reduce]');
  const ms = (v: string | undefined, all: Vars): number => {
    const ref = /^var\((--[\w-]+)\)$/.exec(v ?? '');
    return Number.parseFloat((ref ? all[ref[1] as string] : v) ?? 'NaN');
  };

  it('every duration is at most 100 ms (fades only) and translation is off', () => {
    const all = { ...rules.get(':root'), ...reduced };
    for (const name of ['--pd-duration-micro', '--pd-duration', '--pd-duration-large']) expect(ms(all[name], all), name).toBeLessThanOrEqual(100);
    expect(all['--pd-motion-scale']).toBe('0');
  });

  it('full motion by default', () => {
    expect(rules.get(':root')?.['--pd-motion-scale']).toBe('1');
    expect(Number.parseFloat(rules.get(':root')?.['--pd-duration-large'] ?? '')).toBeGreaterThan(100);
  });

  it('follows the OS setting unless the app chose full motion', () => {
    expect(rules.get('@media (prefers-reduced-motion: reduce) | :root:not([data-motion=full])')).toEqual(reduced);
  });
});

describe('density and structure', () => {
  it.each([
    ['comfortable', '36px', '20px'],
    ['compact', '24px', '12px'],
  ])('%s sets row height %s and card padding %s', (name, row, pad) => {
    const r = rules.get(`:root[data-density=${name}]`);
    expect(r?.['--pd-row-height']).toBe(row);
    expect(r?.['--pd-card-padding']).toBe(pad);
  });

  it('standard is the default (32 / 16)', () => {
    expect(rules.get(':root')?.['--pd-row-height']).toBe('32px');
    expect(rules.get(':root')?.['--pd-card-padding']).toBe('16px');
  });

  it('hit targets are at least 24 px', () => {
    expect(rules.get(':root')?.['--pd-hit-min']).toBe('24px');
  });
});

describe('widget frame (ADR 0035)', () => {
  const src = (f: string): string => readFileSync(new URL(`../../projects/paddock-ui/widgets/src/${f}`, import.meta.url), 'utf8');

  it('is outlined with the strong border colour in high contrast, by the OS preference and by the app setting', () => {
    for (const f of ['frame.ts', 'area.ts']) {
      const text = src(f);
      expect(text, f).toMatch(/@media \(prefers-contrast: more\) \{ :root:not\(\[data-contrast='off'\]\)[^}]*outline: 1px solid var\(--pd-border-strong\)/);
      expect(text, f).toMatch(/:root\[data-contrast='more'\][^}]*outline: 1px solid var\(--pd-border-strong\)/);
    }
  });

  it('keeps one geometry at every density: no row-height or card-padding token, the popup is 8 / 12 px by design', () => {
    for (const f of ['frame.ts', 'area.ts']) expect(src(f), f).not.toMatch(/--pd-(row-height|card-padding)/);
    expect(src('frame.ts')).toContain('padding: var(--pd-space-2) var(--pd-space-3)');
  });
});

// The count ramp (--pd-count-1 to -5, fewest to most): five legend steps drawn as country fills on Dyno's connections map, where
// neighbouring countries are often neighbouring steps. Lightness carries the order (it survives every colour-vision deficiency):
// neighbours are CIEDE2000 >= 10 apart and at least 1.3:1 in luminance (1.4:1 for the last pair, the darkest or lightest end) in
// normal vision and under protanopia, deuteranopia and tritanopia, and L* >= 10 apart, rising with the count in dark and falling
// in light, with the dark end at L* >= 12 so it never reads as text. Step 1 is 3:1 on the page in normal vision only (WCAG 1.4.11), and
// every step stays clear of the warning colour of the hatched "flagged" marker (the hatch and the flag glyph carry it too). The
// map's markers are the text colour with a page-colour halo, outside the ramp: CIEDE2000 >= 15 in normal vision; fill or halo 3:1
// in every vision.
const COUNT_MIN_DE00 = 10;
const COUNT_MIN_DL = 10;
const COUNT_MIN_RATIO = 1.3;
const COUNT_MIN_RATIO_END = 1.4;
const COUNT_MIN_END_L = 12;
const COUNT_MIN_DE00_WARNING = 7;
const COUNT_MIN_DE00_MARKER = 15;
const RAMPED = ACCENTS.filter((a) => resolve(rules, 'dark', a)['--pd-count-1'] !== undefined);

describe('count ramp', () => {
  it('Dyno defines one (its connections map uses it)', () => {
    expect(RAMPED).toContain('dyno');
  });
});

describe.each(SCHEMES.flatMap((s) => RAMPED.map((a) => [s, a] as const)))('count ramp, %s, %s', (scheme, accent) => {
  const v = resolve(rules, scheme, accent);
  const ramp = [1, 2, 3, 4, 5].map((i) => col(v, `--pd-count-${i}`));
  const L = (c: Rgba): number => lab(c)[0];

  it.each(['normal', ...CVDS] as const)(`neighbouring steps are CIEDE2000 >= ${COUNT_MIN_DE00} apart, %s`, (kind) => {
    const see = (c: Rgba): Rgba => (kind === 'normal' ? c : simulate(c, kind));
    for (let i = 0; i + 1 < ramp.length; i++) {
      expect(deltaE2000(see(ramp[i] as Rgba), see(ramp[i + 1] as Rgba)), `step ${i + 1} vs ${i + 2}`).toBeGreaterThanOrEqual(COUNT_MIN_DE00);
    }
  });

  it(`lightness orders the steps: L* >= ${COUNT_MIN_DL} per step, lighter with the count in dark, darker in light`, () => {
    for (let i = 0; i + 1 < ramp.length; i++) {
      const step = (L(ramp[i + 1] as Rgba) - L(ramp[i] as Rgba)) * (scheme === 'dark' ? 1 : -1);
      expect(step, `step ${i + 1} to ${i + 2}`).toBeGreaterThanOrEqual(COUNT_MIN_DL);
    }
  });

  it.each(['normal', ...CVDS] as const)(`neighbouring steps are ${COUNT_MIN_RATIO}:1 apart in luminance (the last pair ${COUNT_MIN_RATIO_END}:1), %s`, (kind) => {
    const see = (c: Rgba): Rgba => (kind === 'normal' ? c : simulate(c, kind));
    for (let i = 0; i + 1 < ramp.length; i++) {
      const min = i + 2 === ramp.length ? COUNT_MIN_RATIO_END : COUNT_MIN_RATIO;
      expect(contrast(see(ramp[i] as Rgba), see(ramp[i + 1] as Rgba)), `step ${i + 1} vs ${i + 2}`).toBeGreaterThanOrEqual(min);
    }
  });

  it(`the darkest step is L* >= ${COUNT_MIN_END_L} (it never reads as black ink)`, () => {
    expect(Math.min(...ramp.map(L))).toBeGreaterThanOrEqual(COUNT_MIN_END_L);
  });

  it(`the marker (the text colour) is CIEDE2000 >= ${COUNT_MIN_DE00_MARKER} from every step, normal vision`, () => {
    for (const [i, c] of ramp.entries()) expect(deltaE2000(c, col(v, '--pd-text')), `step ${i + 1}`).toBeGreaterThanOrEqual(COUNT_MIN_DE00_MARKER);
  });

  it.each(['normal', ...CVDS] as const)('the marker\'s fill (the text colour) or its halo (the page colour) is 3:1 against every step, %s', (kind) => {
    const see = (c: Rgba): Rgba => (kind === 'normal' ? c : simulate(c, kind));
    for (const [i, c] of ramp.entries()) {
      const best = Math.max(contrast(see(col(v, '--pd-text')), see(c)), contrast(see(col(v, '--pd-bg')), see(c)));
      expect(best, `step ${i + 1}`).toBeGreaterThanOrEqual(3);
    }
  });

  it('every step is 3:1 against the page (the map\'s sea), normal vision', () => {
    for (const [i, c] of ramp.entries()) expect(contrast(c, col(v, '--pd-bg')), `step ${i + 1}`).toBeGreaterThanOrEqual(3);
  });

  it.each(['normal', ...CVDS] as const)(`every step is CIEDE2000 >= ${COUNT_MIN_DE00_WARNING} from the warning colour (the flagged hatch), %s`, (kind) => {
    const see = (c: Rgba): Rgba => (kind === 'normal' ? c : simulate(c, kind));
    for (const [i, c] of ramp.entries()) expect(deltaE2000(see(c), see(col(v, '--pd-warning'))), `step ${i + 1}`).toBeGreaterThanOrEqual(COUNT_MIN_DE00_WARNING);
  });
});

/**
 * Chart marks on the surfaces an app really draws its charts on, in the colours it really draws them with. A token validated only on the
 * shared surfaces failed on Pitcrew's dark card (2.975:1), and colours an app keeps itself (Dyno's and Pitwall's token tables, Pitcrew's
 * --chart-muted, Spotter's muted line) were never measured: every app that draws charts is declared here, once, with what it draws, and
 * its marks are measured on its surfaces in every scheme (and theme). The completeness test below fails when an app that draws charts is
 * not on this list.
 */
const REPO = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
const MIN_MARK_CONTRAST = 3;
/** Marks the apps draw with: the palette, the neutral bar and its alt tone, and the status colours. */
const SHARED_MARKS = ['--pd-chart-neutral-bar', '--pd-chart-neutral-bar-alt', '--pd-danger', '--pd-success', '--pd-warning', '--pd-info', ...[1, 2, 3, 4, 5, 6, 7, 8].map((i) => `--pd-chart-${i}`)];
/** The surfaces a chart is drawn on: the card (surface-1) and its second surface (Debrief's measured list is beside `CHART_SURFACE_TOKEN`). */
const CHART_SURFACES = ['--pd-surface-1', '--pd-surface-2'];
const MIN_LABEL_CONTRAST = 4.5;
const MIN_PAIR_GAP = 1.3;
const MIN_CVD_DELTA_E = 20;
/** The visions a neighbour pair must hold in: normal and the three dichromacies. */
const VISIONS: ('normal' | Cvd)[] = ['normal', 'deuteranopia', 'protanopia', 'tritanopia'];

/** How a cue reads the colours of a case: a token through the app's aliases, then its tokens, then the shared palette. */
type Getter = (name: string) => string | undefined;

/**
 * A cue that is not colour (a hatch, a casing), which a pair below may rest on instead of a luminance gap. It counts only when it is
 * drawn: its colour, read from the code that draws it, is measured against every colour it borders where it is drawn (3:1).
 */
interface Cue {
  id: string;
  /** The colour the cue is drawn in, in this case. */
  colour: (get: Getter) => string | undefined;
  /** The marks the cue is drawn on or beside: it must be 3:1 against each. */
  borders: string[];
}

/** What an app declares about its chart marks, measured together on every one of its surfaces. */
interface AppMarks {
  /** Marks drawn as solid fills or lines: 3:1 on the chart surfaces. Names resolve through the app's aliases, then its tokens, then the shared palette. */
  marks: string[];
  /** Marks whose fill may be under 3:1 because each is outlined: the outline colour is measured instead (3:1 on the surface it borders), and the fill still has to differ from its neighbours. */
  outlined?: { marks: string[]; outline: string };
  /** Marks that carry label text: the ink the app picks for each must be 4.5:1 on it. */
  labelled?: { marks: string[]; ink: (fill: string) => string };
  /** The cues that are not colour, each measured where it is drawn (see `Cue`). */
  cues?: Cue[];
  /** Marks that touch (stacked, or side by side): a luminance gap of `gap` (1.3:1 when absent) or more, or a measured `cue`. */
  pairs: { a: string; b: string; cue?: string; gap?: number }[];
  /**
   * Marks that sit next to each other and must stay apart in every vision: under each (normal and the three dichromacies), a delta-E
   * 2000 of 20 or more, or a luminance step of `gap` (1.3:1 when absent) taken on the colours as that vision sees them; or a
   * measured `cue`.
   */
  cvdPairs?: { a: string; b: string; cue?: string; gap?: number }[];
  /** Marks that must recede: `quiet`'s contrast on each chart surface, times `gap` (1.3 when absent), is at most `loud`'s. */
  hierarchy?: { quiet: string; loud: string; gap?: number }[];
}

interface AppSurfaces {
  app: (typeof ACCENTS)[number];
  /** The stylesheet that declares the app's `--pd-*` aliases (none for an app whose chart colours are a TypeScript token table). */
  aliasFile?: string;
  /** Whether the app also loads the shared token file (tokens.css): marks it does not alias then come from the shared palette. */
  loadsShared: boolean;
  /** `minMark`: a stricter floor for the marks of a case (the high contrast theme promises 4.5:1 for marks). */
  cases(): { name: string; scheme: Scheme; tokens: Vars; minMark?: number }[];
  chart: AppMarks;
}

const sassVars = (file: string, selector: string): Vars => cssRules(compile(join(REPO, file), { style: 'expanded', quietDeps: true, loadPaths: [join(REPO, 'node_modules')] }).css).get(selector) ?? {};

/** The alias declarations (`--pd-*`) of a stylesheet, from every rule that has them. */
function aliasesOf(file: string): Vars {
  const out: Vars = {};
  for (const vars of cssRules(compile(join(REPO, file), { style: 'expanded', quietDeps: true, loadPaths: [join(REPO, 'node_modules')] }).css).values()) {
    for (const [name, value] of Object.entries(vars)) if (name.startsWith('--pd-')) out[name] = value;
  }
  return out;
}

/** Debrief's Other hatch: the stripes are the chart surface token both renderers read (`CHART_SURFACE_TOKEN`), 2 px in 5. */
const OTHER_HATCH_INK = `--${CHART_SURFACE_TOKEN}`;
/** The problem levels: every quiet mark stays below each of them. */
/** The token a level chart fills a level with (`HIST_VARS`, which every level chart draws with). */
const levelFill = (level: (typeof LEVEL_STACK)[number]): string => /^var\((--[\w-]+)\)$/.exec(HIST_VARS[level])?.[1] ?? HIST_VARS[level];
/** Every pair of neighbours in the one stack order of Debrief's level charts (`LEVEL_STACK`), generated, never listed by hand. */
const LEVEL_NEIGHBOURS = LEVEL_STACK.slice(1).map((level, i) => ({ a: levelFill(LEVEL_STACK[i]!), b: levelFill(level), problems: !OUTLINED_LEVELS.has(level) && !OUTLINED_LEVELS.has(LEVEL_STACK[i]!) }));
/** Problem levels that touch in the stack keep a wider luminance step than the family's 1.3:1, so each reads apart at a glance in every vision. */
const MIN_PROBLEM_GAP = 1.5;
const PROBLEM_LEVELS = LEVEL_STACK.filter((l) => !OUTLINED_LEVELS.has(l)).map(levelFill);
/** The quiet levels' chart fills. */
const QUIET_FILLS = LEVEL_STACK.filter((l) => OUTLINED_LEVELS.has(l)).map(levelFill);

/** The token each outcome style names, when `outcomeItemStyle` is handed the token names as its colours (the accessor says what it draws). */
const OUTCOME_TOKENS: PdOutcomeColors = { neutralBar: '--pd-chart-neutral-bar', neutralBarAlt: '--pd-chart-neutral-bar-alt', danger: '--pd-danger', surface1: '--pd-surface-1' };
/** Every pair of outcomes (a chart may stack them in any order), generated from `PD_OUTCOMES`; a pair with the Failed hatch rests on it. */
const OUTCOME_PAIRS = PD_OUTCOMES.flatMap((x, i) =>
  PD_OUTCOMES.slice(i + 1).map((y) => {
    const [sx, sy] = [outcomeItemStyle(x, OUTCOME_TOKENS), outcomeItemStyle(y, OUTCOME_TOKENS)];
    return { a: sx.color, b: sy.color, ...(sx.decal || sy.decal ? { cue: 'failed-hatch' } : {}) };
  }),
);
const SERIES = ['--s1', '--s2', '--s3', '--s4'];
/** Other's fill may be at most this much louder than the quietest named series (its contrast on the surface, as a factor). */
const OTHER_NO_LOUDER_THAN = 1.05;

/** A TypeScript token table's colours as the variables the checks read: the card is both chart surfaces. */
const table = (card: string, colours: Record<string, string>): Vars => ({ '--pd-surface-1': card, '--pd-surface-2': card, ...colours });
const slots = (palette: readonly string[]): Record<string, string> => Object.fromEntries(palette.map((c, i) => [`--chart-${i + 1}`, c]));
const SLOTS = [1, 2, 3, 4, 5, 6, 7, 8].map((i) => `--chart-${i}`);

const APPS: AppSurfaces[] = [
  {
    app: 'pitcrew',
    aliasFile: 'apps/pitcrew/app/src/styles/_tokens.scss',
    loadsShared: true,
    cases: () => [
      { name: 'light', scheme: 'light', tokens: sassVars('apps/pitcrew/app/src/styles/_tokens.scss', ':root') },
      { name: 'dark', scheme: 'dark', tokens: sassVars('apps/pitcrew/app/src/styles/_tokens.scss', ':root[data-theme=dark]') },
    ],
    chart: {
      marks: SHARED_MARKS,
      // The rest of the machine is a pale --chart-muted fill under a 3:1 line in the neutral bar colour: its edge is the mark.
      outlined: { marks: ['--chart-muted'], outline: '--pd-chart-neutral-bar' },
      cues: [
        {
          id: 'failed-hatch',
          // The stripes of the Failed hatch as the shared outcome style draws them (failedDecal: the chart surface colour) on the danger fill.
          colour: (get) => {
            const [danger, surface1] = [get('--pd-danger'), get('--pd-surface-1')];
            if (!danger || !surface1) return undefined;
            return (outcomeItemStyle('failed', { neutralBar: '', neutralBarAlt: '', danger, surface1 }).decal as { color?: string } | undefined)?.color;
          },
          borders: ['--pd-danger'],
        },
      ],
      // The outcome stacks: every pair of outcomes, from the shared outcome style.
      pairs: OUTCOME_PAIRS,
      cvdPairs: OUTCOME_PAIRS,
    },
  },
  {
    app: 'debrief',
    aliasFile: 'apps/debrief/app/src/styles.scss',
    loadsShared: false,
    cases: () =>
      BUILT_IN_THEMES.flatMap((theme) =>
        (['light', 'dark'] as const).map((scheme) => ({ name: `${theme.id} ${scheme}`, scheme, minMark: theme.id === 'contrast' ? 4.5 : undefined, tokens: Object.fromEntries(Object.entries(resolveTokens(theme, scheme, 'comfortable')).map(([k, v]) => [`--${k}`, v])) })),
      ),
    chart: {
      // What Debrief draws as solid marks: the four series and Other, the problem levels, the quiet levels' outline, and the status colours its aliases name.
      marks: ['--pd-chart-neutral-bar', '--pd-danger', '--pd-success', '--pd-warning', '--pd-info', '--pd-chart-1', '--pd-chart-2', '--pd-chart-3', '--pd-chart-4', '--s-other', ...PROBLEM_LEVELS],
      // The quiet levels keep their pale fills and are drawn with a 1 px outline (a box, or a stack-top line on thin bars) in their own token.
      outlined: { marks: QUIET_FILLS, outline: '--hist-quiet-edge' },
      // Flame labels: the better of black and white (the glyph model's rule, which the flame uses) on every fill.
      labelled: { marks: [...SERIES, '--s-other', '--lvl-error'], ink: (fill) => glyphInk(fill) },
      cues: [{ id: 'other-hatch', colour: (get) => get(OTHER_HATCH_INK), borders: ['--s-other'] }],
      pairs: [
        // The level stack: every pair of neighbours in its one order, the problem levels with the wider step.
        ...LEVEL_NEIGHBOURS.map(({ a, b, problems }) => ({ a, b, ...(problems ? { gap: MIN_PROBLEM_GAP } : {}) })),
        // Other sits on the last named series; the hatch tells it from every series (a neutral 3:1 cannot keep a luminance gap from all four).
        ...SERIES.map((a) => ({ a, b: '--s-other', cue: 'other-hatch' })),
      ],
      // Problem levels keep their wider step in every vision, so Warning, Error and Fatal never merge for anyone.
      cvdPairs: [...LEVEL_NEIGHBOURS.map(({ a, b, problems }) => ({ a, b, ...(problems ? { gap: MIN_PROBLEM_GAP } : {}) })), ...SERIES.map((a) => ({ a, b: '--s-other', cue: 'other-hatch' }))],
      hierarchy: [
        // Problems stand out: every quiet fill stays well below every problem level, and the quiet outline is never louder than one.
        ...QUIET_FILLS.flatMap((quiet) => PROBLEM_LEVELS.map((loud) => ({ quiet, loud }))),
        ...PROBLEM_LEVELS.map((loud) => ({ quiet: '--hist-quiet-edge', loud, gap: 1 })),
        // Named series stay dominant: Other's fill is the quietest mark, at most 5% over the quietest series (light series 3 sits at
        // 3.06:1 on precision's second surface, where Other needs 3:1). Its hatch makes it quieter still; its mean is not measured, as a
        // hatch's contrast reads louder than its mean.
        ...SERIES.map((loud) => ({ quiet: '--s-other', loud, gap: 1 / OTHER_NO_LOUDER_THAN })),
      ],
    },
  },
  {
    // Dyno keeps its chart colours in a token table (shared/tokens.ts) and draws on its card (surface 2).
    app: 'dyno',
    loadsShared: false,
    cases: () =>
      (['light', 'dark'] as const).map((scheme) => {
        const t = scheme === 'light' ? DYNO_LIGHT : DYNO_DARK;
        return { name: scheme, scheme, tokens: table(t.surface2, { ...slots(t.chart), '--chart-neutral': t.chartNeutral, '--accent': t.accent, '--warn': t.warn, '--bad': t.bad }) };
      }),
    chart: { marks: [...SLOTS, '--chart-neutral', '--accent', '--warn', '--bad'], pairs: [] },
  },
  {
    // Pitwall keeps its chart colours in a token table (shared/theme-tokens.ts) and draws on its card.
    app: 'pitwall',
    loadsShared: false,
    cases: () =>
      (['light', 'dark'] as const).map((scheme) => {
        const t = PITWALL_TOKENS[scheme];
        return { name: scheme, scheme, tokens: table(t.surface, { ...slots(t.series), '--accent': t.accent, '--bad': t.bad, '--neutral-bar': t.neutralBar }) };
      }),
    // The usage chart stacks Errors on Successful as outcomes: the danger colour, hatched in the card colour, on the neutral bar.
    chart: {
      marks: [...SLOTS, '--accent', '--bad', '--neutral-bar'],
      cues: [
        {
          id: 'failed-hatch',
          colour: (get) => {
            const [danger, surface1] = [get('--bad'), get('--pd-surface-1')];
            if (!danger || !surface1) return undefined;
            return (outcomeItemStyle('failed', { neutralBar: '', neutralBarAlt: '', danger, surface1 }).decal as { color?: string } | undefined)?.color;
          },
          borders: ['--bad'],
        },
      ],
      pairs: [{ a: '--neutral-bar', b: '--bad', cue: 'failed-hatch' }],
      cvdPairs: [{ a: '--neutral-bar', b: '--bad', cue: 'failed-hatch' }],
    },
  },
  {
    // Spotter draws with the shared tokens on the shared surfaces, and its downloads line in the muted text colour.
    app: 'spotter',
    loadsShared: true,
    cases: () => (['light', 'dark'] as const).map((scheme) => ({ name: scheme, scheme, tokens: {} })),
    chart: {
      marks: [...SHARED_MARKS, '--pd-text-muted'],
      cues: [
        {
          id: 'failed-hatch',
          colour: (get) => {
            const [danger, surface1] = [get('--pd-danger'), get('--pd-surface-1')];
            if (!danger || !surface1) return undefined;
            return (outcomeItemStyle('failed', { neutralBar: '', neutralBarAlt: '', danger, surface1 }).decal as { color?: string } | undefined)?.color;
          },
          borders: ['--pd-danger'],
        },
      ],
      pairs: OUTCOME_PAIRS,
      cvdPairs: OUTCOME_PAIRS,
    },
  },
];

/** `var(--x)` resolved through `tokens` (to a colour), or the value itself. */
function resolveAlias(value: string, tokens: Vars, shared: Vars | null, depth = 0): string | undefined {
  const m = /^var\((--[\w-]+)\)$/.exec(value.trim());
  if (!m) return value.trim();
  const next = tokens[m[1]!] ?? shared?.[m[1]!];
  return next === undefined || depth > 5 ? undefined : resolveAlias(next, tokens, shared, depth + 1);
}

describe.each(APPS)('chart marks on the surfaces $app draws on', (appDef) => {
  const aliases = appDef.aliasFile ? aliasesOf(appDef.aliasFile) : {};
  const { chart } = appDef;
  const measuredIn = (tokens: Vars, shared: Vars | null) => (name: string): string | undefined =>
    aliases[name] !== undefined ? resolveAlias(aliases[name]!, tokens, shared) : tokens[name] !== undefined ? resolveAlias(tokens[name]!, tokens, shared) : shared?.[name];

  it.each(appDef.cases())(`$name: marks are ${MIN_MARK_CONTRAST}:1 on the chart surfaces (4.5:1 in the high contrast theme), outlines too`, ({ scheme, tokens, minMark }) => {
    const get = measuredIn(tokens, appDef.loadsShared ? resolve(rules, scheme, appDef.app) : null);
    const failing: string[] = [];
    let measured = 0;
    for (const surfaceName of CHART_SURFACES) {
      const surface = get(surfaceName);
      if (!surface) throw new Error(`${appDef.app}: ${surfaceName} resolves to nothing (declare it in ${appDef.aliasFile ?? 'its token table'})`);
      const names = [...chart.marks, ...(chart.outlined ? [chart.outlined.outline] : [])];
      for (const mark of names) {
        const colour = get(mark);
        if (!colour) continue; // not drawn by this app (Debrief has no alt neutral: its charts do not draw outcome series)
        measured += 1;
        const r = contrast(parseColor(colour), parseColor(surface));
        if (r < (minMark ?? MIN_MARK_CONTRAST)) failing.push(`${mark} ${colour} on ${surfaceName} ${surface}: ${r.toFixed(2)}`);
      }
    }
    expect(measured, 'no mark was measured').toBeGreaterThan(0);
    expect(failing).toEqual([]);
  });

  it.each(appDef.cases())(`$name: the label ink is ${MIN_LABEL_CONTRAST}:1 on every filled mark that carries a label`, ({ scheme, tokens }) => {
    if (!chart.labelled) return;
    const get = measuredIn(tokens, appDef.loadsShared ? resolve(rules, scheme, appDef.app) : null);
    const failing: string[] = [];
    for (const mark of chart.labelled.marks) {
      const fill = get(mark);
      if (!fill) throw new Error(`${appDef.app}: labelled mark ${mark} resolves to nothing`);
      const ink = chart.labelled.ink(fill);
      const r = contrast(parseColor(ink), parseColor(fill));
      if (r < MIN_LABEL_CONTRAST) failing.push(`${ink} on ${mark} ${fill}: ${r.toFixed(2)}`);
    }
    expect(failing).toEqual([]);
  });

  /** The cue's contrast against the least distinct colour it borders in this case, or null when the cue or a border resolves to nothing. */
  const cueContrast = (cue: Cue, get: Getter): number | null => {
    const ink = cue.colour(get);
    const borders = cue.borders.map(get);
    if (!ink || borders.some((b) => !b)) return null;
    return Math.min(...borders.map((b) => contrast(parseColor(ink), parseColor(b!))));
  };
  const cueById = (id: string): Cue => {
    const cue = chart.cues?.find((c) => c.id === id);
    if (!cue) throw new Error(`${appDef.app}: a pair rests on cue ${id}, which is not declared`);
    return cue;
  };

  it.each(appDef.cases())(`$name: every cue a pair rests on is ${MIN_MARK_CONTRAST}:1 against what it borders, where it is drawn`, ({ scheme, tokens }) => {
    const get = measuredIn(tokens, appDef.loadsShared ? resolve(rules, scheme, appDef.app) : null);
    const failing: string[] = [];
    for (const cue of chart.cues ?? []) {
      const r = cueContrast(cue, get);
      if (r === null) throw new Error(`${appDef.app}: cue ${cue.id} or what it borders resolves to nothing: not measured`);
      if (r < MIN_MARK_CONTRAST) failing.push(`${cue.id} ${cue.colour(get)} against ${cue.borders.join(', ')}: ${r.toFixed(2)}`);
    }
    expect(failing).toEqual([]);
  });

  it.each(appDef.cases())(`$name: marks that touch differ by ${MIN_PAIR_GAP}:1 in luminance (problem levels ${MIN_PROBLEM_GAP}:1), or by a measured cue`, ({ scheme, tokens }) => {
    const get = measuredIn(tokens, appDef.loadsShared ? resolve(rules, scheme, appDef.app) : null);
    const failing: string[] = [];
    for (const { a, b, cue, gap = MIN_PAIR_GAP } of chart.pairs) {
      const [x, y] = [get(a), get(b)];
      if (!x || !y) throw new Error(`${appDef.app}: pair ${a} / ${b} resolves to nothing: not measured`);
      const r = contrast(parseColor(x), parseColor(y));
      if (r >= gap) continue;
      const c = cue === undefined ? undefined : cueById(cue);
      const held = c !== undefined && (cueContrast(c, get) ?? 0) >= MIN_MARK_CONTRAST;
      if (!held) failing.push(`${a} ${x} against ${b} ${y}: ${r.toFixed(2)} (needs ${gap})${cue ? `, and cue ${cue} is under ${MIN_MARK_CONTRAST}:1` : ''}`);
    }
    expect(failing).toEqual([]);
  });

  it.each(appDef.cases())(`$name: neighbours stay apart in every vision (${MIN_CVD_DELTA_E} delta-E, or a luminance step on the simulated colours), or by a measured cue`, ({ scheme, tokens }) => {
    const get = measuredIn(tokens, appDef.loadsShared ? resolve(rules, scheme, appDef.app) : null);
    const failing: string[] = [];
    for (const { a, b, cue, gap = MIN_PAIR_GAP } of chart.cvdPairs ?? []) {
      const [x, y] = [get(a), get(b)];
      if (!x || !y) throw new Error(`${appDef.app}: pair ${a} / ${b} resolves to nothing: not measured`);
      const [cx, cy] = [parseColor(x), parseColor(y)];
      // Each vision on its own: the pair holds there by a delta-E of 20 or by a luminance step of 1.3:1, both measured on the colours as
      // that vision sees them (a step taken on the unsimulated colours let Warning and Error pass at 1.28:1 under protanopia).
      const lost = VISIONS.flatMap((k) => {
        const [sx, sy] = k === 'normal' ? [cx, cy] : [simulate(cx, k), simulate(cy, k)];
        const [d, r] = [deltaE2000(sx, sy), contrast(sx, sy)];
        return d >= MIN_CVD_DELTA_E || r >= gap ? [] : [`${k}: delta-E ${d.toFixed(1)}, luminance ${r.toFixed(2)} (needs ${gap})`];
      });
      if (lost.length === 0) continue;
      const c = cue === undefined ? undefined : cueById(cue);
      // A hatch is luminance against its fill, so it survives every deficiency as measured (3:1).
      const held = c !== undefined && (cueContrast(c, get) ?? 0) >= MIN_MARK_CONTRAST;
      if (!held) failing.push(`${a} ${x} against ${b} ${y}: ${lost.join('; ')}`);
    }
    expect(failing).toEqual([]);
  });

  it.each(appDef.cases())('$name: a quiet mark stays below its loud neighbour on every chart surface (the hierarchy)', ({ scheme, tokens }) => {
    const get = measuredIn(tokens, appDef.loadsShared ? resolve(rules, scheme, appDef.app) : null);
    const failing: string[] = [];
    let measured = 0;
    for (const surfaceName of CHART_SURFACES) {
      const surface = parseColor(get(surfaceName) ?? '');
      for (const { quiet, loud, gap = MIN_PAIR_GAP } of chart.hierarchy ?? []) {
        const [q, l] = [get(quiet), get(loud)];
        if (!q || !l) continue;
        measured += 1;
        const [rq, rl] = [contrast(parseColor(q), surface), contrast(parseColor(l), surface)];
        if (rq * gap > rl) failing.push(`${quiet} (${rq.toFixed(2)}) is not ${gap.toFixed(2)}x below ${loud} (${rl.toFixed(2)}) on ${surfaceName}`);
      }
    }
    if (chart.hierarchy?.length) expect(measured, 'no hierarchy entry was measured').toBeGreaterThan(0);
    expect(failing).toEqual([]);
  });
});

describe('Debrief draws Other\'s hatch in the colour its cue is measured in', () => {
  it('the ECharts decal is OTHER_HATCH in the colour it is given (the chart surface), and the surface is a chart surface', () => {
    expect(otherDecal('#123456')).toMatchObject({ color: '#123456', dashArrayY: [OTHER_HATCH.stripePx, OTHER_HATCH.gapPx], rotation: OTHER_HATCH.angle });
    // The pd-chart aliases name bg-1 and bg-2 as the chart surfaces; the hatch's ink is the first.
    expect(aliasesOf('apps/debrief/app/src/styles.scss')['--pd-surface-1']).toBe(`var(${OTHER_HATCH_INK})`);
  });
});

describe('every app that draws charts is on the list', () => {
  const walk = (dir: string): string[] =>
    readdirSync(dir, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? (e.name === 'node_modules' ? [] : walk(join(dir, e.name))) : [join(dir, e.name)]));
  const appDirs = readdirSync(join(REPO, 'apps'))
    .map((a) => ({ app: a, src: join(REPO, 'apps', a, 'app', 'src') }))
    .filter((a) => existsSync(a.src) && statSync(a.src).isDirectory());
  // Keyed on drawing charts, not on owning a surface token: colours an app keeps itself were missed while the list asked for a surface.
  const drawsCharts = (src: string): boolean => walk(src).some((f) => /\.(html|ts)$/.test(f) && !/\.spec\.ts$/.test(f) && /<pd-chart\b/.test(readFileSync(f, 'utf8')));

  it('lists every app with pd-chart charts, and none without', () => {
    const needed = appDirs.filter((a) => drawsCharts(a.src)).map((a) => a.app).sort();
    expect(needed.length, 'the walk found the chart apps').toBeGreaterThan(0);
    expect(APPS.map((a) => a.app).sort()).toEqual(needed);
  });
});

/**
 * Every place Debrief draws or reads the neutral Other colour (`--s-other`), and the cue each gives it. The pairs above rest on the
 * hatch (`other-hatch`, measured against the fill it is drawn on), so a new use must be named here, with its cue, before it can land.
 * File paths are relative to `apps/debrief/app/src/`.
 */
const OTHER_RENDERERS: Record<string, string> = {
  'app/theme/theme-tokens.ts': 'the token list: defines --s-other, draws nothing',
  'app/metrics/chart-theme.ts': 'reads the token for the chart option builders below, draws nothing',
  'app/metrics/chart-option.ts': 'ECharts bars: the surface-coloured hatch (otherDecal) and an edge in its own fill; lines: 1 px, unlabelled, under the named lines, which get a surface halo',
  'app/shared/colors.ts': 'OTHER_VAR, and OTHER_HATCH / otherDecal: the hatch every renderer of Other draws',
  'app/profiling/flame/flame-colors.ts': 'flame: frames of unknown kind or without a module slot (isOtherFrame), and the hatched legend key (hatchedKey)',
  'app/profiling/flame/flame-chart.ts': 'flame: Other frames get the surface-coloured hatch (drawFlame), their legend key the same hatch (hatchedKey)',
  'app/tools/monitor/monitor-live-charts.ts': 'legend key of a monitor line without a palette slot: thin like the drawn Other line, every entry named in words beside the key',
  'app/profile/extractor-editor.ts': 'a 28% tint behind a capture name that is already text: no mark',
  'styles.scss': 'the --pd-chart-neutral-bar alias of the shared chart: Debrief draws no outcome bars, so it paints nothing today',
};

describe('every use of Debrief Other (--s-other) is named, with its second cue', () => {
  const walk = (dir: string): string[] =>
    readdirSync(dir, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? (e.name === 'node_modules' ? [] : walk(join(dir, e.name))) : [join(dir, e.name)]));
  const SRC = join(REPO, 'apps', 'debrief', 'app', 'src');
  const THEMES = join('app', 'theme', 'themes') + '/';
  // The token itself, its one alias constant, and the resolved field (`t.other`, `p.other`, `palette().other`) the builders read.
  const USE = /--s-other|'s-other'|\bOTHER_VAR\b|(?<![\w.])(?:t|p)\.other\b|palette\(\)\.other\b/;

  it('lists exactly the files that name the token or read its resolved field', () => {
    const used = walk(SRC)
      .filter((f) => /\.(ts|scss|html)$/.test(f) && !/\.spec\.ts$/.test(f))
      .map((f) => f.slice(SRC.length + 1).split('\\').join('/'))
      .filter((f) => !f.startsWith(THEMES) && USE.test(readFileSync(join(SRC, f), 'utf8')))
      .sort();
    expect(used).toEqual(Object.keys(OTHER_RENDERERS).sort());
  });

  it('names a cue for every use', () => {
    expect(Object.entries(OTHER_RENDERERS).filter(([, cue]) => cue.trim().length < 20)).toEqual([]);
  });
});
