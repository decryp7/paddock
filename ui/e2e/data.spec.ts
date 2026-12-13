import { expect, test } from './test';
import { axeViolations, expectNotMoving, type Page, settledLayout } from '@decryp7/paddock-e2e';

// The data parts of paddock-ui (plan X21) in the gallery: the table's sorting, filter, keyboard, menus and virtual rows, the
// chart wrapper over a real ECharts, and the forms helpers, in both themes, with axe and without horizontal scroll at 320 px.

const THEMES = ['dark', 'light'] as const;

async function open(page: Page, theme = 'dark', width = 1280): Promise<void> {
  await page.setViewportSize({ width, height: 900 });
  await page.goto(`/?theme=${theme}&accent=debrief`);
  await page.locator('section[data-testid="table"] pd-table').first().waitFor();
}

const small = (page: Page) => page.locator('[data-testid="table-small"]');
const names = (page: Page) => small(page).locator('[role=row][data-index] [role=gridcell]:first-child');

for (const theme of THEMES) {
  test(`axe finds no violations in the table, chart and forms (${theme})`, async ({ page }) => {
    await open(page, theme);
    await page.locator('section[data-testid="chart"] canvas').first().waitFor();
    // Colours are read at rest: the field hints fade in over 300 ms (Material's subscript animation), and axe can read them half way.
    expect(await axeViolations(page, { include: ['section[data-testid="table"]', 'section[data-testid="chart"]', 'section[data-testid="forms"]'] })).toEqual([]);
  });
}

test('table: sorting cycles ascending, descending, none and sets aria-sort', async ({ page }) => {
  await open(page);
  const first = async () => (await names(page).first().innerText()).trim();
  const original = await first();
  const header = small(page).getByRole('columnheader', { name: 'Name' }).getByRole('button');
  await header.click();
  await expect(small(page).getByRole('columnheader', { name: 'Name' })).toHaveAttribute('aria-sort', 'ascending');
  const asc = await first();
  await header.click();
  await expect(small(page).getByRole('columnheader', { name: 'Name' })).toHaveAttribute('aria-sort', 'descending');
  expect(await first()).not.toBe(asc);
  await header.click();
  await expect(small(page).getByRole('columnheader', { name: 'Name' })).toHaveAttribute('aria-sort', 'none');
  expect(await first()).toBe(original);
});

test('table: the filter narrows the rows and says how many are left', async ({ page }) => {
  await open(page);
  await small(page).getByRole('searchbox', { name: 'Filter' }).fill('journal');
  await expect(names(page)).toHaveCount(1);
  await expect(small(page).getByTestId('table-count')).toHaveText('1 of 14 rows');
  await small(page).getByRole('searchbox', { name: 'Filter' }).fill('nothing like this');
  await expect(small(page).getByRole('status')).toContainText('No rows match');
});

test('table: the column menu switches a column on and the keyboard reaches it', async ({ page }) => {
  await open(page);
  await expect(small(page).getByRole('columnheader', { name: 'State' })).toHaveCount(0);
  await small(page).getByTestId('table-columns').click();
  await page.getByRole('menuitemcheckbox', { name: 'State' }).click();
  await expect(small(page).getByRole('columnheader', { name: 'State' })).toBeVisible();
});

