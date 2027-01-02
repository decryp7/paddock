// `paddock-conformance sync`: shows (or with --write repairs) the baseline files (C28) of an app in a repository of its own.
import { existsSync } from 'node:fs';
import { dirname, basename, join, resolve } from 'node:path';
import { loadConfig } from '../context.mjs';
import { ownPaddock, paddockRoot } from './paddock-root.mjs';
import { planBaseline, writePlan } from './plan.mjs';

/** Is `root` an app folder of the Paddock monorepo (`<monorepo>/apps/<app>`)? Such an app has no per-repository baseline (C28 does not run there). */
export function inMonorepoApp(root) {
  const apps = dirname(resolve(root));
  const mono = dirname(apps);
  return basename(apps) === 'apps' && existsSync(join(mono, '.gitea')) && existsSync(join(mono, 'tools', 'paddock-dev'));
}

/** Runs the sync; returns the exit status (0 in sync or repaired, 1 differences without --write, 2 usage). */
export function syncMain(o, { log = console.log, err = console.error } = {}) {
  if (!o.app && !o.root) throw new Error('sync needs --app <name>');
  const root = resolve(o.root ?? '.');
  const config = loadConfig(root, o.app);
  const paddock = paddockRoot({ paddock: o.paddock ? resolve(o.paddock) : ownPaddock() });
  if (!paddock) {
    err('paddock-conformance sync: no Paddock checkout with templates/repo; pass --paddock <dir>');
    return 2;
  }
  if (inMonorepoApp(root)) {
    // The baseline would rewrite files that the app owns.
    err('paddock-conformance sync: an app of this repository has no baseline files. Its shared text blocks: `./dev conformance sync --blocks-only [--write]`, from the top of the checkout.');
    return 2;
  }
  const baseline = planBaseline({ root, paddock, config });
  const differing = baseline.filter((i) => i.state !== 'ok').map((i) => `${i.path}: ${i.detail}`);
  for (const d of differing) log(`${o.write ? 'fixing' : 'differs'}  ${d}`);
  if (!differing.length) {
    log('in sync with Paddock');
    return 0;
  }
  if (!o.write) {
    err(`${differing.length} difference(s); run with --write to repair them`);
    return 1;
  }
  const written = writePlan({ root, baseline });
  log(`wrote ${written.length} file(s): ${written.join(', ')}`);
  return 0;
}
