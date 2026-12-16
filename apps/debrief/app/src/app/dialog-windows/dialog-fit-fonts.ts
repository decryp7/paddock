/** What the fit reads of `document.fonts`. */
export interface FontSetLike {
  readonly status: string;
  readonly ready: Promise<unknown>;
}

/**
 * Frames the wait follows before it gives up: a font can ask for another (a fallback chain, a second unicode-range file), so one
 * frame is not always the end, but a page whose fonts never stop arriving must still get its fit. The limit bounds the wait; it
 * is not a time.
 */
const MAX_FRAMES = 5;

/**
 * Resolves when the fonts the content uses are in. `document.fonts.ready` alone is not the event: it is already resolved when the
 * first measure asks, and a font the text layout needs (the paste dialog's text area, whose 14 rows grew by 28 px) is requested only
 * when a frame draws that layout, so the fit ran at 406 px and again at 434 (job 71893 of train bn's full run). Each round waits for
 * `ready`, lets one frame draw, and is done when no font is loading after it.
 */
export async function fontsSettled(fonts: FontSetLike | undefined, nextFrame: () => Promise<void>, onGaveUp?: (frames: number) => void): Promise<void> {
  if (!fonts) return;
  for (let frame = 0; frame < MAX_FRAMES; frame++) {
    await fonts.ready;
    await nextFrame();
    if (fonts.status !== 'loading') return;
  }
  // The fit goes ahead with a font still loading: the window may be fitted again when it arrives. Say so (ER-27).
  onGaveUp?.(MAX_FRAMES);
}

/** The next drawn frame. A window that draws none (hidden) is not held up for ever: the timer is a hang detector, not the wait. */
export function nextFrame(): Promise<void> {
  return new Promise((resolve) => {
    let done = false;
    const finish = () => {
      if (done) return;
      done = true;
      resolve();
    };
    if (typeof requestAnimationFrame === 'function') requestAnimationFrame(() => finish());
    setTimeout(finish, HIDDEN_FRAME_FALLBACK_MS);
  });
}

/** Measured: a frame came 1.0 s after the load at a 4x CPU slow-down and 2.2 s at 8x (this file's probe, 2026-12-15); only a window that draws no frame waits the whole limit. */
const HIDDEN_FRAME_FALLBACK_MS = 10_000;
