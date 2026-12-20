import { expect, test as base } from '@playwright/test';
import { pinnedClockTest } from '../../src/pinned-clock.ts';

const test = pinnedClockTest(base);

const BOX = '<label><input type="checkbox" checked> Planted box</label><input type="password" aria-label="Planted password" value="planted-secret"><a href="/m?filter=(a)&token=planted-secret">Planted link</a><table><tr><td>Planted token <input value="planted-secret"></td></tr></table><label><input type="checkbox"> Planted key <input aria-label="Planted key" value="planted-secret"></label>';
// The page itself makes the three errors, as an app would (an error from a script of no address may lose its message in WebKit).
const ERRORS = `<script>console.error('planted console error'); fetch('/missing?token=planted-secret'); throw new Error('planted page error');</script>`;

// Fails on its first try and passes on the retry: only the first try's page has something to show.
test('planted', async ({ page }, info) => {
  const first = info.retry === 0;
  await page.route('http://planted.test/**', (route) =>
    new URL(route.request().url()).pathname === '/missing' ? route.fulfill({ status: 404 }) : route.fulfill({ contentType: 'text/html', body: first ? BOX + ERRORS : BOX }),
  );
  const answered = first ? page.waitForResponse(/\/missing/) : undefined;
  await page.goto('http://planted.test/');
  await answered;
  await expect(page.getByRole('checkbox', { name: 'Planted box' })).toBeVisible();
  // A locator that is not there: the failure of both nightlies, whose snapshot Playwright takes with the failed expect.
  if (first) await expect(page.getByText('never there')).toBeVisible({ timeout: 1_000 });
});