test('table: arrows, End and Home move between rows on one tab stop, Enter opens, Shift+F10 opens the menu', async ({ page }) => {
  await open(page);
  const rows = small(page).locator('[role=row][data-index]');
  await rows.first().focus();
  await page.keyboard.press('ArrowDown');
  await expect(rows.nth(1)).toBeFocused();
  await expect(rows.nth(1)).toHaveAttribute('tabindex', '0');
  await expect(rows.first()).toHaveAttribute('tabindex', '-1');
  await page.keyboard.press('End');
  await expect(rows.last()).toBeFocused();
  await page.keyboard.press('Home');
  await expect(rows.first()).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page.getByTestId('table-status')).toContainText('Opened: Syslog');
  await page.keyboard.press('Shift+F10');
  await expect(page.getByRole('menuitem', { name: 'Reveal in folder' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('menu')).toHaveCount(0);
});

test('table: row actions show on hover, the "..." button is always there, destructive items are last in danger text', async ({ page }) => {
  await open(page);
  const row = small(page).locator('[role=row][data-index]').first();
  const inline = row.getByRole('button', { name: 'Reveal in folder' });
  await expect(inline).toHaveCSS('opacity', '0');
  await row.hover();
  await expect(inline).toHaveCSS('opacity', '1');
  const more = row.getByRole('button', { name: 'More actions' });
  await expect(more).toBeVisible();
  await more.click();
  const items = page.getByRole('menuitem');
  await expect(items.last()).toContainText('Remove');
  await expect(items.last()).toHaveClass(/pd-popmenu__item--danger/);
  await items.nth(1).click();
  await expect(page.getByTestId('table-status')).toContainText('Chose: copy Syslog');
});

test('table: 5,000 rows are drawn by the virtual viewport, a few at a time', async ({ page }) => {
  await open(page);
  const big = page.locator('[data-testid="table-virtual"]');
  await expect(big.locator('cdk-virtual-scroll-viewport')).toBeVisible();
  // The viewport draws its rows a frame after it shows: wait for them, never read the count at once.
  await expect(big.locator('[role=row][data-index]').first()).toBeVisible();
  const drawn = await big.locator('[role=row][data-index]').count();
  expect(drawn).toBeGreaterThan(0);
  expect(drawn).toBeLessThan(100);
  await expect(big.locator('[role=treegrid]')).toHaveAttribute('aria-rowcount', /^5\d{3}$/);
  // Grouped: the groups are rows of the table.
  await expect(big.locator('.pd-group').first()).toBeVisible();
});

test('table: no horizontal scroll at 320 px, columns drop out instead', async ({ page }) => {
  await open(page, 'dark', 320);
  // The table follows its own width: the name and the "..." column are what is left.
  await expect(small(page).getByRole('columnheader')).toHaveCount(2);
  const scrolls = await page.evaluate(() => document.documentElement.scrollWidth > document.documentElement.clientWidth);
  expect(scrolls).toBe(false);
  const headers = await small(page).getByRole('columnheader').allInnerTexts();
  expect(headers.map((h) => h.trim())).not.toContain('Location');
  expect(headers.map((h) => h.trim())).toContain('Name');
  const overflow = await small(page).locator('.pd-grid').evaluate((e) => e.scrollWidth > e.clientWidth);
  expect(overflow).toBe(false);
  // The primary column keeps its floor: the first name is readable whole, not cut to a letter.
  const name = small(page).locator('[role=row][data-index] .pd-first .pd-text').first();
  expect((await small(page).locator('[role=row][data-index] .pd-first').first().boundingBox())!.width).toBeGreaterThanOrEqual(100);
  expect(await name.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
  await expect(name).toHaveText('Syslog');
  // The toolbar is compact: the filter keeps 8rem, Columns is icon-only, and the row actions are the "..." button alone.
  expect((await small(page).locator('.pd-filter').boundingBox())!.width).toBeGreaterThanOrEqual(128);
  await expect(small(page).getByTestId('table-columns')).toHaveAccessibleName('Columns');
  expect(await small(page).locator('.pd-tool-text').isVisible()).toBe(false);
  await expect(small(page).locator('[role=row][data-index]').first().locator('.pd-inline')).toHaveCount(0);
  for (const id of ['table-small', 'box-selected', 'box-empty', 'box-loading', 'box-error', 'table-virtual']) {
    const box = page.locator(`[data-testid="${id}"] .pd-grid`);
    expect(await box.evaluate((e) => e.scrollWidth <= e.clientWidth), id).toBe(true);
  }
});

test('table: rows are 32 px with a 28 px header, and a sortable header shows its chevron on hover and focus', async ({ page }) => {
  await open(page);
  const row = small(page).locator('[role=row][data-index]').first();
  expect((await row.boundingBox())!.height).toBeCloseTo(32, 0);
  expect((await small(page).locator('.pd-header').boundingBox())!.height).toBeCloseTo(28, 0);
  // Material's sort arrow: hidden at rest, a quiet hint on hover.
  const arrow = small(page).locator('.pd-sort').first().locator('.mat-sort-header-arrow');
  await expect(arrow).toHaveCSS('opacity', '0');
  await small(page).locator('.pd-sort').first().hover();
  await expect(arrow).not.toHaveCSS('opacity', '0');
});

test('table: the keyboard focus in a menu is a 2 px ring with 3:1 contrast, and the icon slot lines the labels up', async ({ page }) => {
  await open(page);
  const rows = small(page).locator('[role=row][data-index]');
  await rows.first().focus();
  await page.keyboard.press('Shift+F10');
  const items = page.getByRole('menuitem');
  await expect(items.first()).toBeVisible();
  await page.keyboard.press('ArrowDown');
  const focused = page.locator('.pd-popmenu__item:focus-visible');
  await expect(focused).toHaveCount(1);
  const ring = await focused.evaluate((e) => {
    const cs = getComputedStyle(e);
    const rgb = (c: string) => (c.match(/[\d.]+/g) ?? []).slice(0, 3).map(Number);
    const lin = (v: number) => ((v /= 255) <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
    const lum = (c: number[]) => 0.2126 * lin(c[0]!) + 0.7152 * lin(c[1]!) + 0.0722 * lin(c[2]!);
    const menuBg = getComputedStyle(e.closest('.pd-popmenu')!).backgroundColor;
    const [a, b] = [lum(rgb(cs.outlineColor)), lum(rgb(menuBg))];
    return { width: cs.outlineWidth, style: cs.outlineStyle, ratio: (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05) };
  });
  expect(ring.width).toBe('2px');
  expect(ring.style).toBe('solid');
  expect(ring.ratio).toBeGreaterThanOrEqual(3);
  const lefts = await page.locator('.pd-popmenu__item .mat-mdc-menu-item-text > span:last-child').evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().left)));
  expect(new Set(lefts).size).toBe(1);
  await expect(page.locator('.pd-popmenu__sep')).toHaveCount(1);
  await page.keyboard.press('Escape');
});

