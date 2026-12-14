// User decision 355 (ER-21): every chart check states its tool options in full and carries a negative control for the smallest change it
// must catch. This reads the register (chart-check-options.json) against what the checks really do: the values they export, every call
// site in their source (through the TypeScript parser, ER-42), Playwright's own option list (its types), and, for the goldens, Playwright's
// own image comparator on a reviewed golden with one status recoloured and one label moved (round 12 P1-1: the default threshold 0.2
// passed Cancelled drawn in Succeeded's grey).
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import * as checks from './chart-checks.ts';
import { goldenRunArgs } from './golden-run.ts';

const here = dirname(fileURLToPath(import.meta.url));
const ui = join(here, '..', '..', '..');
const require = createRequire(join(ui, 'package.json'));
const ts = require('typescript') as typeof import('typescript');

interface Control {
  file: string;
  contains: string;
}
interface Entry {
  check: string;
  file: string;
  tool: string;
  call?: string;
  optionsArgument?: number;
  optionsName?: string;
  typedOptions?: { file: string; interface: string; method?: string; parameter?: string; ignored?: string[] };
  options?: Record<string, unknown>;
  notSettable?: Record<string, string>;
  args?: string[];
  constants?: Record<string, unknown>;
  controls?: Control[];
  noControl?: string;
}
const register = JSON.parse(readFileSync(join(here, 'chart-check-options.json'), 'utf8')) as { checks: Entry[] };
const exported = checks as unknown as Record<string, unknown>;

/** Every call `<x>.<name>(...)` in `file`, with its arguments' source text. */
function callSites(file: string, name: string): { line: number; args: string[] }[] {
  const text = readFileSync(join(here, file), 'utf8');
  const sf = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true);
  const out: { line: number; args: string[] }[] = [];
  const visit = (n: import('typescript').Node): void => {
    if (ts.isCallExpression(n) && ts.isPropertyAccessExpression(n.expression) && n.expression.name.text === name)
      out.push({ line: sf.getLineAndCharacterOfPosition(n.getStart()).line + 1, args: n.arguments.map((a) => a.getText(sf)) });
    ts.forEachChild(n, visit);
  };
  visit(sf);
  return out;
}

/** The option names a Playwright type declares: an interface's members, or the type literal of one parameter of one of its methods. */
function typedOptionNames(t: NonNullable<Entry['typedOptions']>): string[] {
  const [pkg, ...rest] = t.file.split('/');
  const path = join(dirname(require.resolve(`${pkg}/package.json`)), ...rest);
  const sf = ts.createSourceFile(path, readFileSync(path, 'utf8'), ts.ScriptTarget.Latest, true);
  const names = new Set<string>();
  const members = (m: import('typescript').NodeArray<import('typescript').TypeElement>) => {
    for (const e of m) if (e.name && (ts.isIdentifier(e.name) || ts.isStringLiteral(e.name))) names.add(e.name.text);
  };
  const visit = (n: import('typescript').Node): void => {
    if (ts.isInterfaceDeclaration(n) && n.name.text === t.interface) {
      if (!t.method) members(n.members);
      else
        for (const m of n.members)
          if (ts.isMethodSignature(m) && m.name.getText(sf) === t.method)
            for (const p of m.parameters) if (p.name.getText(sf) === t.parameter && p.type && ts.isTypeLiteralNode(p.type)) members(p.type.members);
    }
    ts.forEachChild(n, visit);
  };
  visit(sf);
  return [...names].filter((n) => !(t.ignored ?? []).includes(n)).sort();
}

test('decision 355: the register names every chart check, each with a negative control or the reason it has none', () => {
  assert.ok(register.checks.length >= 6);
  for (const e of register.checks) {
    assert.ok(existsSync(join(here, e.file)), `${e.check}: ${e.file}`);
    assert.ok((e.controls?.length ?? 0) > 0 || !!e.noControl, `${e.check}: no negative control and no reason`);
    // Each control is a test that exists (its title, in the test file named).
    for (const c of e.controls ?? []) assert.ok(readFileSync(join(here, c.file), 'utf8').includes(c.contains), `${e.check}: no test "${c.contains}" in ${c.file}`);
  }
});

