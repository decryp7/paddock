import { afterEach, describe, expect, it, vi } from 'vitest';
import { installFrameCheck, noFramesMessage, windowHasFrames, type FrameCheckEnvironment, type FrameSource } from './frames';

// The controls run on windows of their own (never the shared one) so that killing a window cannot break this suite.
const LIMIT_MS = 150;
/** The part of a jsdom window the controls use (jsdom ships no types; loaded by name at run time so the build does not need them). */
interface TestWindow {
  readonly requestAnimationFrame: (cb: () => void) => number;
  readonly cancelAnimationFrame: (handle: number) => void;
  close(): void;
}
interface JsdomLike {
  window: TestWindow;
}
const JSDOM_MODULE = 'jsdom';
const { JSDOM } = (await import(/* @vite-ignore */ JSDOM_MODULE)) as { JSDOM: new (html: string, options: { pretendToBeVisual: boolean }) => JsdomLike };
/** One frame asked of a control window (a probe of its liveness, not a wait on frame turns). */
const askFrame = (w: TestWindow, cb: () => void): number => w.requestAnimationFrame.call(w, cb);
const windows: JsdomLike[] = [];
function visualWindow(): { dom: JsdomLike; source: FrameSource } {
  const dom = new JSDOM('<!doctype html>', { pretendToBeVisual: true });
  windows.push(dom);
  const w = dom.window;
  return { dom, source: { request: (cb) => askFrame(w, () => cb()), cancel: (h) => w.cancelAnimationFrame(h as number) } };
}

describe('windowHasFrames (controls on separate jsdom windows)', () => {
  afterEach(() => {
    vi.useRealTimers();
    for (const dom of windows.splice(0)) dom.window.close();
  });

  it('sees a frame come in a healthy window', async () => {
    expect(await windowHasFrames(visualWindow().source, LIMIT_MS)).toBe(true);
  });

  it('sees no frame in a window whose first frame was requested while only setInterval was faked (the check can see this route)', async () => {
    const { dom, source } = visualWindow();
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] });
    askFrame(dom.window, () => undefined);
    vi.useRealTimers();
    expect(await windowHasFrames(source, LIMIT_MS)).toBe(false);
  });

  it('sees no frame in a window that was closed (the check can see this route)', async () => {
    const { dom, source } = visualWindow();
    dom.window.close();
    expect(await windowHasFrames(source, LIMIT_MS)).toBe(false);
  });

  it('takes a missed probe back, and names the file in its message', async () => {
    const cancelled: unknown[] = [];
    expect(await windowHasFrames({ request: () => 7, cancel: (h) => void cancelled.push(h) }, 20)).toBe(false);
    expect(cancelled).toEqual([7]);
    expect(noFramesMessage('src/app/x.spec.ts')).toContain('src/app/x.spec.ts left the window without animation frames');
  });
});

describe('the stub order that left the window without frames (run 11095)', () => {
  const realFrame = globalThis.requestAnimationFrame;
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.useRealTimers();
    globalThis.requestAnimationFrame = realFrame;
  });

  it('control: real timers before unstubbing writes the fake frame function back', () => {
    vi.useFakeTimers();
    vi.stubGlobal('requestAnimationFrame', () => 0);
    vi.useRealTimers();
    vi.unstubAllGlobals();
    expect(globalThis.requestAnimationFrame).not.toBe(realFrame);
  });

  it('unstubbing before real timers puts the real frame function back', () => {
    vi.useFakeTimers();
    vi.stubGlobal('requestAnimationFrame', () => 0);
    vi.unstubAllGlobals();
    vi.useRealTimers();
    expect(globalThis.requestAnimationFrame).toBe(realFrame);
  });
});

describe('installFrameCheck (the hook, with an injected afterAll)', () => {
  type Hook = (context: object, suite?: { file?: { name?: string }; name?: string }) => Promise<void>;
  function setup(options: { alive: boolean; hookLimit?: number | undefined; frames?: boolean }) {
    const calls: string[] = [];
    const registered: { fn: Hook; timeout: number | undefined }[] = [];
    const limits: number[] = [];
    const env: FrameCheckEnvironment = {
      afterAll: (fn, timeout) => void registered.push({ fn, timeout }),
      vi: { unstubAllGlobals: () => void calls.push('unstub'), useRealTimers: () => void calls.push('real timers') },
      hookLimit: options.hookLimit,
      frames:
        options.frames === false
          ? undefined
          : {
              request: (cb) => {
                calls.push('frame requested');
                if (options.alive) cb();
                return 5;
              },
              cancel: (h) => void calls.push(`cancel ${String(h)}`),
            },
      state: { blamed: false },
    };
    installFrameCheck(env);
    return { calls, registered, limits, env };
  }

  it('unstubs before it puts real timers back, then asks for the frame', async () => {
    const { calls, registered } = setup({ alive: true, hookLimit: 50 });
    await registered[0]!.fn({}, { file: { name: 'a.spec.ts' } });
    expect(calls).toEqual(['unstub', 'real timers', 'frame requested']);
  });

  it('gives the hook twice the runner’s limit and waits for the frame at that limit (the limit comes from the runner)', async () => {
    const { registered } = setup({ alive: true, hookLimit: 50 });
    expect(registered).toHaveLength(1);
    expect(registered[0]!.timeout).toBe(100);
    expect(setup({ alive: true, hookLimit: undefined }).registered[0]!.timeout).toBeUndefined();
  });

  it('fails the first file after which no frame came, naming it, takes the probe back, and blames no later file', async () => {
    const { calls, registered } = setup({ alive: false, hookLimit: 20 });
    const hook = registered[0]!.fn;
    await expect(hook({}, { file: { name: 'src/app/leaky.spec.ts' } })).rejects.toThrow(/src\/app\/leaky\.spec\.ts left the window without animation frames/);
    expect(calls).toContain('cancel 5');
    calls.length = 0;
    await expect(hook({}, { file: { name: 'src/app/next.spec.ts' } })).resolves.toBeUndefined();
    expect(calls).toEqual(['unstub', 'real timers']);
  });

  it('has nothing to lose in a window without frames, and throws when the runner has no afterAll', async () => {
    const { calls, registered } = setup({ alive: false, hookLimit: 20, frames: false });
    await expect(registered[0]!.fn({}, undefined)).resolves.toBeUndefined();
    expect(calls).toEqual(['unstub', 'real timers']);
    const env = setup({ alive: true }).env;
    expect(() => installFrameCheck({ ...env, afterAll: undefined })).toThrow(/needs the runner/);
  });
});
