// C114: every Cargo workspace bounds every test in nextest with the one hang guard (ER-21: the class "an unbounded wait on a condition
// that never comes" hung runs three times, ADR 0071), the same for all tests (user decisions 693 and 707; ER-12: a time limit is a hang
// detector, never a speed limit). A workspace is a folder with a tracked Cargo.lock beside a Cargo.toml that has a `[workspace]` table,
// except fuzz, vendored, spike, research and test-fixture folders. Its nextest config is `<folder>/.config/nextest.toml`, or the file a
// `paddock.ci.json` names in `nextestConfig` (the demos share one). `[profile.default]` must set exactly
// `slow-timeout = { period = "60s", terminate-after = 15 }`: a SLOW note at 60 s that fails nothing and a stop at 15 minutes. No other
// profile and no override sets a slow-timeout of its own (every profile inherits the default's); only the `bench` profile (ignored
// benchmarks, `--profile bench`) has its own, with a `terminate-after`. Workspaces are found among tracked and untracked files
// (`git ls-files -co --exclude-standard`); outside a git checkout the check reports "not measured" (ER-33), which fails.
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join, posix } from 'node:path';
import { error } from '../finding.mjs';
import { parseContract } from '../util/fs.mjs';

/** When nextest reports a test as SLOW (a note that fails nothing), in seconds. */
export const SLOW_SECONDS = 60;
/** The one guard: a test still running after this long is stopped and fails, in seconds (15 minutes, user decision 707). */
export const GUARD_SECONDS = 900;
const EXCLUDED = /(?:^|\/)(?:fuzz|vendor|spikes|research|fixture|fixtures|node_modules|target)\//;
const UNITS = { ms: 0.001, s: 1, m: 60, min: 60, h: 3600 };

/** The seconds in a nextest duration such as "30s", "2m" or "500ms" (NaN when it is not one). */
export function durationSeconds(text) {
  const m = /^\s*(\d+(?:\.\d+)?)\s*(ms|s|m|min|h)\s*$/.exec(text);
  return m ? Number(m[1]) * UNITS[m[2]] : NaN;
}

