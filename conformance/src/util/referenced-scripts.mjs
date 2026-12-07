/** `.sh` / `.mjs` paths mentioned in a workflow that exist in the tree. */
export function referencedScripts(ctx, text) {
  const paths = new Set(text.match(/[\w./-]+\.(?:sh|mjs)\b/g) ?? []);
  return [...paths].map((p) => p.replace(/^\.\//, '')).filter((p) => ctx.exists(p));
}
