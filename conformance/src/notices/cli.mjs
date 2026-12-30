// `paddock-notices`: regenerates (or with --check, verifies) THIRD_PARTY_NOTICES.md.
//
//   paddock-notices --app Pitcrew [--root .] [--manifest app/src-tauri/Cargo.toml ...] [--npm app] [--out app/src-tauri/resources ...]
//                   [--rust-json cargo-about.json ...] [--about about.toml] [--check] [--provision]
//   paddock-notices --config apps/<app>/paddock.ci.json [--root <repo>] [--check]
//
// --config reads the app's `notices` block ({ name, manifests, npm, out, about, rustJson, components }; `components` are markdown files for bundled software that is neither a crate nor an npm package, appended verbatim; paths relative to the app's
// folder, the folder of that file) so an app states its facts once and CI and developers run the same command. An
// app without npm packages leaves `npm` out; then a package.json in its app/ folder is an error, never silently left out. The npm
// folder may be a workspace of the root lock above it (the monorepo). Without an `about.toml` of its own, the app uses the
// shared one (templates/repo/about.toml), so the accepted licences are one list.
//
// --provision (what scripts/notices.sh passes) looks after the tools: cargo-about at the pinned version (probed with
// RUSTUP_AUTO_INSTALL=0) and the root npm install. With --check it installs nothing (ER-45) and exits 6 when either is missing; without
// it, it runs `cargo install cargo-about` and `npm ci --ignore-scripts` (at --root) and goes on.
//
// Rust licences come from `cargo about generate` (run once per --manifest, with a timeout) unless --rust-json files are
// given. The npm side reads package-lock.json and node_modules of --npm (run `npm ci --omit=dev --ignore-scripts` first).
// Exit status: 0 written or up to date, 1 --check found a stale file or a non-permissive licence, 2 usage or tool error,
// 6 not measured: the npm install does not match the lock, so nothing was compared or written (ADR 0089; `./dev gen check` reads 6 as
// "could not look").
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseContract } from '../util/fs.mjs';
import { lf, nonPermissive, npmPackages, render, rustCrates } from './generate.mjs';

const MANY = new Set(['manifest', 'out', 'rust-json']);
const FLAGS = new Set(['check', 'provision']);
const ONE = new Set(['app', 'root', 'npm', 'about', 'config']);
/** The shared cargo-about configuration (its `accepted` list equals deny.toml's allow list; a test keeps them equal). */
const SHARED_ABOUT = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', 'templates', 'repo', 'about.toml');
/** ADR 0089's "not measured": a precondition is missing, so there is no verdict. */
const NOT_MEASURED = 6;
/** The cargo-about release the committed notices are the output of: a new release can find more licence texts (0.9.3 found five more). */
export const CARGO_ABOUT = '0.9.2';
const TIMEOUT_MS = 10 * 60 * 1000;

/** Parses the arguments; repeated --manifest/--out/--rust-json collect into arrays. Throws on anything unknown. */
export function parseArgs(argv) {
  const o = { manifest: [], out: [], 'rust-json': [], check: false, provision: false };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (!a.startsWith('--')) throw new Error(`unexpected argument: ${a}`);
    const k = a.slice(2);
    if (FLAGS.has(k)) o[k] = true;
    else if (MANY.has(k) || ONE.has(k)) {
      if (argv[i + 1] === undefined || argv[i + 1].startsWith('--')) throw new Error(`--${k} needs a value`);
      if (MANY.has(k)) o[k].push(argv[++i]);
      else o[k] = argv[++i];
    } else throw new Error(`unknown option: ${a}`);
  }
  if (!o.app && !o.config) throw new Error('--app <product name> or --config <paddock.ci.json> is needed');
  return o;
}

