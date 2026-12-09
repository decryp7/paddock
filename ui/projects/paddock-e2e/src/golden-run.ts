/**
 * The one way chart goldens are compared, in CI and on a developer's machine (user decision 346; round 10 P2-7: the CI step went green
 * when every golden test was skipped, as Playwright exits 0 when all matched tests skip).
 *
 *     node <ui>/projects/paddock-e2e/src/golden-run.ts [--] <playwright test arguments: the spec, --project, --update-snapshots ...>
 *
 * It runs `npx playwright test <arguments> --grep "matches its reviewed golden" --reporter=line,json` in the current folder with
 * `PADDOCK_CHART_GOLDENS=1` (comparison forced on: no skip by platform or CI), the JSON report written to a file in a folder of its own
 * (`PLAYWRIGHT_JSON_OUTPUT_FILE`; stdout also carries the servers' output), reads it and adds up the pictures
 * each golden test compared (its `goldens compared` annotation). Exit 0 when every test passed and at least one picture was compared; 1
 * when a test failed; 6, NOT MEASURED (ER-33), when none was compared or the report could not be read. Never a pass on nothing.
 */
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { GOLDENS_COMPARED } from './chart-checks.ts';

/** The parts of Playwright's JSON report the judge reads (its reporter's documented shape). */
export interface JsonReport {
  suites?: JsonSuite[];
  errors?: { message?: string }[];
}
interface JsonSuite {
  title?: string;
  specs?: { title: string; tests: { status?: string; annotations?: { type: string; description?: string }[]; results?: { status?: string; annotations?: { type: string; description?: string }[]; errors?: { message?: string }[] }[] }[] }[];
  suites?: JsonSuite[];
}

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

/** Judges a golden run from Playwright's JSON report (decision 346). Pure. */
export function judgeGoldenRun(report: JsonReport): GoldenVerdict {
  const v: GoldenVerdict = { passed: 0, failed: 0, skipped: 0, compared: 0, failures: [], exit: 0, line: '' };
  const walk = (suite: JsonSuite, path: string[]): void => {
    for (const spec of suite.specs ?? [])
      for (const t of spec.tests) {
        const last = t.results?.[t.results.length - 1];
        const status = t.status ?? 'unexpected';
        if (status === 'skipped') v.skipped += 1;
        else if (status === 'expected') v.passed += 1;
        else {
          v.failed += 1;
          v.failures.push(`${[...path, spec.title].join(' › ')}: ${(last?.errors?.[0]?.message ?? status).split('\n')[0]}`);
        }
        const notes = last?.annotations?.some((a) => a.type === GOLDENS_COMPARED) ? last.annotations : t.annotations;
        for (const a of notes ?? []) if (a.type === GOLDENS_COMPARED) v.compared += Number(a.description) || 0;
      }
    for (const child of suite.suites ?? []) walk(child, [...path, child.title ?? '']);
  };
  for (const s of report.suites ?? []) walk(s, [s.title ?? '']);
  for (const e of report.errors ?? []) v.failures.push(`run: ${(e.message ?? '').split('\n')[0]}`);
  if (v.failed > 0 || (report.errors?.length ?? 0) > 0) {
    v.exit = 1;
    v.line = `::error::chart goldens: ${v.failed} failed, ${v.passed} passed, ${v.skipped} skipped, ${v.compared} pictures compared. Next step: open the diff pictures in the Playwright results; a picture that changed on purpose is reviewed (ER-23) and rewritten with --update-snapshots.`;
  } else if (v.compared === 0) {
    v.exit = 6;
    v.line = `::error::chart goldens: NOT MEASURED: 0 pictures compared (${v.passed} passed, ${v.skipped} skipped). Next step: check that the spec defines golden tests for this platform and the run's --project and filters reach them (decision 346, ER-33).`;
  } else v.line = `chart goldens: ${v.compared} pictures compared in ${v.passed} tests, all matching their reviewed goldens (${v.skipped} skipped).`;
  return v;
}

/** Runs the golden tests with the arguments given and exits with {@link judgeGoldenRun}'s code. */
function main(args: readonly string[]): never {
  const pw = ['playwright', 'test', ...args.filter((a) => a !== '--'), '--grep', 'matches its reviewed golden', '--reporter=line,json'];
  const dir = mkdtempSync(join(tmpdir(), 'paddock-golden-run-'));
  const file = join(dir, 'report.json');
  console.error(`golden-run: npx ${pw.join(' ')} (PADDOCK_CHART_GOLDENS=1, report ${file})`);
  let exit: number;
  try {
    const r = spawnSync('npx', pw, { env: { ...process.env, PADDOCK_CHART_GOLDENS: '1', PLAYWRIGHT_JSON_OUTPUT_FILE: file }, stdio: 'inherit' });
    let report: JsonReport | undefined;
    try {
      report = JSON.parse(readFileSync(file, 'utf8')) as JsonReport;
    } catch (e) {
      console.error(`::error::chart goldens: NOT MEASURED: Playwright's JSON report could not be read (exit ${r.status ?? r.signal}: ${(e as Error).message}). Next step: run the line above by hand and read its output.`);
    }
    if (report) {
      const v = judgeGoldenRun(report);
      for (const f of v.failures) console.error(`  ${f}`);
      console.error(v.line);
      exit = v.exit;
    } else exit = 6;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
  process.exit(exit);
}

if (import.meta.url === `file://${process.argv[1]}`) main(process.argv.slice(2));
