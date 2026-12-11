import type { PlaywrightTestConfig } from '@playwright/test';

type Trace = NonNullable<NonNullable<PlaywrightTestConfig['use']>['trace']>;

/** The failure trace without screenshots (with DOM snapshots): for WebKit on macOS (below) and for a spec whose page may be 1 px wide (a 0-width screencast). */
export const TRACE_WITHOUT_SCREENSHOTS: Trace = { mode: 'retain-on-failure', screenshots: false, snapshots: true };

/**
 * The `use.trace` of a project running in `browserName`: traces of failed tests, as every Paddock config keeps them. WebKit keeps them
 * without screenshots (and with DOM snapshots), on every OS:
 * - macOS: a trace screenshot taken while the display sleeps fills the WindowServer until it aborts (Playwright #43066; ADR 0120 H2, WP-0);
 * - Linux: with the screencast on, the page applied a theme switch 5.4 to 6.8 s after the click in 25 of 25 runs of one spec (trial 10090),
 *   while the page's own timers fired normally; macOS, which records without screenshots, applied it in 82 ms (docs/lessons.md, 2026-12-11).
 * Every other engine is unchanged.
 */
export function paddockTrace(browserName: string): Trace {
  return browserName === 'webkit' ? TRACE_WITHOUT_SCREENSHOTS : 'retain-on-failure';
}
