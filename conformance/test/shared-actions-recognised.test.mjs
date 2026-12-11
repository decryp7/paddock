// An app that uses Paddock's shared actions (plan X10) satisfies the checks that used to look for the copied scripts.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { findingsOf, makeApp, messages } from './helpers.mjs';

const wf = (step) => `jobs:\n  b:\n    steps:\n      - ${step}\n`;
const W = '.gitea/workflows/build.yml';

test('C15: the install-test-browser action sets the require variable itself', async () => {
  const files = { 'app/playwright.config.ts': 'export default {};\n' };
  assert.match(messages(await findingsOf('C15', makeApp({ ...files, [W]: wf('uses: actions/checkout@v4') }))), /REQUIRE_TEST_BROWSER/);
  assert.doesNotMatch(messages(await findingsOf('C15', makeApp({ ...files, [W]: wf('uses: decryp7/paddock/.gitea/actions/install-test-browser@v0.3.0') }))), /REQUIRE_TEST_BROWSER/);
});