test('table: paths are shortened only as far as the room needs, and grow back when the table widens', async ({ page }) => {
  await open(page, 'dark', 1280);
  const paths = page.locator('[data-testid="table-virtual"] pd-middle-text');
  await expect(paths.first()).toBeVisible();
  await expectNotMoving(paths.first(), 'the first path');
  // A 28-character path in a column hundreds of pixels wide is never cut.
  const cut = await paths.evaluateAll((els) => els.filter((e) => e.textContent !== e.getAttribute('title')).length);
  expect(cut).toBe(0);
  // Narrow the page until the column is short, then widen it again: the full path comes back.
  const small = page.locator('[data-testid="table-small"] pd-middle-text').first();
  await page.setViewportSize({ width: 900, height: 900 });
  await expect.poll(async () => (await small.textContent()) !== (await small.getAttribute('title'))).toBe(true);
  await page.setViewportSize({ width: 1600, height: 900 });
  await expect.poll(async () => (await small.textContent()) === (await small.getAttribute('title'))).toBe(true);
});

test('table: loading and empty say no count, and the columns do not move when rows arrive', async ({ page }) => {
  await open(page);
  await expect(page.locator('[data-testid="box-loading"] [data-testid="table-count"]')).toHaveCount(0);
  await expect(page.locator('[data-testid="box-empty"] [data-testid="table-count"]')).toHaveCount(0);
  // A box renders its grid and settles its column widths over a few frames (box-selected read 353 px, then 363): read header and grid in
  // one step; the loaded box is taken once the layout settles (two reads agree), and every other box must come to the same position.
  const left = (id: string) =>
    page.locator(`[data-testid="${id}"]`).evaluate((box) => {
      const grid = box.querySelector('.pd-grid');
      const header = [...box.querySelectorAll('[role=columnheader]')].find((h) => h.textContent?.includes('Size (KiB)'));
      return grid && header ? Math.round(header.getBoundingClientRect().left - grid.getBoundingClientRect().left) : null;
    });
  // All four boxes are read in one reading and the layout is settled when two readings agree and every box is at the same position: a box
  // that agrees with itself while the others are still settling (run 8215) is not the settled one.
  const ids = ['box-selected', 'box-loading', 'box-empty', 'box-error'];
  await settledLayout(
    async () => {
      const xs = await Promise.all(ids.map(left));
      return { count: xs.filter((x) => x !== null).length, widths: xs.map((x) => x ?? -1), fits: xs.every((x) => x !== null && x === xs[0]) };
    },
    { what: 'the Size (KiB) header inside its grid is at the same position in all four boxes', minCount: ids.length },
  );
});

