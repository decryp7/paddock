// User decision 345 (round 10 P1-1: Pitwall named Inter and bundled none, so its pictures were drawn in Inter only where it was
// installed). Every font family a chart option names, in every app and in ui, is a CSS generic family or one with an @font-face the
// app imports, up to the stack's first generic family (nothing after it is ever drawn). A stack read from the theme at run time must
// pass through paddock-ui's `chartFontStack`, which keeps only those. The TypeScript is read with the TypeScript compiler, the
// stylesheets for their @fontsource imports, and each @fontsource package's own @font-face for its family name (ER-42).
import assert from 'node:assert/strict';
import { readdirSync, readFileSync, existsSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import ts from 'typescript';
import { GENERIC_FONT_FAMILIES } from './chart-checks.ts';

const ROOT = fileURLToPath(new URL('../../../../', import.meta.url));

/** The families of a font stack, quotes off. */
const familiesOf = (stack: string) => (stack.match(/"[^"]*"|'[^']*'|[^,]+/g) ?? []).map((f) => f.trim().replace(/^["']|["']$/g, '').trim()).filter(Boolean);
const isGeneric = (f: string) => (GENERIC_FONT_FAMILIES as readonly string[]).includes(f.toLowerCase());

/** The families of a stack that a browser may draw with and that are neither generic nor bundled. */
export function unbundledFamilies(stack: string, bundled: ReadonlySet<string>): string[] {
  const out: string[] = [];
  for (const f of familiesOf(stack)) {
    if (isGeneric(f)) break;
    if (!bundled.has(f.toLowerCase())) out.push(f);
  }
  return out;
}

interface Source {
  path: string;
  text: string;
}

/**
 * The problems of one app's chart fonts: a `fontFamily` that names an unbundled family, one whose value cannot be read (not measured,
 * never a pass, ER-33), and a theme property a chart reads its font from that is not made by `chartFontStack`.
 */
export function chartFontProblems(sources: readonly Source[], bundled: ReadonlySet<string>): string[] {
  const problems: string[] = [];
  const tokenNames = new Map<string, string>();
  const parsed = sources.map((s) => ({ s, file: ts.createSourceFile(s.path, s.text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS) }));
  const at = (file: ts.SourceFile, node: ts.Node, path: string) => `${path}:${file.getLineAndCharacterOfPosition(node.getStart(file)).line + 1}`;
  const literal = (n: ts.Node): string | undefined => (ts.isStringLiteral(n) || ts.isNoSubstitutionTemplateLiteral(n) ? n.text : undefined);
  const isChartFontStack = (n: ts.Node) => ts.isCallExpression(n) && ts.isIdentifier(n.expression) && n.expression.text === 'chartFontStack';
  const constIn = (file: ts.SourceFile, name: string): ts.Expression | undefined => {
    let found: ts.Expression | undefined;
    const visit = (n: ts.Node): void => {
      if (!found && ts.isVariableDeclaration(n) && ts.isIdentifier(n.name) && n.name.text === name && n.initializer) found = n.initializer;
      ts.forEachChild(n, visit);
    };
    visit(file);
    return found;
  };
  const judge = (file: ts.SourceFile, path: string, node: ts.Node, value: ts.Expression): void => {
    const where = at(file, node, path);
    let init: ts.Expression | undefined = value;
    if (ts.isIdentifier(init)) init = constIn(file, init.text) ?? init;
    const stack = literal(init);
    if (stack !== undefined) {
      for (const f of unbundledFamilies(stack, bundled)) problems.push(`${where}: names "${f}", neither a generic family nor bundled by the app`);
    } else if (isChartFontStack(init)) {
      // Made safe at run time.
    } else if (ts.isPropertyAccessExpression(init)) tokenNames.set(init.name.text, where);
    else problems.push(`${where}: a chart font whose value cannot be read here (not measured): use a literal stack or chartFontStack`);
  };
  for (const { s, file } of parsed) {
    const visit = (n: ts.Node): void => {
      if (ts.isPropertyAssignment(n) && (ts.isIdentifier(n.name) || ts.isStringLiteral(n.name)) && n.name.text === 'fontFamily') judge(file, s.path, n, n.initializer);
      else if (ts.isShorthandPropertyAssignment(n) && n.name.text === 'fontFamily') judge(file, s.path, n, n.name);
      ts.forEachChild(n, visit);
    };
    visit(file);
  }
  // A font read from a theme object: every place that object's property is made must keep only generic or bundled families.
  for (const [name, use] of tokenNames) {
    let made = 0;
    for (const { s, file } of parsed) {
      const visit = (n: ts.Node): void => {
        if (ts.isPropertyAssignment(n) && (ts.isIdentifier(n.name) || ts.isStringLiteral(n.name)) && n.name.text === name && name !== 'fontFamily') {
          made += 1;
          const stack = literal(n.initializer);
          if (stack !== undefined) for (const f of unbundledFamilies(stack, bundled)) problems.push(`${at(file, n, s.path)}: the chart font "${name}" names "${f}", neither generic nor bundled`);
          else if (!isChartFontStack(n.initializer)) problems.push(`${at(file, n, s.path)}: the chart font "${name}" (read at ${use}) is not made by chartFontStack, so it may name a font the machine has and another lacks`);
        }
        ts.forEachChild(n, visit);
      };
      visit(file);
    }
    if (made === 0 && name !== 'fontFamily') problems.push(`${use}: the chart font "${name}" is made nowhere in the app (not measured)`);
  }
  return problems;
}

