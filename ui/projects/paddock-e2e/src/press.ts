import { expect, type Locator, type Page } from '@playwright/test';

/**
 * Where to press the mouse on an element, once it has stopped moving: waits (on the condition, never a sleep) until the element's
 * box is the same on two animation frames, then checks that the point lies over the element it means to grab
 * (`elementFromPoint(...).closest(within)`), so a press aimed at coordinates read earlier fails with a clear message instead of
 * landing on whatever moved there. `dy` presses that many pixels below the element's top instead of its middle.
 */
export async function stablePressPoint(page: Page, el: Locator, within: string, dy?: number): Promise<{ x: number; y: number }> {
  const settled = (): Promise<string> =>
    el.evaluate(
      (e) =>
        new Promise<string>((done) =>
          requestAnimationFrame(() => {
            const r = e.getBoundingClientRect();
            requestAnimationFrame(() => {
              const s = e.getBoundingClientRect();
              done(r.x === s.x && r.y === s.y && r.width === s.width && r.height === s.height ? `${s.x},${s.y},${s.width},${s.height}` : '');
            });
          }),
        ),
    );
  await expect.poll(settled, { message: 'the element to press keeps still', timeout: 10_000 }).not.toBe('');
  const b = await el.boundingBox();
  if (!b) throw new Error('the element to press has no box');
  const x = b.x + b.width / 2;
  const y = dy === undefined ? b.y + b.height / 2 : b.y + dy;
  const hit = await page.evaluate(({ x, y, within }) => document.elementFromPoint(x, y)?.closest(within) != null, { x, y, within });
  expect(hit, `the pointer at ${x},${y} is not over ${within}: the element moved before the press`).toBe(true);
  return { x, y };
}

/**
 * Presses the mouse on `control`, lets `load` finish while the button is down, then releases: the click a person makes just as a
 * view's data arrives, made on purpose. A browser sends no click when the press and the release land on different elements, so a
 * control that the arriving data moves loses it, and a plain `click()` shows that only when the two happen to meet (Dyno's nightlies
 * 10038 and 11079, Debrief's ADR 0061).
 *
 * `load` must end only when the data is drawn (release a held mock answer, then wait for what it shows). An enabled control must be where it
 * was when `load` ends, or this throws with the distance; the caller then expects the control's action. A control that was disabled at the press
 * may move: the caller expects that nothing happened. Returns whether the control was enabled at the press.
 */
export async function pressAcrossLoad(page: Page, control: Locator, load: () => Promise<void>): Promise<boolean> {
  const enabled = await control.isEnabled();
  const before = await control.boundingBox();
  if (!before) throw new Error('the control to press has no box');
  await page.mouse.move(before.x + before.width / 2, before.y + before.height / 2);
  await page.mouse.down();
  try {
    await load();
    const after = await control.boundingBox();
    const moved = after ? movedBy(before, after) : 'it is gone';
    if (enabled && moved) throw new Error(`the control moved under the pointer while the view loaded (${moved}): a click at that moment is lost`);
  } finally {
    await page.mouse.up();
  }
  return enabled;
}

/** A box's place and size in CSS px. */
interface Box {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

/** How `after` differs from `before`, for a message; empty when they are the same to within half a CSS pixel (sub-pixel text widths). */
export function movedBy(before: Box, after: Box): string {
  return (['x', 'y', 'width', 'height'] as const)
    .map((k) => [k, after[k] - before[k]] as const)
    .filter(([, d]) => Math.abs(d) > 0.5)
    .map(([k, d]) => `${k} ${d > 0 ? '+' : ''}${Math.round(d * 10) / 10} px`)
    .join(', ');
}