for (const e of register.checks.filter((x) => x.optionsName))
  test(`decision 355: ${e.check} states every option of ${e.tool} at every call, as registered`, () => {
    // The values the check runs with.
    assert.deepEqual(exported[e.optionsName!], e.options, `${e.optionsName} differs from the register`);
    // Every call names them, nothing inline: an option added at one call would not be in the register.
    const sites = callSites(e.file, e.call!);
    assert.ok(sites.length > 0, `no ${e.call} call in ${e.file}: the check is not where the register says (ER-33)`);
    for (const s of sites) assert.equal(s.args[e.optionsArgument!], e.optionsName, `${e.file}:${s.line} passes ${s.args[e.optionsArgument!] ?? 'no options'}`);
    // In full: every option the tool's own types declare is stated or listed as not settable (a Playwright upgrade that adds one fails).
    const typed = typedOptionNames(e.typedOptions!);
    assert.ok(typed.length > 0, `no options read from ${e.typedOptions!.file} (${e.typedOptions!.interface})`);
    assert.deepEqual(Object.keys(e.options!).sort(), typed, `${e.check}: the options stated against ${e.tool}'s own list`);
  });

test('decision 355: the golden run states its Playwright arguments', () => {
  const golden = register.checks.find((e) => e.check === 'golden run')!;
  const args = goldenRunArgs(['e2e/chart-marks.spec.ts'], '/r');
  for (const a of golden.args!) assert.ok(args.includes(a), `${a} missing from ${args.join(' ')}`);
});

test('decision 355: the constants the checks measure with are the registered ones', () => {
  for (const e of register.checks.filter((x) => x.constants))
    for (const [name, value] of Object.entries(e.constants!)) assert.deepEqual(exported[name], value, `${e.check}: ${name}`);
});

// The goldens' negative controls: Playwright's own comparator, with the options the goldens run with, on reviewed goldens.
// Literal specifiers (the package exports both): a computed one leaves the planner unable to resolve the import, so it marks ui for every change.
const compare = (require('playwright-core/lib/coreBundle') as { utils: { getComparator(mime: string): (a: Buffer, b: Buffer, o: object) => { errorMessage?: string } | null } }).utils.getComparator('image/png');
const { PNG } = require('playwright-core/lib/utilsBundle') as { PNG: { sync: { read(b: Buffer): { width: number; height: number; data: Buffer }; write(p: object): Buffer } } };
const goldenOptions = { threshold: checks.GOLDEN_SCREENSHOT_OPTIONS.threshold, maxDiffPixels: checks.GOLDEN_SCREENSHOT_OPTIONS.maxDiffPixels, maxDiffPixelRatio: checks.GOLDEN_SCREENSHOT_OPTIONS.maxDiffPixelRatio };

/** The two status greys of a scheme, from the compiled token sheet (read through its CSS parser, ER-42). */
function greys(scheme: 'light' | 'dark'): { succeeded: string; cancelled: string } {
  const sass = require('sass') as typeof import('sass');
  const postcss = require('postcss') as typeof import('postcss');
  const css = sass.compile(join(ui, 'projects/paddock-ui/scss/entry-tokens.scss')).css;
  const v: Record<string, string> = {};
  postcss.parse(css).walkDecls(/^--pd-chart-neutral-bar/, (d) => {
    if ((d.parent as import('postcss').Rule).selector === `:root[data-theme=${scheme}]`) v[d.prop] = d.value.toLowerCase();
  });
  return { succeeded: v['--pd-chart-neutral-bar']!, cancelled: v['--pd-chart-neutral-bar-alt']! };
}
const hex = (d: Buffer, i: number) => `#${[0, 1, 2].map((k) => d[i + k]!.toString(16).padStart(2, '0')).join('')}`;
const goldens = (scheme: string) =>
  checks.GOLDEN_PLATFORMS.map((p) => join(ui, `e2e/chart-marks.spec.ts-snapshots/gallery-${scheme}-dpr2-outcome-per-day-last-7-days-gallery-${p}.png`)).filter((f) => existsSync(f));