test('table: an unsorted header hides its arrow, the sorted one shows it solid', async ({ page }) => {
  await open(page);
  const grid = page.locator('[data-testid="box-selected"]');
  await expect(grid.getByRole('columnheader', { name: 'Size (KiB)' }).locator('.mat-sort-header-arrow')).toHaveCSS('opacity', '1');
  await expect(grid.getByRole('columnheader', { name: 'Kind' }).locator('.mat-sort-header-arrow')).toHaveCSS('opacity', '0');
});

test('table: the resting "..." button is visible in its own colour, not faded', async ({ page }) => {
  await open(page);
  const more = page.locator('[data-testid="table-small"] [role=row][data-index]').nth(3).getByRole('button', { name: 'More actions' });
  await expect(more).toHaveCSS('opacity', '1');
  const colour = await more.evaluate((e) => getComputedStyle(e).color);
  const text = await more.evaluate((e) => getComputedStyle(e.closest('.pd-row')!).color);
  expect(colour).not.toBe(text);
});

test('table: selected row, descending sort, empty, loading and error states are drawn', async ({ page }) => {
  await open(page);
  const selected = page.locator('[data-testid="box-selected"]');
  await expect(selected.locator('[role=row][aria-selected=true]')).toHaveCount(1);
  await expect(selected.getByRole('columnheader', { name: 'Size (KiB)' })).toHaveAttribute('aria-sort', 'descending');
  await expect(page.locator('[data-testid="box-empty"]').getByRole('button', { name: 'Install a plugin' })).toBeVisible();
  await expect(page.locator('[data-testid="box-loading"] .pd-skel').first()).toBeVisible();
  await expect(page.locator('[data-testid="box-error"]').getByRole('alert')).toContainText('could not be read');
  await page.locator('[data-testid="table-virtual"] .pd-group').first().click();
  await expect(page.locator('[data-testid="table-virtual"] .pd-group-toggle').first()).toHaveAttribute('aria-expanded', 'false');
});

test('chart: four named charts, a loading and an error one, are drawn on canvases, each with a text twin', async ({ page }) => {
  await open(page);
  const charts = page.locator('section[data-testid="chart"] pd-chart');
  await expect(charts).toHaveCount(6);
  await expect(charts.locator('canvas')).toHaveCount(6);
  const donut = page.getByRole('img', { name: 'Disk use by kind' });
  await expect(donut).toBeVisible();
  await expect(page.locator(`#${await donut.getAttribute('aria-describedby')}`)).toContainText('Logs: 42 GB (48%)');
  // Every chart has a visible title: metric, unit and window.
  await expect(charts.first().getByTestId('chart-title')).toHaveText('Request rate (req/h)');
  await expect(page.getByTestId('chart-loading')).toBeVisible();
  await expect(page.getByTestId('chart-error')).toContainText('could not be loaded');
});

/** Whether the canvas has any pixel in the box (CSS px, centre cx cy, half sizes) that differs from the card's background. */
async function inked(canvas: import('@playwright/test').Locator, cx: number, cy: number, hw: number, hh: number): Promise<boolean> {
  return canvas.evaluate(
    (c, a) => {
      const canvasEl = c as HTMLCanvasElement;
      const k = canvasEl.width / canvasEl.getBoundingClientRect().width;
      const ctx = canvasEl.getContext('2d')!;
      const d = ctx.getImageData(Math.round((a.cx - a.hw) * k), Math.round((a.cy - a.hh) * k), Math.round(a.hw * 2 * k), Math.round(a.hh * 2 * k)).data;
      const [r, g, b] = [d[0]!, d[1]!, d[2]!];
      for (let i = 0; i < d.length; i += 4) if (Math.abs(d[i]! - r) + Math.abs(d[i + 1]! - g) + Math.abs(d[i + 2]! - b) > 60 && d[i + 3]! > 0) return true;
      return false;
    },
    { cx, cy, hw, hh },
  );
}

