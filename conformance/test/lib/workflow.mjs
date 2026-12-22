// Workflow and action YAML as data, for tests: jobs, steps, `if`, `needs`, `env`, `with`, outputs. A test asserts on these
// fields, never on the file's text, so an intended edit (a reordered list, a longer `if`, a moved comment) does not break it
// and a real change (a dropped need, a lost condition) still does. New workflow tests use this helper (ER-21: three tests
// pinned YAML text and broke on intended edits; lib-usage.test.mjs keeps new ones honest).
//
// The reader is `parseYaml` of conformance/src/util/workflows.mjs.
import { readdirSync, readFileSync } from 'node:fs';
import { join, sep } from 'node:path';
import { parseYaml } from '../../src/util/workflows.mjs';
import { PADDOCK } from '../helpers.mjs';

export { parseYaml };

/** Every `.yml` and `.yaml` file below a folder, by its path from there with `/`: Gitea reads both spellings and every folder below. A list of
 *  its own that stops at the first folder or at `.yml` passes over a file that runs (tools/paddock-dev/src/ci_files.rs is the Rust one). */
export const yamlBelow = (dir) =>
  readdirSync(dir, { recursive: true }).map((f) => f.split(sep).join('/')).filter((f) => /\.ya?ml$/.test(f)).sort();
/** Every workflow by its path below `.gitea/workflows`. */
export const workflowFiles = (root = PADDOCK) => yamlBelow(join(root, '.gitea', 'workflows'));
/** Every shared action by its folder below `.gitea/actions`; one spelled `action.yaml` is refused, because the tests read `action.yml`. */
export function actionNames(root = PADDOCK) {
  const files = yamlBelow(join(root, '.gitea', 'actions')).filter((f) => /\/action\.ya?ml$/.test(f));
  const other = files.filter((f) => f.endsWith('.yaml'));
  if (other.length) throw new Error(`name the file action.yml: ${other.join(', ')}`);
  return files.map((f) => f.slice(0, -'/action.yml'.length));
}

/** A workflow or action file of the repository, parsed. */
export const loadYaml = (...rel) => parseYaml(readFileSync(join(PADDOCK, ...rel), 'utf8'));
export const loadWorkflow = (name) => loadYaml('.gitea', 'workflows', name);
export const loadAction = (name) => loadYaml('.gitea', 'actions', name, 'action.yml');

/** An expression without its `${{ }}` wrapper and with single spaces: `${{ a  &&  b }}` and `a && b` compare equal. */
export const expr = (e) => String(e ?? '').trim().replace(/^\$\{\{\s*([\s\S]*?)\s*\}\}$/, '$1').replace(/\s+/g, ' ');

/** The top-level `&&` parts of an expression (not those inside parentheses or quotes), normalised. */
export function conjuncts(e) {
  const s = expr(e);
  const out = []; let depth = 0, q = null, cur = '';
  for (let i = 0; i < s.length; i++) {
    const c = s[i];
    if (q) { cur += c; if (c === q) q = null; continue; }
    if (c === '"' || c === "'") { q = c; cur += c; continue; }
    if (c === '(') depth++;
    if (c === ')') depth--;
    if (c === '&' && s[i + 1] === '&' && depth === 0) { out.push(cur.trim()); cur = ''; i++; } else cur += c;
  }
  if (cur.trim()) out.push(cur.trim());
  return out.filter(Boolean);
}

/** A job's `needs` as a list, whatever the YAML form (absent: none). */
export const needsOf = (job) => [].concat(job?.needs ?? []);
/** A job by id, failing with the ids that exist. */
export function job(wf, id) {
  const j = wf.jobs?.[id];
  if (!j) throw new Error(`no job ${id}; jobs: ${Object.keys(wf.jobs ?? {}).join(', ')}`);
  return j;
}
/** The steps of a job (or of a composite action's `runs`). */
export const stepsOf = (j) => j?.steps ?? j?.runs?.steps ?? [];
/** A step by `id` or `name`. */
export const stepBy = (j, sel) => stepsOf(j).find((s) => s.id === sel || s.name === sel);
/** The steps of a job that `uses` the action `ref` (as written, for example `./.gitea/actions/release-verdict`). */
export const stepsUsing = (j, ref) => stepsOf(j).filter((s) => s.uses === ref);
/** Every `with:` map of a workflow: job-level (reusable workflows) and step-level, as { where, with }. */
export function withs(wf) {
  return Object.entries(wf.jobs ?? {}).flatMap(([id, j]) => [
    ...(j.with ? [{ where: id, with: j.with }] : []),
    ...stepsOf(j).filter((s) => s.with).map((s) => ({ where: `${id}/${s.name ?? s.uses ?? s.id}`, with: s.with })),
  ]);
}

/** The shell of the composite action's `run` step selected by id, name or index, with `${{ key }}` filled from `values` as the runner would. */
export function actionScript(wf, sel, values = {}) {
  const steps = stepsOf(wf);
  const st = typeof sel === 'number' ? steps[sel < 0 ? steps.length + sel : sel] : steps.find((s) => s.id === sel || s.name === sel);
  if (!st?.run) throw new Error(`no run step ${sel}`);
  return st.run.replace(/\$\{\{\s*([\w.]+)\s*\}\}/g, (_, k) => values[k] ?? (() => { throw new Error(`unexpected expression ${k}`); })());
}

/** A $GITHUB_OUTPUT file as a map: `k=v` lines and `k<<DELIM` blocks; a later write wins, as on the runner. */
export function parseOutputs(text) {
  const out = {};
  const lines = text.split('\n');
  for (let i = 0; i < lines.length; i++) {
    const heredoc = /^([^=<]+)<<(.+)$/.exec(lines[i]);
    if (heredoc) {
      const body = [];
      for (i++; i < lines.length && lines[i] !== heredoc[2]; i++) body.push(lines[i]);
      out[heredoc[1]] = body.join('\n');
    } else if (lines[i].includes('=')) {
      const at = lines[i].indexOf('=');
      out[lines[i].slice(0, at)] = lines[i].slice(at + 1);
    }
  }
  return out;
}
