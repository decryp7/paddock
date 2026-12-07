// A report-only check's warnings may not grow on a branch (user decision 302, ER-46, ER-41; rule 83). The warnings a report-only check
// keeps (after waivers) are compared with the list at the merge base, conformance/baselines/report-only-warnings.json, by `baselineGrowth`,
// the one shrink-only comparison. A warning the merge base's list lacks is an error that names it and says the way out: fix it, or waive
// it for a reason where the check allows a waiver (a waived finding is removed before this comparison, so it is never counted). The ones
// the list holds keep warning. A merge base git cannot give (a shallow checkout) is not measured, never a pass (ER-33): a warning here, an
// unwaivable error in CI (`unmeasuredFinding`). Rust host: tools/paddock-dev/src/check/report_only.rs, the same list, keys and wording.
//
// One deliberate exception to "a list absent at the merge base is an empty base" (`baselineGrowth`): the list itself has to land on the
// target branch first (a new gate starts report-only, ER-41), so until it is there the run says so in a note and compares nothing. The
// warnings are read from the run, never from the list in the tree, so deleting or emptying the list on a branch changes nothing.
import { execFileSync } from 'node:child_process';
import { baselineGrowth, isWorkTree, targetRef, unmeasuredFinding } from './baseline.mjs';
import { asBase, error, warn } from '../finding.mjs';

/** The list of the warnings that exist today, shared by both hosts. */
export const FILE = 'conformance/baselines/report-only-warnings.json';
/** The rule it enforces: lists only shrink (ER-46, docs/rules.md rule 83). */
export const RULE = 83;

const WAY_OUT = 'Fix the finding. If it is a reasoned exception, waive it where the check allows one (an entry in paddock.waivers.toml with its reason and expiry, or the check\'s own allow list or inline waiver): a waived finding is not a warning. The list is never grown by hand.';

/** A warning as the list holds it: the check, the file and the message, never a line number (it moves). */
export const entryOf = (f) => ({ check: f.check, file: f.file ?? '', message: f.message });
export const exactKey = (e) => `${e.check}\0${e.file}\0${e.message}`;
/** The check and the file: a warning whose message moved with its line pairs with a base entry nothing matches any more. */
export const looseKey = (e) => `${e.check}\0${e.file}`;

/** The entries of the list's parsed JSON; throws when it is not the list (no `warnings` array, a malformed entry). */
export function entriesOfList(json) {
  if (!Array.isArray(json?.warnings)) throw new Error('no warnings array');
  return json.warnings.map((e) => {
    if (typeof e?.check !== 'string' || typeof e?.file !== 'string' || typeof e?.message !== 'string') throw new Error('malformed entry');
    return { check: e.check, file: e.file, message: e.message };
  });
}

/** Whether the finding is one this rule counts: a plain warning, not a note about a base (those are measured against the base already). */
const counted = (f) => f.severity === 'warn' && !f.unwaivable && f.base === undefined;

const defaultGit = (cwd) => (args) => execFileSync('git', args, { cwd, encoding: 'utf8', maxBuffer: 64 << 20, stdio: ['ignore', 'pipe', 'pipe'] });

/**
 * The findings to add to a run: none when nothing grew. `checks` are the checks that ran, `findings` the run's after waivers.
 * `ctx.options.git` (a function over git's arguments) and `ctx.options.baseRef` are the tests' seams, as for the allow lists.
 */
export function reportOnlyGrowth({ ctx, checks, findings }) {
  const root = ctx.root;
  const git = ctx.options?.git ?? defaultGit(root);
  if (!root || !isWorkTree(root, git)) return [];
  // The list holds repository-root paths: a run rooted in a sub-folder (an app's own run) has other paths and nothing to compare.
  try {
    if (git(['rev-parse', '--show-prefix']).trim() !== '') return [];
  } catch {
    // git cannot say: the merge base below cannot either, and that is reported as not measured.
  }
  const ids = new Set(checks.filter((c) => c.mode === 'report-only').map((c) => c.id));
  const warnings = findings.filter((f) => ids.has(f.check) && counted(f));
  if (warnings.length === 0) return [];
  const baseRef = targetRef(ctx.options);
  const what = 'the report-only warnings list';
  const note = (g) => unmeasuredFinding(ctx, { id: 'RO', rule: RULE, file: FILE, what, g });
  let base;
  try {
    const head = git(['rev-parse', 'HEAD']).trim();
    const mb = git(['merge-base', 'HEAD', baseRef]).trim();
    base = mb === head ? git(['rev-parse', 'HEAD^1']).trim() : mb;
  } catch (e) {
    return [note({ kind: 'no-base', reason: `no merge base (${String(e.message ?? e).split('\n')[0].slice(0, 120)})` })];
  }
  try {
    git(['show', `${base}:${FILE}`]);
  } catch (e) {
    if (/does not exist|exists on disk, but not in|not in/.test(String(e.stderr ?? e.message))) {
      return [asBase(warn('RO', RULE, FILE, 1, `the report-only warnings are not compared: ${FILE} is not on the target branch yet, so the growth of ${warnings.length} warning(s) cannot be measured here; it is measured once the list has landed`, 'Nothing to fix here: land the list first (a new gate starts report-only, ER-41).'), 'note')];
    }
    return [note({ kind: 'unreadable', reason: `the list at ${base.slice(0, 9)} cannot be read` })];
  }
  const current = warnings.map(entryOf);
  const g = baselineGrowth({ root, path: FILE, current, keyOf: exactKey, looseKeyOf: looseKey, entriesOf: entriesOfList, git, baseRef });
  if (g.reason) return [note(g)];
  const byKey = new Map();
  warnings.forEach((f, i) => (byKey.get(exactKey(current[i])) ?? byKey.set(exactKey(current[i]), []).get(exactKey(current[i]))).push(f));
  return g.added
    .map((e) => byKey.get(exactKey(e))?.shift())
    .filter(Boolean)
    .map((f) => asBase({ ...error(f.check, RULE, f.file, f.line, `new report-only warning of ${f.check}, not among the warnings of ${FILE} at the merge base ${g.base.slice(0, 9)}: ${f.message} (${f.file}:${f.line}); a report-only check's warnings may not grow`, WAY_OUT), unwaivable: true }, 'growth'));
}
