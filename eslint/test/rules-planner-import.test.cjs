'use strict';
// `paddock/planner-resolvable-import` (user decision 365): the planner's case list, run through the rule, and the rule in the preset.
const assert = require('node:assert/strict');
const { mkdtempSync, readFileSync, rmSync, writeFileSync } = require('node:fs');
const { tmpdir } = require('node:os');
const { join } = require('node:path');
const { test, after } = require('node:test');
const { Linter } = require('eslint');
const { ESLint } = require('eslint');
const { defineConfig } = require('eslint/config');
const rules = require('../src/rules/index.cjs');
const { preset } = require('../src/index.cjs');

const CASES = join(__dirname, '..', '..', 'tools', 'paddock-dev', 'src', 'repo_model', 'ts', 'computed-specifier-cases.json');

function findings(code) {
  const linter = new Linter({ configType: 'flat' });
  const messages = linter.verify(code, [
    { languageOptions: { ecmaVersion: 'latest', sourceType: 'module' }, plugins: { paddock: { rules } }, rules: { 'paddock/planner-resolvable-import': 'error' } },
  ]);
  const fatal = messages.filter((m) => m.fatal);
  assert.deepEqual(fatal, [], `${code}: does not parse`);
  return messages.filter((m) => m.ruleId === 'paddock/planner-resolvable-import');
}

test('decision 365: the rule reports exactly the imports the planner cannot read (the planner\'s own case list)', () => {
  const { cases } = JSON.parse(readFileSync(CASES, 'utf8'));
  assert.ok(cases.length >= 10, 'the case list is the positive control; it cannot be near empty (ER-33)');
  for (const c of cases) assert.equal(findings(c.code).length, c.computed, c.code);
});

test('live: the message names the planner\'s reason word for word, as ts.rs writes it', () => {
  const [m] = findings('const x = require(join(pw, "a.js"));');
  assert.match(m.message, /"dynamic import\(s\) with a computed specifier"/);
  const planner = readFileSync(join(__dirname, '..', '..', 'tools', 'paddock-dev', 'src', 'repo_model', 'ts.rs'), 'utf8');
  assert.ok(planner.includes('"{} dynamic import(s) with a computed specifier"'), 'the planner\'s reason changed: change the rule\'s REASON with it');
});

test('a `planner-import:` reason on the line before waives one call; an empty reason does not', () => {
  assert.equal(findings('// planner-import: loads the built config it just wrote\nconst m = await import(url);').length, 0);
  assert.equal(findings('// planner-import:\nconst m = await import(url);').length, 1);
  assert.equal(findings('// planner-import: one\nconst a = await import(u);\nconst b = await import(v);').length, 1);
});

const dir = mkdtempSync(join(tmpdir(), 'paddock-eslint-planner-'));
after(() => rmSync(dir, { recursive: true, force: true }));

test('the preset fails a computed require in a TypeScript and a JavaScript file (positive control, ER-33)', async () => {
  const eslint = new ESLint({ cwd: dir, overrideConfigFile: true, overrideConfig: defineConfig(...preset({ prefix: 'pc' })) });
  for (const [file, text] of [
    ['e2e/comparator.ts', "import { join } from 'node:path';\nexport const c = require(join('a', 'lib/coreBundle.js'));\n"],
    ['scripts/load.mjs', "export const m = await import(process.argv[2]);\n"],
  ]) {
    writeFileSync(join(dir, file.replace('/', '-')), text);
    const [r] = await eslint.lintFiles([file.replace('/', '-')]);
    assert.deepEqual(
      r.messages.filter((m) => m.ruleId === 'paddock/planner-resolvable-import').map((m) => m.severity),
      [2],
      `${file}: ${JSON.stringify(r.messages)}`,
    );
  }
  // Control: the literal form passes.
  writeFileSync(join(dir, 'ok.ts'), "export const c = require('playwright-core/lib/coreBundle');\n");
  const [ok] = await eslint.lintFiles(['ok.ts']);
  assert.deepEqual(ok.messages.filter((m) => m.ruleId === 'paddock/planner-resolvable-import'), []);
});
