// What `sync` writes and what C28 compares: one pure planner, shared so the check and the repair cannot disagree.
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { inspectFile, loadManifest, targetPath } from './baseline.mjs';

const readOrNull = (root, p) => {
  try {
    return readFileSync(join(root, p), 'utf8');
  } catch (e) {
    if (e.code === 'ENOENT') return null;
    throw e;
  }
};

/** Baseline items: [{ path, state, detail, desired }] for every manifest entry that is not skipped by config.baselineSkip. */
export function planBaseline({ root, paddock, config }) {
  const skip = new Set(config.baselineSkip ?? []);
  return loadManifest(paddock)
    .filter((e) => !skip.has(e.path))
    .map((e) => {
      const path = targetPath(e.path, config);
      const r = inspectFile(e, readOrNull(root, path), config);
      return { path, ...r };
    });
}

/** Writes the final desired text of every file that has a non-ok item. Returns the paths written. */
export function writePlan({ root, baseline = [] }) {
  const finals = new Map();
  for (const i of baseline) if (i.state !== 'ok') finals.set(i.path, i.desired);
  const written = [];
  for (const [path, text] of finals) {
    const current = readOrNull(root, path);
    if (current === text) continue;
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), text);
    written.push(path);
  }
  return written;
}

export const exists = (root, p) => existsSync(join(root, p));
