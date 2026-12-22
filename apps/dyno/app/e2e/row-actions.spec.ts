import { expect, test } from './test';
import type { Locator, Page } from '@playwright/test';

/**
 * Every icon-only action of a list or table row shows a tooltip with its name (design guide: every icon-only button has an
 * aria-label and a tooltip), and the tooltip never covers a neighbouring action (geometry, not luck): for each icon button,
 * hover it, wait for the tooltip, check its text is the button's aria-label and its box overlaps no other action button of the
 * same list or table (every row's, including the ones only shown on hover). A row's actions share one tooltip, placed left of the
 * whole cluster.
 */
const url = (path: string) => `/?latency=0#${path}`;
const ACTIONS = 'button.mat-mdc-icon-button:not(.chev), a.mat-mdc-icon-button';

type Box = { x: number; y: number; width: number; height: number };
const overlaps = (a: Box, b: Box) => a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;

/** A real pointer move onto the button's centre: away first, then in, so the tooltip's own enter handling runs (no forced hover). */
async function pointAt(page: Page, button: Locator): Promise<void> {
  await page.mouse.move(0, 0);
  const box = await button.boundingBox();
  expect(box, 'the action has a box').not.toBeNull();
  const { x, y, width, height } = box!;
  await page.mouse.move(x + width / 2, y + height / 2, { steps: 4 });
}

/** A cluster is checked in PARTS tests, part k taking the actions i with i % PARTS = k: a test's time is then bounded by a quarter of the
 *  cluster, whatever its size (a 22-action table took 31 to 60 s alone, about 1.4 s an action, mostly the 500 ms tooltip delay). */
const PARTS = 4;
type Part = { index: number };
function clusterTest(title: string, body: (page: Page, part: Part) => Promise<void>): void {
  for (let index = 0; index < PARTS; index++) test(`${title} (part ${index + 1} of ${PARTS})`, ({ page }) => body(page, { index }));
}

async function checkCluster(page: Page, container: Locator, name: string, part: Part): Promise<void> {
  const actions = container.locator(ACTIONS);
  await expect(actions.first(), `${name}: has actions`).toBeAttached();
  const count = await actions.count();
  expect(count, `${name}: has actions`).toBeGreaterThan(0);
  const tip = page.locator('.mat-mdc-tooltip');
  for (let i = part.index; i < count; i += PARTS) {
    await test.step(`${name}: action ${i}`, async () => {
      const button = actions.nth(i);
      await button.scrollIntoViewIfNeeded();
      const label = (await button.getAttribute('aria-label')) ?? '';
      expect(label, `${name}: action ${i} has an aria-label`).not.toBe('');
      await pointAt(page, button);
      // The tooltip is shown once it is visible with this button's name; both retry until then.
      await expect(tip.first(), `${name}: "${label}" shows a tooltip`).toBeVisible();
      await expect(tip.first(), `${name}: the tooltip of "${label}" is its name`).toHaveText(label);
      // One read of every box in one page turn (the tooltip's and every action's, in one coordinate frame): a box per action
      // from the test side was one round trip per pair, so a cluster of n actions cost n squared and a large one ran out of
      // its 60 s under load.
      const { tipBox, boxes } = await actions.evaluateAll((els, tipSelector) => {
        const rect = (e: Element) => {
          const r = e.getBoundingClientRect();
          return { x: r.x, y: r.y, width: r.width, height: r.height };
        };
        return { tipBox: rect(document.querySelector(tipSelector)!), boxes: els.map(rect) };
      }, '.mat-mdc-tooltip');
      const own = boxes[i];
      for (let j = 0; j < count; j++) {
        if (j === i) continue;
        const other = boxes[j];
        expect(overlaps(tipBox, other), `${name}: the tooltip of action ${i} (${JSON.stringify(own)}) must not cover action ${j} (${JSON.stringify(other)}); tooltip ${JSON.stringify(tipBox)}`).toBe(false);
      }
      await page.mouse.move(0, 0);
      await expect(tip).toHaveCount(0);
    });
  }
}

/** Four tests per cluster, each with its own 60 s, so a loaded engine slows one part of one cluster, never the whole page. */
test.describe('row-action tooltips', () => {
  clusterTest('counters: search results', async (page, part) => {
    await page.goto(url('/counters'));
    await page.getByRole('searchbox', { name: 'Search counters' }).fill('bytes');
    const results = page.getByRole('list', { name: 'Search results' });
    await expect(results).toBeVisible();
    await checkCluster(page, results, 'counters search results', part);
  });

  clusterTest('counters: charted table and pinned list', async (page, part) => {
    await page.goto(url('/counters'));
    await page.getByRole('searchbox', { name: 'Search counters' }).fill('bytes');
    const results = page.getByRole('list', { name: 'Search results' });
    await expect(results).toBeVisible();
    for (const n of [/^Chart Bytes Received \(en0\)/, /^Chart Bytes Sent \(en0\)/]) await results.getByRole('button', { name: n }).click();
    await checkCluster(page, page.getByRole('grid', { name: 'Charted counters' }), 'counters charted table', part);
    await checkCluster(page, page.getByRole('list', { name: 'Pinned counters' }), 'counters pinned list', part);
  });

  clusterTest('alarms: active rows', async (page, part) => {
    await page.goto(url('/alarms'));
    await expect(page.getByRole('button', { name: /Acknowledge all/ })).toBeVisible();
    await checkCluster(page, page.getByRole('grid', { name: 'Open alarms' }), 'alarms active', part);
  });

  clusterTest('alarms: custom rules', async (page, part) => {
    await page.goto(url('/alarms'));
    await page.getByRole('tab', { name: 'Rules' }).click();
    await checkCluster(page, page.getByRole('grid', { name: 'Custom alert rules' }), 'custom rules', part);
  });

  clusterTest('network: connections', async (page, part) => {
    await page.goto(url('/network'));
    const grid = page.getByRole('treegrid', { name: 'Connections' });
    await expect(grid.getByRole('row', { name: /Google Chrome/ }).first()).toBeVisible();
    await checkCluster(page, grid, 'network connections', part);
  });

  clusterTest('network: listeners', async (page, part) => {
    await page.goto(url('/network'));
    await page.getByRole('radio', { name: 'Listening' }).click();
    await checkCluster(page, page.getByRole('treegrid', { name: 'Listening ports' }), 'network listeners', part);
  });

  clusterTest('issues', async (page, part) => {
    await page.goto(url('/issues'));
    const issues = page.getByRole('treegrid', { name: 'Issues', exact: true });
    await issues.getByRole('row', { name: /Safari/ }).first().click();
    await checkCluster(page, issues, 'issues', part);
  });

  clusterTest('maintenance windows', async (page, part) => {
    await page.goto(url('/extras?tab=maintenance'));
    await checkCluster(page, page.getByRole('list', { name: 'Windows' }), 'maintenance windows', part);
  });
});
