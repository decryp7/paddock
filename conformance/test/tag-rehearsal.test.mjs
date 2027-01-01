// The tag rehearsal (user, 2026-11-20): a tag's release path run by hand without a tag, a release or a publish. Its workflow went with the
// installers (roadmap 1706); what is left is the answer to "is this a tag" and the checks before a tag, which the next release path needs.
// Two release-path failures showed only on a real tag (run 8384: a bare `dev` spawn; run 8395: Dyno's macOS helper unsigned in the key-stripped hook).
// Every control here is paired with its positive control: the check is shown to go red when the thing it watches is removed.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { isRehearsal, isTagRun } from '../src/util/is-tag-run.mjs';
import { runChecks, summary } from '../ci/request-tag.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
const REHEARSE = { PADDOCK_TAG_REHEARSAL: '1', GITHUB_ACTIONS: 'true', GITHUB_REF: 'refs/heads/main' };
const IS_TAG_RUN = join(HERE, '..', 'src', 'util', 'is-tag-run.mjs');

// ---- is-tag-run: the one definition ----
test('rehearsal: PADDOCK_TAG_REHEARSAL=1 on a branch answers "tag"; 0 and empty change nothing', () => {
  assert.equal(isTagRun(REHEARSE), true);
  assert.equal(isRehearsal(REHEARSE), true);
  assert.equal(isTagRun({ ...REHEARSE, PADDOCK_TAG_REHEARSAL: '0' }), false);
  assert.equal(isTagRun({ ...REHEARSE, PADDOCK_TAG_REHEARSAL: '' }), false);
  assert.equal(isTagRun({ GITHUB_REF: 'refs/heads/main' }), false, 'positive control: without the switch a branch is not a tag');
});

test('rehearsal with a real tag fails closed, in every way a tag shows (ref, either ref type); so does a bad value', () => {
  for (const env of [{ GITHUB_REF: 'refs/tags/dyno-v1.0.0' }, { GITEA_REF: 'refs/tags/dyno-v1.0.0' }, { GITHUB_REF_TYPE: 'tag' }, { GITEA_REF_TYPE: 'tag' }]) {
    assert.throws(() => isTagRun({ PADDOCK_TAG_REHEARSAL: '1', ...env }), /never runs on a tag/);
    const r = spawnSync(process.execPath, [IS_TAG_RUN], { env: { PADDOCK_TAG_REHEARSAL: '1', ...env }, encoding: 'utf8' });
    assert.equal(r.status, 4, JSON.stringify(env));
    assert.match(r.stdout + r.stderr, /::error::is-tag-run:/);
  }
  for (const v of ['true', 'yes', '2', ' 1']) assert.throws(() => isTagRun({ PADDOCK_TAG_REHEARSAL: v }), /is not 1, 0 or empty/);
  assert.equal(spawnSync(process.execPath, [IS_TAG_RUN], { env: { PADDOCK_TAG_REHEARSAL: 'true' }, encoding: 'utf8' }).status, 4);
  // positive controls: the same tag without the switch is a tag (exit 0), the switch on a branch is a tag (exit 0)
  assert.equal(spawnSync(process.execPath, [IS_TAG_RUN], { env: { GITHUB_REF: 'refs/tags/dyno-v1.0.0' }, encoding: 'utf8' }).status, 0);
  assert.equal(spawnSync(process.execPath, [IS_TAG_RUN], { env: REHEARSE, encoding: 'utf8' }).status, 0);
});

// ---- request-tag.mjs --dry-run ----
const SHA = 'a'.repeat(40);
const files = (o) => (p) => o[p] ?? null;
const green = async () => ({ status: 0, stdout: JSON.stringify({ verdict: 'green', run: 7 }) });
const gitOn = (tagExists) => (args) => (args[0] === 'branch' ? '  origin/main\n' : args[0] === 'ls-remote' ? (tagExists ? `${SHA}\trefs/tags/dyno-v1.2.0\n` : '') : 'a commit message');
const base = { tag: 'dyno-v1.2.0', sha: SHA, read: files({ 'apps/dyno/paddock.ci.json': '{"notices":{"manifests":["app/Cargo.toml"]}}', 'apps/dyno/app/Cargo.toml': '', 'apps/dyno/app/bundle.toml': '', 'apps/dyno/Cargo.toml': '[workspace.package]\nversion = "1.2.0"\n', 'apps/dyno/CHANGELOG.md': '## [1.2.0] - 2026-11-21\n\n- A thing\n', '.gitea/workflows/dyno-release.yml': 'jobs:\n  release:\n    steps:\n      - run: true\n' }), verdict: green };

test('tag checks in dry-run mode: the same checks; only "tag does not exist" is a named exception, and a red verdict is still red', async () => {
  const dry = await runChecks({ ...base, git: gitOn(true), dryRun: true });
  assert.deepEqual(dry.filter((r) => !r.ok), [], JSON.stringify(dry));
  assert.match(dry.find((r) => r.name === 'tag does not exist').detail, /skipped \(dry run/);
  // positive controls: a real request for an existing tag is refused, and the dry run still goes red on every other check
  assert.equal((await runChecks({ ...base, git: gitOn(true) })).filter((r) => !r.ok)[0].name, 'tag does not exist');
  const red = await runChecks({ ...base, git: gitOn(true), dryRun: true, verdict: async () => ({ status: 5, stdout: JSON.stringify({ verdict: 'red', detail: 'run 9 is red' }) }) });
  assert.deepEqual(red.filter((r) => !r.ok).map((r) => r.name), ['CI is green on exactly this commit', 'full rule 54 of dyno on exactly this commit']);
  const wrongVersion = await runChecks({ ...base, tag: 'dyno-v9.9.9', git: gitOn(false), dryRun: true });
  assert.ok(wrongVersion.some((r) => r.name === 'version matches the tag' && !r.ok));
  assert.match(summary('dyno-v1.2.0', SHA, dry, true), /Tag rehearsal \(dry run, no tag is made\)/);
});
