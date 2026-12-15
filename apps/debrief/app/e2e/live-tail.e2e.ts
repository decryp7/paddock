import { expect, test } from './test';
import type { Page } from '@playwright/test';
import { gridRows, gridTotal, parseCount } from './app';
import { expectNoSeriousViolations } from './axe';
import { openAppWith } from './mock-url';
import { chooseMenu } from './menu-support';
import { heldToast, pressInToast, toastNamed } from './toast-support';

/** Realistic live simulation: 40 events/s, no rotations or alerts unless a test asks for them. */
const LIVE = '?mockLive=1&mockLiveRate=40&mockLiveRotateMs=0&mockLiveAlertMs=0';

const liveButton = (page: Page) => page.locator('debrief-status-bar').getByRole('button', { name: 'Live tail', exact: true });
const timelineTo = async (page: Page) => Number(await page.locator('debrief-timeline-panel .wrap').getAttribute('data-to'));
const timelineFrom = async (page: Page) => Number(await page.locator('debrief-timeline-panel .wrap').getAttribute('data-from'));

async function liveOn(page: Page): Promise<void> {
  await liveButton(page).click();
  await expect(liveButton(page)).toHaveAttribute('aria-pressed', 'true');
}

/** What the page exposes about live tail: the last `setLive` call the mock backend received (`?mockLive=1`). */
async function liveEnabled(page: Page): Promise<boolean | undefined> {
  return (await liveCalls(page)).at(-1)?.enabled;
}

/**
 * A step's wall time in the test process, kept for the test's attachment (ER-27): where the time goes on a slow runner, per step
 * (the page's own clock is Playwright's, so timings read in the page would include its jumps).
 */
class StepTimes {
  private readonly rows: { step: string; ms: number; ok: boolean }[] = [];
  async step<T>(step: string, run: () => Promise<T>): Promise<T> {
    const at = Date.now();
    let ok = false;
    try {
      const out = await run();
      ok = true;
      return out;
    } finally {
      this.rows.push({ step, ms: Date.now() - at, ok });
    }
  }
  async attach(testInfo: { attach: (name: string, o: { body: string; contentType: string }) => Promise<void> }): Promise<void> {
    await testInfo.attach('live-tail-step-times.json', { body: JSON.stringify({ liveOffFirst: LIVE_OFF_FIRST, steps: this.rows }, null, 2), contentType: 'application/json' });
  }
}

/**
 * The A/B control of the Linux WebKit stress trial of the alerts test (ER-28): the new order (live off before the scans) unless
 * `DEBRIEF_E2E_LIVE_OFF_AFTER_SCANS=1` brings back the old one, so one run measures both on the same runner.
 */
const LIVE_OFF_FIRST = process.env['DEBRIEF_E2E_LIVE_OFF_AFTER_SCANS'] !== '1';

/*
 * Live ticks are expensive in CI's headless WebKit (Linux): each tick of the mock live tail (every 250 ms) costs the page about a
 * second of main-thread work (3 to 18 frames in 3 s with ticks, 184 with live tail on and no ticks), so every click, read and axe
 * scan queues behind the ticks. The status and rolling-files tests took 32 to 37 s of their 60 s on an idle runner (Chromium: 5 to
 * 6 s) and timed out on a loaded one (debrief.yml run 8243; docs/lessons.md, 2026-11-18). Tests that check something other than
 * following new lines therefore run with no tick while they run (QUIET_LIVE) or turn live tail off once they have the lines they
 * need (liveOff). Holding the page clock is no answer: axe and the live toggle wait on page timers.
 */

/** Live tail on with its first tick two minutes away, past any test's 60 s: the files, their status and set_live, no new lines. */
const QUIET_LIVE = '?mockLive=1&mockLiveRate=1&mockLiveMs=120000&mockLiveRotateMs=0&mockLiveAlertMs=0';

/** Turns live tail off once a test has the lines it needs (see above). */
async function liveOff(page: Page): Promise<void> {
  await liveButton(page).click();
  // The state the page exposes first (the backend has been told), then what it shows: a late render cannot hide which of the two lagged.
  await expect.poll(() => liveEnabled(page), { message: 'the mock backend received setLive(false)' }).toBe(false);
  await expect(liveButton(page)).toHaveAttribute('aria-pressed', 'false');
}

