import { pressAcrossLoad } from '../../../../ui/projects/paddock-e2e/src/press.ts';
import { expect, test } from './test';
import { openAiApp, releaseMockHolds } from './ai-support';
import { showProfileEditor } from './menu-support';

// ADR 0061: a view's controls do not move when its data arrives after it opened. A click that starts on a control
// just after the view opened must end on the same control: if the layout shifts between the press and the release,
// the click is lost (ai-entry-points: "Propose…" opened nothing about 1 run in 8 on WebKit). The mock holds the
// profile (`mockHold`) so the press always happens before it arrives, and the release always after (`pressAcrossLoad`,
// which fails when the control moved).

test('the profile editor keeps Propose… in place while its profile loads, and a click across the load opens the dialog', async ({ page }) => {
  await openAiApp(page, 'mockHold=getProfile');
  await showProfileEditor(page);
  const editor = page.locator('debrief-profile-editor');
  const name = editor.locator('.bar .name');
  await expect(name).toHaveText('…');
  const propose = page.getByTestId('ai-profile-propose');
  await expect(propose).toBeEnabled();

  await pressAcrossLoad(page, propose, async () => {
    await releaseMockHolds(page);
    await expect(name).toHaveText('OrderService (Serilog) — demo');
    await expect(editor.getByText('Valid', { exact: true })).toBeVisible();
  });

  await expect(page.getByRole('dialog', { name: 'Propose profile changes' })).toBeVisible();
});
