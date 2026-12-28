// Fixture helpers: apps are built as real folders in a temp dir, good and bad variants side by side.
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { error } from '../src/finding.mjs';
import { runChecks } from '../src/runner.mjs';

/**
 * Git's background maintenance is off: `git commit` and others start `git maintenance run --auto --detach`, which outlives them and holds
 * `objects/maintenance.lock`, so a copy of the repository made meanwhile fails or takes the lock with it (docs/lessons.md, 2026-12-20). The two
 * settings of the Rust testkit (`paddock_testkit::process::GITCONFIG`), given to the git that a test file which imports this one starts. They don't reach
 * the side that receives a local push: git takes `GIT_CONFIG_COUNT` away from it. A test that pushes to a repository of its own, or starts git with
 * an environment or a HOME of its own, writes `QUIET_GITCONFIG` into that home's `.gitconfig`.
 */
Object.assign(process.env, { GIT_CONFIG_COUNT: '2', GIT_CONFIG_KEY_0: 'maintenance.auto', GIT_CONFIG_VALUE_0: 'false', GIT_CONFIG_KEY_1: 'gc.auto', GIT_CONFIG_VALUE_1: '0' });
export const QUIET_GITCONFIG = '[maintenance]\n\tauto = false\n[gc]\n\tauto = 0\n';

let fixtures;

/** One folder per test process for every makeApp folder, removed when the process exits: the folders used to stay in the
 *  system temp folder for good (730,000 of them), and Chrome reads through that folder when it quits (CI 8334, 8341, 8346). */
function fixtureRoot() {
  if (!fixtures) {
    fixtures = mkdtempSync(join(tmpdir(), 'x9-fixture-'));
    const root = fixtures;
    // A folder that cannot be removed is a warning, never a red file: the removal is housekeeping after the tests have run.
    process.on('exit', () => {
      try {
        rmSync(root, { recursive: true, force: true, maxRetries: 3, retryDelay: 50 });
      } catch (e) {
        console.warn(`helpers: could not remove ${root}: ${e.message}`);
      }
    });
  }
  return fixtures;
}

/** A new empty folder named `<prefix>XXXXXX` for a test that needs its own (a repository, a scratch tree), removed when the process
 *  exits, also when a test fails. Never a bare `mkdtempSync(join(tmpdir(), ...))`: 7,217 `full-checkout-*` repositories piled up that way.
 *  The prefix names the folder in a failure message; the folders sit in this process's `x9-fixture-` root, which `temp-prefixes.toml` declares. */
export function makeTempDir(prefix) {
  return mkdtempSync(join(fixtureRoot(), prefix));
}

/** Writes `files` ({ path: string | Buffer }) into a new temp folder and returns it; it is removed when the process exits. */
export function makeApp(files) {
  const root = mkdtempSync(join(fixtureRoot(), 'app-'));
  for (const [p, content] of Object.entries(files)) {
    mkdirSync(dirname(join(root, p)), { recursive: true });
    writeFileSync(join(root, p), content);
  }
  return root;
}

/** Runs one check over a fixture; returns its findings. */
export async function findingsOf(id, root, { app = 'demo', options = {} } = {}) {
  const r = await runChecks({ root, app, only: [id], options });
  return r.findings;
}

/**
 * A stand-in check for the tests of the engine itself (runner, waivers, report, cli): an error at every line that holds `FLAGGED`.
 * The engine's tests use it instead of a real check, so a check moving to the Rust host (decision 371) does not change them.
 */
export const STAND_IN = {
  id: 'C998',
  scope: 'both',
  mode: 'gate',
  title: 'Stand-in for the engine tests',
  rule: 1,
  run(ctx) {
    const out = [];
    for (const f of ctx.files()) {
      (ctx.read(f) ?? '').split('\n').forEach((l, i) => {
        if (l.includes('FLAGGED')) out.push(error('C998', 1, f, i + 1, `flagged: ${l.trim()}`, 'Remove the word.'));
      });
    }
    return out;
  },
};

export const ids = (findings) => findings.map((f) => f.check);
export const messages = (findings) => findings.map((f) => f.message).join('\n');

export const TAURI_CONF = (version = '1.2.3') => JSON.stringify({ productName: 'Demo', version });