/** The `setLive` calls the mock backend received (published by `?mockLive=1`). */
function liveCalls(page: Page) {
  return page.evaluate(() => (globalThis as unknown as { __debriefMockLiveCalls?: { enabled: boolean; options: Record<string, unknown> | null }[] }).__debriefMockLiveCalls ?? []);
}

/** Live alerts on Playwright's clock: one live tick every 500 ms (few ticks to run), the alert interval added per test. */
const ALERTS = '?mockLive=1&mockLiveRate=20&mockLiveMs=500&mockLiveRotateMs=0';

async function openView(page: Page, name: 'Alerts' | 'Tail status'): Promise<void> {
  await chooseMenu(page, 'View', 'Live', name);
}

/**
 * Opens the app on Playwright's clock: the page's timers (and so every mock timer, see core/mock/mock-clock.ts) still
 * run in real time, and `page.clock.runFor` moves them on at once, so alerts due every second arrive on cue however
 * loaded the runner is.
 */
async function openOnClock(page: Page, search: string): Promise<void> {
  await openAppWith(page, search);
}

test.describe('live tail: follow now', () => {
  test('live on: new events appear, and the timeline slides with the newest event in a live window', async ({ page }) => {
    await openAppWith(page, LIVE);
    await expect(gridTotal(page)).toHaveText(/^\d[\d,]*$/);
    const start = parseCount(await gridTotal(page).innerText());
    await liveOn(page);
    const follow = page.getByTestId('follow-toggle');
    await expect(follow).toHaveAttribute('aria-pressed', 'true');
    await expect.poll(async () => parseCount(await gridTotal(page).innerText()), { timeout: 10_000 }).toBeGreaterThan(start);

    await page.getByRole('combobox', { name: 'Live window' }).selectOption('1m');
    // The engine (mock) resolves the window: the timeline spans one minute up to the newest event...
    await expect.poll(async () => (await timelineTo(page)) - (await timelineFrom(page)), { timeout: 10_000 }).toBeLessThanOrEqual(60_000);
    const to1 = await timelineTo(page);
    // ...and slides as new events arrive.
    await expect.poll(() => timelineTo(page), { timeout: 10_000 }).toBeGreaterThan(to1);
    await expect.poll(() => timelineFrom(page), { timeout: 10_000 }).toBeGreaterThan(to1 - 60_000);
    // The grid follows newest-first at the top.
    await page.getByRole('button', { name: /Oldest first/ }).click();
    const first = gridRows(page).first();
    await expect(first).toContainText(/Live event|Process stats/);
    const t1 = await first.textContent();
    await expect.poll(() => first.textContent(), { timeout: 10_000 }).not.toBe(t1);
  });

  test('a manual zoom pauses following; Resume follows again; not following shows "N new events"', async ({ page }, testInfo) => {
    await openAppWith(page, LIVE);
    await liveOn(page);
    await page.getByRole('combobox', { name: 'Live window' }).selectOption('5m');
    await expect(page.getByTestId('follow-toggle')).toBeVisible();
    await page.locator('debrief-timeline-panel').getByRole('button', { name: 'Zoom in' }).click();
    const resume = page.getByTestId('resume-following');
    await expect(resume).toHaveText(/Paused — Resume following/);
    await expectNoSeriousViolations(page, testInfo, 'live-paused', 'debrief-timeline-panel .head');
    // While paused the grid holds its rows and counts what arrives.
    await expect(page.getByTestId('new-events')).toBeVisible({ timeout: 10_000 });
    await expect(page.getByTestId('new-events')).toHaveText(/\d[\d,]* new events? — show/);
    const toBefore = await timelineTo(page);
    await resume.click();
    await expect(page.getByTestId('follow-toggle')).toHaveAttribute('aria-pressed', 'true');
    await expect(page.getByTestId('new-events')).toHaveCount(0);
    await expect.poll(() => timelineTo(page), { timeout: 10_000 }).toBeGreaterThan(toBefore);
    // Follow off: the pill comes back and shows the held events when clicked.
    await page.getByTestId('follow-toggle').click();
    await expect(page.getByTestId('follow-toggle')).toHaveAttribute('aria-pressed', 'false');
    const pill = page.getByTestId('new-events');
    await expect(pill).toBeVisible({ timeout: 10_000 });
    // Clicking shows the held events: the count starts again from zero. Follow is still off, so events arriving
    // after the click are counted again (the pill may come back at once at 40 events/s); wait for a count high
    // enough that "started again" is unambiguous.
    const held = async () => ((await pill.count()) ? parseCount(await pill.innerText()) : 0);
    await expect.poll(held, { timeout: 10_000 }).toBeGreaterThan(60);
    const before = await held();
    await pill.click();
    await expect.poll(held, { timeout: 5_000 }).toBeLessThan(before);
  });
});

