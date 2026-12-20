import { afterEach, describe, expect, it, vi } from 'vitest';
import { noFramesMessage, windowHasFrames, type FrameSource } from './frames';

// The controls run on windows of their own (never the shared one) so that killing a window cannot break this suite.
const LIMIT_MS = 150;
/** The part of a jsdom window the controls use (jsdom ships no types; loaded by name at run time so the build does not need them). */
interface TestWindow {
  requestAnimationFrame(cb: () => void): number;
  cancelAnimationFrame(handle: number): void;
  close(): void;
}
interface JsdomLike {
  window: TestWindow;
}
const JSDOM_MODULE = 'jsdom';
const { JSDOM } = (await import(/* @vite-ignore */ JSDOM_MODULE)) as { JSDOM: new (html: string, options: { pretendToBeVisual: boolean }) => JsdomLike };
const windows: JsdomLike[] = [];
function visualWindow(): { dom: JsdomLike; source: FrameSource } {
  const dom = new JSDOM('<!doctype html>', { pretendToBeVisual: true });
  windows.push(dom);
  const w = dom.window;
  return { dom, source: { request: (cb) => w.requestAnimationFrame(() => cb()), cancel: (h) => w.cancelAnimationFrame(h as number) } };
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
    dom.window.requestAnimationFrame(() => undefined);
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
