import assert from 'node:assert/strict';
import { test } from 'node:test';
import check, { writeAtomicSites } from '../src/checks/C169-write-atomic.mjs';

const lines = (text, file = 'crates/a/src/x.rs') => writeAtomicSites(text, file).map((s) => s.line);

test('C169: a hand-written temporary file and rename is flagged (the avatar and the reuse store)', () => {
  assert.deepEqual(lines('fn w(path: &Path, bytes: &[u8]) -> io::Result<()> {\n    let tmp = path.with_extension("tmp");\n    std::fs::write(&tmp, bytes)?;\n    std::fs::rename(&tmp, path)\n}\n'), [4]);
  assert.deepEqual(lines('fn w() {\n    let _ = fs::rename(tmp_path, to);\n}\n'), [2]);
  assert.deepEqual(lines('fn w(&self) {\n    std::fs::rename(&self.tmp, &self.path).ok();\n}\n'), [2]);
  assert.deepEqual(lines('async fn w() {\n    tokio::fs::rename(&temp_file, to).await.ok();\n}\n'), [2]);
  assert.deepEqual(lines('fn w() {\n    std::fs::write(&tmp, b).and_then(|()| std::fs::rename(&tmp, &path))\n}\n'), [2]);
});

test('C169: streaming writers, moves, rotations, tests, paddock-env, comments, strings and waivers are fine', () => {
  assert.deepEqual(lines('fn w() {\n    std::fs::rename(&part, &dest)?;\n    std::fs::rename(staging, dest)?;\n    std::fs::rename(&path, &aside)?;\n}\n'), []);
  assert.deepEqual(lines('fn w() {\n    // std::fs::rename(&tmp, p)\n    let s = "std::fs::rename(&tmp, p)";\n}\n'), []);
  assert.deepEqual(lines('fn w() {\n    // conformance: write-atomic — the rename claims the name, a lock\n    fs::rename(&tmp, &m).ok();\n}\n'), []);
  assert.deepEqual(lines('fn p() {}\n#[cfg(test)]\nmod tests {\n    fn t() {\n        std::fs::rename(&tmp, &p).unwrap();\n    }\n}\n'), [], 'a test module');
  assert.deepEqual(lines('fn w() {\n    std::fs::rename(&tmp, p)?;\n}\n', 'crates/paddock-env/src/atomic.rs'), [], 'the shared implementation');
  assert.deepEqual(lines('fn w() {\n    std::fs::rename(&tmp, p)?;\n}\n', 'crates/a/tests/it/x.rs'), [], 'an integration test');
  assert.deepEqual(lines('fn w() {\n    std::fs::rename(&attempt, p)?;\n    std::fs::rename(&timeline, p)?;\n}\n'), [], 'a name that only contains the letters');
});

test('C169: in Debrief a write straight to a file is flagged, unless it says why it is fine', () => {
  const debrief = 'apps/debrief/crates/a/src/x.rs';
  assert.deepEqual(lines('fn w() {\n    std::fs::write(&req.path, text)?;\n    let f = File::create(\n        &target)?;\n    fs::write(target.path(), b)\n}\n', debrief), [2, 3, 5]);
  assert.deepEqual(lines('fn w() {\n    std::fs::write(&part, b)?;\n    let f = File::create(&self.tmp)?;\n    std::fs::write(staging.join("a"), b)?;\n}\n', debrief), [], 'not the real file yet');
  assert.deepEqual(lines('fn w() {\n    // conformance: write-atomic — a fresh private folder\n    std::fs::write(&file, b)?;\n}\n', debrief), []);
  assert.deepEqual(lines('fn w() {\n    // conformance: write-atomic\n    std::fs::write(&file, b)?;\n}\n', debrief), [3], 'without a reason');
  assert.deepEqual(lines('fn w() {\n    // std::fs::write(&file, b)\n    fs::read(&file)?;\n    BigFile::create(&file)?;\n}\n#[cfg(test)]\nmod tests {\n    fn t() {\n        std::fs::write(&p, b).unwrap();\n    }\n}\n', debrief), []);
  for (const f of ['crates/a/src/bin/fake_child.rs', 'crates/a/src/testing.rs', 'fuzz/fuzz_targets/a.rs']) {
    assert.deepEqual(lines('fn w() {\n    std::fs::write(&p, b)?;\n}\n', `apps/debrief/${f}`), [], f);
  }
  assert.deepEqual(lines('fn w() {\n    std::fs::write(&p, b)?;\n}\n', 'apps/dyno/crates/a/src/x.rs'), [], 'the other apps');
});

test('C169: a hand-written rename is an error, not a warning (blocking, ER-41)', () => {
  const ctx = { files: () => ['crates/a/src/x.rs'], read: () => 'fn w() {\n    std::fs::rename(&tmp, p)?;\n}\n' };
  const found = check.run(ctx);
  assert.equal(found.length, 1);
  assert.equal(found[0].severity, 'error');
  assert.equal(check.mode, 'gate');
});
