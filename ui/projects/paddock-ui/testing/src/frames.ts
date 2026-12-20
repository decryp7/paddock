/**
 * The window-frames check: after each spec file, one real animation frame must still come.
 *
 * The Angular builder runs Vitest with `isolate: false`, so spec files share one jsdom window per worker. jsdom runs its 16 ms frame
 * interval from a count of outstanding frames, and a window can end up without frames for every later file: a first frame requested
 * while only `setInterval` was faked never fires, so the count never returns to 0 (jsdom/lib/jsdom/browser/Window.js, the 0 to 1
 * step), or a spec closes the shared window (`window.close()`). A later spec that waits for a real frame then times out, and the
 * wrong spec is blamed (debrief.yml run 11095). This check does not care how the window lost its frames: it asks for one frame and
 * names the file after which none came.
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
    const handle = source.request(() => {
      clearTimeout(timeout);
      resolve(true);
    });
    timeout = setTimeout(() => {
      source.cancel(handle);
      resolve(false);
    }, limitMs);
  });
}

/** The runner's own hook limit, as the worker was configured with it; `undefined` when this runner does not show it. */
function hookLimit(): number | undefined {
  const worker = (globalThis as unknown as { __vitest_worker__?: { config?: { hookTimeout?: number } } }).__vitest_worker__;
  const limit = worker?.config?.hookTimeout;
  return typeof limit === 'number' && limit > 0 ? limit : undefined;
}

interface Globals {
  afterAll?: (fn: (context: object, suite?: { file?: { name?: string }; name?: string }) => Promise<void>, timeout?: number) => void;
  vi?: { useRealTimers(): void };
}

/** Set once a file was blamed: every later file of the worker would fail the same way, and only the first is the culprit. */
const BLAMED = Symbol.for('@decryp7/paddock-ui/testing:frames-blamed');

/** The message for a file after which no frame came. */
export function noFramesMessage(file: string): string {
  return (
    `${file} left the window without animation frames: no requestAnimationFrame ran after it, and none will in this worker. ` +
    'Look for a frame requested while only setInterval was faked and never run or cancelled (fake requestAnimationFrame with it, or cancel the frame), or a window.close() on the shared window.'
  );
}

/**
 * Installs the check for the files of the worker: call it from `test-setup.ts`. It runs after the file's last test, with real timers
 * restored, asks the global `requestAnimationFrame` for one frame and waits for it at most the runner's own hook limit (read from the
 * worker's config; no value of its own); the first file after which none comes fails with `noFramesMessage`. A window without `requestAnimationFrame` has nothing to lose.
 */
export function installFrameCheck(): void {
  const g = globalThis as unknown as Globals & Record<string | symbol, unknown>;
  const limit = hookLimit();
  // Vitest 5 hands a hook its context first (it must be destructured) and the suite second.
  // eslint-disable-next-line no-empty-pattern -- an empty pattern asks for no fixtures; Vitest refuses any other first parameter
  g.afterAll?.(async ({}, suite) => {
    g.vi?.useRealTimers();
    if (typeof globalThis.requestAnimationFrame !== 'function' || g[BLAMED] === true) return;
    // Without a readable limit the wait has none of its own: the runner's hook limit then ends the hook (with its own message).
    const alive = await windowHasFrames(
      { request: (cb) => globalThis.requestAnimationFrame(() => cb()), cancel: (h) => globalThis.cancelAnimationFrame(h as number) },
      limit ?? 2 ** 31 - 1,
    );
    if (!alive) {
      g[BLAMED] = true;
      throw new Error(noFramesMessage(suite?.file?.name ?? suite?.name ?? 'a spec file'));
    }
    // The hook may run to twice the runner's limit, so that the wait ends at the limit and this message, not the runner's, is the failure.
  }, limit === undefined ? undefined : limit * 2);
}
