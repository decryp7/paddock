// conformance/ci/volume-access.sh: the first step of every macOS job (the job-isolation action's acquire). The Mac runner lost its
// access to the external work volume mid-job ("Operation not permitted", even in the runner's own teardown; rule 54 run 10353, user
// decision 419): macOS privacy control (Removable Volumes), not code. The step reads and writes the work folder, the job temp folder
// and the CI home, and when it cannot it fails at once with one ::error:: naming the cause and the next step. A fake unreadable
// folder stands for the volume; nothing here touches the real runner.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { parseSteps } from '../src/util/workflows.mjs';
import { PADDOCK } from './helpers.mjs';

const SCRIPT = join(PADDOCK, 'conformance', 'ci', 'volume-access.sh');
const ROOT = process.getuid?.() === 0;

function machine(os) {
  const root = mkdtempSync(join(tmpdir(), 'paddock-volume-access-'));
  const bin = join(root, 'bin');
  for (const d of ['bin', 'work', 'tmp', 'home', 'cihome']) mkdirSync(join(root, d));
  writeFileSync(join(bin, 'uname'), `#!/bin/bash\necho ${os}\n`);
  chmodSync(join(bin, 'uname'), 0o755);
  const run = (env = {}) =>
    spawnSync('bash', [SCRIPT], {
      encoding: 'utf8',
      env: {
        PATH: `${bin}:/usr/bin:/bin`,
        HOME: join(root, 'home'),
        GITHUB_WORKSPACE: join(root, 'work'),
        RUNNER_TEMP: join(root, 'tmp'),
        PADDOCK_CI_HOME: join(root, 'cihome'),
        ...env,
      },
    });
  return { root, run };
}

test('macOS: every folder readable and writable passes, prints one line and leaves no probe file behind', () => {
  const m = machine('Darwin');
  const r = m.run();
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /^volume-access: .* ok/m);
  for (const d of ['work', 'tmp', 'cihome']) assert.deepEqual(readdirSync(join(m.root, d)), [], `${d} keeps no probe file`);
});

test('macOS: an unreadable work folder fails at once with one ::error:: line naming the cause and the next step', { skip: ROOT }, () => {
  const m = machine('Darwin');
  chmodSync(join(m.root, 'work'), 0o000);
  try {
    const r = m.run();
    assert.equal(r.status, 1);
    const errors = (r.stdout + r.stderr).split('\n').filter((l) => l.startsWith('::error::'));
    assert.equal(errors.length, 1, `one error line: ${r.stdout}${r.stderr}`);
    assert.match(errors[0], /Removable Volumes access lost for the runner/);
    assert.match(errors[0], /System Settings > Privacy & Security/);
    assert.match(errors[0], /rerun/);
    assert.ok(errors[0].includes(join(m.root, 'work')), 'names the folder');
  } finally {
    chmodSync(join(m.root, 'work'), 0o755);
  }
});

test('macOS: a folder that can be read but not written (the CI home) fails the same way', { skip: ROOT }, () => {
  const m = machine('Darwin');
  chmodSync(join(m.root, 'cihome'), 0o555);
  try {
    const r = m.run();
    assert.equal(r.status, 1);
    assert.match(r.stdout + r.stderr, /::error::.*Removable Volumes access lost.*cihome/);
  } finally {
    chmodSync(join(m.root, 'cihome'), 0o755);
  }
});

test('macOS: a CI home that does not exist yet (first use of the default) is not an error', () => {
  const m = machine('Darwin');
  const r = m.run({ PADDOCK_CI_HOME: join(m.root, 'not-yet') });
  assert.equal(r.status, 0, r.stderr);
  assert.ok(!existsSync(join(m.root, 'not-yet')), 'a check never creates anything (ER-45)');
});

test('other systems: nothing is checked', { skip: ROOT }, () => {
  const m = machine('Linux');
  chmodSync(join(m.root, 'work'), 0o000);
  try {
    const r = m.run();
    assert.equal(r.status, 0, r.stderr);
    assert.match(r.stdout, /not macOS/);
  } finally {
    chmodSync(join(m.root, 'work'), 0o755);
  }
});

test('the job-isolation action runs the check first, on macOS only, before acquire takes a slot', () => {
  const text = readFileSync(join(PADDOCK, '.gitea', 'actions', 'job-isolation', 'action.yml'), 'utf8');
  const steps = parseSteps(text.slice(text.indexOf('steps:')));
  assert.ok(steps.length >= 2, 'the action has the check and the isolation step');
  assert.match(JSON.stringify(steps[0]), /volume-access\.sh/);
  assert.match(text, /runner\.os == 'macOS'/);
  assert.doesNotMatch(JSON.stringify(steps[1]), /volume-access/);
});