/** The text of the `[profile.default]` table (up to the next table header), or null when there is none. */
export function defaultProfile(toml) {
  const lines = toml.split('\n');
  const at = lines.findIndex((l) => /^\s*\[profile\.default\]\s*(#.*)?$/.test(l));
  if (at < 0) return null;
  const rest = lines.slice(at + 1);
  const end = rest.findIndex((l) => /^\s*\[/.test(l));
  return (end < 0 ? rest : rest.slice(0, end)).join('\n');
}

/** What is wrong with a config's default profile (a sentence), or null when it sets exactly the one guard. */
export function boundProblem(toml) {
  const profile = defaultProfile(toml);
  if (profile === null) return 'has no [profile.default] table';
  const line = profile.split('\n').find((l) => /^\s*slow-timeout\s*=/.test(l));
  if (!line) return '[profile.default] sets no slow-timeout';
  const after = /terminate-after\s*=\s*(\d+)/.exec(line);
  if (!after) return `[profile.default] slow-timeout has no terminate-after (nextest only reports a slow test, it never stops it): ${line.trim()}`;
  const period = /period\s*=\s*"([^"]*)"/.exec(line);
  const slow = period ? durationSeconds(period[1]) : NaN;
  const seconds = slow * Number(after[1]);
  if (!(seconds > 0)) return `[profile.default] slow-timeout is not period * terminate-after: ${line.trim()}`;
  if (seconds !== GUARD_SECONDS) return `[profile.default] stops a test after ${seconds} s, not the one guard of ${GUARD_SECONDS} s: ${line.trim()}`;
  if (slow !== SLOW_SECONDS) return `[profile.default] reports a test as SLOW after ${slow} s, not ${SLOW_SECONDS} s: ${line.trim()}`;
  return null;
}

/** Each slow-timeout set outside `[profile.default]` and the bench profile (a profile's own or an override's), and each bench limit with no
 * `terminate-after`: [line number, sentence] pairs. */
export function ownLimitProblems(toml) {
  const lines = toml.split('\n');
  const problems = [];
  lines.forEach((header, at) => {
    const o = /^\s*\[\[profile\.([^.\]]+)\.overrides\]\]/.exec(header);
    const p = /^\s*\[profile\.([^.\]]+)\]\s*(#.*)?$/.exec(header);
    if (!o && !p) return;
    const profile = (o ?? p)[1];
    if (p && profile === 'default') return;
    const rest = lines.slice(at + 1);
    const end = rest.findIndex((l) => /^\s*\[/.test(l));
    const body = end < 0 ? rest : rest.slice(0, end);
    const index = body.findIndex((l) => /^\s*slow-timeout\s*=/.test(l));
    if (index < 0) return;
    const where = at + 2 + index;
    const line = body[index];
    if (profile === 'bench') {
      if (!/terminate-after\s*=\s*\d+/.test(line)) problems.push([where, `the bench ${o ? 'override' : 'profile'}'s slow-timeout has no terminate-after: ${line.trim()}`]);
      return;
    }
    problems.push([where, o ? `the ${profile} override sets a slow-timeout of its own: ${line.trim()}` : `[profile.${profile}] sets a slow-timeout of its own: ${line.trim()}`]);
  });
  return problems;
}

export default {
  id: 'C114',
  scope: 'root',
  mode: 'gate',
  title: 'Every Cargo workspace bounds every test in nextest with the one hang guard',
  rule: 5,
  run(ctx) {
    const git = ctx.options.git ?? ((args) => execFileSync('git', args, { cwd: ctx.root, encoding: 'utf8', maxBuffer: 64 << 20 }));
    let tracked;
    try {
      git(['rev-parse', '--show-toplevel']);
      tracked = git(['ls-files', '-co', '--exclude-standard', '--', '.']).split('\n').filter(Boolean);
    } catch {
      return [error('C114', 5, '.', 1, 'not measured: this folder is not a git checkout, so its Cargo workspaces and nextest configs cannot be listed (ER-33: a check that did not look does not pass)', 'Run the check in a git checkout (clone the repository; an export or a tarball has no file list).')];
    }
    const files = new Set(tracked);
    const named = []; // [config path, the paddock.ci.json that names it]
    for (const f of tracked.filter((p) => /(?:^|\/)paddock\.ci\.json$/.test(p))) {
      try {
        const cfg = parseContract(f, readFileSync(join(ctx.root, f), 'utf8')).nextestConfig;
        if (typeof cfg === 'string') named.push([posix.normalize(cfg), f]);
      } catch { /* a broken paddock.ci.json is another check's finding */ }
    }
    const workspaces = tracked
      .filter((p) => /(?:^|\/)Cargo\.lock$/.test(p) && !EXCLUDED.test(p))
      .map((p) => posix.dirname(p))
      .filter((d) => {
        const manifest = join(ctx.root, d, 'Cargo.toml');
        return existsSync(manifest) && /^\[workspace\]/m.test(readFileSync(manifest, 'utf8'));
      });
    const configs = new Map(); // config path -> the workspaces it serves
    const findings = [];
    const next = 'Set `slow-timeout = { period = "60s", terminate-after = 15 }` in `[profile.default]` (a SLOW note at 60 s, a stop at 15 minutes: the one hang guard, user decisions 693 and 707); no test and no other profile has a number of its own.';
    for (const ws of workspaces) {
      const own = posix.join(ws, '.config/nextest.toml');
      const shared = named.find(([c, ci]) => files.has(c) && ws.startsWith(`${dirname(ci)}/`))?.[0];
      const config = files.has(own) ? own : shared;
      if (!config) {
        findings.push(error('C114', 5, ws, 1, `Cargo workspace ${ws} has no nextest config (${own}), so its tests have no time bound`, `Create ${own} (copy tools/paddock-dev/.config/nextest.toml) or name a shared config in this app's paddock.ci.json \`nextestConfig\`. ${next}`));
        continue;
      }
      configs.set(config, [...(configs.get(config) ?? []), ws]);
    }
    for (const config of new Set([...configs.keys(), ...tracked.filter((p) => /(?:^|\/)\.config\/nextest[^/]*\.toml$/.test(p))])) {
      if (!existsSync(join(ctx.root, config))) {
        findings.push(error('C114', 5, config, 1, `${config}: file is gone from the working tree but still listed by git, so its workspace's tests have no time bound`, `Restore it (\`git checkout -- ${config}\`) or remove it from git (\`git rm ${config}\`) together with the workspace it served.`));
        continue;
      }
      const text = readFileSync(join(ctx.root, config), 'utf8');
      for (const [line, what] of ownLimitProblems(text)) {
        findings.push(error('C114', 5, config, line, `${config}: ${what}`, 'Remove the slow-timeout: every test has the one guard of `[profile.default]` (user decision 693: the same for all tests, no number of its own); a benchmark goes in the `bench` profile with a `terminate-after`.'));
      }
      const problem = boundProblem(text);
      if (problem) findings.push(error('C114', 5, config, 1, `${config} ${problem}: a test that waits on something that never comes hangs the run`, next));
    }
    return findings;
  },
};
