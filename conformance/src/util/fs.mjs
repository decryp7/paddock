// Read-only helpers over an app checkout. Paths are POSIX-style and relative to the root, so findings read the same everywhere.
import { execFileSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { join, normalize, relative, sep } from 'node:path';

const SKIP_DIRS = new Set(['node_modules', '.git', 'target', 'dist', '.angular', 'coverage', 'test-results', 'playwright-report']);

/** Every file under `root` (relative POSIX paths, sorted), skipping build output and dependencies. */
export function walk(root, dir = root, out = []) {
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return out;
  }
  for (const e of entries) {
    if (e.isDirectory()) {
      if (!SKIP_DIRS.has(e.name)) walk(root, join(dir, e.name), out);
    } else if (e.isFile()) out.push(relative(root, join(dir, e.name)).split(sep).join('/'));
  }
  return out.sort();
}

/**
 * Whether `rel` exists under `root` with exactly this case in every component. `existsSync` follows the file system, and macOS
 * (APFS) and Windows are case-insensitive, so `docs/RULES.md` "exists" there beside `docs/rules.md` and fails only on Linux CI.
 * Reads each folder's names once per `dirs` cache; untracked files that are present still count, as before.
 */
export function existsExact(root, rel, dirs = new Map()) {
  let at = root;
  for (const part of normalize(rel).split(sep).filter((x) => x && x !== '.')) {
    if (!dirs.has(at)) {
      try {
        dirs.set(at, new Set(readdirSync(at)));
      } catch {
        dirs.set(at, new Set());
      }
    }
    if (!dirs.get(at).has(part)) return false;
    at = join(at, part);
  }
  return existsSync(at);
}

const gitIn = (root, args) => execFileSync('git', args, { cwd: root, encoding: 'utf8', maxBuffer: 256 << 20, stdio: ['ignore', 'pipe', 'pipe'] });

/**
 * The files of `onDisk` that git tracks when `root` is inside a work tree, else `onDisk` itself (a fixture folder). A work tree whose
 * list git cannot give throws: a list that cannot confirm itself is not a list (ER-33).
 */
export function trackedOf(root, onDisk) {
  let inside = false;
  try {
    inside = gitIn(root, ['rev-parse', '--is-inside-work-tree']).trim() === 'true';
  } catch {
    return onDisk;
  }
  if (!inside) return onDisk;
  const tracked = new Set(gitIn(root, ['ls-files', '-z']).split('\0'));
  return onDisk.filter((f) => tracked.has(f));
}

/**
 * The inspected tree: lists files once, reads them on demand. `files()` is what git tracks (a file a machine adds to its checkout and git
 * ignores is not judged, nightly 9555); a check whose input is such a file asks `filesOnDisk()` by that name.
 */
export function openTree(root) {
  let files = null;
  let onDisk = null;
  const cache = new Map();
  const dirs = new Map();
  return {
    root,
    files: () => (files ??= trackedOf(root, (onDisk ??= walk(root)))),
    filesOnDisk: () => (onDisk ??= walk(root)),
    exists: (p) => existsExact(root, p, dirs),
    isDir: (p) => {
      try {
        return statSync(join(root, p)).isDirectory();
      } catch {
        return false;
      }
    },
    read: (p) => {
      if (!cache.has(p)) {
        try {
          cache.set(p, readFileSync(join(root, p), 'utf8'));
        } catch {
          cache.set(p, null);
        }
      }
      return cache.get(p);
    },
    readBuffer: (p) => readFileSync(join(root, p)),
  };
}

/** 1-based line of the first match of `re` in `text` (1 when none). */
export function lineOf(text, re) {
  const m = re.exec(text);
  if (!m) return 1;
  return text.slice(0, m.index).split('\n').length;
}

/** `path` against a waiver or filter pattern: exact, or a prefix ending in `*`. */
export function pathMatches(pattern, path) {
  if (pattern === '*') return true;
  return pattern.endsWith('*') ? path.startsWith(pattern.slice(0, -1)) : pattern === path;
}

/** `.sh` / `.mjs` paths mentioned in a workflow that exist in the tree. */
export function referencedScripts(ctx, text) {
  const paths = new Set(text.match(/[\w./-]+\.(?:sh|mjs)\b/g) ?? []);
  return [...paths].map((p) => p.replace(/^\.\//, '')).filter((p) => ctx.exists(p));
}
