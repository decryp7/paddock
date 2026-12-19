// The one shared vitest limit for every Angular unit-test target (decision 392, ER-12). Each app's `vitest-base.config.mts`
// (angular.json "runnerConfig") builds its config with `paddockVitest()`, so no target keeps vitest's 5 s default or a value of its own;
// `ui/test/limits/vitest-limits.spec.ts` fails when a target stops using it.
//
// A limit here is a hang detector, never a speed limit: it is set per test-cost class from measured times with a wide margin, and no
// test asserts elapsed time. A class and its value change only with a new measurement written beside it and in docs/benchmarks.md
// ("hang-detector limits").
import { readFileSync } from 'node:fs';
import { defineConfig, mergeConfig, type ViteUserConfig } from 'vitest/config';

/** One class of docs/test-time-limits.json, the register of every test time limit (read as JSON). */
export interface LimitClass {
  ms: number;
  applies: string;
  measured: string;
  basis: string;
}

/** The register: a new limit takes a class there, with its measurement. */
export function limitRegister(): Record<string, LimitClass> {
  const file = new URL('../docs/test-time-limits.json', import.meta.url);
  return JSON.parse(readFileSync(file, 'utf8')).classes;
}

/**
 * Class `unit-spec`: a jsdom component, store or service spec, mock backend, no process and no network.
 *
 * Measured (docs/benchmarks.md, 2026-12-12, "hang-detector limits"; CI run 10210 on the Linux runner, one run of every app's vitest job):
 * the slowest single test is 0.6 s (spotter), 1.5 s (pitwall, dyno) and 1.8 s (pitcrew) with coverage off, and 1.7 s (dyno) and 4.9 s
 * (pitwall, a settings-page test that mounts the whole page) in the coverage pass; the median test is 0.2 to 0.4 s. On a busy runner (run
 * 10207: dyno and pitwall specs 5.05 to 5.83 s against 0.3 to 0.8 s alone) the default 5 s killed five healthy tests. 30 s is six times
 * the slowest measured test and five times the slowest of the loaded run; a real hang still ends in half a minute.
 */
export const UNIT_SPEC_LIMIT_MS: number = limitRegister()['unit-spec']!.ms;

/** The shared test settings; an app adds its own (for example `restoreMocks`) through `extra`, which cannot change a limit. */
export function paddockVitest(extra: NonNullable<ViteUserConfig['test']> = {}): ViteUserConfig {
  const { testTimeout, hookTimeout, ...rest } = extra;
  if (testTimeout !== undefined || hookTimeout !== undefined) {
    throw new Error('A limit is set per test-cost class in ui/vitest-preset.mts, not per app: add a class there with its measurement.');
  }
  return mergeConfig(defineConfig({ test: { testTimeout: UNIT_SPEC_LIMIT_MS, hookTimeout: UNIT_SPEC_LIMIT_MS } }), { test: rest });
}
