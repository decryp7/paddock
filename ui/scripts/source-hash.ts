// The content hashes of the ui's builds. `ui/dist` and the generated `ui/projects/paddock-ui/css/*.css` carry a `.source-hash`
// stamp written by the build (`npm run build:css`, `npm run build -w ui`); `./dev deps ui` asks `sourceHash` for its cache key
// and leaves a tree whose stamps already match alone (tools/paddock-dev/src/deps_cache.rs, ER-22: one definition). A content
// hash, not mtimes: a rebuild of unchanged sources, a checkout or a touched file never changes it.
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

/** The stamp file inside `css/` and `dist/`. */
export const STAMP_FILE = '.source-hash';

// Not sources of the dist: dependencies, caches, the generated css (it has its own stamp), bin/ (CLI scripts and their tests).
const SKIP_DIRS = new Set(['node_modules', '.angular']);
const SKIP_TOP = new Set(['css', 'bin']);
const TEST_FILE = /\.(spec|test)\.[cm]?[jt]s$/;

function walk(dir: string, rel: string, out: string[]): void {
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return;
  }
  for (const e of entries.sort((a, b) => (a.name < b.name ? -1 : 1))) {
    const r = rel ? `${rel}/${e.name}` : e.name;
    if (e.isDirectory()) {
      if (!SKIP_DIRS.has(e.name) && !(rel === '' && SKIP_TOP.has(e.name))) walk(join(dir, e.name), r, out);
    } else if (!e.name.startsWith('.') && !TEST_FILE.test(e.name)) out.push(r);
  }
}

/**
 * The hash of the files a build is made from, under `uiRoot` (the ui/ folder): `scss/**` for the css; for the dist every
 * file under projects/paddock-ui (all entry points, ng-package.json, package.json, tsconfig.lib*.json) except tests, bin/,
 * the generated css/, node_modules and .angular.
 */
export function sourceHash(uiRoot: string, kind: 'css' | 'dist'): string {
  const pkg = join(uiRoot, 'projects', 'paddock-ui');
  const hash = createHash('sha256');
  const files: string[] = [];
  if (kind === 'css') walk(join(pkg, 'scss'), 'scss', files);
  else walk(pkg, '', files);
  for (const f of files) hash.update(`${f}\0`).update(readFileSync(join(pkg, f))).update('\0');
  return hash.digest('hex');
}

/** The folder of a kind's stamp. */
function stampDir(uiRoot: string, kind: 'css' | 'dist'): string {
  return kind === 'css' ? join(uiRoot, 'projects', 'paddock-ui', 'css') : join(uiRoot, 'dist');
}

/** Writes the stamp of a finished build (called by the build scripts); leaves it alone when unchanged. */
export function stampBuild(uiRoot: string, kind: 'css' | 'dist'): void {
  const dir = stampDir(uiRoot, kind);
  mkdirSync(dir, { recursive: true });
  const file = join(dir, STAMP_FILE);
  const hash = sourceHash(uiRoot, kind);
  if (!existsSync(file) || readFileSync(file, 'utf8') !== hash) writeFileSync(file, hash);
}
