import * as playwright from '@playwright/test';

/*
 * The result of a repeat run (`./dev ci run-test --app ...`: one browser test N times), printed in the form nextest gives a stress run, so the
 * one reader of `ci run-test` (tools/paddock-dev/src/ci_runs/run_test.rs, `read_stress`) reads both: a line per test and repeat, each failure's
 * error, and how many of the asked repeats ran. `resultsReporters` (env.ts) adds it when `PW_REPEATS` is set. A run that had fewer
 * repeats than asked, or no test, ends failed whatever the tests that ran did (ER-33).
 *
 * Under `--list` (the step before the run) it starts and closes the project's browser, so a missing one fails once with its reason instead of
 * failing every repeat as if the test were red.
 */

/** The variable that holds the asked repeats and switches the reporter on. */
export const REPEATS_ENV = 'PW_REPEATS';
/** The most characters of a failure's error. */
export const ERROR_TEXT = 400;

/** The browser options of a project the reporter reads. */
export interface BrowserUse {
  readonly browserName?: string;
  readonly defaultBrowserType?: string;
  readonly channel?: string;
  readonly launchOptions?: object;
}

/** The parts of Playwright's `TestCase` the reporter reads. */
export interface RepeatedTest {
  readonly expectedStatus: string;
  readonly repeatEachIndex: number;
  readonly location: { readonly line: number };
  readonly parent: { project(): { readonly name: string; readonly use: BrowserUse } | undefined };
  titlePath(): string[];
}

/** The parts of Playwright's `TestResult` the reporter reads. */
export interface RepeatResult {
  readonly status: string;
  readonly duration: number;
  readonly error?: { readonly message?: string; readonly value?: string };
}

export interface RepeatOptions {
  /** Playwright's own option: `list` under `--list`. */
  readonly _mode?: string;
  readonly repeats?: number;
  readonly print?: (line: string) => void;
  readonly launch?: (use: BrowserUse) => Promise<void>;
}

export default class RepeatReporter {
  private readonly listing: boolean;
  private readonly asked: number;
  private readonly print: (line: string) => void;
  private readonly launch: (use: BrowserUse) => Promise<void>;
  private tests: readonly RepeatedTest[] = [];
  /** Per repeat (from 1): the tests that gave a result, and those that failed. */
  private readonly ended = new Map<number, { ran: number; failed: number }>();

  constructor(options: RepeatOptions = {}) {
    this.listing = options._mode === 'list';
    this.asked = options.repeats ?? Number(process.env[REPEATS_ENV]);
    this.print = options.print ?? ((line) => console.log(line));
    this.launch = options.launch ?? launchAndClose;
  }

  onBegin(_config: unknown, suite: { allTests(): readonly RepeatedTest[] }): void {
    this.tests = suite.allTests();
  }

  onTestEnd(test: RepeatedTest, result: RepeatResult): void {
    // Neither is a result of the test: the repeat counts as not run.
    if (result.status === 'skipped' || result.status === 'interrupted') return;
    const repeat = test.repeatEachIndex + 1;
    const at = this.ended.get(repeat) ?? { ran: 0, failed: 0 };
    this.ended.set(repeat, at);
    at.ran++;
    const passed = result.status === test.expectedStatus;
    if (!passed) at.failed++;
    const status = passed ? 'PASS' : result.status === 'timedOut' ? 'TIMEOUT' : 'FAIL';
    const name = `${clean(test.titlePath().slice(2).join(' > '))} (line ${test.location.line})`;
    this.print(`${status.padStart(12)} [${seconds(result.duration)}] [${repeat}/${this.asked}] (${at.ran}/${this.perRepeat()}) ${test.parent.project()?.name || 'default'} ${name}`);
    if (!passed) this.print(`    repeat error: ${clean(result.error?.message ?? result.error?.value ?? `the attempt ended ${result.status} with no error`).slice(0, ERROR_TEXT)}`);
  }

  async onEnd(result: { readonly status: string; readonly duration: number }): Promise<{ status: 'failed' } | undefined> {
    if (this.listing) return this.checkBrowsers();
    const each = this.perRepeat();
    const all = Array.from({ length: this.asked }, (_, i) => i + 1);
    const ran = each === 0 ? [] : all.filter((r) => this.ended.get(r)?.ran === each);
    const failed = all.filter((r) => (this.ended.get(r)?.failed ?? 0) > 0).length;
    const passed = ran.filter((r) => this.ended.get(r)?.failed === 0).length;
    this.print(`     Summary [${seconds(result.duration)}] ${ran.length}/${this.asked} stress run iterations: ${passed} passed${failed > 0 ? `, ${failed} failed` : ''}`);
    if (ran.length === this.asked) return undefined;
    const done = new Set(ran);
    this.print(`::error::repeat run: ${ran.length} of ${this.asked} repeats ran, so it is not measured; not run: ${ranges(all.filter((r) => !done.has(r)))}. Next: read why above (a skipped test, a stopped run, no test selected)`);
    return { status: 'failed' };
  }

  printsToStdio(): boolean {
    return false;
  }

  /** The tests one repeat has. */
  private perRepeat(): number {
    return this.tests.filter((t) => t.repeatEachIndex === 0).length;
  }

  private async checkBrowsers(): Promise<{ status: 'failed' } | undefined> {
    const projects = new Map(this.tests.map((t) => [t.parent.project()?.name ?? '', t.parent.project()?.use ?? {}]));
    let ok = true;
    for (const [name, use] of projects) {
      try {
        await this.launch(use);
        this.print(`repeat run: the browser of project ${name} starts (${browserOf(use)})`);
      } catch (e) {
        ok = false;
        this.print(`::error::repeat run: the browser of project ${name} (${browserOf(use)}) does not start, so no repeat ran: ${clean(e instanceof Error ? e.message : String(e)).slice(0, ERROR_TEXT)}. Next: check that the CI image holds this browser for the Playwright version in package-lock.json (ci-image/)`);
      }
    }
    return ok ? undefined : { status: 'failed' };
  }
}

function browserOf(use: BrowserUse): string {
  return use.browserName ?? use.defaultBrowserType ?? 'chromium';
}

/** Starts the project's browser as the tests would, and closes it. */
async function launchAndClose(use: BrowserUse): Promise<void> {
  const type = { chromium: playwright.chromium, firefox: playwright.firefox, webkit: playwright.webkit }[browserOf(use)];
  if (!type) throw new Error(`unknown browser ${browserOf(use)}`);
  await (await type.launch({ ...(use.channel ? { channel: use.channel } : {}), ...use.launchOptions })).close();
}

function seconds(ms: number): string {
  return `${(ms / 1000).toFixed(3).padStart(8)}s`;
}

/** `text` on one line without escape sequences: an error must not write a line of its own into the log. */
function clean(text: string): string {
  // eslint-disable-next-line no-control-regex -- control characters are what is removed
  return text.replace(/\u001b\[[0-9;]*[A-Za-z]/g, '').replace(/[\u0000-\u0020\u007f]+/g, ' ').trim();
}

/** `[1, 2, 3, 7]` as `1-3, 7`. */
function ranges(numbers: readonly number[]): string {
  const out: [number, number][] = [];
  for (const n of numbers) {
    const last = out.at(-1);
    if (last && last[1] === n - 1) last[1] = n;
    else out.push([n, n]);
  }
  return out.map(([a, b]) => (a === b ? `${a}` : `${a}-${b}`)).join(', ');
}
