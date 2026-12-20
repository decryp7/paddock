/**
 * The window-frames check: after each spec file, one real animation frame must still come.
 *
 * The Angular builder runs Vitest with `isolate: false`, so spec files share one jsdom window per worker, and a window can lose its
 * frames for every later file. The one found (debrief.yml run 11095): a timer global stubbed under fake timers and unstubbed after
 * `vi.useRealTimers()`. The stub's saved original is the fake, so unstubbing writes the fake back once its clock is gone, and no
 * `requestAnimationFrame` of any later file runs (a 1 s `vi.waitFor` for a real frame then times out in the wrong file). Two more
 * routes are known and not seen in a spec: jsdom starts its 16 ms frame interval when its count of outstanding frames goes from 0
 * to 1 (jsdom/lib/jsdom/browser/Window.js), so a first frame requested while only `setInterval` is faked never fires and the count
 * never returns to 0; and `window.close()` on the shared window. The check does not care about the route: it asks for one frame and
 * names the file after which none came.
 *
 * It runs in an `afterAll` of the setup file. A file's own `afterAll` that throws skips it for that file, so register it before the
 * setup's other `afterAll` hooks (they run in reverse order).
 */

/** What the check asks for a frame (the global `requestAnimationFrame`, or another window's in the control tests). */
export interface FrameSource {
  request(callback: () => void): unknown;
  cancel(handle: unknown): void;
}

/** Whether `source` runs a requested frame within `limitMs`. A frame that did not come is taken back, so the probe holds no count. */
export function windowHasFrames(source: FrameSource, limitMs: number): Promise<boolean> {
  return new Promise((resolve) => {
    let timeout: ReturnType<typeof setTimeout> | undefined;
    let ran = false;
    const handle = source.request(() => {
      ran = true;
      clearTimeout(timeout);
      resolve(true);
    });
    // A source that runs the frame inside `request` has answered already: no timer is started for it.
    if (ran) return;
    timeout = setTimeout(() => {
      source.cancel(handle);
      resolve(false);
    }, limitMs);
  });
}

/** What the installed hook uses; the globals of the runner by default, injected by the control tests. */
export interface FrameCheckEnvironment {
  /** Registers a hook that runs after the last test of a file; `timeout` is the hook's own limit. */
  readonly afterAll: ((fn: (context: object, suite?: { file?: { name?: string }; name?: string }) => Promise<void>, timeout?: number) => void) | undefined;
  readonly vi: { unstubAllGlobals(): unknown; useRealTimers(): unknown } | undefined;
  /** The runner's own hook limit in ms; `undefined` when this runner does not show it. */
  readonly hookLimit: number | undefined;
  /** The frames of the window, or `undefined` for a window that has none (nothing to lose). */
  readonly frames: FrameSource | undefined;
  /** Set once a file was blamed: every later file of the worker would fail the same way, and only the first is the culprit. */
  readonly state: { blamed: boolean };
}

const SHARED_STATE = Symbol.for('@decryp7/paddock-ui/testing:frames-state');

function runnerEnvironment(): FrameCheckEnvironment {
  const g = globalThis as unknown as Record<string | symbol, unknown> & {
    afterAll?: FrameCheckEnvironment['afterAll'];
    vi?: FrameCheckEnvironment['vi'];
    __vitest_worker__?: { config?: { hookTimeout?: number } };
  };
  const limit = g.__vitest_worker__?.config?.hookTimeout;
  const state = (g[SHARED_STATE] ??= { blamed: false }) as { blamed: boolean };
  return {
    afterAll: g.afterAll,
    vi: g.vi,
    hookLimit: typeof limit === 'number' && limit > 0 ? limit : undefined,
    frames:
      typeof globalThis.requestAnimationFrame === 'function'
        ? { request: (cb) => globalThis.requestAnimationFrame(() => cb()), cancel: (h) => globalThis.cancelAnimationFrame(h as number) }
        : undefined,
    state,
  };
}

/** The message for a file after which no frame came. */
export function noFramesMessage(file: string): string {
  return (
    `${file} left the window without animation frames: no requestAnimationFrame ran after it, and none will in this worker. ` +
    'Look for a timer global (requestAnimationFrame, setTimeout) stubbed under fake timers and unstubbed after vi.useRealTimers() ' +
    '(call vi.unstubAllGlobals() first), a frame requested while only setInterval was faked and never run or cancelled, or a window.close() on the shared window.'
  );
}

/**
 * Installs the check for the files of the worker (`installTestKit` does it; call this directly only for a setup without the kit).
 * After the file's last test the hook puts back what the file stubbed (`vi.unstubAllGlobals()` first, then real timers: so a file
 * that never undoes its stub is judged like the next one, not passed and blamed on its successor), asks the window for one frame and
 * waits for it at most the runner's own hook limit (no value of its own); the first file after which none comes fails with
 * `noFramesMessage`. A window without `requestAnimationFrame` has nothing to lose. Throws when the runner has no `afterAll`: a check
 * that cannot run must not look like one that passed.
 */
export function installFrameCheck(env: FrameCheckEnvironment = runnerEnvironment()): void {
  if (!env.afterAll) throw new Error('installFrameCheck needs the runner’s afterAll (Vitest globals): the frame check cannot run without it.');
  const { vi, frames, hookLimit, state } = env;
  // Vitest 5 hands a hook its context first (it must be destructured) and the suite second.
  // eslint-disable-next-line no-empty-pattern -- an empty pattern asks for no fixtures; Vitest refuses any other first parameter
  env.afterAll(async ({}, suite) => {
    vi?.unstubAllGlobals();
    vi?.useRealTimers();
    if (!frames || state.blamed) return;
    // Without a readable limit the wait has none of its own: the runner's hook limit then ends the hook (with its own message).
    const alive = await windowHasFrames(frames, hookLimit ?? 2 ** 31 - 1);
    if (!alive) {
      state.blamed = true;
      throw new Error(noFramesMessage(suite?.file?.name ?? suite?.name ?? 'a spec file'));
    }
    // The hook may run to twice the runner's limit, so that the wait ends at the limit and this message, not the runner's, is the failure.
  }, hookLimit === undefined ? undefined : hookLimit * 2);
}
