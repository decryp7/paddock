import { defineConfig, devices } from '@playwright/test';
import { assertChromeForTesting } from '../../src/browser.ts';
import { resultsReporters } from '../../src/env.ts';

/** The inner run of `../failure-context.spec.ts`: one planted failure in the outer project's engine, with the reporters every config gets. */
export default assertChromeForTesting(
  defineConfig({
    testDir: '.',
    testMatch: 'planted.ts',
    outputDir: process.env['PLANTED_OUT'],
    retries: 1,
    reporter: [['list'], ...resultsReporters({})],
    projects: [{ name: 'planted', use: devices[process.env['PLANTED_ENGINE'] === 'webkit' ? 'Desktop Safari' : 'Desktop Chrome'] }],
  }),
);