/** Every file below `dir` with one of `exts`, skipping node_modules, build output and specs. */
function filesUnder(dir: string, exts: readonly string[]): string[] {
  if (!existsSync(dir)) return [];
  const out: string[] = [];
  for (const name of readdirSync(dir)) {
    if (['node_modules', 'dist', '.angular', 'target'].includes(name)) continue;
    const p = join(dir, name);
    if (statSync(p).isDirectory()) out.push(...filesUnder(p, exts));
    else if (exts.some((e) => name.endsWith(e)) && !/\.(spec|test)\.ts$/.test(name) && !name.endsWith('.d.ts')) out.push(p);
  }
  return out;
}

/** The families an app bundles: each @fontsource package its stylesheets or angular.json import, named by the package's own @font-face. */
function bundledBy(appRoot: string, srcDirs: readonly string[]): Set<string> {
  const texts = srcDirs.flatMap((d) => filesUnder(d, ['.scss', '.css'])).map((f) => readFileSync(f, 'utf8'));
  const angular = join(appRoot, 'angular.json');
  if (existsSync(angular)) texts.push(readFileSync(angular, 'utf8'));
  const out = new Set<string>();
  for (const t of texts)
    for (const m of t.matchAll(/@fontsource\/([a-z0-9-]+)/g)) {
      const css = join(ROOT, 'node_modules', '@fontsource', m[1]!, 'index.css');
      if (!existsSync(css)) continue;
      const family = /font-family:\s*'([^']+)'/.exec(readFileSync(css, 'utf8'))?.[1];
      if (family) out.add(family.toLowerCase());
    }
  return out;
}

/** The places a chart option can be written: each app's Angular sources and ui's projects. */
function chartProjects(): { name: string; sources: Source[]; bundled: Set<string> }[] {
  const out: { name: string; sources: Source[]; bundled: Set<string> }[] = [];
  const read = (files: string[]) => files.map((f) => ({ path: relative(ROOT, f), text: readFileSync(f, 'utf8') }));
  for (const app of readdirSync(join(ROOT, 'apps'))) {
    const root = join(ROOT, 'apps', app, 'app');
    const src = join(root, 'src');
    if (!existsSync(src)) continue;
    out.push({ name: app, sources: read(filesUnder(src, ['.ts'])), bundled: bundledBy(root, [src]) });
  }
  const ui = join(ROOT, 'ui', 'projects');
  const dirs = readdirSync(ui).filter((p) => p !== 'paddock-e2e').map((p) => join(ui, p));
  out.push({ name: 'ui', sources: read(dirs.flatMap((d) => filesUnder(d, ['.ts']))), bundled: bundledBy(join(ROOT, 'ui'), dirs) });
  return out;
}

test('decision 345: every chart font in every app and ui is generic or bundled by that app', () => {
  const projects = chartProjects();
  // The probe sees: the apps with charts and ui were read, and their fontFamily options found (ER-33).
  for (const name of ['debrief', 'dyno', 'pitwall', 'pitcrew', 'ui']) assert.ok(projects.some((p) => p.name === name && p.sources.length > 0), `${name} read`);
  const all = projects.flatMap((p) => chartFontProblems(p.sources, p.bundled).map((x) => `${p.name}: ${x}`));
  assert.deepEqual(all, []);
  // Pitwall names Inter, so it must bundle it (round 10 P1-1).
  assert.ok(projects.find((p) => p.name === 'pitwall')!.bundled.has('inter'), 'Pitwall bundles Inter');
});

test('decision 345 control: an unbundled family, an unreadable value and a theme font not made by chartFontStack are found', () => {
  const src = (text: string) => [{ path: 'x.ts', text }];
  // Pitwall before the fix: Inter named, nothing bundled.
  assert.match(chartFontProblems(src(`const FONT = "Inter, system-ui, sans-serif"; const o = { textStyle: { fontFamily: FONT } };`), new Set()).join(), /names "Inter"/);
  assert.deepEqual(chartFontProblems(src(`const FONT = "Inter, system-ui, sans-serif"; const o = { textStyle: { fontFamily: FONT } };`), new Set(['inter'])), []);
  // A vendor name before the first generic is not generic; one after it is never reached.
  assert.match(chartFontProblems(src(`const o = { fontFamily: '-apple-system, system-ui' };`), new Set()).join(), /"-apple-system"/);
  assert.deepEqual(chartFontProblems(src(`const o = { fontFamily: 'system-ui, -apple-system, "Segoe UI", sans-serif' };`), new Set()), []);
  assert.match(chartFontProblems(src(`function f(font: string) { return { fontFamily: font }; }`), new Set()).join(), /cannot be read here \(not measured\)/);
  // A theme property: Pitcrew's `font: v('--font-sans')` before the fix, then through chartFontStack.
  assert.match(chartFontProblems(src(`const t = { font: v('--font-sans') }; const o = { fontFamily: t.font };`), new Set()).join(), /"font" .* is not made by chartFontStack/);
  assert.deepEqual(chartFontProblems(src(`const t = { font: chartFontStack(v('--font-sans'), b) }; const o = { fontFamily: t.font };`), new Set()), []);
  assert.match(chartFontProblems(src(`const o = { fontFamily: t.fontSerif };`), new Set()).join(), /made nowhere in the app \(not measured\)/);
});