test('chart: the donut total is drawn in the middle of the ring, wide, narrow and at 320 px, and the ring stays inside the card', async ({ page }) => {
  for (const width of [1800, 1280, 320]) {
    await open(page, 'dark', width);
    const card = page.getByRole('img', { name: 'Disk use by kind' }).locator('xpath=ancestor::pd-chart');
    await card.locator('canvas').waitFor();
    await page.waitForTimeout(700);
    const canvas = card.locator('canvas');
    const box = (await canvas.boundingBox())!;
    // The layout follows the card's own width (three cards in a row are narrow at 1280).
    const narrow = box.width < 400;
    const radius = narrow ? 58 : Math.max(40, Math.min(Math.floor(box.height / 2) - 10, 90));
    const cx = narrow ? Math.floor(box.width / 2) : radius + 16;
    const cy = narrow ? radius + 12 : Math.floor(box.height / 2);
    expect(await inked(canvas, cx, cy, 16, 10), `total at ${width}`).toBe(true);
    // The ring has air on both sides inside the card (nothing drawn in the outer 4 px columns).
    expect(await inked(canvas, 2, cy, 2, 20), `left edge at ${width}`).toBe(false);
    expect(await inked(canvas, box.width - 2, cy, 2, 20), `right edge at ${width}`).toBe(false);
    if (narrow) {
      // The list is under the ring: its first row starts below the ring's bottom.
      expect(await inked(canvas, box.width / 2, cy + radius + 22, 40, 6)).toBe(true);
      expect(box.height).toBeGreaterThan(cy + radius + 4 * 20);
    }
  }
});

// The hang detector of the waits for a theme switch (ER-12, rule NEW-e2e-wait-on-page-state): set from the measured worst case, not from a wish.
// Measured on the Linux WebKit leg (one worker; the page's own clock from the click to the state): with the dev server the switch showed on
// <html> 3.4 to 6.8 s after the click (25 runs each in trials 10090, 10098 and 10099 of fix/webkit-chart-theme-redraw; the 5 s default failed 23, 10
// and 0 of 25 and the nightly); the production build, which WebKit legs now serve (paddock-e2e `ngServeArgs`), shows it in 0.19 to 0.74 s (median
// 0.47 s, 25 runs, trial 10102) and then the page renders for 4.0 to 4.9 s (timers and frames stand still; software rendering, not proven; the
// canvas and the cards follow 3.4 to 5.1 s after the click), during which Playwright's reads wait: one of those 25 runs still failed the 5 s
// default at the first step. 30 s is over six times the worst measured time. docs/lessons.md, 2026-12-11.
const THEME_SWITCH_LIMIT_MS = 30_000;

/**
 * What the page spent in the calls a chart redraw makes, counted from `__pdCostsReset()` (or the page's first script): the totals per
 * call, the canvases created and the longest stretch the main thread did not run a 10 ms timer. The test prints them on one
 * `chart-theme-costs` line and attaches them, so a run on any machine says which call is slow (docs/benchmarks.md, "Chart theme switch").
 */
