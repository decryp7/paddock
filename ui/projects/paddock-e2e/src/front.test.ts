import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { Page } from '@playwright/test';
import { bringWebkitToFront } from './front.ts';

const stub = () => {
  const calls: string[] = [];
  return { calls, page: { bringToFront: async () => void calls.push('front') } as unknown as Page };
};

test('a WebKit page is brought to the front, so the window is not left occluded', async () => {
  const { calls, page } = stub();
  await bringWebkitToFront(page, 'webkit');
  assert.deepEqual(calls, ['front']);
});

test('another engine is left alone', async () => {
  for (const engine of ['chromium', 'firefox']) {
    const { calls, page } = stub();
    await bringWebkitToFront(page, engine);
    assert.deepEqual(calls, [], engine);
  }
});
