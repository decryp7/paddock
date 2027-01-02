// C37: one integration-test binary per crate, and every workspace member wired up (rule 40, docs/dev-setup.md "Tests" and
// "Builds"). Recurring pattern: new test files landed as `tests/<name>.rs` (a binary each, linked separately), and new crates
// landed without a CI step or the workspace-hack dependency, noticed only by publish.test.mjs or a slow build.
//   (a) A crate's integration tests are modules of `tests/it/main.rs`. A `tests/<name>.rs` beside it is an error unless
//       `ownTestBinaries` of `paddock.conformance.json` names it with the reason it needs a process of its own (a feature it
//       needs, a process-wide log or hook, no test harness). A listed file that no longer exists warns. And every file below `tests/it/`
//       is named by its parent module: cargo says nothing about one that no `mod` line names, and its tests never run.
//   (b) Every member of a Cargo workspace is tested by a workflow step (`-p <name>` in a cargo test/nextest/llvm-cov command,
//       or a `--workspace` one that does not `--exclude` it, unless the workspace is in `perCrateSteps`), and, in a workspace with cargo-hakari
//       (`.config/hakari.toml`), depends on the workspace-hack crate.
import { execFileSync } from 'node:child_process';
import { join as pathJoin, posix } from 'node:path';
import { error, warn } from '../finding.mjs';

const TEST_COMMAND = /cargo\s+(?:\+\S+\s+)?(?:test|nextest\s+run|llvm-cov)\b[^\n]*/g;

const MOD_LINE = /^[ \t]*(?:#\[[^\]\n]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+(?:r#)?(\w+)\s*;/gm;
const PATH_ATTRIBUTE = /^[ \t]*#\[path\s*=\s*"([^"]+)"\]/gm;

/**
 * The files below `it/` that no other one names, by `mod <name>;` in their parent module or by `#[path = "..."]`. `texts` has every Rust file
 * there, by its path from `it/`. Blind spots: a `mod` line inside an inline module or a macro is not seen, and one under a `cfg` counts.
 */
export function unnamedModules(texts) {
  const named = new Set(['main.rs']);
  for (const [file, text] of texts) {
    const dir = posix.dirname(file);
    const isRoot = file === 'main.rs' || posix.basename(file) === 'mod.rs';
    const below = isRoot ? dir : posix.join(dir, posix.basename(file, '.rs'));
    for (const [, name] of text.matchAll(MOD_LINE)) {
      named.add(posix.join(below, `${name}.rs`)).add(posix.join(below, name, 'mod.rs'));
    }
    for (const [, path] of text.matchAll(PATH_ATTRIBUTE)) named.add(posix.join(dir, path));
  }
  return [...texts.keys()].filter((file) => !named.has(file));
}

/** The `[package] name` of a Cargo.toml text, or null (a virtual workspace manifest has none). */
export function packageName(text) {
  const m = /^\[package\][^[]*?^name\s*=\s*"([^"]+)"/ms.exec(text ?? '');
  return m ? m[1] : null;
}

/** The member paths (globs as written) of a `[workspace]` table, or null when the manifest has no workspace. */
export function workspaceMembers(text) {
  const ws = /^\[workspace\]([\s\S]*?)(?=^\[[^\]]+\]\s*$|(?![\s\S]))/m.exec(text ?? '');
  if (!ws) return null;
  const members = /members\s*=\s*\[([\s\S]*?)\]/.exec(ws[1]);
  if (!members) return [];
  return [...members[1].replace(/#[^\n]*/g, '').matchAll(/"([^"]+)"/g)].map((m) => m[1]);
}

/** The `hakari-package` of a `.config/hakari.toml` text, or null. */
export function hakariPackage(text) {
  const m = /^hakari-package\s*=\s*"([^"]+)"/m.exec(text ?? '');
  return m ? m[1] : null;
}

/** Whether a workflow command text tests package `name` (`-p name`, `--package name`, `--package=name`). */
export function namesPackage(command, name) {
  const esc = name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  return new RegExp(`(?:^|\\s)(?:-p|--package)(?:\\s+|=)${esc}(?=\\s|$)`).test(command);
}

/** Whether a `--workspace` workflow command text tests package `name`: it does unless it names it in `--exclude`. */
export function workspaceTests(command, name) {
  if (!/\s--workspace\b/.test(command)) return false;
  const esc = name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  return !new RegExp(`(?:^|\\s)--exclude(?:\\s+|=)${esc}(?=\\s|$)`).test(command);
}

/**
 * The members of the crates workspace that no gated nextest command with `--all-features` covers, from the one query that answers it
 * (`./dev gates crate-coverage --json`, jobs::crate_coverage of paddock-ci-config, ADR 0123 section 6), or `null` when it cannot be asked:
 * the tree has no developer tool (a fixture), or the tool failed (the reason is the second element, never silently ignored: ER-33).
 * `ctx.options.crateCoverage` replaces the call in tests.
 */
