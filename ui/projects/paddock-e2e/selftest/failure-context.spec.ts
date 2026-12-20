import { spawnSync } from 'node:child_process';
import { join } from 'node:path';
import { expect, test } from '@playwright/test';

// The positive control of the failure context (ER-33) on a real page in this project's engine: a first try that fails must leave its page
// snapshot, console error, page error and failed request in the run's output, though the retry passes. Without any of them this goes red.
test('a failed first try leaves its page and its browser errors in the output', ({ browserName }, info) => {
  const root = join(__dirname, '../../../..');
  const run = spawnSync(process.execPath, [join(root, 'node_modules/@playwright/test/cli.js'), 'test', '-c', join(__dirname, 'failure-context/playwright.config.ts')], {
    encoding: 'utf8',
    env: { ...process.env, PLANTED_ENGINE: browserName, PLANTED_OUT: info.outputPath('planted'), FORCE_COLOR: '0' },
  });
  const out = `${run.stdout}${run.stderr}`;
  expect(out).toContain('1 flaky');
  expect(out).toMatch(/^\[failure context\] \[planted\] planted\.ts:\d+ planted \(attempt 1, failed\)$/m);
  expect(out).toMatch(/^ {2}\| .*checkbox "Planted box" \[checked\]/m);
  expect(out).toMatch(/^ {2}\| \+\d+ ms console error: planted console error$/m);
  expect(out).toMatch(/^ {2}\| \+\d+ ms page error: .*planted page error/m);
  expect(out).toMatch(/^ {2}\| \+\d+ ms failed request: \(HTTP 404\) GET http:\/\/planted\.test\/missing$/m);
  expect(out).toMatch(/^ {2}\| .*textbox "Planted password": \(value removed\)$/m);
  // The control of the next line: the row's name is there, built from the field in it.
  expect(out).toMatch(/^ {2}\| .*row "Planted token \(value removed\)"/m);
  expect(out).not.toContain('planted-secret');
  expect(out).not.toContain('(attempt 2');
});