/** Runs `cargo about generate` for each manifest and returns the parsed JSON documents. `exec` is injectable. */
export function cargoAbout({ manifests, aboutToml, root, exec = execFileSync }) {
  const tmp = mkdtempSync(join(tmpdir(), 'paddock-notices-'));
  try {
    return manifests.map((manifest, i) => {
      const out = join(tmp, `${i}.json`);
      try {
        exec('cargo', ['about', 'generate', '--locked', '-c', aboutToml, '--format', 'json', '--manifest-path', manifest, '-o', out], { cwd: root, stdio: ['ignore', 'pipe', 'pipe'], timeout: TIMEOUT_MS });
      } catch (e) {
        if (e.code === 'ENOENT') throw new Error('cargo is not installed');
        const why = `${e.stderr ?? ''}`.trim() || e.message;
        if (/no such command|not found/i.test(why)) throw new Error('cargo-about is not installed: cargo install cargo-about --locked --features cli');
        throw new Error(`cargo about failed for ${manifest}: ${why.split('\n').slice(-3).join(' ')}`);
      }
      return JSON.parse(readFileSync(out, 'utf8'));
    });
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
}

/** An error that means "no verdict" (exit 6): a precondition is missing, with its cause and the next step in the message. */
function notMeasured(message) {
  return Object.assign(new Error(message), { notMeasured: true });
}

/** Makes sure cargo-about is at the pinned version: with `install` it installs it, otherwise (--check) a missing one is not measured. */
export function ensureCargoAbout({ install, root, exec = execFileSync }) {
  const probe = () => {
    try {
      return `${exec('cargo', ['about', '--version'], { cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'], env: { ...process.env, RUSTUP_AUTO_INSTALL: '0' } })}`.trim().split(/\s+/)[1];
    } catch {
      return undefined;
    }
  };
  if (probe() === CARGO_ABOUT) return;
  const cmd = `cargo install cargo-about --version ${CARGO_ABOUT} --locked --features cli`;
  if (!install) throw notMeasured(`cargo-about ${CARGO_ABOUT} is not installed and --check installs nothing. Next step: ${cmd}`);
  exec('cargo', ['install', 'cargo-about', '--version', CARGO_ABOUT, '--locked', '--force', '--features', 'cli'], { cwd: root, stdio: 'inherit' });
}

/** Entry point; returns the exit status. */
export function main(argv, { log = console.log, err = console.error, exec } = {}) {
  try {
    const o = parseArgs(argv);
    const root = resolve(o.root ?? '.');
    let base = root;
    let name = o.app;
    let npmRel = o.npm ?? 'app';
    let outRel = o.out;
    let manifestRel = o.manifest;
    let jsonRel = o['rust-json'];
    let aboutRel = o.about;
    let componentRel = [];
    if (o.config) {
      const file = resolve(root, o.config);
      const n = parseContract(o.config, readFileSync(file, 'utf8')).notices;
      if (!n) throw new Error(`${o.config} has no "notices" block ({ "name": "<product>", "manifests": [...], "out": [...] })`);
      base = dirname(file);
      name = o.app ?? n.name;
      if (!name) throw new Error(`${o.config}: notices.name (the product name) is needed`);
      npmRel = o.npm ?? n.npm;
      if (!npmRel && existsSync(join(base, 'app/package.json'))) throw new Error(`${o.config}: app/package.json is there, but notices.npm names no folder. Add "npm": "app", so that its packages are listed`);
      outRel = o.out.length ? o.out : n.out ?? [];
      manifestRel = o.manifest.length ? o.manifest : n.manifests ?? ['app/src-tauri/Cargo.toml'];
      jsonRel = o['rust-json'].length ? o['rust-json'] : n.rustJson ?? [];
      aboutRel = o.about ?? n.about;
      componentRel = n.components ?? [];
    }
    const npmDir = npmRel && resolve(base, npmRel);
    const outs = (outRel.length ? outRel : ['app/src-tauri/resources']).map((d) => resolve(base, d));
    const manifests = manifestRel.length ? manifestRel : existsSync(join(base, 'app/src-tauri/Cargo.toml')) ? ['app/src-tauri/Cargo.toml'] : [];
    const aboutToml = aboutRel ? resolve(base, aboutRel) : existsSync(join(base, 'about.toml')) ? join(base, 'about.toml') : SHARED_ABOUT;
    let npm = { packages: [], warnings: [] };
    try {
      if (npmDir) npm = npmPackages(npmDir);
    } catch (e) {
      if (!e.notInstalled || !o.provision || o.check) throw e;
      (exec ?? execFileSync)('npm', ['ci', '--ignore-scripts'], { cwd: root, stdio: 'inherit' });
      npm = npmPackages(npmDir);
    }
    let docs;
    if (jsonRel.length) docs = jsonRel.map((f) => JSON.parse(readFileSync(resolve(base, f), 'utf8')));
    else if (manifests.length) {
      if (o.provision) ensureCargoAbout({ install: !o.check, root, exec });
      docs = cargoAbout({ manifests: manifests.map((m) => resolve(base, m)), aboutToml, root: base, exec });
    } else throw new Error('no Rust manifest: pass --manifest <Cargo.toml> or --rust-json <file>');
    const rust = rustCrates(docs, base);
    const { markdown, counts } = render(rust.packages, npm.packages, name, componentRel.map((f) => readFileSync(resolve(base, f), 'utf8')));
    for (const w of [...rust.warnings, ...npm.warnings]) err(`warning: ${w}`);
    const bad = nonPermissive([...rust.packages, ...npm.packages]);
    for (const b of bad) err(`NON-PERMISSIVE: ${b}`);
    log(`notices: ${counts.rust} Rust crates, ${counts.npm} npm packages, ${counts.texts} distinct licence texts, ${counts.tally.size} licence expressions`);
    if (o.check) {
      let stale = 0;
      for (const dir of outs) {
        const file = join(dir, 'THIRD_PARTY_NOTICES.md');
        const have = existsSync(file) ? lf(readFileSync(file, 'utf8')) : null;
        if (have !== markdown) {
          err(`${file} is ${have === null ? 'missing' : 'out of date'}: run paddock-notices (without --check) and commit the result`);
          stale++;
        }
      }
      return stale || bad.length ? 1 : 0;
    }
    for (const dir of outs) {
      mkdirSync(dir, { recursive: true });
      writeFileSync(join(dir, 'THIRD_PARTY_NOTICES.md'), markdown);
      log(`wrote ${join(dir, 'THIRD_PARTY_NOTICES.md')}`);
    }
    return bad.length ? 1 : 0;
  } catch (e) {
    if (e.notInstalled || e.notMeasured) {
      err(`::error::paddock-notices: not measured: ${e.message}. Nothing was compared or written.`);
      return NOT_MEASURED;
    }
    err(`paddock-notices: ${e.message}`);
    return 2;
  }
}
