// C30: a Rust test does not assert that a product's grace period was long enough for this machine (rule 40; lesson "Tests that measure
// the wall clock fail under load"). Inside a `#[test]` fn, a non-negated `assert!`/`assert_eq!`/`assert_ne!` over `.close()` or
// `.close_gracefully(..)` is an error (ER-21). Two comments allow it, on the assertion's line or the line above: a hang guard,
// `// conformance: hang-guard` on a `close_gracefully` with a grace of at least 10 s and under 60 s, and
// `// conformance: grace-free — <why>` when the thing has ended already.
// A clock read in a test is C201's matter (tools/paddock-dev/src/check/c201.rs), in the folders it names. The half of this check that
// only warned about clocks and sleeps, and its allow list, went in January 2027 (decision 2155 of 2027-01-02).
import { maskRust } from '../util/mask-rust.mjs';
import { error, unwaivable } from '../finding.mjs';

const HANG_GUARD = /conformance:\s*hang-guard/;
const MIN_GUARD_MS = 10_000;
/** CI's budget for one test: nextest's ci profile reports it slow after 30 s and kills it after 2 periods (60 s). A hang
 * guard at or above it never reports: the test is killed first, without its diagnostics. */
const CI_TEST_BUDGET_MS = 60_000;
const OVER_BUDGET = (ms, text) => `a hang guard of ${ms / 1000} s is at or above CI's 60 s test budget (nextest kills the test first, without its message): ${text}`;
const OVER_BUDGET_FIX = 'Lower the guard below 60 s (40 s is over three times the slowest browser exit measured under load, 11.7 s, docs/benchmarks.md).';

/** `text` with comments and the insides of every literal blanked (newlines kept), so braces and parentheses in them do not count: rustc's own lexing, the one the other checks share (raw strings, `cr".."`, nested block comments). */
export const mask = maskRust;

/** Index of the bracket closing the one at `open` (in masked text), or -1. */
function closing(text, open) {
  const [o, c] = text[open] === '{' ? ['{', '}'] : ['(', ')'];
  let depth = 0;
  for (let i = open; i < text.length; i++) {
    if (text[i] === o) depth++;
    else if (text[i] === c && --depth === 0) return i;
  }
  return -1;
}

/** The smallest hang-guard limit written as `Duration::from_secs(N)` / `from_millis(N)` in `args`, in ms (null when none is written). */
function literalLimitMs(args) {
  const limits = [...args.matchAll(/from_(secs|millis)\s*\(\s*([\d_]+)\s*\)/g)].map((m) => Number(m[2].replace(/_/g, '')) * (m[1] === 'secs' ? 1000 : 1));
  return limits.length ? Math.min(...limits) : null;
}

/** Calls that wait out a product's grace period and answer whether it was enough: `.close()` with no argument (a browser's own) and `.close_gracefully(..)`. `.close(id)` (a store, a renderer) is something else. */
const GRACE_CALL = /\.close\s*\(\s*\)|\.close_gracefully\s*\(/;
/** The waiver of an assert over a call that cannot wait: `// conformance: grace-free — <why>` (the thing has ended already, so no grace is waited out). */
const GRACE_FREE = /conformance:\s*grace-free\s*[—–-]+\s*(\S.{2,})/;

/**
 * Asserts over a call that waits out a grace period, in `#[test]` fns of a Rust file: [{ line, text, call, waiver, limitMs }].
 * `waiver` is 'grace-free' (with a reason), 'hang-guard' (only for `close_gracefully`, whose limit `limitMs` is the literal
 * `Duration` written, null when none) or null. Negated asserts (`assert!(!b.close_gracefully(Duration::ZERO))`: forced end,
 * nothing waited for) are not reported.
 */
export function graceAsserts(source) {
  const masked = mask(source);
  const raw = source.split('\n');
  const out = [];
  for (const t of masked.matchAll(/#\[(?:[\w]+::)*test(?:\([^)]*\))?\]/g)) {
    const fn = /\bfn\s+\w+[^{;]*\{/.exec(masked.slice(t.index));
    if (!fn) continue;
    const open = t.index + fn.index + fn[0].length - 1;
    const end = closing(masked, open);
    if (end < 0) continue;
    const body = masked.slice(open, end);
    for (const a of body.matchAll(/\b(?:debug_)?assert(?:_eq|_ne)?!\s*\(/g)) {
      const start = open + a.index + a[0].length - 1;
      const stop = closing(masked, start);
      if (stop < 0) continue;
      const args = masked.slice(start, stop);
      const call = GRACE_CALL.exec(args);
      if (!call || /^\(\s*!/.test(args)) continue;
      const line = masked.slice(0, start).split('\n').length;
      const near = [raw[line - 1] ?? '', raw[line - 2] ?? ''];
      const gracious = call[0].includes('close_gracefully');
      const waiver = near.some((l) => GRACE_FREE.test(l)) ? 'grace-free' : gracious && near.some((l) => HANG_GUARD.test(l)) ? 'hang-guard' : null;
      out.push({ line, text: (raw[line - 1] ?? '').trim().slice(0, 100), call: call[0], waiver, limitMs: gracious ? literalLimitMs(args) : null });
    }
  }
  return out;
}

/** The findings of one Rust file `f` with text `text`. */
export function findingsIn(f, text) {
  const out = [];
  for (const a of graceAsserts(text)) {
    if (a.waiver === 'grace-free') continue;
    if (a.waiver === 'hang-guard') {
      if (a.limitMs !== null && a.limitMs < MIN_GUARD_MS) out.push(error('C30', 40, f, a.line, `a hang guard of ${a.limitMs} ms is too tight to be one: ${a.text}`, 'Raise the grace to at least 10 s (the exit is waited for on the condition, so a long guard costs nothing), or assert the mechanism instead.'));
      else if (a.limitMs !== null && a.limitMs >= CI_TEST_BUDGET_MS) out.push(error('C30', 40, f, a.line, OVER_BUDGET(a.limitMs, a.text), OVER_BUDGET_FIX));
      continue;
    }
    out.push(error('C30', 40, f, a.line, `asserts that a call outlasted by load finished within its grace: ${a.text}`, 'Wait for the exit on the condition with a hang guard (`close_gracefully(Duration::from_secs(40))` with `// conformance: hang-guard`: over three times the slowest exit measured under load, 11.7 s, and under CI\'s 60 s test kill), assert the mechanism, not the budget, or, when the thing has ended already, say so with `// conformance: grace-free — <why>` (lesson "Chromium tests compared a loaded machine with a product timeout").'));
  }
  return out;
}

export default {
  id: 'C30',
  scope: 'root',
  mode: 'gate',
  title: 'Rust tests do not assert that a grace period was long enough',
  rule: 40,
  run(ctx) {
    const out = [];
    for (const f of ctx.files()) {
      if (!f.endsWith('.rs')) continue;
      const text = ctx.read(f);
      if (text === null || text === undefined) {
        out.push(unwaivable(error('C30', 40, f, 1, `not measured: ${f} could not be read, so an assertion over a grace period in it cannot be seen`, 'Make the file readable and run the check again.'), 'not-measured'));
      } else out.push(...findingsIn(f, text));
    }
    return out;
  },
};