for (const scheme of ['light', 'dark'] as const)
  test(`decision 355 negative control, goldens: one status recoloured by one grey step fails (${scheme})`, () => {
    const { succeeded, cancelled } = greys(scheme);
    const files = goldens(scheme);
    assert.ok(files.length > 0, 'no gallery golden to recolour (ER-33)');
    for (const f of files) {
      const buf = readFileSync(f);
      const img = PNG.sync.read(buf);
      let n = 0;
      for (let i = 0; i < img.data.length; i += 4)
        if (hex(img.data, i) === cancelled) {
          const to = succeeded.slice(1).match(/../g)!.map((h) => parseInt(h, 16));
          for (let k = 0; k < 3; k += 1) img.data[i + k] = to[k]!;
          n += 1;
        }
      // The control can see the signal: the golden draws Cancelled (precondition, ER-33).
      assert.ok(n >= 100, `${f}: only ${n} Cancelled pixels (${cancelled})`);
      const recoloured = PNG.sync.write(img);
      assert.equal(compare(buf, buf, goldenOptions), null, `${f}: the golden against itself`);
      assert.ok(compare(buf, recoloured, goldenOptions), `${f}: ${n} Cancelled pixels in Succeeded's grey passed`);
      // Why the threshold is stated: at Playwright's default the same change passes (round 12 P1-1).
      assert.equal(compare(buf, recoloured, { ...goldenOptions, threshold: undefined }), null, `${f}: the default threshold now sees it; recheck the note in chart-checks.ts`);
    }
  });

for (const scheme of ['light', 'dark'] as const)
  test(`decision 355 smallest-change control, goldens: one status moved by one RGB level fails only at threshold 0 (${scheme}, round 13 P2-1)`, () => {
    // The smallest change a threshold-0 comparison must see: every Cancelled pixel one level redder. Any tolerance above 0 lets it
    // through, so this control fails the moment the stated threshold is loosened, register and code together.
    assert.equal(checks.GOLDEN_SCREENSHOT_OPTIONS.threshold, 0, 'decision 355 and rule NEW-check-options-stated: goldens compare at threshold 0');
    const { cancelled } = greys(scheme);
    for (const f of goldens(scheme)) {
      const buf = readFileSync(f);
      const img = PNG.sync.read(buf);
      let n = 0;
      for (let i = 0; i < img.data.length; i += 4)
        if (hex(img.data, i) === cancelled) {
          img.data[i] = img.data[i]! < 255 ? img.data[i]! + 1 : 254;
          n += 1;
        }
      assert.ok(n >= 100, `${f}: only ${n} Cancelled pixels (${cancelled}) (ER-33)`);
      const nudged = PNG.sync.write(img);
      assert.ok(compare(buf, nudged, goldenOptions), `${f}: ${n} Cancelled pixels one level off passed`);
      // pixelmatch passes a pixel whose YIQ delta is under 35215 * threshold^2; one red level is a delta of about 0.16, so it passes
      // from a threshold of about 0.0022 up (measured: 0.001 still sees it).
      for (const loose of [0.01, 0.1])
        assert.equal(compare(buf, nudged, { ...goldenOptions, threshold: loose }), null, `${f}: threshold ${loose} now sees one level; the control no longer shows why 0 is stated`);
    }
  });

test('decision 355 negative control, goldens: one axis label moved by one device pixel fails', () => {
  for (const f of goldens('light')) {
    const buf = readFileSync(f);
    const img = PNG.sync.read(buf);
    const { width: w, height: h, data } = img;
    // The first label of the bottom axis: the leftmost run of columns with dark text in the bottom eighth (the card's edge there is light).
    const ink = (x: number, y: number) => {
      const i = (y * w + x) * 4;
      return (data[i]! + data[i + 1]! + data[i + 2]!) / 3 < 160;
    };
    const rows = Array.from({ length: Math.floor(h / 8) }, (_, k) => h - 1 - k);
    const col = (x: number) => rows.some((y) => ink(x, y));
    let x0 = 0;
    while (x0 < w && !col(x0)) x0 += 1;
    let x1 = x0;
    while (x1 < w && col(x1)) x1 += 1;
    assert.ok(x1 > x0 && x1 < w - 1, `${f}: no label found in the bottom rows (ER-33)`);
    // The label's columns, one device pixel to the right; the column it leaves takes the pixel left of it (the surface beside the label).
    const moved = Buffer.from(data);
    for (const y of rows)
      for (let x = x1; x >= x0; x -= 1) {
        const from = (y * w + (x - 1)) * 4;
        data.copy(moved, (y * w + x) * 4, from, from + 4);
      }
    assert.ok(compare(buf, PNG.sync.write({ ...img, data: moved }), goldenOptions), `${f}: a label moved a pixel passed`);
  }
});