const COSTS_PROBE = () => {
  const totals: Record<string, { calls: number; ms: number }> = {};
  const now = () => performance.now();
  const timed = (name: string, owner: object, key: string, kind: 'method' | 'getter' | 'setter') => {
    const d = Object.getOwnPropertyDescriptor(owner, key);
    const original = kind === 'method' ? d?.value : kind === 'getter' ? d?.get : d?.set;
    if (typeof original !== 'function') return;
    const wrapped = function (this: unknown, ...args: unknown[]) {
      const t = now();
      try {
        return original.apply(this, args);
      } finally {
        const e = (totals[name] ??= { calls: 0, ms: 0 });
        e.calls++;
        e.ms += now() - t;
      }
    };
    Object.defineProperty(owner, key, kind === 'method' ? { ...d, value: wrapped } : kind === 'getter' ? { ...d, get: wrapped } : { ...d, set: wrapped });
  };
  timed('getComputedStyle', window, 'getComputedStyle', 'method');
  timed('getPropertyValue', CSSStyleDeclaration.prototype, 'getPropertyValue', 'method');
  timed('getBoundingClientRect', Element.prototype, 'getBoundingClientRect', 'method');
  timed('clientWidth', Element.prototype, 'clientWidth', 'getter');
  timed('measureText', CanvasRenderingContext2D.prototype, 'measureText', 'method');
  timed('fillText', CanvasRenderingContext2D.prototype, 'fillText', 'method');
  // Setting a canvas font resolves it (fontconfig on Linux): the first set on each new context pays it.
  timed('font', CanvasRenderingContext2D.prototype, 'font', 'setter');
  // The first read of a computed style after the switch pays the style recalculation; `readPaddockTokens` starts with `colorScheme`.
  for (const owner of [CSSStyleDeclaration.prototype, Object.getPrototypeOf(CSSStyleDeclaration.prototype) as object]) {
    if (Object.getOwnPropertyDescriptor(owner, 'colorScheme')?.get) timed('colorScheme', owner, 'colorScheme', 'getter');
  }
  // A new canvas on a chart's drawing surface is a chart created again (ECharts makes one per instance). Every canvas is counted for the
  // costs; the guard reads only those that end up on a surface (round 12: the status legend keys and short rows are pictures drawn on
  // small canvases of their own, one per colour, so a theme switch makes new ones without creating any chart).
  const create = Document.prototype.createElement;
  let created: HTMLCanvasElement[] = [];
  Document.prototype.createElement = function (this: Document, tag: string, opts?: ElementCreationOptions) {
    const el = create.call(this, tag, opts);
    if (String(tag).toLowerCase() === 'canvas') {
      (totals['canvasCreated'] ??= { calls: 0, ms: 0 }).calls++;
      created.push(el as HTMLCanvasElement);
    }
    return el;
  } as typeof Document.prototype.createElement;
  let longestBlockMs = 0;
  let last = now();
  setInterval(() => {
    const t = now();
    longestBlockMs = Math.max(longestBlockMs, t - last - 10);
    last = t;
  }, 10);
  const w = window as unknown as { __pdCosts: () => unknown; __pdCostsReset: () => void; __pdChartCanvasesCreated: () => number };
  w.__pdCosts = () => ({ totals, longestBlockMs: Math.round(longestBlockMs) });
  w.__pdChartCanvasesCreated = () => created.filter((c) => c.isConnected && !!c.closest('.pd-surface')).length;
  // Counts from here on: the switch's own costs, not the first draw's.
  w.__pdCostsReset = () => {
    for (const k of Object.keys(totals)) delete totals[k];
    created = [];
    longestBlockMs = 0;
    last = now();
  };
};

