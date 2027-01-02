import assert from 'node:assert/strict';
import { test } from 'node:test';
import c30, { graceAsserts, mask } from '../src/checks/C30-wall-clock.mjs';
import { findingsOf, makeApp } from './helpers.mjs';

const wrap = (body) => `use std::time::*;\n#[test]\nfn it() {\n${body}\n}\n`;

test('mask keeps newlines and blanks comments and strings', () => {
  const m = mask('a // x\n"b{" /* c\n d */ e');
  assert.equal(m.split('\n').length, 3);
  assert.ok(!m.includes('{') && !m.includes('x'));
});

test('C30 through the runner: an assertion over a product grace period is an error (ER-21); a hang guard or grace-free waiver is not', async () => {
  const f = await findingsOf('C30', makeApp({ 'crates/a/tests/close.rs': wrap('    assert!(b.close(), "ends by itself");') }));
  assert.equal(f.length, 1);
  assert.equal(f[0].severity, 'error');
  assert.match(f[0].message, /within its grace/);
  const g = await findingsOf('C30', makeApp({ 'crates/a/tests/g.rs': wrap('    assert!(b.close_gracefully(Duration::from_secs(5)));') }));
  assert.equal(g[0].severity, 'error');
  const guarded = wrap('    // conformance: hang-guard — only stops a browser that never exits\n    assert!(b.close_gracefully(Duration::from_secs(40)));');
  assert.deepEqual(await findingsOf('C30', makeApp({ 'crates/a/tests/h.rs': guarded })), []);
  const ended = wrap('    // conformance: grace-free — it ended already\n    assert!(b.close(), "a second close");');
  assert.deepEqual(await findingsOf('C30', makeApp({ 'crates/a/tests/e.rs': ended })), []);
});

test('C30 hang guards at or above the CI test budget (60 s) are flagged: CI kills the test before the guard reports', async () => {
  const long = wrap('    // conformance: hang-guard — only stops a browser that never exits\n    assert!(b.close_gracefully(Duration::from_secs(120)));');
  const f = await findingsOf('C30', makeApp({ 'crates/a/tests/l.rs': long }));
  assert.equal(f.length, 1);
  assert.equal(f[0].severity, 'error');
  assert.match(f[0].message, /60 s/);
  const ok = wrap('    // conformance: hang-guard — only stops a browser that never exits\n    assert!(b.close_gracefully(Duration::from_secs(40)));');
  assert.deepEqual(await findingsOf('C30', makeApp({ 'crates/a/tests/ok.rs': ok })), []);
  const err = await findingsOf('C30', makeApp({ 'crates/a/tests/e.rs': wrap('    assert!(b.close());') }));
  assert.match(err[0].fix, /from_secs\(40\)/);
});

test('C30 grace: assert! over close() or close_gracefully() is flagged, waivers and other calls are not', () => {
  assert.equal(graceAsserts(wrap('    assert!(b.close(), "ends by itself");')).length, 1);
  assert.equal(graceAsserts(wrap('    assert!(b.close_gracefully(Duration::from_secs(5)));'))[0].waiver, null);
  const [g] = graceAsserts(wrap('    // conformance: hang-guard — only stops a browser that never exits\n    assert!(b.close_gracefully(Duration::from_secs(40)));'));
  assert.deepEqual([g.waiver, g.limitMs], ['hang-guard', 40_000]);
  assert.equal(graceAsserts(wrap('    // conformance: grace-free — it ended already\n    assert!(b.close(), "a second close");'))[0].waiver, 'grace-free');
  // A hang-guard comment does not waive a bare close() (its grace is fixed), and a grace-free one needs a reason.
  assert.equal(graceAsserts(wrap('    // conformance: hang-guard\n    assert!(b.close());'))[0].waiver, null);
  assert.equal(graceAsserts(wrap('    // conformance: grace-free\n    assert!(b.close());'))[0].waiver, null);
  assert.deepEqual(graceAsserts(wrap('    b.close();\n    assert!(!dir.exists());')), []);
  assert.deepEqual(graceAsserts('fn helper(b: &mut B) { assert!(b.close()); }\n'), []);
  assert.deepEqual(graceAsserts(wrap('    // assert!(b.close());\n    let s = "assert!(b.close())";')), []);
});

test('C30 grace: close(id), negated asserts and other close_* names are not the browser close', () => {
  assert.deepEqual(graceAsserts(wrap('    assert!(s.close(id));')), []);
  assert.deepEqual(graceAsserts(wrap('    assert_eq!(store.close(7), Ok(()));')), []);
  assert.deepEqual(graceAsserts(wrap('    assert!(!b.close_gracefully(Duration::ZERO));')), []);
  assert.deepEqual(graceAsserts(wrap('    assert!( ! b.close_gracefully(Duration::ZERO), "forced");')), []);
  assert.deepEqual(graceAsserts(wrap('    assert!(window.close_all());')), []);
});

test('C30 grace: a guarded close_gracefully of under 10 s is too tight', async () => {
  const tight = wrap('    // conformance: hang-guard\n    assert!(b.close_gracefully(Duration::from_millis(200)));');
  assert.equal(graceAsserts(tight)[0].limitMs, 200);
  const f = await findingsOf('C30', makeApp({ 'crates/a/tests/t.rs': tight }));
  assert.equal(f.length, 1);
  assert.equal(f[0].severity, 'error');
  assert.match(f[0].message, /too tight/);
  const ok = wrap('    // conformance: hang-guard\n    assert!(b.close_gracefully(Duration::from_secs(40)));');
  assert.deepEqual(await findingsOf('C30', makeApp({ 'crates/a/tests/t.rs': ok })), []);
});

test('C30 grace through the runner: one finding for an unguarded assert over close()', async () => {
  const f = await findingsOf('C30', makeApp({ 'crates/a/tests/b.rs': wrap('    assert!(b.close());'), 'crates/a/tests/ok.rs': wrap('    b.close();') }));
  assert.equal(f.length, 1);
  assert.equal(f[0].file, 'crates/a/tests/b.rs');
});

test('C30: a tree without an allow list is looked at, a clock or a sleep in a test is not its matter, and a file that cannot be read is not a pass', async () => {
  const clock = wrap('    let t = Instant::now();\n    assert!(t.elapsed() < Duration::from_millis(700));\n    std::thread::sleep(Duration::from_millis(5));');
  assert.deepEqual(await findingsOf('C30', makeApp({ 'crates/a/tests/clock.rs': clock })), []);
  const [unread] = c30.run({ files: () => ['crates/a/tests/gone.rs'], read: () => null });
  assert.deepEqual([unread.severity, unread.unwaivable, unread.outcome], ['error', true, 'not-measured']);
});
