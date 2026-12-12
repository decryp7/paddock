/**
 * Every attempt of every test as its own record (user decision 365; ER-21, ER-33). A Playwright reporter that judges a run keeps one
 * record per test, project, `--repeat-each` copy and retry, never replacing one with another, and a check built on it is red when any
 * record is red. Why: the golden reporter keyed tests by title, so a test's second repeat replaced its first and a red first repeat
 * passed the run (review of round 12). Every reporter of @decryp7/paddock-e2e records through this one type; what a reporter keeps of
 * each attempt is its own (`data`).
 */

/** The parts of Playwright's `TestCase` a record is keyed by. */
export interface AttemptTest {
  readonly parent: { project(): { readonly name: string } | undefined };
  titlePath(): string[];
  /** Which `--repeat-each` copy this is (0 for the first; absent in older Playwright and in fixtures: 0). */
  readonly repeatEachIndex?: number;
}

/** The parts of Playwright's `TestResult` a record reads. */
export interface AttemptResult {
  /** `passed`, `failed`, `timedOut`, `skipped` or `interrupted`. */
  readonly status: string;
  /** The retry this result is (0 for the first try). */
  readonly retry: number;
}

/** One attempt of one test. */
export interface AttemptRecord<T> {
  readonly project: string;
  /** The test's title path without its empty root (`project › file › describe › test`). */
  readonly title: string;
  readonly repeat: number;
  readonly retry: number;
  readonly status: string;
  readonly data: T;
}

/** A status that makes a check red: the test ran and did not pass. Skipped is neither red nor a pass. */
export function isRed(status: string): boolean {
  return status === 'failed' || status === 'timedOut' || status === 'interrupted';
}

/** The records of one run, one per test, project, repeat and retry. */
export class AttemptRecords<T> {
  private readonly list: AttemptRecord<T>[] = [];
  private readonly keys = new Set<string>();
  /** Keys reported twice (a reporter wired twice, a Playwright change): kept, both records count, and the run says so. */
  readonly duplicates: string[] = [];

  /** Records one attempt; never replaces an earlier one. */
  add(test: AttemptTest, result: AttemptResult, data: T): AttemptRecord<T> {
    const r: AttemptRecord<T> = {
      project: test.parent.project()?.name ?? '',
      title: test.titlePath().filter(Boolean).join(' › '),
      repeat: test.repeatEachIndex ?? 0,
      retry: result.retry,
      status: result.status,
      data,
    };
    const key = attemptKey(r);
    if (this.keys.has(key)) this.duplicates.push(key);
    this.keys.add(key);
    this.list.push(r);
    return r;
  }

  /** Every record, in the order reported. */
  get records(): readonly AttemptRecord<T>[] {
    return this.list;
  }

  /** The red records: any one makes the check red (decision 365). */
  get red(): readonly AttemptRecord<T>[] {
    return this.list.filter((r) => isRed(r.status));
  }

  /**
   * The test copies (test, project, repeat) whose last attempt passed after a red one: flaky. Each copy is its own entry, so a
   * test flaky in its second repeat is not hidden by a clean first one.
   */
  get flaky(): readonly AttemptRecord<T>[] {
    const byCopy = new Map<string, AttemptRecord<T>[]>();
    for (const r of this.list) {
      const k = copyKey(r);
      byCopy.set(k, [...(byCopy.get(k) ?? []), r]);
    }
    const out: AttemptRecord<T>[] = [];
    for (const tries of byCopy.values()) {
      const last = tries.reduce((a, b) => (b.retry >= a.retry ? b : a));
      // Playwright retries only after a red attempt, so a passed retry is flaky even if that attempt was not reported.
      if (last.status === 'passed' && (last.retry > 0 || tries.some((t) => isRed(t.status)))) out.push(last);
    }
    return out;
  }
}

/** One test copy: test, project and repeat. */
export function copyKey(r: Pick<AttemptRecord<unknown>, 'project' | 'title' | 'repeat'>): string {
  return JSON.stringify([r.project, r.title, r.repeat]);
}

/** One attempt: test, project, repeat and retry. */
export function attemptKey(r: Pick<AttemptRecord<unknown>, 'project' | 'title' | 'repeat' | 'retry'>): string {
  return JSON.stringify([r.project, r.title, r.repeat, r.retry]);
}
