// Freezes the real-tree answer of the repository and workflow checks of WP-13 (C06, C114, C116, C117, C167, C172) while their JavaScript
// modules exist: run it from a checkout that still has them (the base of feat/check-repo-doc-scans, bd9b8950f), with this repository's
// node_modules:
//
//   node tools/paddock-dev/tests/fixtures/check/harvest/freeze-repo-doc-scans.mjs <repo> <out.json>
//
// One run over the root as `paddock` (every one of them reaches the root; C114 and C116 list the files through git, so the frozen copy is
// a git checkout with every file added). It keeps the files the checks read: the workflows (C06, C117, C167), the scripts a workflow
// that passes a signing key names (C06), the composite actions (C117), the contracts (C114, C167), the Cargo workspaces and nextest configs (C114; a lockfile's text is never
// read, so it is kept empty), the registry and the generated files no entry covers (C116), one file for each `outputs` glob of the
// registry (empty unless another check reads it, so a glob still matches), and the local gate code that names a container or VM tool
// (C172). The script then runs the JavaScript host over the frozen copy and fails unless its answer equals the answer over the real tree,
// so the selection is proven, not assumed. Token-shaped strings are redacted (redact.mjs) and host names masked by class (C186, ER-62),
// both at the same length. The Rust host is held to `js` by tests/it/check_repo_doc_scans_frozen.rs.
import { readFileSync, existsSync, statSync, mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { tmpdir } from 'node:os';
import { pathToFileURL } from 'node:url';
import { execFileSync } from 'node:child_process';
import { redactSecrets } from './redact.mjs';

const [repo, out] = process.argv.slice(2);
const { runChecks } = await import(pathToFileURL(join(repo, 'conformance/src/runner.mjs')).href);
const { parseRegistry, globRegex } = await import(pathToFileURL(join(repo, 'conformance/src/checks/C116-generator-registry.mjs')).href);
const ONLY = ['C06', 'C114', 'C116', 'C117', 'C167', 'C172'];
// The files of HEAD's tree (the base the golden is recorded at), not the index: work in progress is not frozen.
const tracked = execFileSync('git', ['ls-tree', '-r', '-z', '--name-only', 'HEAD'], { cwd: repo, encoding: 'utf8' }).split('\0').filter(Boolean);
const text = (f) => {
  const p = join(repo, f);
  if (!existsSync(p) || !statSync(p).isFile()) return null;
  const b = readFileSync(p);
  return b.includes(0) ? null : b.toString('utf8');
};

const HOSTS = [/\b[a-z0-9-]+\.[a-z0-9-]+\.net\b/g, /\b[a-z]-[a-z]{3,}\d+\b/g];
const neutral = (t) => HOSTS.reduce((acc, re) => acc.replace(re, (m) => m.replace(/[A-Za-z0-9]/g, 'x')), t);
const shared = (r) => ({ app: r.app, checks: r.checks, findings: r.findings, waived: r.waived, errors: r.errors, warnings: r.warnings });
const runOver = async (dir) => shared(await runChecks({ root: dir, app: 'paddock', only: ONLY, options: { baseRef: 'origin/main' } }));

const real = await runOver(repo);
const keep = new Map(); // path -> text
const add = (f, t = text(f)) => {
  if (t !== null && !keep.has(f)) keep.set(f, t);
};
const has = (f, re) => {
  const t = text(f);
  return t !== null && re.test(t);
};
const VM = /docker|podman|nerdctl|orb|vmrun|linux-container\.sh/;
const IN_SCOPE = /^(?:tools\/paddock-dev\/src\/[^]+\.rs|crates\/[^/]+\/src\/[^]+\.rs|apps\/[^/]+\/scripts\/[^]+|tools\/githooks\/.+|lefthook\.ya?ml)$/;
for (const f of tracked) {
  if (/^\.gitea\/workflows\/[^/]+\.ya?ml$/.test(f)) {
    add(f);
    // C06 reads a named script only for a step that passes a signing key: the scripts of a workflow that names one.
    if (!/TAURI_SIGNING_PRIVATE_KEY|TAURI_UPDATER_PUBKEY/.test(text(f) ?? '')) continue;
    for (const p of new Set(text(f)?.match(/[\w./-]+\.(?:sh|mjs)\b/g) ?? [])) {
      const s = p.replace(/^\.\//, '');
      if (tracked.includes(s)) add(s);
    }
  }
  if (/^\.gitea\/actions\/.+\/action\.ya?ml$/.test(f)) add(f);
  if (/(?:^|\/)paddock\.ci\.json$/.test(f)) add(f);
  if (/(?:^|\/)\.config\/nextest[^/]*\.toml$/.test(f)) add(f);
  if (/(?:^|\/)Cargo\.lock$/.test(f)) {
    add(f, '');
    const manifest = f.replace(/Cargo\.lock$/, 'Cargo.toml');
    if (tracked.includes(manifest)) add(manifest);
  }
  if (IN_SCOPE.test(f) && has(f, VM)) add(f);
}
add('docs/generators.toml');
// C116: the generated files no entry covers (the real run's findings), and one tracked file for each outputs glob.
for (const x of real.findings.filter((x) => x.check === 'C116' && x.file !== 'docs/generators.toml')) add(x.file);
for (const e of parseRegistry(text('docs/generators.toml'))) {
  for (const g of e.outputs) {
    const re = globRegex(g);
    if ([...keep.keys()].some((f) => re.test(f))) continue;
    const hit = tracked.find((f) => re.test(f));
    if (hit) add(hit, '');
  }
}

const files = [...keep].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)).map(([f, t]) => [f, neutral(redactSecrets(t).text)]);
const dir = mkdtempSync(join(tmpdir(), 'frozen-repo-doc-'));
for (const [p, t] of files) {
  mkdirSync(dirname(join(dir, p)), { recursive: true });
  writeFileSync(join(dir, p), t);
}
const git = (...args) => execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.invalid', ...args], { cwd: dir, encoding: 'utf8' });
git('init', '-q');
git('add', '.');
const frozen = await runOver(dir);
rmSync(dir, { recursive: true, force: true });
if (JSON.stringify(frozen) !== JSON.stringify(real)) {
  console.error('the frozen copy answers differently from the real tree');
  const key = (x) => `${x.check} ${x.file}:${x.line} ${x.message}`;
  const a = new Set(frozen.findings.map(key));
  const b = new Set(real.findings.map(key));
  console.error(JSON.stringify({ onlyFrozen: [...a].filter((k) => !b.has(k)), onlyReal: [...b].filter((k) => !a.has(k)) }, null, 1));
  process.exit(1);
}
console.log(`.: ${files.length} files, ${frozen.findings.length} findings, ${frozen.waived.length} waived`);
writeFileSync(out, `${JSON.stringify({ files, runs: [{ root: '', app: 'paddock', only: ONLY, js: frozen }] }, null, 1)}\n`);
