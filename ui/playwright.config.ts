import { defineConfig, devices } from '@playwright/test';
import { assertChromeForTesting, e2ePort, isOn, ngServeArgs, paddockServers, paddockTrace, resultsReporters, reuseServer, SCREENSHOT_SPECS, uiConfigGuard } from './projects/paddock-e2e/src/index.ts';
import { E2E_EXPECT_LIMIT_MS } from './projects/paddock-e2e/src/limits.ts';
import { SHOT } from './e2e/shot-tag.ts';

/**
 * Browser checks of the reference apps (`npx playwright test`): the gallery (`ng serve gallery`) and the shell demo
 * (`ng serve shell-demo`), and the documentation screenshots (`SCREENSHOTS=1 npx playwright test`, written to
 * docs/screenshots with hashes.json). Ports come from PW_PORT, SHELL_DEMO_PORT and WORKBENCH_DEMO_PORT; unset, they derive from the worktree's path (CI must set them: e2ePort refuses a default there).
 * A running server is reused only with PW_REUSE_SERVER=1; a stale ui/dist or css fails the run (rebuild ui: npm run build -w ui). The
 * browser is Playwright's Chromium (Chrome for Testing), never the installed Chrome (rule 7, @decryp7/paddock-e2e).
 *
 * WebKit (the engine of WKWebView, so what the Paddock apps render in on macOS): `PADDOCK_WEBKIT=1 npx playwright test
 * --project=gallery-webkit --project=shell-demo-webkit --project=workbench-demo-webkit`. These projects exist only when the
 * variable is set, so a plain run (and a branch run, rule 3) stays Chromium; the full gate before a build sets it.
 */
// A reused server does not rebuild the css (the servers below do): then it must be fresh (build-guard.ts).
uiConfigGuard(__dirname);

const PORT = e2ePort('PW_PORT', 4300);
const SHELL_DEMO_PORT = e2ePort('SHELL_DEMO_PORT', 4301);
const WORKBENCH_DEMO_PORT = e2ePort('WORKBENCH_DEMO_PORT', 4302);

// The specs read the same variables, so they reach the derived ports too (workers inherit the environment).
process.env['PW_PORT'] ??= String(PORT);
process.env['SHELL_DEMO_PORT'] ??= String(SHELL_DEMO_PORT);
process.env['WORKBENCH_DEMO_PORT'] ??= String(WORKBENCH_DEMO_PORT);

const webkit = isOn(process.env['PADDOCK_WEBKIT']);
const SHOT_GREP = new RegExp(SHOT);
const GALLERY_SPECS = ['gallery.spec.ts', 'data.spec.ts', 'view.spec.ts', 'material.spec.ts', 'widgets.spec.ts', 'widget-grid.spec.ts', 'grid-header.spec.ts', 'table-virtual-blank.spec.ts', 'sunburst.spec.ts'];
const safari = { ...devices['Desktop Safari'], viewport: { width: 1280, height: 900 }, deviceScaleFactor: 1 };

export default assertChromeForTesting(
  defineConfig({
    testDir: './e2e',
    outputDir: './.angular/playwright-results',
    fullyParallel: false,
    workers: 1,
    // A flake is fixed, not retried (rule 5, ER-12): a retry hides it and runs the test twice on every CI failure.
    retries: 0,
    reporter: [['list'], ...resultsReporters()],
    timeout: 120_000,
    // The shared hang-detector limit of every expect (ui/projects/paddock-e2e/src/limits.ts).
    expect: { timeout: E2E_EXPECT_LIMIT_MS },
    use: {
      ...devices['Desktop Chrome'],
      viewport: { width: 1280, height: 900 },
      deviceScaleFactor: 1,
    },
    projects: [
      // The picture captures (tests tagged @shot, e2e/shot-tag.ts) are left out here and run only by the capture and review projects below.
      { name: 'gallery', testMatch: GALLERY_SPECS, grepInvert: SHOT_GREP, use: { baseURL: `http://localhost:${PORT}` } },
      // Only on request, so a plain `npx playwright test` (CI's) never writes review pictures and no capture is ever a skipped test (C100, ER-33):
      // `SCREENSHOTS=1 MATERIAL_SHOTS=<dir> npx playwright test --project=capture` (each capture names its folder variable and fails without it),
      // `CONTACT_SHEET=1 npx playwright test --project=review` (the contact sheets rewrite docs/review).
      ...(isOn(process.env['SCREENSHOTS'])
        ? [{ name: 'capture', testMatch: GALLERY_SPECS, grep: SHOT_GREP, use: { baseURL: `http://localhost:${PORT}` } }]
        : []),
      ...(isOn(process.env['CONTACT_SHEET'])
        ? [{ name: 'review', testMatch: ['contact-sheet.spec.ts', 'contact-sheet-x21.spec.ts', 'contact-sheet-x50.spec.ts', 'contact-sheet-x3x.spec.ts', 'contact-sheet-x51.spec.ts'] }]
        : []),
      // The documentation screenshots (e2e/screenshots.spec.ts, the kit's captureDocScreens): `SCREENSHOTS=1 npx playwright test --project=screenshots`.
      { name: 'screenshots', testMatch: SCREENSHOT_SPECS, use: { deviceScaleFactor: 2 } },
      { name: 'shell-demo', testMatch: /shell-demo(-[a-z0-9]+)?\.spec\.ts$/, use: { baseURL: `http://localhost:${SHELL_DEMO_PORT}` } },
      { name: 'workbench-demo', testMatch: /workbench-demo(-[a-z]+)?\.spec\.ts$/, use: { baseURL: `http://localhost:${WORKBENCH_DEMO_PORT}` } },
      ...(webkit
        ? [
            { name: 'gallery-webkit', testMatch: ['gallery.spec.ts', 'data.spec.ts', 'view.spec.ts', 'grid-header.spec.ts', 'table-virtual-blank.spec.ts', 'sunburst.spec.ts'], use: { ...safari, trace: paddockTrace('webkit'), baseURL: `http://localhost:${PORT}` } },
            { name: 'shell-demo-webkit', testMatch: /shell-demo(-[a-z0-9]+)?\.spec\.ts$/, use: { ...safari, trace: paddockTrace('webkit'), baseURL: `http://localhost:${SHELL_DEMO_PORT}` } },
            { name: 'workbench-demo-webkit', testMatch: /workbench-demo(-[a-z]+)?\.spec\.ts$/, use: { ...safari, trace: paddockTrace('webkit'), baseURL: `http://localhost:${WORKBENCH_DEMO_PORT}` } },
          ]
        : []),
    ],
    ...paddockServers(
      (
        [
          ['gallery', PORT],
          ['shell-demo', SHELL_DEMO_PORT],
          ['workbench-demo', WORKBENCH_DEMO_PORT],
        ] as const
      ).map(([app, port]) => ({
        // Every run serves the production build without hot reload (paddock-e2e `ngServeArgs`, rule 120).
        command: `npm run build:css && npx ng serve ${app} --port ${port}${ngServeArgs()}`,
        url: `http://localhost:${port}`,
        reuseExisting: reuseServer(),
        // The former Playwright webServer timeout, carried over unchanged (no new limit).
        timeoutMs: 180_000,
      })),
    ),
  }),
);
