import type { Page } from '@playwright/test';

/**
 * Brings a WebKit page to the front of its window before a test uses it (rule NEW-e2e-wait-on-page-state).
 *
 * Measured on the Linux WebKit leg (trial 10085, the page's own timeline): the page's timer and animation-frame callbacks stood still for
 * 3.7 to 3.9 s while its input events and Playwright's evaluate calls were answered at once, so an app that applies a change on its next
 * tick (a zoneless Angular app, the gallery's theme switch) showed it 3.4 s after the click, and the nightly saw 5.5 s. WebKit withholds
 * frames from a window it counts as occluded (docs/lessons.md, 2026-11-04). The engine's own document is `visible` and focused, so the
 * page cannot tell; the front window is what the engine asks for. Other engines are left alone.
 */
export async function bringWebkitToFront(page: Page, engine: string): Promise<void> {
  if (engine === 'webkit') await page.bringToFront();
}
