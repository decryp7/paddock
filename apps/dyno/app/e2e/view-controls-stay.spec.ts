import { pressAcrossLoad } from '@decryp7/paddock-e2e';
import { expect, test } from './test';

/** The mock's hold and release of one answer (`?gates`, core/backend-factory.ts). */
type Gates = { __mockHold(name: string): void; __mockRelease(name: string): void };

/**
 * A view's controls do not move under the pointer when its data arrives (the rule of Debrief's ADR 0061): a click whose press and release
 * land on different elements is lost. Health puts the score above the start-up list, so the score's arrival pushes the list's filters down.
 */
test.describe('health: the start-up filters while the score loads', () => {
  test('a click across the arrival is never half taken, and the filter works once the score is there', async ({ page }) => {
    // Start on a page that reads no health, hold the score, then open Health: the start-up list is there, the score is not.
    await page.goto('/?latency=0&gates#/inventory');
    await expect(page.getByRole('heading', { level: 1, name: 'Inventory' })).toBeVisible();
    await page.evaluate(() => (window as unknown as Gates).__mockHold('health'));
    await page.getByRole('link', { name: 'Health', exact: true }).click();
    const section = page.getByRole('region', { name: 'Start-up items' });
    const counted = section.getByText(/Showing \d+ of \d+ entries/);
    await expect(counted).toBeVisible();
    await expect(page.getByLabel('Loading health score')).toBeVisible();
    const hide = section.getByRole('checkbox', { name: /Hide signed apps/ });

    const taken = await pressAcrossLoad(page, hide, async () => {
      await page.evaluate(() => (window as unknown as Gates).__mockRelease('health'));
      await expect(page.getByText('What holds it back')).toBeVisible();
    });
    await expect(hide).toBeEnabled();
    await expect(hide).toBeChecked({ checked: taken });
    if (!taken) await hide.click();
    await expect(hide).toBeChecked();
    await expect(section.getByText('Showing 1 of 9 entries, 8 hidden by the filter.')).toBeVisible();
  });
});
