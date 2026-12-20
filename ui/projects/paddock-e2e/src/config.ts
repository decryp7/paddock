import { defineConfig, devices, type PlaywrightTestConfig, type ReporterDescription } from '@playwright/test';
import { assertChromeForTesting, pinnedChrome } from './browser.ts';
import { assertFreshBuilds, reuseServer, type BuildGuard } from './build-guard.ts';
import { e2ePort, failureContextReporter, isOn } from './env.ts';
import { paddockServers } from './servers.ts';
import { paddockTrace } from './trace.ts';
import { E2E_EXPECT_LIMIT_MS } from './limits.ts';

export { isOn };
export { paddockServers };

/**
 * The Playwright config every Paddock app starts from (plan X39): `export default paddockConfig({ app: 'dyno', portEnv:
 * 'PW_PORT', defaultPort: 4352, serve: (port) => `npx ng serve --port ${port}` })`.
 *
 * - Projects `chromium` and `webkit` (rule 3: a branch runs `--project=chromium`; WebKit runs on the combined result and
 *   in CI), plus `screenshots` only when `SCREENSHOTS` is set, so a plain run never rewrites the documentation images.
 * - The port comes from the environment (one per worktree, rule 2); unset locally it is derived from the worktree, on CI it is required ({@link e2ePort}).
 * - The browser is Playwright's Chromium (Chrome for Testing), or the binary named in `CHROMIUM_TEST_PATH`; the installed
 *   Chrome is refused (rule 7, {@link assertChromeForTesting}).
 * - `retries: 0` (a flake is fixed, not retried, rule 5), traces kept on failure, one worker at a time, `test.only` refused on
 *   CI, and a running server is reused only when `PW_REUSE_SERVER=1` is set (never on CI; a stale one on the port would be tested instead of the build).
 * - Sharding: run `playwright test --shard=i/n` with `PADDOCK_E2E_BLOB=1`; every shard writes a blob report
 *   (`blob-report/`), and the merge job runs `npx playwright merge-reports --reporter list,html blob-report`.
 */
export interface PaddockConfigOptions {
  /** The app's name (the HTML report title and the blob report's name). */
  readonly app: string;
  /** The environment variable that holds the e2e port (default `PW_PORT`). */
  readonly portEnv?: string;
  /** The port when the variable is unset locally (CI requires the variable). */
  readonly defaultPort: number;
  /** The command that serves the app on `port` (`ng serve`, `vite`, ...); omit when the test starts its own server. */
  readonly serve?: (port: number) => string;
  /** How long the server may take to come up (default 180 s). */
  readonly serveTimeoutMs?: number;
  /** The folder of the specs (default `./e2e`). */
  readonly testDir?: string;
  /** Run the specs in WebKit too (default true; Pitcrew-style apps without a Safari target say false). */
  readonly webkit?: boolean;
  /**
   * What the config checks at load, before any server starts: `none` (default: the app builds nothing of ui), `ui` (the generated css) or
   * `ui-dist` (css and `ui/dist`, for an app that maps @decryp7/paddock-ui to it). Anything but `none` needs `uiRoot`; `PW_SKIP_BUILD_GUARD=1` skips it.
   */
  readonly buildGuard?: BuildGuard;
  /** The repo's ui/ folder (for `buildGuard`). */
  readonly uiRoot?: string;
  /** The window size of the specs (default 1280 x 800). */
  readonly viewport?: { readonly width: number; readonly height: number };
  /** A test's time limit (default 60 s). */
  readonly timeoutMs?: number;
  /** Specs that only take screenshots (default {@link SCREENSHOT_SPECS}); the other projects ignore them. */
  readonly screenshotSpecs?: RegExp;
  /** Extra reporters (after `list`). */
  readonly reporters?: readonly ReporterDescription[];
  /** The environment (default `process.env`); tests pass their own. */
  readonly env?: Readonly<Record<string, string | undefined>>;
  /** Merged over the defaults for anything else (`use`, `projects`, `webServer`, ...). */
  readonly extend?: PlaywrightTestConfig;
}

/** The default pattern of screenshot-only specs: `screenshots.spec.ts` and `*.shot.ts`. */
export const SCREENSHOT_SPECS = /(?:screenshots\.spec|\.shot)\.ts$/;

