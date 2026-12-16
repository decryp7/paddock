// The one Playwright expect limit of every Paddock e2e config (user decision 392, ER-12). A limit is a hang detector, never a speed
// limit: it is set from measured times with a wide margin, no test asserts elapsed time, and a new value changes only with a new
// measurement written here, in docs/test-time-limits.json (class `e2e-expect`) and in docs/benchmarks.md ("hang-detector limits").

/**
 * What an `expect(...)` (auto-retrying: `toHaveText`, `toBeVisible`, `expect.poll`) waits before it fails.
 *
 * Measured (docs/benchmarks.md, 2026-12-13, "hang-detector limits of the Playwright expect"; CI run 10269, Debrief's end-to-end shards
 * on the Linux runner): Playwright's default of 5 s ended a healthy wait once, `context-actions.e2e.ts:33` (`expect.poll` of the event
 * total after a drop step, 40420 against 40418, FLAKY, passed on the retry); the whole of that test took 12.3 s (Chromium) and 16.5 s
 * (WebKit) in the passing runs, and the slowest whole test of the four shards took 50.6 s. 15 s is three times the default that was too
 * short and as long as the dialog waits already in this package (`dialog-fits.ts`); a real hang still ends in 15 s, and the test's own
 * 60 s limit holds three such waits.
 */
export const E2E_EXPECT_LIMIT_MS = 15_000;
