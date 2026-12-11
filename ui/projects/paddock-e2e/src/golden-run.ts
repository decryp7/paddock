/**
 * The one way chart goldens are compared, in CI and on a developer's machine (user decisions 346 and 350; round 10 P2-7: the CI step
 * went green when every golden test was skipped; round 11 P2-3: `--ignore-snapshots` and `--update-snapshots` passed as "compared").
 *
 *     node <ui>/projects/paddock-e2e/src/golden-run.ts [--] <playwright test arguments: the spec, --project, --workers ...>
 *
 * It runs `npx playwright test <arguments> --update-snapshots=none --retries=0 --repeat-each=2 --grep "matches its reviewed golden" --reporter=line,<golden-reporter>`
 * in the current folder with `PADDOCK_CHART_GOLDENS=1` (comparison forced on: no skip by platform or CI). The golden reporter
 * (golden-reporter.ts) writes what Playwright resolved and ran to a file in a folder of its own: the snapshot settings and every
 * `toHaveScreenshot` step. The run counts those steps, never a number a test reports. It refuses, before Playwright starts, every
 * argument that turns comparison off or rewrites the goldens (`-u`, `--update-snapshots`, `--ignore-snapshots`) or replaces what it
 * reads (`--reporter`, `--grep`, `--list`), and it is NOT MEASURED when Playwright resolved anything but `updateSnapshots: none` or a
 * project with `ignoreSnapshots` (a config file can set both). Exit 0 when every test passed and at least one picture was compared; 1
 * when a test or comparison failed; 6, NOT MEASURED (ER-33), when none was compared, a setting bypassed comparison or the record could
 * not be read. Never a pass on nothing. To rewrite goldens on purpose, run Playwright itself with `--update-snapshots` and review them.
 */
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, realpathSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import type { GoldenRecord } from './golden-reporter.ts';

/** What a golden run found: tests by outcome, pictures compared, the exit code and one line saying why. */
export interface GoldenVerdict {
  passed: number;
  failed: number;
  skipped: number;
  compared: number;
  failures: string[];
  exit: 0 | 1 | 6;
  line: string;
}

const GREP = 'matches its reviewed golden';

/** The arguments the run refuses, by flag (with or without `=value`), and why. */
const REFUSED: [RegExp, string][] = [
  [/^(-u|--update-snapshots)(=.*)?$/, 'it rewrites the goldens instead of comparing them (ER-45)'],
  [/^--ignore-snapshots(=.*)?$/, 'it makes every comparison a no-op that passes'],
  [/^--reporter(=.*)?$/, 'it replaces the reporter the run reads'],
  [/^(-g|--grep|--grep-invert)(=.*)?$/, 'it replaces the filter that picks the golden tests'],
  [/^--list$/, 'it lists the tests without running them'],
  [/^--retries(=.*)?$/, 'the run states its own (none: a picture that matches only on a retry is not exact, decision 355)'],
  [/^--repeat-each(=.*)?$/, 'the run states its own (2: each picture is drawn and compared twice, so a set that is not bit-stable on its OS fails, round 12 P1-1)'],
];

/** Why the run refuses `args`, or null (round 11 P2-3: these passed as "compared"). Pure. */
export function refusedArgument(args: readonly string[]): string | null {
  for (const a of args)
    for (const [flag, why] of REFUSED)
      if (flag.test(a)) return `::error::golden-run refuses "${a}": ${why}. Next step: drop it; to rewrite goldens on purpose, run npx playwright test with --update-snapshots and review the pictures (decision 350).`;
  return null;
}

/**
 * The Playwright command line of a golden run: the caller's arguments, then comparison forced on, no retries, every test twice and the run's own reporter,
 * every option that decides the verdict stated (user decision 355; register: chart-check-options.json). Pure.
 */
export function goldenRunArgs(args: readonly string[], reporter: string): string[] {
  return ['playwright', 'test', ...args.filter((a) => a !== '--'), '--update-snapshots=none', '--retries=0', '--repeat-each=2', '--grep', GREP, `--reporter=line,${reporter}`];
}

