import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import postcss, { type Root } from 'postcss';
import { compile } from 'sass';

/** The eight series colours `pd-chart` draws with in Pitcrew: 1 to 4 are Pitcrew's own, 5 to 8 the shared palette (user decision 246). */
const cwd = process.cwd();
const own = postcss.parse(compile(join(cwd, 'src/styles/_tokens.scss')).css);
const shared = postcss.parse(readFileSync(join(cwd, '../../../ui/dist/paddock-ui/css/tokens.css'), 'utf8'));

function decls(root: Root, selector: string): Map<string, string> {
  const found = new Map<string, string>();
  root.walkRules((rule) => {
    if (rule.selector.replace(/['"]/g, '') !== selector) return;
    rule.walkDecls((d) => void found.set(d.prop, d.value));
  });
  return found;
}

function channel(hex: string): [number, number, number] {
  const n = parseInt(hex.slice(1), 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}
const lin = (c: number) => ((c /= 255) <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
const lum = (hex: string) => {
  const [r, g, b] = channel(hex).map(lin) as [number, number, number];
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const contrast = (a: string, b: string) => (Math.max(lum(a), lum(b)) + 0.05) / (Math.min(lum(a), lum(b)) + 0.05);

const schemes = [
  { name: 'light', own: ':root', shared: ':root[data-theme=light]' },
  { name: 'dark', own: ':root[data-theme=dark]', shared: ':root[data-theme=dark]' },
] as const;

describe('Pitcrew chart series colours', () => {
  const aliases = decls(own, ':root:root:root');

  it('aliases series 1 to 4 to its own tokens and leaves 5 to 8 to the shared palette', () => {
    for (const i of [1, 2, 3, 4]) expect(aliases.get(`--pd-chart-${i}`)).toBe(`var(--chart-${i})`);
    for (const i of [5, 6, 7, 8]) expect(aliases.has(`--pd-chart-${i}`)).toBe(false);
  });

  for (const s of schemes) {
    describe(s.name, () => {
      const mine = decls(own, s.own);
      const theirs = decls(shared, s.shared);
      const colours = [1, 2, 3, 4].map((i) => mine.get(`--chart-${i}`) ?? '').concat([5, 6, 7, 8].map((i) => theirs.get(`--pd-chart-${i}`) ?? ''));

      it('has eight hex colours, no two the same', () => {
        expect(colours.every((c) => /^#[0-9a-f]{6}$/i.test(c))).toBe(true);
        expect(new Set(colours.map((c) => c.toLowerCase())).size).toBe(8);
      });

      // Slots 1 to 4 are Pitcrew's own, older colours (light 3 and 4 measure 2.8:1 and 2.2:1 on white: the user decides those); 5 to 8 are the shared, validated ones.
      it('has the shared colours 5 to 7 at 3:1 against the surface they are drawn on (WCAG 2.2 AA, 1.4.11); slot 8 is the neutral', () => {
        const surface = mine.get('--surface') ?? '';
        expect(surface).toMatch(/^#[0-9a-f]{6}$/i);
        const low = colours.map((c, i) => ({ slot: i + 1, ratio: contrast(c, surface) })).filter((x) => x.ratio < 3 && x.slot >= 5 && x.slot <= 7);
        expect(low).toEqual([]);
      });
    });
  }
});
