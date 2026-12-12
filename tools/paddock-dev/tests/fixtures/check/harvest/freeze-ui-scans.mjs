// Freezes the real-tree answer of the 11 UI-scan checks (C33, C43, C45, C48, C50, C51, C61, C136, C137, C138, C156; WP-14 of the Rust
// tooling plan) while their JavaScript modules exist: run it from a checkout that still has them (the base of feat/check-ui-scans,
// d08b5a8a9), with this repository's node_modules:
//
//   node tools/paddock-dev/tests/fixtures/check/harvest/freeze-ui-scans.mjs <repo> <out.json>
//
// One run for the root (app `paddock`, every check whose scope reaches the root) and one for each app as its own tree (`apps/<app>`, app
// `<app>`, all 11). A run keeps the files its checks read that hold one of their tokens (a file with none cannot change an answer) and
// the files those name (contracts, workflows, templates), stored once by repository path; the script then runs the JavaScript host over the frozen copy and fails unless
// its answer equals the answer over the real tree, so the selection is proven, not assumed. Token-shaped test strings are redacted
// (redact.mjs, same length), and host names are masked by class (C186, ER-62). The Rust host is held to `js` of each run by tests/it/check_ui_scans_frozen.rs.
import { readFileSync, existsSync, statSync, mkdtempSync, mkdirSync, writeFileSync, rmSync, readdirSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { tmpdir } from 'node:os';
import { pathToFileURL } from 'node:url';
import { execFileSync } from 'node:child_process';
import { redactSecrets } from './redact.mjs';

const [repo, out] = process.argv.slice(2);
const { runChecks } = await import(pathToFileURL(join(repo, 'conformance/src/runner.mjs')).href);
const ALL = ['C33', 'C43', 'C45', 'C48', 'C50', 'C51', 'C61', 'C136', 'C137', 'C138', 'C156'];
// The files of HEAD's tree (the base the golden is recorded at), not the index: work in progress is not frozen.
const tracked = execFileSync('git', ['ls-tree', '-r', '-z', '--name-only', 'HEAD'], { cwd: repo, encoding: 'utf8' }).split('\0').filter(Boolean);

/** The files of one run (paths relative to its root) the checks may read, each kept when its token test passes. */
function select(rootRel, real) {
  const pre = rootRel ? `${rootRel}/` : '';
  const files = tracked.filter((f) => f.startsWith(pre)).map((f) => f.slice(pre.length));
  const text = (f) => {
    const p = join(repo, pre, f);
    if (!existsSync(p) || !statSync(p).isFile()) return null;
    const b = readFileSync(p);
    return b.includes(0) ? null : b.toString('utf8');
  };
  const keep = new Set();
  // A check that judges each file alone keeps the files the real run reported (for that check) and the files with its waiver: a file
  // with neither cannot change its answer. The other checks keep every file with one of their tokens.
  const reported = (id) => new Set([...real.findings, ...real.waived].filter((x) => x.check === id).map((x) => x.file));
  const r45 = reported('C45'), r51 = reported('C51'), r136 = reported('C136'), r138 = reported('C138'), r156 = reported('C156');
  const has = (f, re) => {
    const t = text(f);
    return t !== null && re.test(t);
  };
  for (const f of files) {
    // C33: the app's specs that run axe, walk the keyboard or test the accent, and its contracts.
    if (f.startsWith('app/') && (/\.(?:spec|test)\.[mc]?[jt]sx?$/.test(f) || /(^|\/)e2e\/.*\.[mc]?[jt]sx?$/.test(f)) && has(f, /axeViolations|axeInThemes|axeTargets|axeEveryDialog|AxeBuilder|expectTabOrder|expectReachableByKeyboard|unreachableByKeyboard|expectEscapeReturnsFocus|tabWalk|accentProblems/)) keep.add(f);
    if (/\/dialog-contracts\.(ts|json)$/.test(f)) keep.add(f);
    // C43: sticky rules.
    if (/(^|\/)(src|projects)\/.*\.(ts|scss|css)$/.test(f) && has(f, /position\s*:\s*sticky/i)) keep.add(f);
    // C45: the files it reported.
    if (r45.has(f)) keep.add(f);
    // C48 and C50: the src-tauri manifests and capabilities; C50's tests and sources that hold what it reads.
    if (/(^|\/)src-tauri\/Cargo\.toml$/.test(f)) keep.add(f);
    if (/(^|\/)src-tauri\/capabilities\/[^/]+\.json$/.test(f)) keep.add(f);
    if (/(^|\/)src-tauri\/tests\/.*\.rs$/.test(f) && has(f, /paddock_shell::testing/)) keep.add(f);
    if (/(^|\/)src-tauri\/src\/.*\.rs$/.test(f) && has(f, /paddock_window::tauri|\.setup|paddock_shell::logging::install|paddock_log::/)) keep.add(f);
    // C51: the files it reported and the files with its waiver beside a timed wait.
    if (r51.has(f) || (f.endsWith('.rs') && has(f, /\/\/\s*(?:cap|external|shutdown|ui|pace):/) && has(f, /Duration|Deadline::after|recv_timeout|wait_timeout|Instant::now/))) keep.add(f);
    // C61: the app's angular.json and the stylesheets that name Material.
    if (f === 'app/angular.json' || (/^app\/src\/.*\.scss$/.test(f) && has(f, /mat\./))) keep.add(f);
    // C136: the files it reported.
    if (r136.has(f)) keep.add(f);
    // C137: e2e specs that name the kit, every app contract and the workflows they name.
    if (/\/app\/e2e\/.+\.ts$/.test(f) && has(f, /paddock-e2e/)) keep.add(f);
    if (/^apps\/[^/]+\/paddock\.ci\.json$/.test(f)) {
      keep.add(f);
      try {
        const w = JSON.parse(text(f) ?? '').workflow;
        if (typeof w === 'string' && files.includes(`.gitea/workflows/${w}`)) keep.add(`.gitea/workflows/${w}`);
      } catch {}
    }
    // C138: the files it reported and the files with its waiver.
    if (r138.has(f) || (f.endsWith('.ts') && has(f, /conformance:\s*owned-scroll/))) keep.add(f);
    // C156: the files it reported.
    if (r156.has(f)) keep.add(f);
  }
  return [...keep].sort().map((f) => [f, text(f)]).filter(([, t]) => t !== null).map(([f, t]) => [f, neutral(redactSecrets(t).text)]);
}

/**
 * Host names by class, so no frozen file names a machine or the project's server (C186, ER-62: a test holds invented values): a
 * `<name>.<domain>.net` host and a runner label of the `<letter>-<letters><digits>` form have their letters and digits masked with `x`,
 * the same length, so no offset or line moves; the run below proves no answer did.
 */
const HOSTS = [/\b[a-z0-9-]+\.[a-z0-9-]+\.net\b/g, /\b[a-z]-[a-z]{3,}\d+\b/g];
const neutral = (t) => HOSTS.reduce((acc, re) => acc.replace(re, (m) => m.replace(/[a-z0-9]/g, 'x')), t);

const shared = (r) => ({ app: r.app, checks: r.checks, findings: r.findings, waived: r.waived, errors: r.errors, warnings: r.warnings });

async function runOver(dir, app, only) {
  return shared(await runChecks({ root: dir, app, only, options: { baseRef: 'origin/main' } }));
}

const runs = [{ root: '', app: 'paddock', only: ALL.filter((c) => c !== 'C33') }];
for (const a of readdirSync(join(repo, 'apps')).sort()) runs.push({ root: `apps/${a}`, app: a, only: ALL });

// Each file once, by its repository path; a run reads the files under its root.
const table = new Map();
for (const run of runs) {
  run.real = await runOver(join(repo, run.root), run.app, run.only);
  for (const [p, t] of select(run.root, run.real)) table.set(run.root ? `${run.root}/${p}` : p, t);
}
const all = [...table].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
const result = [];
for (const run of runs) {
  const pre = run.root ? `${run.root}/` : '';
  const files = all.filter(([p]) => p.startsWith(pre)).map(([p, t]) => [p.slice(pre.length), t]);
  const dir = mkdtempSync(join(tmpdir(), 'frozen-ui-'));
  for (const [p, t] of files) {
    mkdirSync(dirname(join(dir, p)), { recursive: true });
    writeFileSync(join(dir, p), t);
  }
  const frozen = await runOver(dir, run.app, run.only);
  rmSync(dir, { recursive: true, force: true });
  const real = run.real;
  if (JSON.stringify(frozen) !== JSON.stringify(real)) {
    console.error(`${run.root || '.'}: the frozen copy answers differently from the real tree`);
    console.error(JSON.stringify({ frozen: frozen.findings, real: real.findings }, null, 1));
    process.exit(1);
  }
  result.push({ root: run.root, app: run.app, only: run.only, js: frozen });
  console.log(`${run.root || '.'}: ${files.length} files, ${frozen.findings.length} findings, ${frozen.waived.length} waived`);
}
writeFileSync(out, `${JSON.stringify({ files: all, runs: result }, null, 1)}\n`);
