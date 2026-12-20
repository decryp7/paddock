/** The first port of the range the local defaults are derived into. */
export const PORT_RANGE_START = 20_000;
/** The number of worktree blocks; each block holds 100 ports (the default's last two digits pick the port in it). */
export const PORT_BLOCKS = 160;

/** A stable 32-bit FNV-1a hash of a string. */
export function hashString(text: string): number {
  let h = 0x811c9dc5;
  for (const ch of Buffer.from(text, 'utf8')) {
    h ^= ch;
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h;
}

import { existsSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { kitFile } from './kit-file.ts';

/** The top level of the git checkout (worktree) holding `start`: the nearest folder with a `.git` (a folder, or a file in a worktree); `start` itself when none. */
export function repoRoot(start: string = process.cwd()): string {
  for (let dir = start; ; dir = dirname(dir)) {
    if (existsSync(join(dir, '.git'))) return dir;
    if (dirname(dir) === dir) return start;
  }
}

/**
 * The local default port of a config whose usual port is `fallback` (4300, 4352, ...): a block of 100 ports picked by a
 * hash of `root` (the git top level of the run, so one per worktree), plus the last two digits of `fallback`. Two worktrees
 * land in different blocks unless the hashes collide (1 in 160), and all stay below 49152 (the ephemeral range), and the ports of one worktree never overlap.
 */
export function worktreePort(fallback: number, root: string): number {
  return PORT_RANGE_START + (hashString(root) % PORT_BLOCKS) * 100 + (fallback % 100);
}

/**
 * The e2e port of a worktree or CI job (rule 2: each agent its own port). Read from the environment variable `name`;
 * locally, when it is unset, the port is derived from the worktree ({@link worktreePort}, so two worktrees do not collide
 * by default), on CI (`CI` set) a missing port is an error, because a default could collide with another job on the same
 * runner host.
 */
export function e2ePort(name: string, fallback: number, env: Readonly<Record<string, string | undefined>> = process.env, root: string = repoRoot()): number {
  return portFrom(name, fallback, env, root, false);
}

/**
 * Like {@link e2ePort} for the apps' own configs, which have always run on CI with fixed ports: on CI an unset variable gives
 * `fallback` itself (deterministic), locally the worktree-derived port.
 */
export function e2ePortOrCiDefault(name: string, fallback: number, env: Readonly<Record<string, string | undefined>> = process.env, root: string = repoRoot()): number {
  return portFrom(name, fallback, env, root, true);
}

function portFrom(name: string, fallback: number, env: Readonly<Record<string, string | undefined>>, root: string, ciDefault: boolean): number {
  const raw = env[name];
  if (raw === undefined || raw === '') {
    if (env['CI']) {
      if (ciDefault) return fallback;
      throw new Error(`CI: set ${name} (the e2e server's port); a fixed default could collide with another job`);
    }
    return worktreePort(fallback, root);
  }
  const port = Number(raw);
  if (!Number.isInteger(port) || port < 1 || port > 65_535) throw new Error(`${name} is not a port: ${JSON.stringify(raw)}`);
  return port;
}

/** Whether a variable is switched on (set to anything but empty or `0`): the one test for CI, PW_REUSE_SERVER and PW_SKIP_BUILD_GUARD. */
export function isOn(value: string | undefined): boolean {
  return value !== undefined && value !== '' && value !== '0';
}

/** The reporter that prints a failed attempt's page snapshot and browser log (failure-context-reporter.ts), as a config names it. */
export function failureContextReporter(): [string] {
  return [kitFile('failure-context-reporter')];
}

/**
 * The reporters every e2e config adds after `list` (spread it into `reporter`; `tests/it/test_results_producers.rs` checks that each does):
 * {@link failureContextReporter} everywhere, and in CI Playwright's JSON reporter for the results file (user decision 398): in a CI job
 * (`RUNNER_TEMP` set by the runner, on every OS and every job) one `playwright-<pid>.json` in `<runner temp>/test-results`, the one folder
 * `./dev ci test-results write --runner-reports` reads (`ci_build_jobs::test_results_folder`; a test ties the two names) and turns into
 * `results.jsonl` for the `job-record` action to upload. The `list` reporter stays for the log. A repeat run (`./dev ci run-test --app`,
 * which sets `PW_REPEATS`) also gets repeat-reporter.ts, which prints each repeat's result and the count.
 */
export function resultsReporters(env: NodeJS.ProcessEnv = process.env): ([string] | [string, { outputFile: string }])[] {
  const dir = env['RUNNER_TEMP'];
  const repeat: [string][] = env['PW_REPEATS'] ? [[kitFile('repeat-reporter')]] : [];
  return [failureContextReporter(), ...repeat, ...(dir ? [['json', { outputFile: join(dir, 'test-results', `playwright-${process.pid}.json`) }] as [string, { outputFile: string }]] : [])];
}
