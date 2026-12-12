import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import postcss, { type Root } from 'postcss';
import { compile } from 'sass';
import { contrast, parseColor } from '../../../../../../../ui/test/tokens/color';

/** The eight series colours `pd-chart` draws with in Pitcrew: all of them the shared palette (user decisions 246 and 249). The contrast is measured with the helper `npm run test:tokens` uses. */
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

const schemes = [
  { name: 'light', own: ':root', shared: ':root[data-theme=light]' },
  { name: 'dark', own: ':root[data-theme=dark]', shared: ':root[data-theme=dark]' },
] as const;

describe('Pitcrew chart series colours', () => {
  const aliases = decls(own, ':root:root:root');

  it('aliases none of the eight series colours, so the shared palette supplies them', () => {
    for (let i = 1; i <= 8; i++) expect(aliases.has(`--pd-chart-${i}`)).toBe(false);
  });

  it('keeps no chart colour of its own for the series (no --chart-1 to 4)', () => {
    for (const s of schemes) for (let i = 1; i <= 4; i++) expect(decls(own, s.own).has(`--chart-${i}`)).toBe(false);
  });

  for (const s of schemes) {
    describe(s.name, () => {
      const surface = decls(own, s.own).get('--surface') ?? '';
      const theirs = decls(shared, s.shared);
      const colours = [1, 2, 3, 4, 5, 6, 7, 8].map((i) => theirs.get(`--pd-chart-${i}`) ?? '');

      it('has eight hex colours, no two the same', () => {
        expect(colours.every((c) => /^#[0-9a-f]{6}$/i.test(c))).toBe(true);
        expect(new Set(colours.map((c) => c.toLowerCase())).size).toBe(8);
      });

      it('has every colour at 3:1 against the surface it is drawn on (WCAG 2.2 AA, 1.4.11)', () => {
        expect(surface).toMatch(/^#[0-9a-f]{6}$/i);
        const low = colours.map((c, i) => ({ slot: i + 1, ratio: contrast(parseColor(c), parseColor(surface)) })).filter((x) => x.ratio < 3);
        expect(low).toEqual([]);
      });
    });
  }
});
