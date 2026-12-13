// The register of the repository's test time limits (docs/test-time-limits.json), read through its JSON (user decision 392, ER-12, ER-42).
// A node:test that makes a step hang on purpose takes its limit from a class here, never from a number of its own;
// ui/projects/paddock-e2e/src/limits.test.ts fails on a literal `*TIMEOUT*` value in a conformance test.
import { readFileSync } from 'node:fs';

/** One class of the register: `ms`, what it applies to and the measurement it rests on. */
export function testLimitClass(name) {
  const register = JSON.parse(readFileSync(new URL('../../docs/test-time-limits.json', import.meta.url), 'utf8'));
  const c = register.classes[name];
  if (!c) throw new Error(`docs/test-time-limits.json has no class ${name}`);
  return c;
}
