import { FontSetLike, fontsSettled, nextFrame } from './dialog-fit-fonts';

/**
 * A font set that behaves as the paste dialog's did in CI (job 71893 of train bn's full run: fitted at 406 px, then 434): `ready` is
 * resolved and the status "loaded" when the fit first asks, and the font the text area needs starts loading only in the next frame.
 */
function lateFonts() {
  let release: () => void = () => undefined;
  const set: { status: string; ready: Promise<unknown> } = { status: 'loaded', ready: Promise.resolve() };
  let asked = false;
  return {
    set: set as FontSetLike,
    /** What a frame does: the layout it draws asks for the font. */
    frame: async () => {
      if (asked) return; // the one font; later frames ask for nothing more
      asked = true;
      set.status = 'loading';
      set.ready = new Promise<void>((resolve) => (release = resolve));
    },
    /** The font arrives. */
    arrive: () => {
      set.status = 'loaded';
      release();
    },
  };
}

describe('fontsSettled', () => {
  it('waits for a font that only starts loading in the frame after the first measure', async () => {
    const f = lateFonts();
    let settled = false;
    const done = fontsSettled(f.set, f.frame).then(() => (settled = true));
    await vi.waitFor(() => expect(f.set.status).toBe('loading')); // the frame ran and asked for the font; it has not arrived
    for (let i = 0; i < 10; i++) await Promise.resolve(); // every promise that could settle the wait has had its turn
    expect(settled, 'the fit must not run before the font the frame asked for').toBe(false);
    f.arrive();
    await done;
    expect(settled).toBe(true);
  });

  it('is done after one frame when no font loads, and without a font set', async () => {
    const frames: number[] = [];
    const quiet: FontSetLike = { status: 'loaded', ready: Promise.resolve() };
    await fontsSettled(quiet, async () => void frames.push(1));
    expect(frames.length).toBe(1);
    await expect(fontsSettled(undefined, async () => undefined)).resolves.toBeUndefined();
  });

  it('gives up after a bounded number of frames when fonts keep arriving', async () => {
    let frames = 0;
    const set = { status: 'loading', ready: Promise.resolve() as Promise<unknown> };
    const gaveUp: number[] = [];
    await fontsSettled(set, async () => void frames++, (n) => gaveUp.push(n));
    expect(frames).toBeGreaterThan(0);
    expect(frames).toBeLessThanOrEqual(8);
    expect(gaveUp, 'giving up is reported, with the frames waited, so a real hang is visible').toEqual([frames]);
  });

  it('does not report a wait that ended with the fonts in', async () => {
    const f = lateFonts();
    const gaveUp: number[] = [];
    const done = fontsSettled(f.set, f.frame, (n) => gaveUp.push(n));
    await vi.waitFor(() => expect(f.set.status).toBe('loading'));
    f.arrive();
    await done;
    expect(gaveUp).toEqual([]);
  });
});

describe('nextFrame', () => {
  afterEach(() => {
    // Unstub first: a global stubbed under fake timers keeps the fake as its original, so `useRealTimers()` before `unstubAllGlobals()`
    // wrote the fake requestAnimationFrame back for every later spec file of the worker (its frames never ran: run 11095).
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it('follows the drawn frame, not the timer', async () => {
    vi.useFakeTimers();
    let draw: () => void = () => undefined;
    vi.stubGlobal('requestAnimationFrame', (cb: () => void) => void (draw = cb));
    let done = false;
    void nextFrame().then(() => (done = true));
    await vi.advanceTimersByTimeAsync(5000);
    expect(done, 'a slow host that has drawn no frame yet is still waited for').toBe(false);
    draw();
    await vi.advanceTimersByTimeAsync(0);
    expect(done).toBe(true);
  });

  it('is not held for ever by a window that draws no frame', async () => {
    vi.useFakeTimers();
    vi.stubGlobal('requestAnimationFrame', () => 0);
    let done = false;
    void nextFrame().then(() => (done = true));
    await vi.advanceTimersByTimeAsync(10_000);
    expect(done).toBe(true);
  });
});