/** Judges a golden run from what Playwright resolved and ran (decision 350): only `toHaveScreenshot` steps count. Pure. */
export function judgeGoldenRun(record: GoldenRecord): GoldenVerdict {
  const v: GoldenVerdict = { passed: 0, failed: 0, skipped: 0, compared: 0, failures: [], exit: 0, line: '' };
  for (const t of record.tests) {
    for (const c of t.comparisons) {
      v.compared += 1;
      if (c.error) v.failures.push(`${t.title}: ${c.title}: ${c.error}`);
    }
    if (t.outcome === 'skipped') v.skipped += 1;
    // A failed comparison fails its test, a retried one included (flaky counts only with every comparison of its last try passing).
    else if (t.outcome === 'expected' || (t.outcome === 'flaky' && !t.comparisons.some((c) => c.error))) v.passed += 1;
    else {
      v.failed += 1;
      v.failures.push(`${t.title}: ${t.error ?? t.outcome}`);
    }
  }
  for (const e of record.errors) v.failures.push(`run: ${e}`);
  const counts = `${v.failed} failed, ${v.passed} passed, ${v.skipped} skipped, ${v.compared} pictures compared`;
  const ignored = record.projects.filter((p) => p.ignoreSnapshots).map((p) => p.name);
  if (v.failed > 0 || record.errors.length > 0) {
    v.exit = 1;
    v.line = `::error::chart goldens: ${counts}. Next step: open the diff pictures in the Playwright results; a picture that changed on purpose is reviewed (ER-23) and rewritten with npx playwright test --update-snapshots.`;
  } else if (record.updateSnapshots !== 'none') {
    v.exit = 6;
    v.line = `::error::chart goldens: NOT MEASURED: Playwright's updateSnapshots is "${record.updateSnapshots}", so a picture may have been written instead of compared (${counts}). Next step: run through golden-run.ts, which forces --update-snapshots=none (decision 350).`;
  } else if (ignored.length > 0) {
    v.exit = 6;
    v.line = `::error::chart goldens: NOT MEASURED: ignoreSnapshots is set for ${ignored.join(', ')}, so every comparison passed without comparing (${counts}). Next step: take ignoreSnapshots out of the Playwright config (decision 350).`;
  } else if (v.compared === 0) {
    v.exit = 6;
    v.line = `::error::chart goldens: NOT MEASURED: 0 pictures compared (${counts}). Next step: check that the spec defines golden tests for this platform and the run's --project and filters reach them (decisions 346 and 350, ER-33).`;
  } else v.line = `chart goldens: ${v.compared} pictures compared in ${v.passed} tests, all matching their reviewed goldens (${v.skipped} skipped).`;
  return v;
}

/** Runs the golden tests with the arguments given and exits with {@link judgeGoldenRun}'s code. */
function main(args: readonly string[]): never {
  const refused = refusedArgument(args);
  if (refused) {
    console.error(refused);
    process.exit(6);
  }
  const reporter = fileURLToPath(new URL('./golden-reporter.ts', import.meta.url));
  const pw = goldenRunArgs(args, reporter);
  const dir = mkdtempSync(join(tmpdir(), 'paddock-golden-run-'));
  const file = join(dir, 'record.json');
  console.error(`golden-run: npx ${pw.join(' ')} (PADDOCK_CHART_GOLDENS=1, record ${file})`);
  let exit: number;
  try {
    const r = spawnSync('npx', pw, { env: { ...process.env, PADDOCK_CHART_GOLDENS: '1', PADDOCK_GOLDEN_RECORD: file }, stdio: 'inherit' });
    let record: GoldenRecord | undefined;
    try {
      record = JSON.parse(readFileSync(file, 'utf8')) as GoldenRecord;
    } catch (e) {
      console.error(`::error::chart goldens: NOT MEASURED: the golden reporter's record could not be read (exit ${r.status ?? r.signal}: ${(e as Error).message}). Next step: run the line above by hand and read its output.`);
    }
    if (record) {
      const v = judgeGoldenRun(record);
      for (const f of v.failures) console.error(`  ${f}`);
      console.error(v.line);
      exit = v.exit;
    } else exit = 6;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
  process.exit(exit);
}

/**
 * Whether this file is the one node was started with (round 12 P2-1: comparing with `file://` + argv[1] missed a path with a space,
 * which a URL encodes, and one reached through a symlink, which node resolves, and the run then did nothing and exited 0).
 */
function startedAsMain(): boolean {
  try {
    return import.meta.url === pathToFileURL(realpathSync(process.argv[1] ?? '')).href;
  } catch {
    return false;
  }
}

if (startedAsMain()) main(process.argv.slice(2));