test.describe('live tail: alerts', () => {
  test('an alert toast says its severity in words; Show applies the evidence query', async ({ page }, testInfo) => {
    await openOnClock(page, `${ALERTS}&mockLiveAlertMs=1500`);
    await liveOn(page);
    // The first alert (an error spike) is due 1.5 s of live ticks after live tail starts.
    await page.clock.runFor(2_000);
    // The toast stack shows the newest three: take a visible error spike (an older toast may be folded away meanwhile).
    const toast = await heldToast(page, 'Error spike', { pick: (all) => all.filter({ visible: true }).last() });
    await expect(toast).toContainText('Critical');
    await expect(toast).toContainText('Error spike');
    await expectNoSeriousViolations(page, testInfo, 'notification', 'debrief-notification-host');
    await pressInToast(page, toast, toast.getByRole('button', { name: 'Show' }));
    // The evidence: errors and fatals in the alert's time range (which pauses following).
    const level = (l: string) => page.getByRole('toolbar', { name: 'Levels' }).locator(`button[data-level=${l}]`);
    await expect(level('Error')).toHaveAttribute('aria-pressed', 'true');
    await expect(level('Fatal')).toHaveAttribute('aria-pressed', 'true');
    await expect(level('Information')).toHaveAttribute('aria-pressed', 'false');
    await expect(page.getByTestId('resume-following')).toBeVisible();
    await expect(gridRows(page).first()).toBeVisible();
  });

  test('mute this kind for 15 min stops its toasts', async ({ page }) => {
    // Not waiting on timers (the clock moves them on) but rendering every simulated frame of ~9 s of live tail.
    test.slow();
    await openOnClock(page, `${ALERTS}&mockLiveAlertMs=1000`);
    // The alerts panel lists every alert received, so the test can tell when the next error spike was due.
    await openView(page, 'Alerts');
    await liveOn(page);
    // One alert a second, in turn: error spike, rule, silence.
    await page.clock.runFor(1_500);
    const toast = await heldToast(page, 'Error spike');
    await pressInToast(page, toast, toast.getByRole('button', { name: 'Mute this kind for 15 min' }));
    await expect(toastNamed(page, 'Error spike')).toHaveCount(0);
    // The next alerts of other kinds still toast.
    await page.clock.runFor(1_000);
    await expect(toastNamed(page, /Rule: payment errors|Silence/).first()).toBeVisible();
    // Two more rule alerts mean an error spike was due in between, and it was not toasted (the engine holds muted
    // kinds back).
    const ruleRows = page.locator('debrief-alerts-view').getByTestId('alert-row').filter({ hasText: 'Rule: payment errors' });
    const rules = await ruleRows.count();
    await page.clock.runFor(6_000);
    await expect.poll(() => ruleRows.count()).toBeGreaterThanOrEqual(rules + 2);
    await expect(toastNamed(page, 'Error spike')).toHaveCount(0);
  });

  test('the alerts panel lists, filters, clears, counts on its tab, and passes axe', async ({ page }, testInfo) => {
    // Two axe scans and every simulated frame of live tail rendered: CPU work, not waiting on timers.
    test.slow();
    const timing = new StepTimes();
    try {
      await openOnClock(page, `${ALERTS}&mockLiveAlertMs=500`);
      await openView(page, 'Alerts');
      const panel = page.locator('debrief-alerts-view');
      await expect(panel).toContainText('No alerts yet');
      await timing.step('live on: click until the mock backend has the call and the button is pressed', () => liveOn(page));
      // Three alerts (one of each kind) are due within 1.5 s of live ticks.
      await timing.step('2 s of page clock: every due live tick runs (their cost)', () => page.clock.runFor(2_000));
      await timing.step('the three alert rows are listed', () =>
        expect.poll(() => panel.getByTestId('alert-row').count()).toBeGreaterThanOrEqual(3),
      );
      await expect(page.locator('.debrief-tab-label', { hasText: /^Alerts \(\d+\)$/ })).toBeVisible();
      // The panel has what the scans need: no further tick helps, and each costs the page about a second of main-thread time on the
      // Linux WebKit runner (run 10369: the click after the scans found the button still pressed 15 s later). Live tail goes off
      // first, and the test waits on what the page exposes (the backend's setLive calls), not on how soon it renders.
      if (LIVE_OFF_FIRST) await timing.step('live off before the scans: click until the mock backend has the call', () => liveOff(page));
      await timing.step('axe scan of the alerts panel', () => expectNoSeriousViolations(page, testInfo, 'alerts-panel', 'debrief-alerts-view'));
      if (!LIVE_OFF_FIRST) await timing.step('live off after the scans (the old order)', () => liveOff(page));
    } finally {
      await timing.attach(testInfo);
    }
    const panel = page.locator('debrief-alerts-view');
    // The toasts float over the panel (critical ones stay until closed): close them so they cannot cover its buttons.
    const dismiss = page.getByRole('button', { name: 'Dismiss notification' });
    // (A warning toast may time out on its own between the count and the click.)
    while (await dismiss.count()) await dismiss.first().click({ timeout: 2_000 }).catch(() => undefined);
    const filters = panel.getByRole('group', { name: 'Filter by severity' });
    await filters.getByRole('button', { name: /Critical/ }).click();
    await expect(filters.getByRole('button', { name: /Critical/ })).toHaveAttribute('aria-pressed', 'true');
    const rows = panel.getByTestId('alert-row');
    // Web-first: the filtered list has rows, and none of another severity (a count read at once may predate the filter).
    await expect(rows.first()).toContainText('Critical');
    await expect(rows.filter({ hasNotText: 'Critical' })).toHaveCount(0);
    await filters.getByRole('button', { name: /^All/ }).click();
    await panel.getByRole('button', { name: 'Show evidence: Error spike' }).first().click();
    await expect(page.getByRole('toolbar', { name: 'Levels' }).locator('button[data-level=Error]')).toHaveAttribute('aria-pressed', 'true');
    // "Show" brings the events grid to the front; go back to the alerts tab.
    await page.locator('.debrief-tab-label', { hasText: /^Alerts/ }).click();
    await panel.getByRole('button', { name: 'Clear' }).click();
    await expect(panel).toContainText('No alerts yet');
    await expect(page.locator('.debrief-tab-label', { hasText: /^Alerts$/ })).toBeVisible();
  });

  test('the alert rules editor shows the engine error next to the rule and saves a valid rule', async ({ page }, testInfo) => {
    await openAppWith(page, LIVE);
    await openView(page, 'Alerts');
    await page.locator('debrief-alerts-view').getByRole('button', { name: 'Alert rules…' }).click();
    const dialog = page.getByRole('dialog', { name: 'Live alert rules' });
    await expect(dialog).toBeVisible();
    await dialog.getByRole('button', { name: '+ Add rule' }).click();
    const rule = dialog.locator('fieldset.rule');
    await rule.getByLabel('Window').fill('soon');
    await rule.getByLabel('Window').press('Tab');
    await dialog.getByRole('button', { name: 'Validate' }).click();
    await expect(rule.getByRole('alert')).toContainText('live.rule "rule 1".window');
    await expectNoSeriousViolations(page, testInfo, 'rules-editor', '[role=dialog]');
    await rule.getByLabel('Window').fill('2m');
    await rule.getByLabel('Window').press('Tab');
    const condition = rule.getByRole('combobox', { name: 'Condition of rule 1' });
    await condition.fill('level = "Error"');
    await dialog.getByRole('button', { name: 'Validate' }).click();
    await expect(dialog).toContainText('The rules are valid');
    await dialog.getByRole('button', { name: 'Save' }).click();
    await expect(dialog).toHaveCount(0);
  });
});