// ---- the shared sources (templates/repo, docs/blocks, lint) of this very checkout --------------------------------------
import { fileURLToPath } from 'node:url';
import { readFileSync } from 'node:fs';
import { loadManifest } from '../src/sync/baseline.mjs';
import { fill } from '../src/sync/fill.mjs';
import { loadBlocks, inspectBlock } from '../src/sync/blocks.mjs';

/** This checkout of Paddock: the reference for baseline and doc-block tests. */
export const PADDOCK = fileURLToPath(new URL('../..', import.meta.url));

/** The files of an app repo that is exactly in line with the templates (placeholders filled for `app`). */
export function baselineFiles(app = 'demo') {
  const config = { app, appDir: 'app' };
  const files = {};
  for (const e of loadManifest(PADDOCK)) {
    const text = fill(e.text, config);
    const path = e.path.startsWith('app/') ? e.path : e.path;
    files[path] = e.mode === 'sections' && e.path === 'Cargo.toml' ? `[workspace]\nmembers = []\n\n${text}` : text;
  }
  return files;
}

/** AGENTS.md and the other doc files with every default block in place, plus an app section of its own. */
export function blockFiles(app = 'demo') {
  const config = { app, appDir: 'app' };
  const reg = loadBlocks(PADDOCK);
  const files = {};
  for (const [file, names] of Object.entries(reg.defaultTargets)) {
    let text = file === 'AGENTS.md' ? `# ${app} rules\n\nOwn intro.\n\n## Own section\n\nKept.\n` : '';
    for (const n of names) text = inspectBlock(text, reg.blocks.find((b) => b.name === n), config).desired;
    files[file] = text;
  }
  return files;
}
export const readText = (p) => readFileSync(p, 'utf8');

/**
 * A minimal PE image with one section (.idata at RVA 0x1000, file offset 0x200) holding the import and delay-import
 * descriptors and the DLL names. `plus` selects PE32+ (x64) or PE32; `delayAttributes` 0 writes the old VA-based delay-load
 * descriptors.
 */
export function pe({ imports = [], delay = [], plus = true, delayAttributes = 1 } = {}) {
  const optSize = plus ? 240 : 224;
  const peOff = 0x40;
  const secTable = peOff + 24 + optSize;
  const raw = 0x200;
  const va = 0x1000;
  const sec = Buffer.alloc(0x400);
  // Layout inside the section: import descriptors, a zero one, delay descriptors, a zero one, then the names.
  const impAt = 0;
  const delayAt = (imports.length + 1) * 20;
  let nameAt = delayAt + (delay.length + 1) * 32;
  const putName = (n) => {
    const at = nameAt;
    sec.write(`${n}\0`, at, 'latin1');
    nameAt += n.length + 1;
    return va + at;
  };
  imports.forEach((n, i) => sec.writeUInt32LE(putName(n), impAt + i * 20 + 12));
  delay.forEach((n, i) => {
    sec.writeUInt32LE(delayAttributes, delayAt + i * 32);
    sec.writeUInt32LE(putName(n), delayAt + i * 32 + 4);
  });

  const b = Buffer.alloc(raw + sec.length);
  b.writeUInt16LE(0x5a4d, 0);
  b.writeUInt32LE(peOff, 0x3c);
  b.writeUInt32LE(0x00004550, peOff);
  b.writeUInt16LE(plus ? 0x8664 : 0x14c, peOff + 4);
  b.writeUInt16LE(1, peOff + 6);
  b.writeUInt16LE(optSize, peOff + 20);
  const opt = peOff + 24;
  b.writeUInt16LE(plus ? 0x20b : 0x10b, opt);
  const dirs = opt + (plus ? 112 : 96);
  b.writeUInt32LE(16, opt + (plus ? 108 : 92));
  if (imports.length) b.writeUInt32LE(va + impAt, dirs + 8);
  if (delay.length) b.writeUInt32LE(va + delayAt, dirs + 13 * 8);
  b.write('.idata', secTable, 'latin1');
  b.writeUInt32LE(sec.length, secTable + 8);
  b.writeUInt32LE(va, secTable + 12);
  b.writeUInt32LE(sec.length, secTable + 16);
  b.writeUInt32LE(raw, secTable + 20);
  sec.copy(b, raw);
  return b;
}
