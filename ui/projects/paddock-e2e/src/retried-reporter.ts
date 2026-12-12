import { appendFileSync, writeFileSync } from 'node:fs';
import { AttemptRecords, type AttemptTest } from './attempt-records.ts';

/*
 * A Playwright reporter that lists the tests that passed only after a retry (flaky), so a retry never hides a flake:
 * printed at the end, written to `playwright-retried.md` and appended to `$GITHUB_STEP_SUMMARY` when set. It never
 * changes the exit code (fixing the flake is a test task). Use it as `reporter: [['list'], ['@decryp7/paddock-e2e/retried-reporter']]`.
 */

/** One test that passed after a retry. */
export interface Flaky {
  readonly project: string;
  readonly file: string;
  readonly title: string;
  readonly retries: number;
}

/** Markdown for the flaky tests (empty when there are none). */
export function renderFlaky(flaky: readonly Flaky[]): string {
  if (!flaky.length) return '';
  const cell = (s: string) => s.replaceAll('|', '\\|');
  const rows = flaky.map((f) => `| ${cell(f.project)} | ${cell(f.file)} | ${cell(f.title)} | ${f.retries} |`).join('\n');
  return `### Flaky tests (passed only after a retry)\n\n| Project | File | Test | Retries |\n| --- | --- | --- | --- |\n${rows}\n`;
}

/** The parts of Playwright's `TestCase` the reporter reads. */
interface TestLike extends AttemptTest {
  readonly location: { readonly file: string };
}

export default class RetriedReporter {
  /** Every attempt as its own record (decision 365): a flaky copy is found per repeat, never merged across repeats. */
  private readonly attempts = new AttemptRecords<Omit<Flaky, 'retries'>>();
  private readonly out: { readonly file?: string; readonly env?: Readonly<Record<string, string | undefined>> };

  /** `file`: where the Markdown goes (default `playwright-retried.md`); `env`: for tests. */
  constructor(out: { readonly file?: string; readonly env?: Readonly<Record<string, string | undefined>> } = {}) {
    this.out = out;
  }

  onTestEnd(test: TestLike, result: { readonly status: string; readonly retry: number }): void {
    const repeat = test.repeatEachIndex ?? 0;
    this.attempts.add(test, result, {
      project: test.parent.project()?.name ?? '',
      file: test.location.file.replace(/^.*[\\/]e2e[\\/]/, ''),
      // The title path is ['', project, file, ...describe, test]; a repeat after the first is named.
      title: test.titlePath().slice(3).join(' > ') + (repeat > 0 ? ` [repeat ${repeat + 1}]` : ''),
    });
  }

  /** The tests that passed only after a retry, one entry per repeat. */
  get flaky(): Flaky[] {
    return this.attempts.flaky.map((r) => ({ ...r.data, retries: r.retry }));
  }

  onEnd(): void {
    const md = renderFlaky(this.flaky);
    if (!md) return;
    console.log(`\n${md}`);
    const env = this.out.env ?? process.env;
    try {
      writeFileSync(this.out.file ?? 'playwright-retried.md', md);
      if (env['GITHUB_STEP_SUMMARY']) appendFileSync(env['GITHUB_STEP_SUMMARY'], `${md}\n`);
    } catch {
      // The summary is a convenience; the console list above is the record.
    }
  }

  printsToStdio(): boolean {
    return false;
  }
}