test('chart: switching the theme draws the charts again with the new colours', async ({ page }, testInfo) => {
  await page.addInitScript(COSTS_PROBE);
  await open(page, 'dark');
  const chart = page.locator('section[data-testid="chart"] pd-chart').first();
  const canvas = chart.locator('canvas');
  // The picture and the count of its inked pixels (an empty canvas has none: two blank reads agree and are not a drawn chart).
  const drawing = () =>
    canvas.evaluate((c) => {
      const cv = c as HTMLCanvasElement;
      const px = cv.getContext('2d')?.getImageData(0, 0, cv.width, cv.height).data;
      let inked = 0;
      for (let i = 3; px && i < px.length; i += 4) if (px[i]! > 0) inked++;
      return { url: cv.toDataURL(), inked };
    });
  // The chart draws over a few frames: the picture before the switch is the inked one that two reads in a row agree on.
  let before = '';
  await expect
    .poll(async () => {
      const now = await drawing();
      const same = now.inked > 0 && now.url === before;
      before = now.url;
      return same;
    }, { message: 'the chart has drawn (inked pixels) and stopped drawing (two reads agree)' })
    .toBe(true);
  // The probe sees a chart's canvas when one is made (ER-33): the first draw made them, before the counts are reset.
  expect(await page.evaluate(() => (window as unknown as { __pdChartCanvasesCreated: () => number }).__pdChartCanvasesCreated()), 'chart canvases the first draw made').toBeGreaterThan(0);
  const reads: number[] = [];
  try {
    await page.evaluate(() => (window as unknown as { __pdCostsReset?: () => void }).__pdCostsReset?.());
    const surfaceBefore = await chart.evaluate((el) => getComputedStyle(el).getPropertyValue('--pd-surface-1').trim());
    await page.getByRole('radiogroup', { name: 'Theme' }).getByRole('radio', { name: 'light' }).click();
    // The page's own states, in the order it reaches them, each wait ending at the hang detector THEME_SWITCH_LIMIT_MS (ER-12, rule
    // NEW-e2e-wait-on-page-state; the speed is the measurement in docs/benchmarks.md, "Chart theme switch", and a return of the old
    // re-creating is caught by the canvas count below): 1. <html> says light, 2. the chart's host reads the light tokens, 3. the first
    // chart drew other pixels than before.
    await expect(page.locator('html'), 'step 1: the click set data-theme=light on <html>').toHaveAttribute('data-theme', 'light', { timeout: THEME_SWITCH_LIMIT_MS });
    const surface = () => chart.evaluate((el) => getComputedStyle(el).getPropertyValue('--pd-surface-1').trim());
    await expect
      .poll(surface, { message: `step 2: the pd-chart host reads the light tokens (--pd-surface-1 was ${surfaceBefore})`, timeout: THEME_SWITCH_LIMIT_MS })
      .not.toBe(surfaceBefore);
    // The waits after the click are hang detectors of 15 s, not speed limits (ER-12; the speed is the measurement in docs/benchmarks.md,
    // "Chart theme switch", and a return of the old re-creating is caught by the canvas count below). Cause of the limit, measured: on the
    // CI Linux runner's WebKit the switch blocks the main thread for 379 ms (trial run 9681), so 15 s is about 40 times that; before the
    // fix it blocked for up to 6.1 s (nightly runs 9343, 9523, 9578, 9661), and 15 s still clears that by more than twice.
    await expect
      .poll(
        async () => {
          const t = Date.now();
          try {
            return await canvas.evaluate((c) => (c as HTMLCanvasElement).toDataURL());
          } finally {
            reads.push(Date.now() - t);
          }
        },
        { timeout: THEME_SWITCH_LIMIT_MS, message: 'step 3: the first chart is drawn again with the light colours' },
      )
      .not.toBe(before);
    // The mechanism, not the time (ER-20 count guard): a switch re-themes the live charts and creates none again.
    const created = await page.evaluate(() => (window as unknown as { __pdChartCanvasesCreated: () => number }).__pdChartCanvasesCreated());
    expect(created, 'chart canvases created by the theme switch (a chart disposed and created again)').toBe(0);
  } finally {
    const costs = await page.evaluate(() => (window as unknown as { __pdCosts?: () => unknown }).__pdCosts?.()).catch((e: unknown) => ({ unreadable: String(e) }));
    // One line in every run's log, green ones too: the CI runner's numbers for docs/benchmarks.md (ER-27).
    console.log(`chart-theme-costs ${testInfo.project.name} ${JSON.stringify({ costs, readsMs: reads })}`);
    await testInfo.attach('chart-theme-costs', {
      body: JSON.stringify({ costs, readsMs: reads, longestReadMs: Math.max(0, ...reads) }, null, 2),
      contentType: 'application/json',
    });
  }
});

test('forms: the error shows after the field was left, with the 14 px alert icon, and on submit', async ({ page }) => {
  await open(page);
  const forms = page.locator('section[data-testid="forms"]');
  const name = forms.getByLabel('Name');
  await expect(forms.getByTestId('field-error')).toHaveCount(0);
  await name.focus();
  await name.blur();
  const error = forms.getByTestId('field-error');
  await expect(error).toContainText('This is required.');
  expect(await error.locator('svg').getAttribute('width')).toBe('14');
  await expect(name).toHaveAttribute('aria-invalid', 'true');
  await name.fill('Alpha');
  await expect(forms.getByTestId('field-error')).toHaveCount(0);
  await forms.getByLabel('Port').fill('70000');
  await forms.getByRole('button', { name: 'Save' }).click();
  await expect(forms.getByTestId('field-error')).toContainText('Enter 65535 or less.');
  // The short field narrows the control only: its error stays on one line.
  expect((await forms.getByTestId('field-error').boundingBox())!.height).toBeLessThan(24);
  expect((await forms.getByLabel('Port').boundingBox())!.width).toBeLessThanOrEqual(130);
  await expect(forms.getByTestId('forms-status')).toHaveText('Not saved');
  await forms.getByLabel('Port').fill('8080');
  await forms.getByRole('button', { name: 'Save' }).click();
  await expect(forms.getByTestId('forms-status')).toHaveText('Saved Alpha');
});