test.describe('live tail: status, sources and opening', () => {
  test('the tail status panel shows each file and links to Settings ▸ Live tail, whose controls call set_live', async ({ page }, testInfo) => {
    // Live tail stays on (the options go to set_live only then), with no live tick while the test runs (QUIET_LIVE).
    await openAppWith(page, QUIET_LIVE);
    await openView(page, 'Tail status');
    const panel = page.locator('debrief-tail-status-view');
    await expect(panel.getByTestId('tail-file').first()).toBeVisible();
    await panel.getByRole('button', { name: 'Live tail off' }).click();
    await expect(panel.getByRole('button', { name: 'Live tail on' })).toHaveAttribute('aria-pressed', 'true');
    await expect(panel).toContainText('lines/s');
    await expectNoSeriousViolations(page, testInfo, 'tail-status', 'debrief-tail-status-view');

    // The options live in Settings ▸ Live tail (I2); Settings… opens them.
    await panel.getByTestId('tail-settings').click();
    const dialog = page.getByRole('dialog', { name: 'Settings' });
    const form = dialog.getByRole('form', { name: 'Live tail options' });
    await expect(form).toBeVisible();
    await form.getByLabel('Watch').selectOption('polling');
    await expect.poll(async () => (await liveCalls(page)).at(-1)?.options?.['watch']).toBe('polling');
    await form.getByLabel('Poll every').fill('500');
    await form.getByLabel('Poll every').press('Tab');
    await expect.poll(async () => (await liveCalls(page)).at(-1)?.options?.['pollIntervalMs']).toBe(500);
    await form.getByLabel('Deleted files').selectOption('drop');
    await expect.poll(async () => (await liveCalls(page)).at(-1)?.options?.['deletedFiles']).toBe('drop');
    await form.getByLabel('Write the newest event after').fill('750');
    await form.getByLabel('Write the newest event after').press('Tab');
    await expect.poll(async () => (await liveCalls(page)).at(-1)?.options?.['carryFlushMs']).toBe(750);
    // Detector interval: applied, and clamped to the engine's range (0 .. 600000 ms).
    const detect = form.getByTestId('detect-every');
    await expect(detect).toHaveValue('1000');
    await detect.fill('250');
    await detect.press('Tab');
    await expect.poll(async () => (await liveCalls(page)).at(-1)?.options?.['detectEveryMs']).toBe(250);
    await detect.fill('99999999');
    await detect.press('Tab');
    await expect.poll(async () => (await liveCalls(page)).at(-1)?.options?.['detectEveryMs']).toBe(600000);
    await expect(detect).toHaveValue('600000');
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await expect(panel.getByTestId('tail-file').filter({ hasText: 'Polling' }).first()).toBeVisible();
  });

  test('rolling files of one log collapse into a group that expands, with a rotated badge', async ({ page }, testInfo) => {
    // A tick every 500 ms: the 2.5 s below run 5 ticks, not 10 (each tick is costly in WebKit, see above).
    await openOnClock(page, '?mockLive=1&mockLiveRate=20&mockLiveMs=500&mockLiveRotateMs=1000&mockLiveAlertMs=0');
    await liveOn(page);
    // Two rotations are due within 2 s of live ticks; then nothing needs new lines (liveOff, see above).
    await page.clock.runFor(2_500);
    await liveOff(page);
    const group = page.getByTestId('source-group').first();
    await expect(group).toBeVisible();
    await expect(group).toHaveAttribute('aria-expanded', 'false');
    await expect(group).toContainText(/\d+ files/);
    await group.click();
    await expect(group).toHaveAttribute('aria-expanded', 'true');
    const members = page.locator('debrief-sidebar .src.member');
    await expect.poll(() => members.count()).toBeGreaterThanOrEqual(2);
    await expect(page.locator('debrief-sidebar .state', { hasText: 'Rotated' }).first()).toBeVisible();
    await expectNoSeriousViolations(page, testInfo, 'source-groups', 'debrief-sidebar');
    await group.click();
    await expect(members).toHaveCount(0);
  });

  test('"Open for live tail" starts at the end: the new file has no history and only gets new lines', async ({ page }, testInfo) => {
    await openAppWith(page, LIVE);
    await page.getByRole('button', { name: 'Open for live tail' }).click();
    const dialog = page.getByRole('dialog', { name: 'Open for live tail' });
    const atEnd = dialog.getByRole('checkbox', { name: 'Live: start at end (only new lines)' });
    await expect(atEnd).toBeChecked();
    await expectNoSeriousViolations(page, testInfo, 'open-live', '[role=dialog]');
    await dialog.getByRole('button', { name: 'Open files…' }).click();
    await expect(dialog).toHaveCount(0);
    await expect(liveButton(page)).toHaveAttribute('aria-pressed', 'true');
    const row = page.locator('debrief-sidebar .src', { hasText: 'extra-service.log' });
    await expect(row).toBeVisible();
    // Its history was skipped: none of the file's existing lines ("Sent N notifications") were imported...
    await page.getByTestId('query-field').fill('notifications');
    await expect(gridTotal(page)).toHaveText('0');
    // ...but it grows with the new lines.
    await expect.poll(async () => parseCount((await row.locator('.count').innerText()) || '0'), { timeout: 10_000 }).toBeGreaterThan(0);
    await expect(gridTotal(page)).toHaveText('0');
  });
});

