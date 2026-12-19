import { expect, test } from './test';
import { SHOT } from './shot-tag';
import { mkdirSync } from 'node:fs';
import { FIXTURES as DIALOG_FIXTURES } from './dialog-fixtures';
import { dialogContracts, dialogWindowUrl, newPinnedContext, type DialogContractEntry } from '@decryp7/paddock-e2e';

// Every Dyno dialog at its fitted size, light and dark, in the macOS and the Windows button order, for the independent
// review (rule 22). Only on request: `SCREENSHOTS=1 DIALOG_SHOTS_DIR=<dir> npx playwright test --project=capture e2e/screenshots-dialogs.spec.ts`.
const UI = '../../../ui/projects/paddock-ui/shell';
const CONTRACTS = dialogContracts('src/app/generated/dialog-contracts.ts', ...['about', 'confirm'].map((p) => `${UI}/${p}/generated/dialog-contracts.ts`));
const OUT = process.env['DIALOG_SHOTS_DIR'] ?? '';
const PLATFORMS = { mac: { platform: 'MacIntel', ua: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 Chrome/130 Safari/537.36' }, win: { platform: 'Win32', ua: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/130 Safari/537.36' } } as const;
const BASE: Record<string, unknown> = Object.fromEntries(Object.entries(DIALOG_FIXTURES).map(([id, list]) => [id, list[0]]));
/** What a dialog is opened with in the picture: the contract fixtures prove redaction with a user name and an address, which leaves odd text. */
const OVERRIDES: Record<'mac' | 'win', Record<string, unknown>> = {
  mac: {
    'dy.web-search': { text: 'Slack crashed with EXC_BAD_ACCESS on macOS 27', subject: 'Slack' },
    'dy.file-hash': { source: { path: '/Applications/Slack.app/Contents/MacOS/Slack' }, name: 'Slack' },
  },
  win: {
    'dy.web-search': { text: 'Slack crashed with 0xC0000005 on Windows 11', subject: 'Slack' },
    'dy.file-hash': { source: { path: 'C:\\Users\\alex\\AppData\\Local\\slack\\slack.exe' }, name: 'Slack' },
  },
};
/** The path typed into What is locking this file: each frame shows its own system's. */
const LOCKED_PATH = { mac: '~/Projects/dyno/build.log', win: 'C:\\Users\\alex\\Projects\\dyno\\build.log' } as const;
const fixtureFor = (id: string, os: 'mac' | 'win'): unknown => OVERRIDES[os][id] ?? BASE[id] ?? {};
const CAP = 0.75;
/** What shows that a dialog has its content (not the loading skeleton): the shot waits for it, then for the refit it causes. */
const LOADED: Record<string, string> = {
  'dy.web-search': 'input[name=query]',
  'dy.file-hash': 'code[aria-label="SHA-256 hash"]',
  'dy.alert-rule': '[aria-label="Name"]',
};

test.describe('Dyno dialog screenshots', { tag: SHOT }, () => {
  test.beforeEach(() => {
    if (!OUT) throw new Error('set DIALOG_SHOTS_DIR to a folder (the capture project: npm run shots)');
  });
  for (const [id, contract] of Object.entries(CONTRACTS) as [string, DialogContractEntry][]) {
    for (const scheme of ['light', 'dark'] as const) {
      for (const [os, p] of Object.entries(PLATFORMS)) {
        test(`${id} ${scheme} ${os}`, async ({ browser, baseURL }) => {
          mkdirSync(OUT, { recursive: true });
          const area = { width: 1920, height: 1080 };
          const capH = Math.floor(area.height * CAP);
          const context = await newPinnedContext(browser, { baseURL, colorScheme: scheme, deviceScaleFactor: 2, userAgent: p.ua, viewport: { width: contract.width, height: capH } });
          await context.addInitScript((platform) => Object.defineProperty(navigator, 'platform', { get: () => platform }), p.platform);
          try {
            const page = await context.newPage();
            // The mock machine is the platform the frame shows (About reports its system).
            await page.goto(dialogWindowUrl(id, fixtureFor(id, os as 'mac' | 'win'), { title: id, query: `?mock=${os === 'mac' ? 'macos' : 'windows'}` }));
            await page.locator('html[data-dialog-ready]').waitFor({ timeout: 15_000 });
            if (id === 'dy.lockers') {
              // The empty state is a form and one line in a tall window: the picture shows what the dialog is for, a found list.
              await page.getByRole('textbox').fill(LOCKED_PATH[os as 'mac' | 'win']);
              await page.getByRole('button', { name: 'Find' }).click();
              await expect(page.locator('li strong').first()).toBeVisible();
            }
            // A rule's name is a value a person typed, not the placeholder (which is muted).
            if (id === 'dy.alert-rule') await page.getByRole('textbox', { name: 'Name' }).fill('High CPU while idle');
            const loaded = LOADED[id];
            if (loaded) {
              await expect(page.locator(loaded).first()).toBeVisible({ timeout: 15_000 });
              // The frame refits after the content arrives (one frame per fit): wait until the fitted height stops changing.
              let last = -1;
              await expect(async () => {
                const h = await page.evaluate(() => Number(document.documentElement.dataset['fittedHeight'] ?? '0'));
                const previous = last;
                last = h;
                expect(h).toBe(previous);
              }).toPass({ timeout: 10_000, intervals: [200, 200, 300] });
            }
            const asked = await page.evaluate(() => ({ h: Number(document.documentElement.dataset['fittedHeight'] ?? '0'), min: document.documentElement.dataset['minContent'] ?? '0x0' }));
            const minH = Number(asked.min.split('x')[1] ?? '0');
            const height = contract.kind === 'tool' ? Math.min(contract.height ?? capH, capH) : Math.max(Math.min(asked.h, capH), minH);
            await page.setViewportSize({ width: contract.width, height });
            await expect(page.locator('[data-testid=dialog-footer]')).toBeVisible();
            await page.screenshot({ path: `${OUT}/${id}--${scheme}--${os}.png` });
          } finally {
            await context.close();
          }
        });
      }
    }
  }
});
