import type { BrowserContext, TestInfo } from '@playwright/test';
import { addressOf, bounded, oneLine, withoutQueries } from './log-text.ts';

/** The attachment a failed attempt's browser log travels in, from the worker to the reporter (failure-context-reporter.ts). */
export const BROWSER_LOG = 'paddock-browser-log';
/** The most entries kept per attempt; the number dropped is kept too. The first ones stay: a cause comes before its effects. */
export const LOG_ENTRIES = 40;

/** What the attachment holds: how many contexts were listened to, one line per entry, and how many came after the limit. */
export interface BrowserLog {
  readonly watched: number;
  readonly entries: readonly string[];
  readonly dropped: number;
}

/**
 * The errors a browser reports during one attempt of a test: console errors, uncaught page errors and failed requests (no answer,
 * or HTTP 400 and up). Never a header, a cookie, storage or a body; an address without its query (log-text.ts). Bounded by {@link LOG_ENTRIES}.
 */
export class FailureLog {
  private readonly now: () => number;
  private readonly began: number;
  private entries: string[] = [];
  private dropped = 0;
  private watched = 0;
  private attached = false;

  constructor(now: () => number = () => performance.now()) {
    this.now = now;
    this.began = now();
  }

  /** Listens to every page of `context`, until the context closes. */
  watch(context: Pick<BrowserContext, 'on'>): void {
    this.watched++;
    context.on('console', (m) => {
      if (m.type() === 'error') this.add('console error', withoutQueries(oneLine(m.text())));
    });
    context.on('weberror', (e) => this.add('page error', withoutQueries(oneLine(e.error().message))));
    context.on('requestfailed', (r) => this.add('failed request', `(${withoutQueries(r.failure()?.errorText ?? 'no reason given')}) ${r.method()} ${addressOf(r.url())}`));
    context.on('response', (r) => {
      if (r.status() >= 400) this.add('failed request', `(HTTP ${r.status()}) ${r.request().method()} ${addressOf(r.request().url())}`);
    });
  }

  private add(kind: string, text: string): void {
    if (this.entries.length >= LOG_ENTRIES) {
      this.dropped++;
      return;
    }
    this.entries.push(bounded(`+${Math.round(this.now() - this.began)} ms ${kind}: ${text}`));
  }

  /** What was kept so far. */
  take(): BrowserLog {
    return { watched: this.watched, entries: [...this.entries], dropped: this.dropped };
  }

  /** Attaches the log to a failed attempt, once; the reporter prints it. */
  async attachIfFailed(info: TestInfo): Promise<void> {
    if (this.attached || info.status === info.expectedStatus || info.status === 'skipped') return;
    this.attached = true;
    await info.attach(BROWSER_LOG, { body: JSON.stringify(this.take()), contentType: 'application/json' });
  }
}

/**
 * The log of the attempt that runs in this worker (a worker runs one test at a time). On the global object, because one worker can hold the
 * kit twice: an app's `test` comes from the sources and its helpers from the built package.
 */
const CURRENT = Symbol.for('@decryp7/paddock-e2e/attempt-log');
const worker = globalThis as unknown as Record<symbol, FailureLog | undefined>;

/** Starts the log of an attempt (the fixture of `pinnedClockTest`). */
export function beginAttempt(): FailureLog {
  return (worker[CURRENT] = new FailureLog());
}

/** Ends it: a context made later belongs to no attempt. */
export function endAttempt(): void {
  worker[CURRENT] = undefined;
}

/** The log of the running attempt. */
export function attemptLog(): FailureLog | undefined {
  return worker[CURRENT];
}

/** `context`, listened to by the running attempt's log. Every context the kit makes or hands out goes through here. */
export function watched<C extends Pick<BrowserContext, 'on'>>(context: C): C {
  attemptLog()?.watch(context);
  return context;
}