test.describe('live tail: reveal newest', () => {
  /** Moves the pinned clock on in 20 ms steps until `done()` holds, at most `maxMs` of page time (virtual time, not wall time). */
  async function runUntil(page: Page, done: () => Promise<boolean>, maxMs: number): Promise<boolean> {
    for (let spent = 0; spent <= maxMs; spent += 20) {
      if (await done()) return true;
      await page.clock.runFor(20);
    }
    return done();
  }

  // A real browser clamps a scroll written before the spacer has grown, and the scroll event that follows differs from the written
  // position: the grid must not take that for the user scrolling away (it would drop the follow-up of the reveal and stay short).
  // `mockPageStaggerMs` answers the reveal's pages at different times, and the pinned clock moves them and the live ticks (every
  // 50 ms) on in small steps, so events are pushed between the pages' answers. The grid's scroll log (ER-27, category ui.grid) is
  // attached when the test fails.
  test('reveal newest ends on the newest row when events are pushed between the reveal pages', async ({ page }, testInfo) => {
    const gridLog: string[] = [];
    page.on('console', (m) => void (m.text().startsWith('[ui.grid]') && gridLog.push(m.text())));
    try {
      await openOnClock(page, '?mockTotal=5000&mockLive=1&mockLiveRate=20&mockLiveMs=50&mockLiveRotateMs=0&mockLiveAlertMs=0&mockPageStaggerMs=10');
      await liveOn(page);
      await page.getByTestId('follow-toggle').click();
      await expect(page.getByTestId('follow-toggle')).toHaveAttribute('aria-pressed', 'false');
      await page.clock.runFor(1_000);
      const pill = page.getByTestId('new-events');
      await expect(pill).toBeVisible();
      await pill.click();
      const gap = () => page.locator('debrief-events-grid .viewport').evaluate((el) => el.scrollHeight - el.clientHeight - el.scrollTop);
      // The reveal's pages answer 20 to 220 ms after the click and a tick comes every 50 ms: 3 s of page time is far more than needed.
      expect(await runUntil(page, async () => (await gap()) <= 2, 3_000), 'the view reaches the last row').toBe(true);
      // The last follow-up may still be due: once everything has arrived the view is on the last row and a further stretch of pushes
      // (held now) leaves it there.
      await page.clock.runFor(1_000);
      expect(await runUntil(page, async () => (await gap()) <= 2, 1_000), 'and stays there').toBe(true);
      await expect(gridRows(page).last()).not.toHaveClass(/placeholder/);
    } catch (e) {
      await testInfo.attach('grid-log', { body: gridLog.join('\n'), contentType: 'text/plain' });
      throw e;
    }
  });
});