const DEFAULT_VIEWPORT = { width: 1280, height: 800 } as const;
/** The documentation screenshots' window: 1440 x 900 at twice the pixel density. */
export const DOC_SCREEN_VIEWPORT = { width: 1440, height: 900 } as const;

/** The config described at {@link PaddockConfigOptions}. */
export function paddockConfig(options: PaddockConfigOptions): PlaywrightTestConfig {
  if (options.extend?.expect?.timeout !== undefined) {
    throw new Error('The expect limit is set per test-cost class in ui/projects/paddock-e2e/src/limits.ts, not per app: add a class there with its measurement.');
  }
  const env = options.env ?? process.env;
  const guard = options.buildGuard ?? 'none';
  if (guard !== 'none') {
    if (!options.uiRoot) throw new Error(`buildGuard '${guard}' needs uiRoot (the repo's ui/ folder)`);
    assertFreshBuilds(options.uiRoot, guard, env);
  }
  const port = e2ePort(options.portEnv ?? 'PW_PORT', options.defaultPort, env);
  const viewport = options.viewport ?? DEFAULT_VIEWPORT;
  const shots = options.screenshotSpecs ?? SCREENSHOT_SPECS;
  const executablePath = pinnedChrome(env);
  const chromium = { ...devices['Desktop Chrome'], viewport, ...(executablePath ? { launchOptions: { executablePath } } : {}) };
  const reporter: PlaywrightTestConfig['reporter'] = isOn(env['PADDOCK_E2E_BLOB'])
    ? [['blob', { outputDir: 'blob-report', fileName: `${options.app}-${env['PADDOCK_E2E_SHARD'] ?? 'all'}.zip` }], ['list'], failureContextReporter()]
    : [['list'], failureContextReporter(), ...(options.reporters ?? [])];
  const config = defineConfig({
    testDir: options.testDir ?? './e2e',
    // Inside .angular/, which git ignores.
    outputDir: './.angular/playwright-results',
    fullyParallel: false,
    workers: 1,
    forbidOnly: isOn(env['CI']),
    retries: 0,
    reporter,
    timeout: options.timeoutMs ?? 60_000,
    use: { baseURL: `http://localhost:${port}`, viewport, trace: 'retain-on-failure' },
    projects: [
      { name: 'chromium', testIgnore: shots, use: chromium },
      ...(options.webkit === false ? [] : [{ name: 'webkit', testIgnore: shots, use: { ...devices['Desktop Safari'], viewport, trace: paddockTrace('webkit') } }]),
      // Only on request, so a plain `npx playwright test` never rewrites the documentation images.
      ...(isOn(env['SCREENSHOTS'])
        ? [{ name: 'screenshots', testMatch: shots, use: { ...chromium, viewport: DOC_SCREEN_VIEWPORT, deviceScaleFactor: 2 } }]
        : []),
    ],
    ...options.extend,
    // The shared hang-detector limit of every expect (limits.ts); `extend` may add other expect settings, never another timeout.
    expect: { ...options.extend?.expect, timeout: E2E_EXPECT_LIMIT_MS },
    ...mergedServers(
      options.serve
        ? paddockServers([{ command: options.serve(port), url: `http://localhost:${port}`, timeoutMs: options.serveTimeoutMs ?? 180_000, reuseExisting: reuseServer(env) }])
        : {},
      options.extend,
    ),
  });
  return assertChromeForTesting(config, env);
}

/**
 * The preset's global setup and server list together with `extend`'s own: neither side loses its global setup (Playwright takes an
 * array), and a second server list under `metadata.paddockServers` is an error, since one would silently replace the other.
 */
function mergedServers(servers: Pick<PlaywrightTestConfig, 'globalSetup' | 'metadata'>, extend: PlaywrightTestConfig | undefined): Pick<PlaywrightTestConfig, 'globalSetup' | 'metadata'> {
  if (servers.globalSetup === undefined) return {};
  if (extend?.metadata && 'paddockServers' in extend.metadata) throw new Error("paddock-e2e: `extend.metadata.paddockServers` would replace the server list of `serve`; name the servers in one place");
  const theirs = extend?.globalSetup === undefined ? [] : Array.isArray(extend.globalSetup) ? extend.globalSetup : [extend.globalSetup];
  return { globalSetup: [servers.globalSetup as string, ...theirs], metadata: { ...extend?.metadata, ...servers.metadata } };
}
