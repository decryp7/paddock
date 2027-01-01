// C169: a file is written whole through `paddock_env::write_atomic`, never by a hand-written "write a temporary file, then rename"
// (user decision 2026-11-25; the ER-21 class: two writers that shared one temporary name lost data twice, Spotter's avatar
// `write_atomic` with `path.with_extension("tmp")` and the pre-push reuse store). `paddock_env::write_atomic` (and
// `write_atomic_created` where the caller creates the file, for a mode or a security descriptor) names its temporary file with a
// per-process counter, flushes it, renames it and removes it on failure, so concurrent writers never share one.
//
// Flagged, in Rust production code (test items are not read; comments and string insides are masked) outside `crates/paddock-env/`:
// a `rename(` call (`std::fs::rename`, `fs::rename`, `tokio::fs::rename`) whose first argument is a name that says it is a temporary
// file: `tmp`, `temp` or a name made of them (`tmp_path`, `self.tmp`, `temp_file`). Streaming writers (`.part` downloads, a zip or a
// segment written in pieces), directory moves and rotations name their source `part`, `staging`, `aside` and so on and are not
// flagged; a site that is fine anyway (a rename used as a lock claim) carries `// conformance: write-atomic — <why>` on its line or
// the line above.
//
// In Debrief (`apps/debrief/`) writing straight to a file is flagged too: `fs::write(` and `File::create(`. After a crash, a full disk or a
// cancel half a file would stand under the name that the user chose, and the older file of that name would be gone. A file whose name says
// that it is not the real one yet (`part`, `tmp`, a file in `staging`) is fine, and so are the stand-ins and fuzz programs that only tests
// start. A private folder or one that is new says so in the same comment.
//
// What this check doesn't see, so look for it yourself: `OpenOptions` or `File::options` with `truncate`, `fs::copy` over a file, a `write`
// that was imported by its name, `persist` of a temporary file, a library that gets the path and writes by itself, and the rights of the new
// file. It believes names: a file called `part`, `tmp` or `staging` passes whatever it is, and so does everything in `testing.rs`, `fake.rs`
// and `fake_*.rs`.
// ER-41: blocking since fix/rule54-record-write-atomic fixed the last four sites (0 findings on the real tree); first green run: CI trial 9999 (head 8b4cc0e1b, onto origin/main).
import { error } from '../finding.mjs';
import { withoutTestItems } from '../util/rust-test-items.mjs';
import { maskRust } from '../util/mask-rust.mjs';

const WAIVER = /conformance:\s*write-atomic\s*[—–-]+\s*\S.{2,}/;
const SKIP_PATH = /(?:^|\/)(?:target|vendor)\/|(?:^|\/)fixtures?\/|^crates\/paddock-env\/|(?:^|\/)(?:tests|benches|examples)\/.+\.rs$|(?:^|\/)tests\.rs$|_tests?\.rs$|^apps\/debrief\/docs\/research\//;
// `rename(` after an optional path (`std::fs::`, `fs::`, `tokio::fs::`), then the first argument: `&`, `self.`, `mut`-less names.
const SITE = /(?<![\w.])(?:(?:std|tokio)::)?(?:fs::)?rename\s*\(\s*&?\s*(?:self\.)?([A-Za-z_]\w*)\b/g;
const TEMPORARY = /^(?:tmp|temp)(?:_\w+|\d*)$|^\w+_(?:tmp|temp)$/;
// `fs::write(` and `File::create(` with any path before them, then the name of the file.
const STRAIGHT = /(?<![\w.])(?:\w+::)*(?:fs::write|File::create)\s*\(\s*&?\s*(?:self\.)?(\w*)/g;
const NOT_YET = /^(?:part|partial|staging)$/;
const TEST_PROGRAM = /(?:^|\/)(?:fuzz\/|fake\.rs$|fake_\w+\.rs$|testing\.rs$|test_scratch\.rs$)/;
const DEBRIEF = /^apps\/debrief\//;
const FIX_STRAIGHT = 'Use `paddock_env::write_atomic(path, bytes, private)`, or `paddock_env::write_atomic_with(path, |new| ...)` for content that comes in pieces: the older file stays until the new one is whole. Where nobody can lose a file, say so on the line or the line above: `// conformance: write-atomic — <why>`.';
const FIX = 'Write the bytes with `paddock_env::write_atomic(path, bytes, private)` (a temporary name of its own per write, flushed, renamed, removed on failure), or `paddock_env::write_atomic_created` when the file needs a mode or a security descriptor; `From<EnvError> for std::io::Error` keeps an io::Result. A site that is fine carries `// conformance: write-atomic — <why>`.';

/** The sites of one file: [{ line, straight }], `straight` for a write without a temporary file. Empty for a file that is not Rust production code. */
export function writeAtomicSites(text, file) {
  if (!file.endsWith('.rs') || SKIP_PATH.test(file)) return [];
  const masked = withoutTestItems(maskRust(text));
  const lines = text.split('\n');
  const out = [];
  const add = (index, straight) => {
    const line = masked.slice(0, index).split('\n').length;
    if (WAIVER.test(lines[line - 1] ?? '') || WAIVER.test(lines[line - 2] ?? '')) return;
    if (!out.some((o) => o.line === line)) out.push({ line, straight });
  };
  for (const m of masked.matchAll(SITE)) {
    if (TEMPORARY.test(m[1])) add(m.index, false);
  }
  if (DEBRIEF.test(file) && !TEST_PROGRAM.test(file)) {
    for (const m of masked.matchAll(STRAIGHT)) {
      if (!NOT_YET.test(m[1]) && !TEMPORARY.test(m[1])) add(m.index, true);
    }
  }
  return out;
}

export default {
  id: 'C169',
  scope: 'root',
  mode: 'gate',
  title: 'A file is written whole through paddock_env::write_atomic, never a hand-written temporary file and rename',
  rule: 55,
  run(ctx) {
    const out = [];
    for (const f of ctx.files()) {
      if (!f.endsWith('.rs')) continue;
      const text = ctx.read(f);
      if (!text || !/rename|fs::write|File::create/.test(text)) continue;
      for (const s of writeAtomicSites(text, f)) {
        if (s.straight) out.push(error('C169', 55, f, s.line, 'writes straight to the file: a crash, a full disk or a cancel leaves half a file, and the older one is gone', FIX_STRAIGHT));
        else out.push(error('C169', 55, f, s.line, 'renames a temporary file over its target by hand: writers that share the temporary name lose data (Spotter avatar, the pre-push reuse store)', FIX));
      }
    }
    return out;
  },
};
