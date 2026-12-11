import { existsSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { PlaywrightTestConfig } from '@playwright/test';
import type { ServerSpec } from './server-ready.ts';

/**
 * The global setup module next to this file, with this file's own extension: `.ts` from the sources (Playwright and `node --test`
 * run them), `.js` in the published package (the build emits only `.js`).
 */
function globalSetupFile(): string {
  // Playwright loads configs as CommonJS (`__dirname`; `import.meta` is a syntax error there), `node --test` and the built
  // package as ESM (no `__dirname`; the frame of this call names the file by URL).
  let dir: string;
  if (typeof __dirname === 'string') dir = __dirname;
  else {
    const url = /(file:\/\/[^\s)]+?):\d+:\d+/.exec(new Error().stack ?? '')?.[1];
    if (!url) throw new Error('paddock-e2e: cannot locate its own folder for the global setup');
    dir = dirname(fileURLToPath(url));
  }
  for (const ext of ['ts', 'js']) {
    const file = join(dir, `global-setup.${ext}`);
    if (existsSync(file)) return file;
  }
  throw new Error(`paddock-e2e: no global-setup.ts or global-setup.js in ${dir}; the package is incomplete`);
}

/**
 * The servers a run needs, as config fields (`...paddockServers([{ command, url, timeoutMs, reuseExisting }])`). Replaces
 * Playwright's `webServer`: a server that never answers (or ends first) fails the run once at start-up with one `::error::`
 * line naming the URL, the probe, the exit status and the stderr tail, and its output reaches the job log (ER-27, server-ready.ts).
 * Why not `maxFailures`: it would fire after the 2 min limit of its first N tests, and N has no measured basis (ER-12); a
 * readiness check says the cause once, before any test runs.
 */
export function paddockServers(servers: readonly ServerSpec[]): Pick<PlaywrightTestConfig, 'globalSetup' | 'metadata'> {
  return { globalSetup: globalSetupFile(), metadata: { paddockServers: selectServers(servers, process.env['PADDOCK_E2E_SERVERS']) } };
}

/**
 * The servers a run starts: those `PADDOCK_E2E_SERVERS` names (a comma list of `name`s), or all when it is unset or empty. A step that
 * needs one app (the chart goldens: the gallery) starts only that one (round 10 P2-14: all three servers were built for one). A name no
 * server has fails at once with the names there are (fail fast; a run with no server would only time out).
 */
function selectServers(servers: readonly ServerSpec[], wanted: string | undefined): readonly ServerSpec[] {
  const names = (wanted ?? '').split(',').map((n) => n.trim()).filter(Boolean);
  if (names.length === 0) return servers;
  const known = servers.map((s) => s.name ?? s.url);
  for (const n of names) if (!known.includes(n)) throw new Error(`PADDOCK_E2E_SERVERS names "${n}", which is not one of ${known.join(', ')}`);
  return servers.filter((s) => names.includes(s.name ?? s.url));
}

/**
 * What `ng serve` gets on a WebKit leg: the production build, without hot reload or live reload (rule NEW-e2e-wait-on-page-state).
 * Measured on the Linux WebKit leg (trials 10090, 10098, 10099 and 10102 of fix/webkit-chart-theme-redraw, 25 runs each, one worker): the
 * dev server applied a theme switch 3.4 to 6.8 s after its click (median 4.1 to 6.1 s); the production build applied it in 0.19 to 0.74 s
 * (median 0.47 s). macOS applies it in 0.08 s either way.
 */
export const WEBKIT_SERVE_ARGS = '--configuration production --no-hmr --no-live-reload';

/** The project names a Playwright command line selects (`--project=a`, `--project a`, `-p a`), in order. */
function selectedProjects(argv: readonly string[]): string[] {
  const out: string[] = [];
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i]!;
    if (arg.startsWith('--project=')) out.push(arg.slice('--project='.length));
    else if ((arg === '--project' || arg === '-p') && argv[i + 1] !== undefined) out.push(argv[++i]!);
  }
  return out;
}

/** Whether the command line selects WebKit projects only: a run that names no project runs every project, Chromium included. */
export function isWebkitRun(argv: readonly string[] = process.argv): boolean {
  const projects = selectedProjects(argv);
  return projects.length > 0 && projects.every((p) => p.includes('webkit'));
}

/** The extra `ng serve` arguments of this run, with a leading space (empty on a run that is not a WebKit one): `npx ng serve --port ${port}${ngServeArgs()}`. */
export function ngServeArgs(argv: readonly string[] = process.argv): string {
  return isWebkitRun(argv) ? ` ${WEBKIT_SERVE_ARGS}` : '';
}
