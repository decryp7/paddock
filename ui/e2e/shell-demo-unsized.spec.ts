import { expect, test } from './test';
import { dialogContracts, TRACE_WITHOUT_SCREENSHOTS } from '@decryp7/paddock-e2e';

// A window that is not sized yet (ADR 0026 §4, method d). Its own file because `trace` is a worker-scoped option: Playwright allows
// it only at a file's top level, never in a describe group (it fails the whole file's load with "Cannot use({ trace }) in a describe
// group"; https://playwright.dev/docs/test-api-testing#test-use and https://playwright.dev/docs/api/class-testoptions#test-options-trace).
// No trace screenshots here: the screencast of a 1 px page would be 0 wide (WebKit on Linux; the viewport stays 1 px, it is the test's point).
test.use({ viewport: { width: 1, height: 700 }, trace: TRACE_WITHOUT_SCREENSHOTS });

const CONTRACTS = dialogContracts('projects/shell-demo/src/app/generated/dialog-contracts.ts');

test.describe('a window that is not sized yet (ADR 0026 §4, method d)', () => {
  // A hidden window may lay its page out at any width, even 0 (WebKitGTK under Xvfb): the frame measures at the contract's.
  test('sd.rename is measured at its contract width, not the 1 px viewport', async ({ app, page }) => {
    await app.dialogs.openWindow('sd.rename', { current: 'Old name' });
    await expect(page.locator('html')).toHaveAttribute('data-dialog-ready', 'true');
    const html = page.locator('html');
    await expect(html).toHaveAttribute('data-content-width', String(CONTRACTS['sd.rename']!.width));
    expect(Number(await html.getAttribute('data-fitted-height'))).toBeLessThan(400);
    await expect(page.locator('pd-dialog-frame')).not.toHaveClass(/pd-frame--pinned/);
  });
});
