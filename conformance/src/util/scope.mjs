// `--scope apps/<app>` (C99, the release path, ER-31): what one app's release is judged on. The app's folder and
// the shared crates/.

/** The scope as given, without a trailing slash, or null. */
export const normalizeScope = (scope) => (typeof scope === 'string' && scope ? scope.replace(/\/+$/, '') : null);

/** Whether a repository path (a file, or a waiver path with a `#key` suffix) is inside the scope. No scope: everything. */
export function inScope(scope, path) {
  const s = normalizeScope(scope);
  if (!s) return true;
  const f = String(path).split('#')[0];
  return f === s || f.startsWith(`${s}/`) || f.startsWith('crates/');
}
