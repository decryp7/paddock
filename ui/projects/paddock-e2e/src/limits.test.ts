// The one Playwright expect limit (user decision 392, ER-12): every config of the repository takes it from E2E_EXPECT_LIMIT_MS, so no app
// keeps Playwright's 5 s default or a value of its own, and the register of test time limits carries its measurement.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { test } from 'node:test';
import ts from 'typescript';
import { paddockConfig } from './config.ts';
import { repoRoot } from './env.ts';
import { E2E_EXPECT_LIMIT_MS } from './limits.ts';

const root = repoRoot();

/** Every Playwright config of the repository: the app configs, ui's, the screenshot tools' and the selftest's. */
function playwrightConfigs(dir: string = root, out: string[] = []): string[] {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    if (e.name === 'node_modules' || e.name === 'dist' || e.name.startsWith('.') || e.name === 'target') continue;
    const p = join(dir, e.name);
    if (e.isDirectory()) playwrightConfigs(p, out);
    else if (e.name === 'playwright.config.ts') out.push(p);
  }
  return out;
}

test('the register names the e2e expect class with its value and its measurement', () => {
  const register = JSON.parse(readFileSync(join(root, 'docs/test-time-limits.json'), 'utf8')).classes['e2e-expect'];
  assert.ok(register, 'docs/test-time-limits.json has class e2e-expect');
  assert.equal(register.ms, E2E_EXPECT_LIMIT_MS);
  assert.ok(register.measured && register.basis.startsWith('docs/benchmarks.md, '), 'a measurement and its basis are written beside the value');
});

test('the limit is above the 5 s that ended a healthy wait on a loaded runner', () => {
  assert.ok(E2E_EXPECT_LIMIT_MS > 5000);
});

test('the preset sets it and an app cannot give another value', () => {
  const c = paddockConfig({ app: 'demo', defaultPort: 4390, env: {} });
  assert.equal(c.expect?.timeout, E2E_EXPECT_LIMIT_MS);
  assert.throws(() => paddockConfig({ app: 'demo', defaultPort: 4390, env: {}, extend: { expect: { timeout: 7000 } } }), /limit is set per test-cost class/);
});

/** The names a config's `expect: { timeout: <name> }` takes its limit from, read with the TypeScript parser (ER-42). */
function expectTimeoutNames(file: string): string[] {
  const source = ts.createSourceFile(file, readFileSync(file, 'utf8'), ts.ScriptTarget.Latest, true);
  const names: string[] = [];
  const visit = (node: ts.Node): void => {
    if (ts.isPropertyAssignment(node) && node.name.getText(source) === 'expect' && ts.isObjectLiteralExpression(node.initializer)) {
      for (const p of node.initializer.properties) {
        if (ts.isPropertyAssignment(p) && p.name.getText(source) === 'timeout') names.push(p.initializer.getText(source));
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return names;
}

test('every Playwright config of the repository takes its expect timeout from the shared constant', () => {
  const files = playwrightConfigs().filter((f) => !f.includes(`${join('paddock-e2e', 'selftest')}`));
  assert.ok(files.length >= 8, `found ${files.length} configs`);
  for (const f of files) {
    assert.deepEqual(expectTimeoutNames(f), ['E2E_EXPECT_LIMIT_MS'], `${relative(root, f)}: expect: { timeout: E2E_EXPECT_LIMIT_MS } (limits.ts)`);
    assert.match(readFileSync(f, 'utf8'), /import \{ E2E_EXPECT_LIMIT_MS \} from '[./]*(?:[\w.-]+\/)*limits\.ts';/, `${relative(root, f)} imports it from limits.ts`);
  }
});

/** Every `*TIMEOUT*` property of an object literal in a node:test file, with its initializer's text (read with the TypeScript parser, ER-42). */
function timeoutProperties(file: string): string[] {
  const source = ts.createSourceFile(file, readFileSync(file, 'utf8'), ts.ScriptTarget.Latest, true);
  const found: string[] = [];
  const visit = (node: ts.Node): void => {
    if (ts.isPropertyAssignment(node) && /TIMEOUT/.test(node.name.getText(source).replace(/['"]/g, ''))) found.push(node.initializer.getText(source));
    ts.forEachChild(node, visit);
  };
  visit(source);
  return found;
}

test('a node:test of the conformance suite takes the limit it gives a hung step from the register, never a number of its own', () => {
  const dir = join(root, 'conformance/test');
  const files = readdirSync(dir).filter((f) => f.endsWith('.test.mjs'));
  assert.ok(files.length > 50, `found ${files.length} test files`);
  const bad: string[] = [];
  for (const f of files) {
    for (const value of timeoutProperties(join(dir, f))) {
      if (/^['"`]?\d+['"`]?$/.test(value)) bad.push(`conformance/test/${f}: a *TIMEOUT* of ${value}`);
    }
  }
  assert.deepEqual(bad, [], 'set it from testLimitClass(<class>) of conformance/test/test-limits.mjs (docs/test-time-limits.json)');
});

test('the node:test files the register names import its reader', () => {
  const classes = JSON.parse(readFileSync(join(root, 'docs/test-time-limits.json'), 'utf8')).classes as Record<string, { reads?: string }>;
  const readers = Object.values(classes).map((c) => c.reads).filter((r): r is string => !!r && r.startsWith('conformance/test/'));
  assert.ok(readers.length > 0);
  for (const file of readers) {
    assert.match(readFileSync(join(root, file), 'utf8'), /testLimitClass/, `${file} reads its limit through testLimitClass`);
  }
});
