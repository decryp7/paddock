import { pressAcrossLoad } from '@decryp7/paddock-e2e';
import { expect, test } from './test';

/** The mock's hold and release of one answer (`?gates`, core/backend-factory.ts). */
type Gates = { __mockHold(name: string): void; __mockRelease(name: string): void };

/**
 * A view's controls do not move under the pointer when its data arrives (the rule of Debrief's ADR 0061): a click whose press and release
 * land on different elements is lost. Health puts the score above the start-up list, so the score's arrival pushes the list's filters down.
 */
const WAYS = [
  // Inventory reads no health: the score is a skeleton until it arrives.
  { from: 'Inventory', hash: 'inventory', known: false },
  // The Dashboard shows the score, so Health opens with that one and reads it again: the new one can be taller.
  { from: 'Dashboard', hash: '', known: true },
] as const;

test.describe('health: the start-up filters while the score loads', () => {
  for (const way of WAYS) {
    test(`from ${way.from}: a filter cannot be pressed before this visit's score, and works after it`, async ({ page }) => {
      await page.goto(`/?latency=0&gates#/${way.hash}`);
      await expect(page.getByRole('heading', { level: 1, name: way.from })).toBeVisible();
      const reasons = page.getByText('What holds it back');
      await expect(reasons).toHaveCount(way.known ? 1 : 0);
      await page.evaluate(() => (window as unknown as Gates).__mockHold('health'));
      await page.getByRole('link', { name: 'Health', exact: true }).click();
      const section = page.getByRole('region', { name: 'Start-up items' });
      await expect(section.getByText(/Showing \d+ of \d+ entries/)).toBeVisible();
      await expect(reasons).toHaveCount(way.known ? 1 : 0);
      const hide = section.getByRole('checkbox', { name: /Hide signed apps/ });

      const taken = await pressAcrossLoad(page, hide, async () => {
        await page.evaluate(() => (window as unknown as Gates).__mockRelease('health'));
        await expect(reasons).toBeVisible();
        await expect(hide).toBeEnabled();
      });
      expect(taken, 'the filter could be pressed while the score was still being read').toBe(false);
      await expect(hide).not.toBeChecked();
      await hide.click();
      await expect(hide).toBeChecked();
      await expect(section.getByText('Showing 1 of 9 entries, 8 hidden by the filter.')).toBeVisible();
    });
  }
});
