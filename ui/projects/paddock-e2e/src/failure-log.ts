import type { BrowserContext, TestInfo } from '@playwright/test';

/** The attachment a failed attempt's browser log travels in, from the worker to the reporter (failure-context-reporter.ts). */
export const BROWSER_LOG = 'paddock-browser-log';
/** The most entries kept per attempt; the number dropped is kept too. The first ones stay: a cause comes before its effects. */
export const LOG_ENTRIES = 40;
/** The most characters of one entry's text. */
export const LOG_TEXT = 500;

/** What the attachment holds: one line per entry, and how many came after the limit. */
export interface BrowserLog {
  readonly entries: readonly string[];
  readonly dropped: number;
}

/** The text with every http(s) address cut to scheme, host and path: a query, a fragment or a user name may hold a secret. */
export function withoutQueries(text: string): string {
  return text.replace(/(\bhttps?:\/\/)(?:[^\s/?#@"']*@)?([^\s?#"')]*)([?#][^\s"')]*)?/g, (_all, scheme: string, rest: string, query?: string) =>
    `${scheme}${rest}${query ? `${query[0]}(${query[0] === '?' ? 'query' : 'fragment'} removed)` : ''}`,
  );
}

/**
 * The errors a browser reports during one attempt of a test: console errors, uncaught page errors and failed requests (no answer,
 * or HTTP 400 and up). Never a header, a cookie, storage or a body; an address without its query. Bounded by {@link LOG_ENTRIES}.
 */
export class FailureLog {
  private readonly now: () => number;
  private readonly began: number;
  private entries: string[] = [];
  private dropped = 0;
  private attached = false;

  constructor(now: () => number = () => performance.now()) {
    this.now = now;
    this.began = now();
  }

  /** Listens to every page of `context`, until the context closes. */
  watch(context: Pick<BrowserContext, 'on'>): void {
    context.on('console', (m) => {
      if (m.type() === 'error') this.add('console error', m.text());
    });
    context.on('weberror', (e) => this.add('page error', e.error().message));
    context.on('requestfailed', (r) => this.add('failed request', `${r.method()} ${r.url()} (${r.failure()?.errorText ?? 'no reason given'})`));
    context.on('response', (r) => {
      if (r.status() >= 400) this.add('failed request', `${r.request().method()} ${r.request().url()} (HTTP ${r.status()})`);
    });
  }

  private add(kind: string, text: string): void {
    if (this.entries.length >= LOG_ENTRIES) {
      this.dropped++;
      return;
    }
    const clean = withoutQueries(text);
    this.entries.push(`+${Math.round(this.now() - this.began)} ms ${kind}: ${clean.length > LOG_TEXT ? `${clean.slice(0, LOG_TEXT)}… (cut)` : clean}`);
  }

  /** What was kept so far. */
  take(): BrowserLog {
    return { entries: [...this.entries], dropped: this.dropped };
  }

  /** Attaches the log to a failed attempt, once; the reporter prints it. */
  async attachIfFailed(info: TestInfo): Promise<void> {
    if (this.attached || info.status === info.expectedStatus || info.status === 'skipped') return;
    this.attached = true;
    await info.attach(BROWSER_LOG, { body: JSON.stringify(this.take()), contentType: 'application/json' });
  }
}
