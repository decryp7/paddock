import { readFileSync } from 'node:fs';
import { BROWSER_LOG, type BrowserLog } from './failure-log.ts';

/*
 * A Playwright reporter that puts what a failed attempt's page looked like into the job log (ER-27): the accessibility snapshot Playwright
 * itself writes to `error-context.md`, and the browser's console errors, page errors and failed requests (failure-log.ts). Every attempt,
 * so a first try that passes on its retry leaves its evidence too. `resultsReporters` (env.ts) gives it to every config. It never changes
 * the exit code. Every line of page text is prefixed, so it can be neither a workflow command (`::error::`) nor a line a log reader looks for.
 */

/** The most snapshot lines printed per attempt, and characters per line. */
export const SNAPSHOT_LINES = 300;
export const LINE_TEXT = 300;
/** The most attempts printed in full per run: a run where everything fails has one cause, and its log stays readable. */
export const FULL_ATTEMPTS = 20;

/** The parts of Playwright's `TestCase` the reporter reads. */
export interface FailedTest {
  readonly expectedStatus: string;
  readonly location: { readonly file: string; readonly line: number };
  readonly parent: { project(): { readonly name: string } | undefined };
  titlePath(): string[];
}

/** The parts of Playwright's `TestResult` the reporter reads. */
export interface AttemptLike {
  readonly status: string;
  readonly retry: number;
  readonly attachments: readonly { readonly name: string; readonly path?: string; readonly body?: Buffer }[];
}

export default class FailureContextReporter {
  private readonly print: (line: string) => void;
  private shown = 0;

  /** `print`: for tests (default: standard output). */
  constructor(out: { readonly print?: (line: string) => void } = {}) {
    this.print = out.print ?? ((line) => console.log(line));
  }

  onTestEnd(test: FailedTest, result: AttemptLike): void {
    if (result.status === test.expectedStatus || result.status === 'skipped') return;
    const project = test.parent.project()?.name;
    const file = test.location.file.replace(/^.*[\\/]/, '');
    // The title path is ['', project, file, ...describe, test].
    this.print(`[failure context] ${project ? `[${project}] ` : ''}${file}:${test.location.line} ${test.titlePath().slice(3).join(' > ')} (attempt ${result.retry + 1}, ${result.status})`);
    if (this.shown >= FULL_ATTEMPTS) {
      this.print(`  cut: ${FULL_ATTEMPTS} failed attempts were shown in full in this run; this one is in its error-context.md and trace`);
      return;
    }
    this.shown++;
    this.snapshot(attachment(result, 'error-context'));
    this.browserLog(attachment(result, BROWSER_LOG));
  }

  private snapshot(context: string | null): void {
    // The last yaml block: Playwright writes one per failed matcher, or one under "# Page snapshot".
    const yaml = context === null ? undefined : [...context.matchAll(/^```yaml\n([\s\S]*?)\n```$/gm)].at(-1)?.[1];
    if (yaml === undefined) {
      this.print('  page snapshot: not measured (Playwright made none: no page was open, or it did not answer)');
      return;
    }
    const lines = yaml.split('\n');
    this.print(`  page snapshot (${lines.length} lines):`);
    for (const line of lines.slice(0, SNAPSHOT_LINES)) this.quote(line);
    if (lines.length > SNAPSHOT_LINES) this.print(`  cut: ${lines.length - SNAPSHOT_LINES} of ${lines.length} snapshot lines not shown; all are in error-context.md in the job's results artifact`);
  }

  private browserLog(body: string | null): void {
    if (body === null) {
      this.print("  browser log: not measured (the spec's `test` is not made by `pinnedClockTest`, or the test ended before its fixtures)");
      return;
    }
    const log = JSON.parse(body) as BrowserLog;
    if (log.entries.length === 0) {
      this.print('  browser log: no console error, page error or failed request');
      return;
    }
    this.print(`  browser log (${log.entries.length} entries, from the start of the attempt):`);
    for (const entry of log.entries) this.quote(entry);
    if (log.dropped > 0) this.print(`  cut: ${log.dropped} later entries not kept`);
  }

  private quote(text: string): void {
    // eslint-disable-next-line no-control-regex -- control characters are what is removed: an escape or a line break must not reach the log
    const clean = text.replace(/\u001b\[[0-9;]*[A-Za-z]/g, '').replace(/[\u0000-\u0008\u000a-\u001f\u007f]+/g, ' ');
    this.print(`  | ${clean.length > LINE_TEXT ? `${clean.slice(0, LINE_TEXT)}… (cut)` : clean}`);
  }

  printsToStdio(): boolean {
    return false;
  }
}

/** The text of an attachment, or null when there is none or its file cannot be read. */
function attachment(result: AttemptLike, name: string): string | null {
  const found = result.attachments.find((a) => a.name === name);
  if (found?.body) return found.body.toString('utf8');
  if (!found?.path) return null;
  try {
    return readFileSync(found.path, 'utf8');
  } catch {
    return null;
  }
}
