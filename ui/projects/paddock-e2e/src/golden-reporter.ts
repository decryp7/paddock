import { writeFileSync } from 'node:fs';
import { AttemptRecords, isRed, type AttemptTest } from './attempt-records.ts';

/*
 * The Playwright reporter of the golden run (golden-run.ts, user decision 350): it writes what Playwright itself resolved and ran, so the
 * run is judged on the picture comparisons that actually ran, never on a number a test reports about itself. Playwright's JSON reporter
 * cannot carry this: it keeps only `test.step` steps (a `toHaveScreenshot` step is in the `expect` category) and leaves
 * `project.ignoreSnapshots` out (playwright 1.64.1, `lib/runner/index.js`, `_serializeTestResult` and `_serializeReport`). This reporter
 * reads the same events the JSON reporter is built on and writes them as they are, to the file named by `PADDOCK_GOLDEN_RECORD`.
 */

/** One `toHaveScreenshot` step as Playwright reported it: its title, and its error when the comparison failed. */
export interface RecordedComparison {
  title: string;
  error?: string;
}

/** One test as Playwright reported it: its title path, project, outcome and the picture comparisons it ran. */
export interface RecordedTest {
  title: string;
  project: string;
  /** This attempt's outcome: expected, unexpected or skipped (from its status and its comparisons, never `test.outcome()`, which folds a retry in). */
  outcome: string;
  error?: string;
  comparisons: RecordedComparison[];
}

/** What the golden run reads (decision 350): Playwright's resolved snapshot settings and every test's comparisons. */
export interface GoldenRecord {
  /** `FullConfig.updateSnapshots` as Playwright resolved it (the command line over the config file). */
  updateSnapshots: string;
  /** Each project's resolved `ignoreSnapshots`. */
  projects: { name: string; ignoreSnapshots: boolean }[];
  tests: RecordedTest[];
  /** Errors outside a test (a config that does not load, a server that does not start). */
  errors: string[];
}

/** A `toHaveScreenshot` step's title: `Expect "toHaveScreenshot(<name>)"`, `soft` before the matcher for `expect.soft`. */
export const SCREENSHOT_STEP = /^Expect "(?:soft )?toHaveScreenshot\((.+)\)"$/;

/** The parts of Playwright's `TestStep` the reporter reads. */
export interface StepLike {
  readonly category: string;
  readonly title: string;
  readonly error?: { readonly message?: string };
  readonly steps: readonly StepLike[];
}

/** The `toHaveScreenshot` steps under `steps`, at any depth (a comparison inside a `test.step` counts too). Pure. */
export function screenshotSteps(steps: readonly StepLike[]): RecordedComparison[] {
  const out: RecordedComparison[] = [];
  const walk = (list: readonly StepLike[]): void => {
    for (const s of list) {
      if (s.category === 'expect' && SCREENSHOT_STEP.test(s.title)) out.push(s.error ? { title: s.title, error: firstLine(s.error.message) } : { title: s.title });
      walk(s.steps);
    }
  };
  walk(steps);
  return out;
}

function firstLine(s: string | undefined): string {
  return (s ?? 'failed').split('\n')[0]!;
}

/** The parts of Playwright's `FullConfig`, `TestCase` and `TestResult` the reporter reads. */
interface ConfigLike {
  readonly updateSnapshots: string;
  readonly projects: readonly { readonly name: string; readonly ignoreSnapshots?: boolean }[];
}
type TestLike = AttemptTest;
interface ResultLike {
  /** `passed`, `failed`, `timedOut`, `skipped` or `interrupted`. */
  readonly status: string;
  /** The retry this result is (0 for the first try). */
  readonly retry: number;
  readonly steps: readonly StepLike[];
  readonly error?: { readonly message?: string };
}

/** What one attempt keeps beyond its key and status: its error and the picture comparisons it ran. */
interface AttemptData {
  readonly error?: string;
  readonly comparisons: RecordedComparison[];
}

export default class GoldenReporter {
  readonly record: GoldenRecord = { updateSnapshots: 'unknown', projects: [], tests: [], errors: [] };
  /** Every attempt as its own record (decision 365): a test's repeats and retries are kept apart and never replace one another. */
  private readonly attempts = new AttemptRecords<AttemptData>();
  private readonly file: string | undefined;

  /** `file`: where the record goes (default `$PADDOCK_GOLDEN_RECORD`; none: kept in memory, for tests). */
  constructor(out: { readonly file?: string } = {}) {
    this.file = out.file ?? process.env['PADDOCK_GOLDEN_RECORD'];
  }

  onBegin(config: ConfigLike): void {
    this.record.updateSnapshots = config.updateSnapshots;
    this.record.projects = config.projects.map((p) => ({ name: p.name, ignoreSnapshots: p.ignoreSnapshots === true }));
  }

  onTestEnd(test: TestLike, result: ResultLike): void {
    // Each `--repeat-each` copy and each retry is its own record (golden-run draws every picture twice, round 12 P1-1; decision 365): a
    // later one never hides an earlier one's failure, and any red record fails the run.
    const data: AttemptData = { comparisons: screenshotSteps(result.steps) };
    if (result.error) (data as { error?: string }).error = firstLine(result.error.message);
    const r = this.attempts.add(test, result, data);
    const title = r.title + (r.repeat > 0 ? ` [repeat ${r.repeat + 1}]` : '') + (r.retry > 0 ? ` [retry ${r.retry}]` : '');
    const outcome = r.status === 'skipped' ? 'skipped' : isRed(r.status) || data.comparisons.some((c) => c.error) ? 'unexpected' : 'expected';
    const t: RecordedTest = { title, project: r.project, outcome, comparisons: data.comparisons };
    if (data.error) t.error = data.error;
    this.record.tests.push(t);
  }

  onError(error: { readonly message?: string }): void {
    this.record.errors.push(firstLine(error.message));
  }

  onEnd(): void {
    if (this.file) writeFileSync(this.file, JSON.stringify(this.record, null, 2));
  }

  printsToStdio(): boolean {
    return false;
  }
}
