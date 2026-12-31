import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import {
  SHIPPED_DIRS,
  assertProbeSees,
  cratesIn,
  elevationOffences,
  featureTree,
  forbiddenIn,
  installedPrograms,
  programsOf,
  shipped,
  shippedPrograms,
  startedByAgent,
  testSupportEnabledIn,
  tree,
  workspace,
} from './check-shipped.mjs';

const root = new URL('..', import.meta.url).pathname;

const SHIPPED_NOW = ['dyno-app', 'dyno-agent', 'dyno-cli', 'dyno-bench', 'dyno-bench-gpu', 'dyno-helper'];

test('the shipped set is what the packages hold and includes the helper', () => {
  assert.deepEqual(shipped(root).sort(), [...SHIPPED_NOW].sort());
});

test('every program of the workspace stands in exactly one list, and a name that nothing builds fails', () => {
  const app = { name: 'dyno-app', targets: [{ name: 'paddock-dyno', kind: ['bin'] }] };
  const metadata = { packages: [app, { name: 'a-pkg', targets: [{ name: 'a-bin', kind: ['bin'] }, { name: 'a_lib', kind: ['lib'] }] }] };
  const packages = (installed, notShipped) => [...shippedPrograms(metadata, installed, notShipped).values()];
  assert.deepEqual(packages(['paddock-dyno', 'a-bin'], {}), ['dyno-app', 'a-pkg']);
  assert.deepEqual(packages(['paddock-dyno'], { 'a-bin': 'only for tests' }), ['dyno-app']);
  assert.throws(() => packages(['paddock-dyno'], {}), /a-bin must be in exactly one list/);
  assert.throws(() => packages(['paddock-dyno', 'a-bin'], { 'a-bin': 'only for tests' }), /a-bin must be in exactly one list/);
  assert.throws(() => packages(['a-bin'], {}), /paddock-dyno must be in exactly one list/);
  assert.throws(() => packages(['paddock-dyno', 'a-bin', 'ghost'], {}), /builds ghost/);
  assert.throws(() => packages(['paddock-dyno', 'a-bin'], { a_lib: 'a library' }), /builds a_lib/);
});

test('the programs of a bundle.toml are read whole or not at all', () => {
  assert.deepEqual(programsOf('program = "app"\nside_programs = ["a", "b-c"]\n'), ['app', 'a', 'b-c']);
  for (const strange of ['program = "app"\n', 'side_programs = ["a"]\n', 'program = "app"\nside_programs = [\n  "a",\n]\n', 'program = "app"\nside_programs = ["a", x]\n']) {
    assert.throws(() => programsOf(strange), /needs one line/, strange);
  }
});

test('no shipped binary other than the helper depends on the helper', () => {
  for (const pkg of shipped(root)) assert.deepEqual(forbiddenIn(tree(root, pkg), pkg), [], `${pkg} must not depend on dyno-helper`);
});

test('no shipped package enables test-support on the crates that hold the test doubles', () => {
  assertProbeSees(root);
  for (const pkg of shipped(root)) assert.deepEqual(testSupportEnabledIn(featureTree(root, pkg, 'normal')), [], `${pkg} must not enable test-support`);
});

test('the feature probe sees test-support when the dev edges are in, and reports check broken when it cannot', () => {
  const withIt = [
    'dyno-agent v1.1.0 (/x/a)',
    'dyno-platform v1.1.0 (/x/p) test-support',
    'dyno-core v1.1.0 (/x/c) test-support,ts',
    'paddock-power v0.1.0 (/y/power) test-support',
    'serde v1.0.0 derive,std',
  ].join('\n');
  assert.deepEqual(testSupportEnabledIn(withIt), ['dyno-core', 'dyno-platform', 'paddock-power']);
  assert.doesNotThrow(() => assertProbeSees(root, withIt));
  // A tree without the feature (the probe changed, or the feature was renamed): never a silent pass.
  const without = 'dyno-agent v1.1.0 (/x/a)\ndyno-platform v1.1.0 (/x/p)\ndyno-core v1.1.0 (/x/c) ts\n';
  // dyno-platform alone is not enough: the forwarding to dyno-core and paddock-power must be seen too.
  assert.throws(() => assertProbeSees(root, 'dyno-platform v1.1.0 (/x/p) test-support\ndyno-core v1.1.0 (/x/c) ts\n'), /dyno-core, paddock-power/);
  // A dedupe marker after the features is stripped.
  assert.deepEqual(testSupportEnabledIn('dyno-core v1.1.0 (/x/c) test-support,ts (*)\n'), ['dyno-core']);
  assert.deepEqual(testSupportEnabledIn(without), []);
  assert.throws(() => assertProbeSees(root, without), /check broken/);
  // The feature on an unrelated crate does not count, and a path with a space still parses.
  assert.deepEqual(testSupportEnabledIn('other v1.0.0 test-support\ndyno-platform v1.1.0 (/x y/p) test-support\n'), ['dyno-platform']);
});

test('every executable the agent starts ships', () => {
  const programs = shippedPrograms(workspace(root), installedPrograms(root));
  const started = startedByAgent(root);
  assert.ok(started.length > 0, 'the agent starts at least the benchmark runner');
  for (const exe of started) assert.ok(programs.has(exe), `${exe} is started by dyno-agent but does not ship`);
});

test('no source of a shipped crate asks for administrator rights', () => {
  assert.deepEqual(elevationOffences(root, SHIPPED_DIRS), []);
});

test('the check reads a dependency tree and finds the helper and elevation calls', () => {
  const out = 'dyno-app v0.1.0 (/x)\ndyno-core v0.1.0 (/x)\nserde v1.0.0\ndyno-helper v0.1.0 (/x/h)\n';
  assert.deepEqual([...cratesIn(out)].sort(), ['dyno-app', 'dyno-core', 'dyno-helper', 'serde']);
  assert.deepEqual(forbiddenIn(out, 'dyno-app'), ['dyno-helper']);
  assert.deepEqual(forbiddenIn(out, 'dyno-helper'), []);
  assert.deepEqual(forbiddenIn('dyno-app v0.1.0\n', 'dyno-app'), []);
  const dir = mkdtempSync(join(tmpdir(), 'dyno-shipped-'));
  mkdirSync(join(dir, 'crates/a/src'), { recursive: true });
  writeFileSync(join(dir, 'crates/a/src/lib.rs'), '// "pkexec" in a comment is fine\nfn f() { run("pkexec"); }\nconst T: &str = "Install polkit (pkexec) first.";\nfn g() { verb("runas"); }\n');
  assert.deepEqual(elevationOffences(dir, ['crates/a']), ['crates/a/src/lib.rs:2 "pkexec"', 'crates/a/src/lib.rs:4 "runas"']);
});
