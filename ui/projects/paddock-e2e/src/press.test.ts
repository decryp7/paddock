import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { Locator, Page } from '@playwright/test';
import { movedBy, pressAcrossLoad } from './press.ts';

const at = (x: number, y: number) => ({ x, y, width: 28, height: 28 });

/** A page and a control that moves from `from` to `to` when `load` runs; `log` is the order of what happened. */
function fake(enabled: boolean, from: ReturnType<typeof at>, to: ReturnType<typeof at> | null) {
  const log: string[] = [];
  let box: ReturnType<typeof at> | null = from;
  const mouse = { move: async (x: number, y: number) => void log.push(`move ${x},${y}`), down: async () => void log.push('down'), up: async () => void log.push('up') };
  const control = { isEnabled: async () => enabled, boundingBox: async () => box } as unknown as Locator;
  const load = async () => {
    log.push('load');
    box = to;
  };
  return { log, run: () => pressAcrossLoad({ mouse } as unknown as Page, control, load) };
}

test('the load runs between the press and the release, on the middle of the control', async () => {
  const f = fake(true, at(10, 20), at(10, 20));
  assert.equal(await f.run(), true);
  assert.deepEqual(f.log, ['move 24,34', 'down', 'load', 'up']);
});

test('an enabled control that the load moves, or removes, fails with the distance, and the button is released', async () => {
  const moved = fake(true, at(1082.3, 243), at(1082.3, 551.1));
  await assert.rejects(moved.run(), /moved under the pointer while the view loaded \(y \+308\.1 px\)/);
  assert.equal(moved.log.at(-1), 'up');
  await assert.rejects(fake(true, at(1, 1), null).run(), /it is gone/);
});

test('a control that was disabled at the press may move, and says it was not enabled', async () => {
  assert.equal(await fake(false, at(10, 20), at(10, 300)).run(), false);
});

test('a sub-pixel difference is no move', () => {
  assert.equal(movedBy(at(10, 20), at(10.4, 20)), '');
  assert.equal(movedBy(at(10, 20), { ...at(3, 20), width: 35 }), 'x -7 px, width +7 px');
});