export function crateCoverage(ctx) {
  if (ctx.options?.crateCoverage) return { names: new Set(ctx.options.crateCoverage), why: null };
  if (!ctx.exists('tools/paddock-dev/Cargo.toml') || !ctx.exists('dev')) return { names: null, why: null };
  try {
    const out = execFileSync(pathJoin(ctx.root, 'dev'), ['gates', 'crate-coverage', '--json', '--root', ctx.root], { cwd: ctx.root, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024, timeout: 600_000 });
    return { names: new Set(JSON.parse(out).gaps.filter((g) => g.noNextest).map((g) => g.member)), why: null };
  } catch (e) {
    return { names: null, why: String(e.message).split('\n')[0] };
  }
}

const join = (dir, p) => (dir ? `${dir}/${p}` : p);
const dirOf = (f) => (f.includes('/') ? f.slice(0, f.lastIndexOf('/')) : '');

export default {
  id: 'C37',
  scope: 'root',
  mode: 'gate',
  title: 'One integration-test binary per crate; every workspace member tested in CI and on the workspace hack',
  rule: 40,
  run(ctx) {
    const out = [];
    const files = ctx.files();
    const manifests = files.filter((f) => f === 'Cargo.toml' || f.endsWith('/Cargo.toml'));
    const allowed = ctx.config.ownTestBinaries ?? {};

    // (a) tests/<name>.rs outside tests/it.
    for (const m of manifests) {
      if (!packageName(ctx.read(m))) continue;
      const dir = dirOf(m);
      const prefix = join(dir, 'tests/');
      for (const f of files) {
        if (!f.startsWith(prefix) || !f.endsWith('.rs') || f.slice(prefix.length).includes('/')) continue;
        const reason = allowed[f];
        if (typeof reason === 'string' && reason.trim()) continue;
        if (f in allowed) {
          out.push(error('C37', 40, 'paddock.conformance.json', 1, `ownTestBinaries lists ${f} without a reason`, 'Say why it needs a test binary of its own (a feature it needs, a process-wide log or hook, no test harness).'));
          continue;
        }
        out.push(error('C37', 40, f, 1, `${f} is a test binary of its own: a crate's integration tests are modules of ${prefix}it/main.rs`, `Move it to ${prefix}it/ and add a \`mod\` line to main.rs; if it needs a process of its own, list it in ownTestBinaries of paddock.conformance.json with the reason.`));
      }
      const it = `${prefix}it/`;
      const texts = new Map(files.filter((f) => f.startsWith(it) && f.endsWith('.rs')).map((f) => [f.slice(it.length), ctx.read(f) ?? '']));
      if (!texts.has('main.rs')) continue;
      for (const f of unnamedModules(texts)) {
        out.push(error('C37', 40, it + f, 1, `no module names ${it + f}, so nobody compiles it and its tests never run`, 'Add its `mod` line to the file of the module that it belongs to (main.rs for a file directly in tests/it/), or remove the file.'));
      }
    }
    for (const f of Object.keys(allowed)) {
      if (!ctx.exists(f)) out.push(warn('C37', 40, 'paddock.conformance.json', 1, `ownTestBinaries lists ${f}, which does not exist`, 'Remove the entry.'));
    }

    // (b) workspace members: a CI step, the workspace-hack dependency.
    const commands = ctx.workflows().flatMap((w) => [...w.text.matchAll(TEST_COMMAND)].map((m) => m[0]));
    const perCrate = new Set(ctx.config.perCrateSteps ?? []);
    const coverage = manifests.includes('crates/Cargo.toml') ? crateCoverage(ctx) : { names: null, why: null };
    if (coverage.why) out.push(warn('C37', 40, 'crates/Cargo.toml', 1, `the crate-coverage query could not run (${coverage.why}); the members of crates/ are read from the workflow text this time`, 'Run `./dev gates crate-coverage --json` and fix what it prints.'));
    for (const root of manifests) {
      const members = workspaceMembers(ctx.read(root));
      if (!members) continue;
      const wsDir = dirOf(root);
      const hack = hakariPackage(ctx.read(join(wsDir, '.config/hakari.toml')));
      const memberDirs = members.flatMap((p) => {
        const full = join(wsDir, p);
        if (!full.endsWith('/*')) return [full];
        const base = full.slice(0, -2);
        return manifests.filter((x) => dirOf(dirOf(x)) === base).map(dirOf);
      });
      const wholeWorkspace = !perCrate.has(wsDir);
      for (const d of memberDirs) {
        const manifest = join(d, 'Cargo.toml');
        const text = ctx.read(manifest);
        const name = packageName(text);
        if (!name || name === hack) continue;
        // crates/ asks the query (one definition of "tested": gated, branch level, --all-features); every other workspace reads the text.
        const tested = wsDir === 'crates' && coverage.names ? !coverage.names.has(name) : commands.some((c) => namesPackage(c, name) || (wholeWorkspace && workspaceTests(c, name)));
        if (!tested) {
          out.push(error('C37', 40, manifest, 1, `${name} is a workspace member that no workflow tests`, `Add a CI step for it (\`cargo nextest run -p ${name}\`, as the other members have).`));
        }
        if (hack && !new RegExp(`^${hack.replace(/[-]/g, '\\-')}(?:\\.workspace)?\\s*=`, 'm').test(text ?? '')) {
          out.push(error('C37', 40, manifest, 1, `${name} does not depend on ${hack}, so it builds its dependencies with its own feature set`, 'Run `cargo hakari generate && cargo hakari manage-deps` in the workspace.'));
        }
      }
    }
    return out;
  },
};
