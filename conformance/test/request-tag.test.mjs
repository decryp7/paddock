// The tag request (.gitea/workflows/tag.yml, conformance/ci/request-tag.mjs): the checks, and the workflow's structure.
import assert from 'node:assert/strict';
import { chmodSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { test } from 'node:test';
import { canPublish, checkInstaller, checkNotes, checkNotSkipCi, checkVerdict, checkVersion, gateWorkflow, parseTag, releaseWorkflow, runChecks, summary, unpackingSteps } from '../ci/request-tag.mjs';
import { parseYaml } from '../src/util/workflows.mjs';
import { makeTempDir, PADDOCK } from './helpers.mjs';
import { job as jobOf, loadWorkflow, needsOf } from './lib/workflow.mjs';

const SHA = 'a'.repeat(40);
const files = (o) => (p) => o[p] ?? null;
/** An app's contract that names its packages. */
const contract = (...manifests) => JSON.stringify({ workflow: 'dyno.yml', notices: { manifests } });
/** The files of Dyno that a tag needs, at the version `v`: laid out as the real ones are. */
const app = (v) => ({
  'apps/dyno/Cargo.toml': `[workspace]\nmembers = []\n\n[workspace.dependencies]\nversion = "9.9.9"\n\n[workspace.package]\n# One version for all.\nversion = "${v}"\n`,
  'apps/dyno/CHANGELOG.md': `# Changelog\n\n## [Unreleased]\n\n- Later\n\n## [${v}] - 2027-01-31\n\n### Added\n\n- A thing\n\n## [0.0.1] - 2026-01-31\n\n- The first\n`,
  'apps/dyno/paddock.ci.json': contract('app/src-tauri/Cargo.toml', 'crates/dyno-cli/Cargo.toml'),
  'apps/dyno/app/src-tauri/Cargo.toml': '',
  'apps/dyno/app/src-tauri/bundle.toml': '',
  'apps/dyno/crates/dyno-cli/Cargo.toml': '',
});
/** A crates/Cargo.toml as the real one is laid out: the shared version, and another version in a table before and one behind it. */
const SHARED = '[workspace.dependencies]\nversion = "9.9.9"\n\n[workspace.metadata.paddock]\n# Why it is here.\nversion = "0.3.0"\n\n[workspace.package]\nversion = "8.8.8"\n';

test('tag names: <app>-vX.Y.Z and vX.Y.Z, nothing else', () => {
  assert.deepEqual(parseTag('pitcrew-v1.2.3'), { app: 'pitcrew', version: '1.2.3' });
  assert.deepEqual(parseTag('two-words-v0.1.0-rc.1'), { app: 'two-words', version: '0.1.0-rc.1' });
  assert.deepEqual(parseTag('v0.3.0'), { app: null, version: '0.3.0' });
  for (const bad of ['pitcrew-1.2.3', 'pitcrew-v1.2', 'Pitcrew-v1.2.3', 'pitcrew-v1.2.3;rm', 'v1.2.3 ', '-v1.2.3', 'latest']) assert.throws(() => parseTag(bad), /is not/, bad);
});

test('a skip-ci commit is refused, every spelling', () => {
  for (const m of ['x [skip ci]', 'x\n\n[CI SKIP]', 'x [no ci]', 'x [skip actions]']) assert.throws(() => checkNotSkipCi(m, SHA), /skip-ci/, m);
  checkNotSkipCi('fix: skip ci handling in the docs', SHA);
});

test('the version source must say the tag version (the app\'s Cargo.toml, crates/Cargo.toml)', () => {
  assert.equal(checkVersion('dyno', 'dyno-v1.1.0', files(app('1.1.0'))), '1.1.0');
  assert.throws(() => checkVersion('dyno', 'dyno-v1.1.0', files(app('1.0.0'))), /says 1\.1\.0, apps\/dyno\/Cargo\.toml says 1\.0\.0/);
  // The shared crates: one line of crates/Cargo.toml, and no file below ui/ is asked for.
  const shared = 'crates/Cargo.toml';
  assert.equal(checkVersion(null, 'v0.3.0', files({ [shared]: SHARED })), '0.3.0');
  assert.throws(() => checkVersion(null, 'v0.4.0', files({ [shared]: SHARED })), /says 0\.4\.0, crates\/Cargo\.toml says 0\.3\.0/);
  // The real file is laid out so that the line is found.
  assert.throws(() => checkVersion(null, 'v99.0.0', (p) => readFileSync(join(PADDOCK, p), 'utf8')), /crates\/Cargo\.toml says \d+\.\d+\.\d+:/);
  // A version in another table is not this one.
  assert.throws(() => checkVersion(null, 'v0.3.0', files({ [shared]: '[workspace.metadata.paddock]\n\n[workspace.package]\nversion = "0.3.0"\n' })), /says nothing/);
  assert.throws(() => checkVersion('nope', 'nope-v1.0.0', files({})), /no version source/);
  assert.throws(() => checkVersion(null, 'v1.0.0', files({})), /cannot be read/);
});

test('an app\'s tag needs its version in the changelog, with a date and an entry (ADR 0014)', () => {
  const log = 'apps/dyno/CHANGELOG.md';
  const good = app('1.1.0');
  assert.match(checkNotes('dyno', 'dyno-v1.1.0', files(good)), /2027-01-31/);
  for (const [why, text] of [
    ['still under "Unreleased"', good[log].replace('[1.1.0] - 2027-01-31', '[1.0.9] - 2027-01-31')],
    ['no date', good[log].replace(' - 2027-01-31', '')],
    ['no entry of its own', good[log].replace('- A thing\n', '')],
    ['another version that starts the same', good[log].replace('[1.1.0]', '[1.1.0-rc.1]')],
    ['no changelog', undefined],
  ]) assert.throws(() => checkNotes('dyno', 'dyno-v1.1.0', files({ ...good, [log]: text })), /CHANGELOG\.md.*## \[1\.1\.0\] - /, why);
  // A version to try has a part of its own, and the shared packages write their own notes.
  assert.throws(() => checkNotes('dyno', 'dyno-v1.1.0-rc.1', files(good)), /1\.1\.0-rc\.1/);
  assert.match(checkNotes(null, 'v0.3.0', files({})), /need none/);
});

test('the gate workflow is the app\'s own, else ci.yml', () => {
  assert.equal(gateWorkflow('debrief', files({ 'apps/debrief/paddock.ci.json': '{"workflow":"debrief.yml"}' })), 'debrief.yml');
  assert.equal(gateWorkflow('spotter', files({ 'apps/spotter/paddock.ci.json': '{"cargo":"."}' })), 'ci.yml');
  assert.equal(gateWorkflow(null, files({})), 'ci.yml');
});

const res = (status, o = {}) => ({ status, stdout: JSON.stringify(o), stderr: '' });

test('the verdict of ./dev: only exit 0 with a green verdict passes; 5, 6 and silence never do', () => {
  assert.equal(checkVerdict(res(0, { verdict: 'green', run: 7, detail: 'x' })), 7);
  assert.throws(() => checkVerdict(res(5, { verdict: 'red', detail: 'ci.yml on aaaaaaaaaa: red or partial. run 9 failed' })), /run 9 failed.*request the tag/);
  assert.throws(() => checkVerdict(res(6, { verdict: 'not_measured', detail: 'not measured. no run' })), /not measured. no run/);
  // Exit 0 without a green verdict, a crash, a missing tool and unreadable output are all "not measured".
  assert.throws(() => checkVerdict(res(0, {})), /not measured: .*did not answer/);
  assert.throws(() => checkVerdict(res(1, { ok: false, error: 'boom' })), /did not answer \(exit 1: boom\)/);
  assert.throws(() => checkVerdict({ status: null, error: new Error('ENOENT') }), /did not answer \(exit none: ENOENT\)/);
  assert.throws(() => checkVerdict({ status: 0, stdout: 'not json', stderr: '' }), /did not answer/);
});

test('the verdict is read from the last line, so tool chatter before it does not matter', () => {
  const out = `building...\n${JSON.stringify({ verdict: 'green', run: 3 })}\n`;
  assert.equal(checkVerdict({ status: 0, stdout: out, stderr: '' }), 3);
});

/**
 * The checker as tag.yml runs it: the script itself, from the trusted checkout as the working folder, with `--root .`. A stand-in
 * `dev` there answers `ci verdict`; the row "CI is green on exactly this commit" is what it said. Run 8384 (2026-11-20) refused
 * dyno-v1.2.0 because `join('.', 'dev')` is `dev`, which spawnSync looked up on PATH (ENOENT): every unit test above injects the
 * verdict, so the CLI's own call was never run (broken since 3f876f2af, 2026-11-12).
 */
function cliCiRow(devScript) {
  const base = makeTempDir('request-tag-cli-');
  const cwd = join(base, 'root');
  const decoys = join(base, 'path');
  try {
    for (const [dir, script] of [
      [cwd, devScript],
      // A `dev` on PATH that answers red: the check must never reach it (run 8384 looked `dev` up on PATH).
      [decoys, `echo '${JSON.stringify({ verdict: 'red', detail: 'decoy dev on PATH' })}'; exit 5`],
    ]) {
      mkdirSync(dir);
      writeFileSync(join(dir, 'dev'), `#!/bin/sh\n${script}\n`);
      chmodSync(join(dir, 'dev'), 0o755);
    }
    const out = spawnSync(
      process.execPath,
      [join(PADDOCK, 'conformance/ci/request-tag.mjs'), '--tag', 'v1.2.0', '--sha', SHA, '--api', 'http://127.0.0.1:9/api/v1', '--repo', 'o/r', '--root', '.'],
      {
        cwd,
        encoding: 'utf8',
        // The checker's git calls stay in the temp folder: no repository above it is ever read, and no `ls-remote origin` goes out
        // (ER-14, ER-45).
        env: { ...process.env, GITHUB_STEP_SUMMARY: '', GIT_CEILING_DIRECTORIES: base, PATH: `${decoys}:${process.env.PATH}` },
      },
    );
    const row = out.stdout.split('\n').find((l) => l.startsWith('| CI is green on exactly this commit |'));
    assert.ok(row, `the summary has the CI row: ${out.stdout}${out.stderr}`);
    return row;
  } finally {
    rmSync(base, { recursive: true, force: true });
  }
}

test('the CLI with --root . runs the ./dev of that folder, not a dev on PATH (run 8384)', { skip: process.platform === 'win32' && 'a POSIX shell stand-in' }, () => {
  const green = cliCiRow(`echo '${JSON.stringify({ verdict: 'green', run: 8372 })}'`);
  assert.match(green, /\| pass \| ci\.yml full run 8372 \|/);
  assert.doesNotMatch(green, /ENOENT|decoy/);
  // The positive control (ER-33): the same call, the stand-in says not measured, and the row fails with its words.
  const notMeasured = cliCiRow(`echo '${JSON.stringify({ verdict: 'not_measured', detail: 'stand-in: not measured' })}'; exit 6`);
  assert.match(notMeasured, /\| FAIL \| stand-in: not measured; then request the tag \|/);
});

/** A workflow that unpacks nothing. */
const CLEAN = 'jobs:\n  release:\n    steps:\n      - run: node conformance/ci/receive-artifacts.mjs\n';

function world(over = {}) {
  return {
    tag: 'dyno-v1.1.0',
    sha: SHA,
    read: files({ ...app('1.1.0'), '.gitea/workflows/dyno.yml': CLEAN }),
    git: (a) => (a[0] === 'branch' ? '  origin/main\n' : a[0] === 'log' ? 'feat: x\n' : ''),
    verdict: async () => res(0, { verdict: 'green', run: 1 }),
    ...over,
  };
}

test('all checks pass on a good request', async () => {
  const r = await runChecks(world());
  assert.equal(r.length, 10);
  assert.ok(r.every((x) => x.ok), JSON.stringify(r.filter((x) => !x.ok)));
  assert.match(summary('dyno-v1.1.0', SHA, r), /All checks passed/);
});

test('an app tag asks the verdict for that app (docs/ci-active-apps.toml: the run must have planned it); a package tag asks for none', async () => {
  const asked = [];
  const ask = async (wf, sha, app) => (asked.push([wf, app]), res(0, { verdict: 'green', run: 1 }));
  assert.ok((await runChecks(world({ verdict: ask }))).every((x) => x.ok));
  assert.deepEqual(asked, [['dyno.yml', 'dyno']]);
  // Positive control: the reader's refusal of a run that left the app inactive fails the check with its words.
  const refused = await runChecks(world({ verdict: async () => res(5, { verdict: 'red', detail: 'run 5 is green but not dyno\'s: dyno was inactive in it' }) }));
  assert.match(refused.find((x) => !x.ok)?.detail ?? '', /dyno was inactive/);
});

test('a product tag also needs a full green run of its release workflow on that commit (decision 431), and a missing one refuses it', async () => {
  const withRelease = (verdict) =>
    world({ verdict, read: files({ ...app('1.1.0'), '.gitea/workflows/dyno-release.yml': CLEAN }) });
  const asked = [];
  const ok = await runChecks(withRelease(async (wf, sha, app) => (asked.push([wf, app]), res(0, { verdict: 'green', run: 1 }))));
  assert.ok(ok.every((x) => x.ok), JSON.stringify(ok.filter((x) => !x.ok)));
  assert.deepEqual(asked, [['dyno.yml', 'dyno'], ['dyno-release.yml', 'dyno']]);
  // Positive control: green CI but no full run of the release workflow on the commit refuses the tag, by that check's name.
  const refused = await runChecks(withRelease(async (wf) => (wf === 'dyno-release.yml' ? res(5, { verdict: 'red', detail: 'no full run of dyno-release.yml on this commit' }) : res(0, { verdict: 'green', run: 1 }))));
  const bad = refused.filter((x) => !x.ok);
  assert.equal(bad.length, 1);
  assert.match(bad[0].name, /full rule 54 of dyno/);
  assert.match(bad[0].detail, /no full run of dyno-release\.yml/);
});

test('a release whose job unpacks other jobs\' artifacts beside its token is refused, read from the commit being tagged', async () => {
  const ask = (text) => {
    const w = world();
    return runChecks({ ...w, read: (p) => (p === '.gitea/workflows/dyno.yml' ? text : w.read(p)) });
  };
  const bad = (await ask(`${CLEAN}      - uses: ChristopherHX/gitea-download-artifact@${'a'.repeat(40)} # v4\n`)).filter((x) => !x.ok);
  assert.deepEqual(bad.map((x) => x.name), ['the release unpacks no artifact']);
  assert.match(bad[0].detail, /dyno\.yml, job \w+: ChristopherHX\/gitea-download-artifact@.*Missing at this commit: .*tag a commit that has it/);
  assert.ok((await ask(`${CLEAN}# gitea-download-artifact@ in a comment\n`)).every((x) => x.ok));
});

test('the unpacking check follows the workflow an app names and the ones it calls, and refuses what it cannot read', () => {
  const real = (p) => { try { return readFileSync(join(PADDOCK, p), 'utf8'); } catch { return null; } };
  // An app has no release job until its GPUI version (roadmap 1706): Debrief's workflow unpacks nothing, and Dyno's is the first release.
  for (const app of ['debrief', 'dyno']) assert.deepEqual(unpackingSteps(releaseWorkflow(app, real), real), [], app);
  for (const app of ['pitcrew', 'pitwall', 'spotter']) assert.throws(() => unpackingSteps(releaseWorkflow(app, real), real), /is missing/, app);
  assert.deepEqual(unpackingSteps(releaseWorkflow(null, real), real), [], 'publish.yml unpacks no file that another job made');

  const uses = (u) => `jobs:\n  a:\n    steps:\n      - uses: ${u}\n`;
  const get = 'someone/Get-ARTIFACT@v1';
  const at = (o) => (p) => o[p] ?? null;
  const w = '.gitea/workflows/';
  // A second level, a local action, the `.paddock` checkout and a flow map.
  assert.equal(unpackingSteps('a.yml', at({ [`${w}a.yml`]: 'jobs:\n  x:\n    uses: ./.gitea/workflows/b.yml\n', [`${w}b.yml`]: uses('./.paddock/.gitea/actions/c'), '.gitea/actions/c/action.yml': `runs:\n  using: composite\n  steps:\n    - { uses: ${get} }\n` })).length, 1);
  for (const [why, files] of Object.entries({
    'a.yml is missing': {},
    'a.yml > b.yml is missing': { [`${w}a.yml`]: 'jobs:\n  x:\n    uses: ./.gitea/workflows/b.yml\n' },
    'a.yml cannot be read': { [`${w}a.yml`]: 'x: &a\njobs: *a\n' },
    'a.yml has neither jobs': { [`${w}a.yml`]: 'name: a\n' },
    'does not follow': { [`${w}a.yml`]: 'jobs:\n  x:\n    uses: other/repo/.gitea/workflows/b.yml@main\n' },
    'kind node20': { [`${w}a.yml`]: uses('./.gitea/actions/c'), '.gitea/actions/c/action.yml': 'runs:\n  using: node20\n  main: x.js\n' },
    'calls ./tools/x, which': { [`${w}a.yml`]: uses('./tools/x') },
  })) assert.throws(() => unpackingSteps('a.yml', at(files)), (e) => e.message.startsWith('not measured: ') && e.message.includes(why), why);
  // An app with no release workflow at all is named, never read as ci.yml.
  assert.throws(() => unpackingSteps(releaseWorkflow('nope', at({})), at({})), /nope-release\.yml is missing/);
});

test('a shared cache counts only in a job that can publish, also behind an action another job uses too', () => {
  const at = (o) => (p) => o[p] ?? null;
  const w = '.gitea/workflows/';
  const action = { '.gitea/actions/c/action.yml': 'runs:\n  using: composite\n  steps:\n    - uses: actions/cache/restore@v4\n' };
  const job = (id, head, step) => `  ${id}:\n${head}    steps:\n      - uses: ${step}\n`;
  const secret = '    env:\n      T: ${{ secrets.RELEASE_TOKEN }}\n';
  const of = (...jobs) => unpackingSteps('a.yml', at({ ...action, [`${w}a.yml`]: `jobs:\n${jobs.join('')}` }));
  for (const step of ['./.gitea/actions/c', 'actions/cache@v4']) {
    assert.deepEqual(of(job('build', '', step)), [], step);
    const found = of(job('build', '', step), job('release', secret, step));
    assert.equal(found.length, 1, step);
    assert.match(found[0], /the shared cache, in a job that can publish/);
  }
  assert.deepEqual(of(job('release', secret, 'actions/cache/save@v4')), [], 'a save unpacks nothing');
});

test('a job that can publish is the same here and in the Rust check of the workflows', () => {
  const { cases, actions } = JSON.parse(readFileSync(join(PADDOCK, 'conformance', 'test', 'fixtures', 'publishing-jobs.json'), 'utf8'));
  assert.ok(cases.length > 10);
  for (const c of cases) {
    const doc = parseYaml(c.workflow);
    assert.equal(canPublish(doc, doc.jobs.a), c.publishes, c.why);
  }
  for (const { uses, unpacks } of actions) {
    const text = `permissions:\n  contents: write\njobs:\n  a:\n    steps:\n      - uses: ${uses}\n`;
    assert.equal(unpackingSteps('a.yml', () => text).length, unpacks ? 1 : 0, uses);
  }
});

test('P1-3: a commit only on a feature branch is refused; main and release/* are accepted', async () => {
  const on = (b) => world({ git: (a) => (a[0] === 'branch' ? b : a[0] === 'log' ? 'feat: x' : '') });
  for (const b of ['  origin/feature/x\n', '  origin/fix/y\n  origin/mainline\n', '  origin/release\n']) {
    assert.equal((await runChecks(on(b))).find((x) => !x.ok)?.name, 'commit is on origin main or release/*', b);
  }
  for (const b of ['  origin/main\n', '  origin/release/1.2\n  origin/feature/x\n']) assert.ok((await runChecks(on(b))).every((x) => x.ok), b);
});

test('an app without an installer gets no tag, and the one reason is said', async () => {
  // As the apps are until their GPUI version: a version source and a release workflow alone build nothing.
  const { read } = world();
  const r = await runChecks(world({ read: (p) => (p.endsWith('bundle.toml') ? null : read(p)), verdict: async () => assert.fail('nothing more is asked') }));
  const last = r.at(-1);
  assert.deepEqual([last.name, last.ok, r.length], ['the app has an installer', false, 3]);
  assert.match(last.detail, /^Dyno has no installer until its GPUI version; see 1706\. .*apps\/dyno\/app\/src-tauri\/bundle\.toml/);
  // A name that is no app, or a commit that can't be read, is not an app without an installer.
  assert.match((await runChecks(world({ read: () => null }))).at(-1).detail, /^not measured: .*is "dyno" an app/);
  // The real one lies where the check looks.
  const real = (p) => { try { return readFileSync(join(PADDOCK, p), 'utf8'); } catch { return null; } };
  assert.match(checkInstaller('dyno', real), /^apps\/dyno\/app\/(src-tauri\/)?bundle\.toml$/);
  assert.match(checkVersion('dyno', `dyno-v${/^version = "(.*)"/m.exec(real('apps/dyno/Cargo.toml'))[1]}`, real), /^\d+\.\d+\.\d+/);
  // The shared packages have none and need none.
  const packages = await runChecks(world({ tag: 'v0.3.0', read: files({ 'crates/Cargo.toml': SHARED, '.gitea/workflows/publish.yml': CLEAN }) }));
  assert.ok(packages.every((x) => x.ok), JSON.stringify(packages));
});

test('the folder of the installer comes from the contract of the commit that is checked, before and after a folder moves', () => {
  const at = (dir, named = dir, more = {}) => files({ 'apps/dyno/paddock.ci.json': contract(`${named}/Cargo.toml`, 'crates/x/Cargo.toml'), [`apps/dyno/${dir}/Cargo.toml`]: '', 'apps/dyno/crates/x/Cargo.toml': '', ...more });
  for (const dir of ['app/src-tauri', 'app']) {
    const file = `apps/dyno/${dir}/bundle.toml`;
    assert.equal(checkInstaller('dyno', at(dir, dir, { [file]: '' })), file);
    assert.throws(() => checkInstaller('dyno', at(dir)), /^Error: Dyno has no installer until its GPUI version/, dir);
  }
  // A package that isn't where the contract says: nobody looked beside it, so "no installer" would be a guess. Also when another one is there.
  assert.throws(() => checkInstaller('dyno', at('app', 'app/src-tauri', { 'apps/dyno/app/bundle.toml': '' })), /^Error: not known: folder not found at this commit: apps\/dyno\/paddock\.ci\.json names app\/src-tauri\/Cargo\.toml/);
  for (const [why, text] of [['no package', '{"workflow":"dyno.yml"}'], ['an empty list', contract()], ['no list', '{"notices":{"manifests":"app/Cargo.toml"}}'], ['not a path', '{"notices":{"manifests":[1]}}'], ['another app', contract('../pitcrew/Cargo.toml')]]) {
    assert.throws(() => checkInstaller('dyno', files({ 'apps/dyno/paddock.ci.json': text })), /^Error: not known: apps\/dyno\/paddock\.ci\.json names no package/, why);
  }
  assert.throws(() => checkInstaller('dyno', files({ 'apps/dyno/paddock.ci.json': '{' })), /^Error: not measured: apps\/dyno\/paddock\.ci\.json can't be read/);
});

test('each failing check is reported by name, all of them, and the summary says no tag was made', async () => {
  const r = await runChecks(
    world({
      git: (a) => (a[0] === 'branch' ? '' : a[0] === 'log' ? 'x [skip ci]' : 'abc\trefs/tags/dyno-v1.1.0'),
      read: files({ 'apps/dyno/paddock.ci.json': contract('app/Cargo.toml'), 'apps/dyno/app/Cargo.toml': '', 'apps/dyno/app/bundle.toml': '' }),
      verdict: async () => res(6, { verdict: 'not_measured', detail: 'not measured. HTTP 403' }),
    }),
  );
  assert.deepEqual(r.filter((x) => !x.ok).map((x) => x.name), ['commit is on origin main or release/*', 'not a skip-ci commit', 'tag does not exist', 'version matches the tag', 'the changelog has the notes of the release', 'the release unpacks no artifact', 'CI is green on exactly this commit']);
  assert.match(summary('dyno-v1.1.0', SHA, r), /Refused: 7 check\(s\) failed\.\*\* No tag was made/);
});

test('a bad tag or sha stops early with the input failure', async () => {
  assert.equal((await runChecks(world({ tag: 'dyno-1.1.0' }))).filter((x) => !x.ok)[0].name, 'tag name');
  const r = await runChecks(world({ sha: 'abc' }));
  assert.equal(r.filter((x) => !x.ok)[0].name, 'sha format');
  assert.equal(r.length, 2);
});

// ---- the workflow's structure -------------------------------------------------------------------------------------------------
const wf = readFileSync(join(PADDOCK, '.gitea', 'workflows', 'tag.yml'), 'utf8');
const code = wf.split('\n').filter((l) => !l.trim().startsWith('#')).join('\n');
/** The text of one job (`  check:` up to the next job). */
const job = (id) => {
  const m = new RegExp(`^  ${id}:\\n([\\s\\S]*?)(?=^  [a-z]+:\\n|(?![\\s\\S]))`, 'm').exec(code);
  assert.ok(m, `job ${id}`);
  return m[1];
};
const check = job('check');
const push = job('push');
const runBlocks = (text) => {
  const lines = text.split('\n');
  const out = [];
  lines.forEach((l, i) => {
    if (!/^\s+run: \|\s*$/.test(l)) return;
    const base = l.length - l.trimStart().length;
    for (let j = i + 1; j < lines.length && (lines[j].trim() === '' || lines[j].length - lines[j].trimStart().length > base); j++) out.push(lines[j]);
  });
  return out.join('\n');
};

test('tag.yml: manual only, with the two inputs, validated before anything runs', () => {
  assert.match(code, /^on:\n  workflow_dispatch:\n    inputs:\n      tag:[\s\S]*?\n      sha:/m);
  assert.doesNotMatch(/^on:\n([\s\S]*?)^permissions:/m.exec(code)[1], /^\s{2}(push|pull_request|schedule):/m);
  assert.match(check, /\^\[a-z0-9\]\+\(-\[a-z0-9\]\+\)\*-v\[0-9\]\+/);
  assert.match(check, /\^\[0-9a-f\]\{40\}\$/);
  assert.ok(check.indexOf('name: Inputs') < check.indexOf('actions/checkout'), 'inputs are checked before the checkout');
});

test('tag.yml: inputs reach scripts only through env, never spliced into run text', () => {
  const runs = runBlocks(code);
  assert.ok(runs.split('\n').length > 20, 'run blocks were found');
  assert.doesNotMatch(runs, /\$\{\{\s*inputs\./);
  assert.doesNotMatch(runs, /\$\{\{\s*secrets\./);
});

test('P1-1: the check job names actions: read (unnamed scopes are None on Gitea 28)', () => {
  assert.match(check, /permissions:\n      contents: read\n      actions: read\n/);
  assert.doesNotMatch(push, /actions: read/);
  assert.match(push, /permissions:\n      contents: read\n/);
  assert.doesNotMatch(code, /write-all|: write/);
  assert.match(code, /^permissions:\n  contents: read\n/m);
});

test('P1-2: both jobs run only from main, the checker comes from main in its own folder, the tagged tree is never checked out', () => {
  for (const j of [check, push]) assert.match(j, /^    if: github\.ref == 'refs\/heads\/main'$/m);
  assert.match(check, /uses: actions\/checkout@[0-9a-f]{40}( # v[0-9.]+)?\n        with:\n          ref: main\n          path: trusted\n/);
  assert.equal((code.match(/actions\/checkout/g) ?? []).length, 1, 'one checkout, of main');
  assert.doesNotMatch(code, /ref: \$\{\{\s*inputs\.sha/);
  assert.doesNotMatch(push, /actions\/checkout/);
  assert.match(check, /node conformance\/ci\/request-tag\.mjs/);
  assert.equal((check.match(/working-directory: trusted/g) ?? []).length, 2, 'checks and gates run in the trusted folder');
  // the tagged commit is data: an archive extracted to a separate folder, and --root points there; nothing is run from it
  assert.match(check, /git [^\n]*archive "\$SHA" \| tar -x -C "\$target"/);
  assert.match(check, /\.\/dev gates ratchet --root "\$target"/);
  assert.match(check, /\.\/dev check ipc-endpoints --root "\$target"/);
  // A `v*` tag: the versions are checked before the bot's job, which needs this one, makes the tag that can never be moved.
  assert.match(check, /\.\/dev packages publish --root "\$target" --versions/);
  // What the tag releases is asked for known holes, at GitHub as the tag's run does, and red when it finds one or couldn't ask.
  assert.match(check, /\.\/dev audit nightly --root "\$target" --only crates --enforce\n/);
  assert.match(check, /\.\/dev audit nightly --root "\$target" --only "apps\/\$\{TAG%%-v\[0-9\]\*\}" --enforce\n/);
  assert.doesNotMatch(code, /PADDOCK_ADVISORY_DB_URL/);
  assert.doesNotMatch(runBlocks(check), /\bcd "?\$target|working-directory: \$|npm |cargo /);
});

test('P1-2: the push job has no checkout, needs check, fetches the sha, hooks off on every git command, token off argv', () => {
  assert.deepEqual(needsOf(jobOf(loadWorkflow('tag.yml'), 'push')), ['check']);
  const r = runBlocks(push);
  assert.match(r, /git init -q "\$dir"/);
  assert.match(r, /fetch -q --no-tags "\$url" "\$SHA"/);
  const gits = r.split('\n').filter((l) => /(^|[\s=])git\s(?!init)/.test(l) && !/^\s*#/.test(l) && !/echo/.test(l));
  assert.ok(gits.length >= 3, 'fetch, tag, push');
  for (const l of gits) assert.match(l, /core\.hooksPath=\/dev\/null/, l);
  assert.match(r, /git -c core\.hooksPath=\/dev\/null -c user\.name=release-bot [^\n]*tag -a "\$TAG" "\$SHA"/);
  assert.match(r, /push "\$url" "refs\/tags\/\$TAG"/);
  assert.match(r, /export GIT_ASKPASS=/);
  // the token is never an argument: it appears only in the mask line, the empty test and the env assignment for askpass
  for (const l of r.split('\n').filter((x) => /RELEASE_BOT_TOKEN|JOB_TOKEN/.test(x))) {
    assert.match(l, /add-mask|::error::tag: the secret|-z "\$RELEASE_BOT_TOKEN"|GIT_AUTH_PASS="\$(RELEASE_BOT|JOB)_TOKEN" git/, l);
  }
  assert.doesNotMatch(r, /extraheader|https?:\/\/[^"\s]*@|base64/);
  assert.doesNotMatch(r, /set -x/);
});

test('tag.yml: the bot token is in the push job only, masked before use', () => {
  assert.equal((code.match(/secrets\.RELEASE_BOT_TOKEN/g) ?? []).length, 1);
  assert.doesNotMatch(check, /RELEASE_BOT_TOKEN/);
  const r = runBlocks(push);
  assert.ok(r.indexOf('::add-mask::$RELEASE_BOT_TOKEN') >= 0);
  assert.ok(r.indexOf('::add-mask::$RELEASE_BOT_TOKEN') < r.indexOf('GIT_AUTH_PASS="$RELEASE_BOT_TOKEN"'));
});

test('tag.yml: a Linux runner, no skip-ci text, tag-keyed concurrency without cancelling', () => {
  assert.equal((code.match(/runs-on: ubuntu-latest/g) ?? []).length, 2);
  assert.doesNotMatch(wf, /\[(skip ci|ci skip|no ci|skip actions)\]/i);
  assert.match(code, /group: tag-\$\{\{ inputs\.tag \}\}\n\s+cancel-in-progress: false/);
});

test('P2: the app/shared split is a regex on the tag (^v[0-9]), not startsWith', () => {
  assert.doesNotMatch(code, /startsWith\(inputs\.tag/);
  assert.match(runBlocks(check), /if \[\[ "\$TAG" =~ \^v\[0-9\] \]\]; then/);
});

test('docs: tag.yml, releasing.md and AGENTS.md say plainly it is a guard rail, not a security boundary', () => {
  for (const [name, text] of [['tag.yml', wf], ['releasing.md', readFileSync(join(PADDOCK, 'docs', 'blocks', 'releasing.md'), 'utf8')], ['AGENTS.md', readFileSync(join(PADDOCK, 'AGENTS.md'), 'utf8')]]) {
    assert.match(text.replace(/\s+/g, ' '), /guard rail against mistakes, not a security boundary/i, name);
  }
  assert.match(wf, /TOCTOU/);
  assert.doesNotMatch(wf + readFileSync(join(PADDOCK, 'docs', 'blocks', 'releasing.md'), 'utf8'), /\.\/dev release tag/);
});