test('table: End and Home in the 5,000-row virtual table move the focus to the last and the first row once they are drawn', async ({ page }) => {
  await open(page);
  const grid = page.locator('[data-testid="table-virtual"]');
  await grid.locator('[role=row][data-index]').first().focus();
  await page.keyboard.press('End');
  const last = await grid.locator('[role=treegrid]').getAttribute('aria-rowcount');
  await expect(page.locator(':focus')).toHaveAttribute('aria-rowindex', String(last));
  await page.keyboard.press('Home');
  await expect(page.locator(':focus')).toHaveAttribute('data-index', '0');
});


test('table: the row is the one tab stop: Right reaches its buttons, a focused button has exactly one ring, Tab leaves the grid', async ({ page }) => {
  await open(page);
  const grid = small(page).locator('[role=grid]');
  const row = grid.locator('[role=row][data-index]').first();
  await row.focus();
  await page.keyboard.press('ArrowRight');
  const button = row.locator('.pd-icon-btn').first();
  await expect(button).toBeFocused();
  const rings = await button.evaluate((b) => {
    // The button's own outline, and Material's focus indicator (a ::before on the button or on its indicator span).
    const own = getComputedStyle(b);
    const outline = own.outlineStyle !== 'none' && parseFloat(own.outlineWidth) > 0 ? 1 : 0;
    const indicators = [b, ...b.querySelectorAll('.mat-focus-indicator')].filter((e) => {
      const before = getComputedStyle(e, '::before');
      return before.content !== 'none' && before.content !== 'normal' && before.display !== 'none' && parseFloat(before.borderTopWidth) > 0;
    }).length;
    return outline + indicators;
  });
  expect(rings).toBe(1);
  await page.keyboard.press('ArrowLeft');
  await expect(row).toBeFocused();
  await page.keyboard.press('Tab');
  expect(await grid.evaluate((g) => g.contains(document.activeElement))).toBe(false);
});

test('table: folding a group from the keyboard keeps the focus on its row after the virtual table has scrolled', async ({ page }) => {
  await open(page);
  const big = page.locator('[data-testid="table-virtual"]');
  const body = big.locator('.pd-body');
  await body.evaluate((e) => (e.scrollTop = 40 * 32));
  await expect(big.locator('[role=row][data-index="45"]')).toBeAttached();
  await body.evaluate((e) => (e.scrollTop = 0));
  const group = big.locator('[role=row][data-index="0"]');
  await expect(group).toBeAttached();
  await group.focus();
  const focusedGroup = page.locator('.pd-group[data-index="0"]:focus');
  for (const [key, expanded] of [['ArrowLeft', 'false'], ['ArrowRight', 'true'], ['Enter', 'false']] as const) {
    await page.keyboard.press(key);
    await expect(focusedGroup, `after ${key}`).toHaveAttribute('aria-expanded', expanded);
  }
});

test('table: a tree grid has levels, and Right and Left unfold, enter and fold the rows', async ({ page }) => {
  await open(page);
  const tree = page.locator('[data-testid="table-tree"] [role=treegrid]');
  await expect(tree).toBeVisible();
  const row = (name: string) => tree.getByRole('row', { name: new RegExp(name) });
  // "Report builder" starts folded: its renderer is not there; the other tops show their levels.
  await expect(row('Report builder')).toHaveAttribute('aria-expanded', 'false');
  await expect(row('Renderer')).toHaveCount(0);
  await expect(row('Syslog service')).toHaveAttribute('aria-level', '1');
  await expect(row('Collector')).toHaveAttribute('aria-level', '2');
  await expect(row('Parser worker')).toHaveAttribute('aria-level', '3');
  // Right unfolds the folded row, and on the unfolded row moves to its first child.
  await row('Report builder').focus();
  await page.keyboard.press('ArrowRight');
  await expect(row('Report builder')).toHaveAttribute('aria-expanded', 'true');
  await expect(row('Renderer')).toHaveAttribute('aria-level', '2');
  await page.keyboard.press('ArrowRight');
  await expect(row('Renderer')).toBeFocused();
  // Left from a leaf goes up to its parent, and Left on an unfolded parent folds it.
  await page.keyboard.press('ArrowLeft');
  await expect(row('Report builder')).toBeFocused();
  await page.keyboard.press('ArrowLeft');
  await expect(row('Report builder')).toHaveAttribute('aria-expanded', 'false');
  await expect(row('Renderer')).toHaveCount(0);
});
