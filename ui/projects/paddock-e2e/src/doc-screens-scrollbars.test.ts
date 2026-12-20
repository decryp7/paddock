import assert from 'node:assert/strict';
import { test } from 'node:test';
import { chromium, type Page } from '@playwright/test';
import { hideScrollbarsBeforeLayout } from './doc-screens.ts';

// A page taller than the window, with a frame of its own that is taller than its box. What the page's own script reads
// (`clientWidth`) is the width the layout was made with, which is what a scrollbar taking 11 css px changes.
const PAGE = `<!doctype html><body style="margin:0"><div style="height:3000px">tall</div>
<iframe id="f" style="width:300px;height:100px" srcdoc="<body style='margin:0'><div style='height:900px'>x</div></body>"></iframe></body>`;

async function widths(page: Page): Promise<{ outer: number; inner: number; frame: number; frameInner: number }> {
  await page.goto(`data:text/html,${encodeURIComponent(PAGE)}`);
  await page.waitForFunction(() => document.getElementById('f') !== null && (document.getElementById('f') as HTMLIFrameElement).contentDocument?.body !== null);
  return page.evaluate(() => {
    const f = (document.getElementById('f') as HTMLIFrameElement).contentWindow!;
    return { outer: window.innerWidth, inner: document.documentElement.clientWidth, frame: f.innerWidth, frameInner: f.document.documentElement.clientWidth };
  });
}

// Classic scrollbars are what the browser draws when the machine's "Show scroll bars" setting says so; Playwright's headless default hides them,
// so the launch keeps them (ignoreDefaultArgs) to make the layout depend on them the way it did on the Mac runner.
test('a page is laid out without a scrollbar width, in its frames too, whatever kind of scrollbar the browser draws', async () => {
  const browser = await chromium.launch({ ignoreDefaultArgs: ['--hide-scrollbars'] });
  try {
    const plain = await browser.newPage({ viewport: { width: 800, height: 600 } });
    const before = await widths(plain);
    // Positive control: the test can see the thing (ER-33): without the fix a classic scrollbar takes width from the page's layout.
    assert.ok(before.inner < before.outer || before.frameInner < before.frame, `the control saw no scrollbar width: ${JSON.stringify(before)}`);
    const fixed = await browser.newPage({ viewport: { width: 800, height: 600 } });
    await hideScrollbarsBeforeLayout(fixed);
    const after = await widths(fixed);
    assert.equal(after.inner, after.outer, JSON.stringify(after));
    assert.equal(after.frameInner, after.frame, JSON.stringify(after));
  } finally {
    await browser.close();
  }
});
