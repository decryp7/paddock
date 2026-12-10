// User decision 354: every window draws in the family font. A static page served beside an app (its `public/` folder, outside the
// Angular bundle) is not reached by the runtime font check, which visits chart views only (round 12 P2-4: both drag ghosts named
// system-ui, -apple-system and Segoe UI). Each such stylesheet names fonts only through --pd-font-sans or --pd-font-mono, and each page
// links the shared fonts.css that defines them and their faces.
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import postcss from 'postcss';
import { describe, expect, it } from 'vitest';

const repo = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..');
const tracked = (globs: string[]): string[] => execFileSync('git', ['ls-files', ...globs], { cwd: repo, encoding: 'utf8' }).split('\n').filter(Boolean);
const PUBLIC = ['apps/*/app/public/**', 'ui/projects/*/public/**'];
const sheets = tracked(PUBLIC).filter((f) => f.endsWith('.css'));
const pages = tracked(PUBLIC).filter((f) => f.endsWith('.html'));

/** A `font` or `font-family` value that names a family other than through the family tokens, or null. */
const GENERIC = /^(?:sans-serif|serif|monospace)$/; // not system-ui: it is the platform font the token replaces (round 12 P2-4)
const TOKEN = /var\(--pd-font-(?:sans|mono)(?:,\s*([^)]*))?\)/g;
const named = (prop: string, value: string): string | null => {
  if (prop !== 'font' && prop !== 'font-family') return null;
  if (!/var\(--pd-font-(?:sans|mono)[,)]/.test(value)) return value;
  // A fallback inside the token may only be a CSS generic family.
  for (const m of value.matchAll(TOKEN)) if (m[1] !== undefined && !GENERIC.test(m[1].trim())) return value;
  // Less the tokens, sizes and line heights (13px/1.2), weights (600) and styles: any word left is a family of its own.
  const rest = value
    .replace(TOKEN, '')
    .replace(/\b\d+(?:\.\d+)?(?:px|rem|em|%)?(?:\/\d+(?:\.\d+)?(?:px|rem|em|%)?)?/g, '')
    .replace(/\b(?:normal|bold|bolder|lighter|italic|oblique)\b/g, '');
  return /[a-z'"]/i.test(rest) ? value : null;
};

type StyleEntry = string | { input: string; bundleName?: string; inject?: boolean };
type Workspace = { projects: Record<string, { architect: { build: { options: { styles?: StyleEntry[] } } } }> };

/** The inputs of the `paddock-fonts` non-injected style bundle of the app that serves `page` (`apps/<a>/app/public/...` or `ui/projects/<p>/public/...`). */
const fontsBundles = (page: string): string[] => {
  const app = /^apps\/([^/]+)\/app\/public\//.exec(page);
  const lib = /^ui\/projects\/([^/]+)\/public\//.exec(page);
  const file = app ? `apps/${app[1]}/app/angular.json` : 'ui/angular.json';
  const ws = JSON.parse(readFileSync(join(repo, file), 'utf8')) as Workspace;
  const projects = lib ? [ws.projects[lib[1]!]] : Object.values(ws.projects);
  return projects
    .flatMap((p) => p?.architect.build.options.styles ?? [])
    .filter((s): s is Exclude<StyleEntry, string> => typeof s === 'object' && s.bundleName === 'paddock-fonts' && s.inject === false)
    .map((s) => s.input);
};

describe('static pages draw in the family font (user decision 354, round 12 P2-4)', () => {
  it('finds the static pages it judges', () => {
    // A check that sees nothing is not a pass (ER-33).
    expect(sheets.length).toBeGreaterThan(0);
    expect(pages.length).toBeGreaterThan(0);
  });

  it.each(sheets)('%s names fonts only through --pd-font-sans and --pd-font-mono', (file) => {
    const bad: string[] = [];
    postcss.parse(readFileSync(join(repo, file), 'utf8')).walkDecls((d) => {
      const v = named(d.prop, d.value);
      if (v) bad.push(`${d.prop}: ${v}`);
    });
    expect(bad).toEqual([]);
  });

  it.each(pages)('%s links the shared fonts bundle, and its app builds that bundle', (file) => {
    const html = readFileSync(join(repo, file), 'utf8');
    expect(html).toMatch(/<link rel="stylesheet" href="paddock-fonts\.css"/);
    // The bundle is fonts.css built by the app (its faces' url()s rewritten to the app's media), emitted beside the page and not
    // injected into the app's own index.html (Angular's `bundleName` + `inject: false` style entry).
    expect(fontsBundles(file)).toEqual([expect.stringMatching(/paddock-ui\/css\/fonts\.css$/)]);
  });

  it('flags a system font stack and passes the token (the control)', () => {
    expect(named('font', "13px/1.2 system-ui, -apple-system, 'Segoe UI', sans-serif")).not.toBeNull();
    expect(named('font-family', 'Menlo')).not.toBeNull();
    expect(named('font', '13px/1.2 var(--pd-font-sans)')).toBeNull();
    expect(named('font-family', 'var(--pd-font-mono)')).toBeNull();
    expect(named('font', '600 13px/1.2 var(--pd-font-sans), Menlo')).not.toBeNull();
    expect(named('color', 'red')).toBeNull();
    // A generic fallback inside the token (round 13 P3-2: a page served without the fonts sheet still draws sans-serif) passes; a family does not.
    expect(named('font', '13px/1.2 var(--pd-font-sans, sans-serif)')).toBeNull();
    expect(named('font', '13px/1.2 var(--pd-font-sans, Menlo)')).not.toBeNull();
    expect(named('font', '13px/1.2 var(--pd-font-sans, system-ui)')).not.toBeNull();
  });
});
