#!/usr/bin/env node
// The checks of .gitea/workflows/tag.yml, before the release bot makes a tag (rules 9 and 54, ER-15, ER-16, ER-31 (c), ER-33).
// A tag is requested for a commit; nothing is pushed here. Each failed check is one `::error::request-tag:` line with the cause
// and the next step, and the exit code is 1. A check that could not look (API unreadable, no run listed) is a failure, never a pass.
//
//   node request-tag.mjs --tag pitcrew-v1.2.3 --sha <40 hex> [--root <trusted checkout>] --api https://host/api/v1 --repo owner/name
//
// "Is there a full green run of the gate workflow on this commit?" is not decided here: the check runs `./dev ci verdict`
// (tools/paddock-dev/src/ci_runs/verdict.rs), the one reader of the Actions runs for that answer. The ./dev of the trusted
// checkout is used, so no code of the tagged tree runs. Its exit code is 0 full green, 5 red or only partial runs, 6 not measured.
//
// This script runs from the DISPATCH ref's checkout (main). The tree being tagged is only read as data (`git show <sha>:path`), never run.
// A guard rail against mistakes, not a security boundary: any repo writer can dispatch from their own ref.
// The token for the Actions API is read from GITEA_TOKEN by ./dev (the job's own read token; the bot's token is used only by the push job).
import { appendFileSync, readFileSync } from 'node:fs';
import { execFileSync, spawnSync } from 'node:child_process';
import { resolve } from 'node:path';
import { isMain } from '../src/util/is-main.mjs';
import { parseYaml } from '../src/util/workflows.mjs';

export const TAG_RE = /^(?:([a-z0-9]+(?:-[a-z0-9]+)*)-)?v(\d+\.\d+\.\d+(?:-[0-9A-Za-z.]+)?)$/;
export const SHA_RE = /^[0-9a-f]{40}$/;
const SKIP_CI = /\[(?:skip ci|ci skip|no ci|skip actions|actions skip)\]/i;

/** `{ app, version }` of a tag (`app` is null for a `v*` tag of the shared packages), or throws. */
export function parseTag(tag) {
  const m = TAG_RE.exec(tag);
  if (!m) throw new Error(`the tag "${tag}" is not <app>-vX.Y.Z or vX.Y.Z; request a tag like dyno-v1.2.0`);
  return { app: m[1] ?? null, version: m[2] };
}

/** Throws when the commit message would make CI skip the tag run (ER-16). */
export function checkNotSkipCi(message, sha) {
  if (SKIP_CI.test(message)) throw new Error(`commit ${sha.slice(0, 10)} carries a skip-ci marker, so no CI run built it or will build the tag; tag a commit CI has built`);
}

/** The version of the tag, or throws when the version source, `where`, says another one: a release's name must not lie. */
function sameVersion(tag, have, where) {
  const want = parseTag(tag).version;
  if (have !== want) throw new Error(`the tag ${tag} says ${want}, ${where} says ${have ?? 'nothing'}: bump the version first, then request the tag`);
  return want;
}

/** Throws unless the single version source of the app, or of the shared crates (`app` null), says the tag's version. `read(path)` returns the file's text or null. */
export function checkVersion(app, tag, read) {
  if (!app) {
    // `./dev packages publish` reads the same line through cargo metadata.
    const shared = 'crates/Cargo.toml';
    const text = read(shared);
    if (text == null) throw new Error(`${shared} is missing at this commit, so the version of ${tag} cannot be read`);
    return sameVersion(tag, /^\[workspace\.metadata\.paddock\][^[]*?^version\s*=\s*"([^"]+)"/m.exec(text)?.[1], shared);
  }
  // `./dev bundle make` gives the packages the version of the same line.
  const own = `apps/${app}/Cargo.toml`;
  const text = read(own);
  if (text == null) throw new Error(`no version source for "${app}" (${own} is missing); is "${app}" an app of this repository?`);
  return sameVersion(tag, /^\[workspace\.package\][^[]*?^version\s*=\s*"([^"]+)"/m.exec(text)?.[1], own);
}

/**
 * Throws unless the app's CHANGELOG.md has a part about exactly the tag's version, with a date and an entry: it is the text of the release's page
 * (ADR 0014, amendment of 31 December 2026). `paddock_updater::release::notes` reads the same part when the release is made, which is
 * too late to write one: the tag is there by then and never moves.
 */
export function checkNotes(app, tag, read) {
  if (!app) return 'the shared packages need none';
  const { version } = parseTag(tag);
  const file = `apps/${app}/CHANGELOG.md`;
  const next = `Give it a heading like "## [${version}] - 2027-01-31" with at least one entry below, land it, then request the tag`;
  const part = read(file)?.split(/^## /m).slice(1).find((p) => p.startsWith(`[${version}]`));
  if (part == null) throw new Error(`${file} has no part about ${version}, and it would be the text of the release's page. ${next}`);
  const date = /^\S+ - (\d{4}-\d{2}-\d{2})\s*$/.exec(part.split('\n')[0])?.[1];
  if (!date || !/^- \S/m.test(part)) throw new Error(`the part about ${version} in ${file} has no ${date ? 'entry' : 'date'}. ${next}`);
  return `${file}, ${date}`;
}

/**
 * Throws when an app has no installer to release: no `bundle.toml`, which describes it, lies beside one of its packages at the commit. Where
 * the packages are says the contract of that commit, because their folders can move. "No installer" is said only when every package that
 * the contract names was there to look beside.
 */
export function checkInstaller(app, read) {
  if (!app) return 'the shared packages need none';
  const contract = `apps/${app}/paddock.ci.json`;
  const text = read(contract);
  if (text == null) throw new Error(`not measured: ${contract} can't be read at this commit; is "${app}" an app of this repository, and is the commit on origin?`);
  let packages;
  try {
    packages = JSON.parse(text).notices?.manifests;
  } catch (e) {
    throw new Error(`not measured: ${contract} can't be read at this commit: ${e.message}. Repair it, land it, then tag that commit`);
  }
  const next = `So whether ${app} has an installer is not known. Name its packages in \`notices.manifests\`, land it, then tag that commit`;
  const own = (p) => typeof p === 'string' && /^([\w.-]+\/)*Cargo\.toml$/.test(p) && !p.split('/').includes('..');
  if (!Array.isArray(packages) || !packages.length || !packages.every(own)) throw new Error(`not known: ${contract} names no package of the app at this commit. ${next}`);
  const missing = packages.filter((p) => read(`apps/${app}/${p}`) == null);
  if (missing.length) throw new Error(`not known: folder not found at this commit: ${contract} names ${missing.join(', ')}. ${next}`);
  const places = packages.map((p) => `apps/${app}/${p.replace(/Cargo\.toml$/, 'bundle.toml')}`);
  const found = places.filter((p) => read(p) != null);
  if (found.length) return found.join(', ');
  throw new Error(`${app[0].toUpperCase()}${app.slice(1)} has no installer until its GPUI version; see 1706. (None of ${places.join(', ')}, which would describe the installer, is in this commit.) Tag it when its GPUI version has landed`);
}

/** The workflow that gates an app: `workflow` of its paddock.ci.json, else ci.yml (a leg of ci.yml; also the shared packages). */
export function gateWorkflow(app, read) {
  // Lenient, not parseContract: `read` answers from another commit, the one to tag, and an older one holds a key twice.
  const text = app && read(`apps/${app}/paddock.ci.json`);
  return (text && JSON.parse(text).workflow) || 'ci.yml';
}

/** The workflow a tag starts: `publish.yml` for a `v*` tag, else `<app>-release.yml`, else the app's own workflow (Debrief's is debrief.yml). */
export function releaseWorkflow(app, read) {
  if (!app) return 'publish.yml';
  const own = `${app}-release.yml`;
  const gate = gateWorkflow(app, read);
  // ci.yml releases nothing: an app with neither file is named as missing by the reader below.
  return read(`.gitea/workflows/${own}`) || gate === 'ci.yml' ? own : gate;
}

const CANNOT_PUBLISH = JSON.parse(readFileSync(new URL('./cannot-publish.json', import.meta.url), 'utf8')).secrets;

/**
 * Whether a job can write or publish: it names a write permission or a secret that is not in cannot-publish.json, in its own text or in the
 * workflow's `env`. The same definition as can_publish in tools/paddock-dev/tests/it/write_jobs.rs; both are held to
 * conformance/test/fixtures/publishing-jobs.json.
 */
export function canPublish(doc, job) {
  const names = (part) => {
    const text = JSON.stringify(part ?? null);
    const whole = [...text.matchAll(/\$\{\{(.*?)\}\}/g)].some((m) => /(?<![\w.-])secrets(?!\.)/i.test(m[1]));
    return whole || [...text.matchAll(/secrets\.(\w*)/gi)].some((m) => !Object.hasOwn(CANNOT_PUBLISH, m[1]));
  };
  const granted = JSON.stringify(job?.permissions ?? doc?.permissions ?? null);
  return granted.includes('write') || job?.secrets === 'inherit' || names(job) || names(doc?.env);
}

/**
 * The places where a workflow unpacks files it did not make with an action, the local workflows and actions it calls included. Such an action
 * lets the archive choose the paths, so a file in it can replace a script that gets the release token. Two kinds: another job's artifact, in any
 * job (the same rule as in tools/paddock-dev/tests/it/workflow_steps.rs: any action with "artifact" in its name but the pinned upload), and the
 * shared cache (actions/cache, actions/cache/restore) in a job that can publish ([canPublish]). Throws when something cannot be read: a file that
 * is missing at this commit, YAML the reader does not know, a workflow or action of another repository's making that a path names, an action that
 * is not `composite`, whose program this does not read.
 * Not seen: what a `run:` line unpacks (tar, unzip, curl), and a cache restored in a job without a secret whose result is then published.
 */
export function unpackingSteps(workflow, read) {
  const found = [];
  const seen = new Set();
  const visit = (path, via, publishes) => {
    // An action two jobs use is read once for each answer.
    const key = `${publishes} ${path}`;
    if (seen.has(key)) return;
    seen.add(key);
    const text = read(path);
    const name = [...via, path.replace(/^\.gitea\/(workflows\/)?/, '')].join(' > ');
    if (!text) throw new Error(`not measured: ${name} is missing at this commit, so what the release unpacks cannot be read`);
    let doc;
    try {
      doc = parseYaml(text);
    } catch (e) {
      throw new Error(`not measured: ${name} cannot be read: ${e.message}`);
    }
    const jobs = doc?.jobs ?? (doc?.runs ? { action: doc.runs } : null);
    if (!jobs) throw new Error(`not measured: ${name} has neither jobs nor an action's steps`);
    if (doc.runs && doc.runs.using !== 'composite') throw new Error(`not measured: ${name} is an action of the kind ${doc.runs.using}, whose program this check does not read`);
    for (const [id, job] of Object.entries(jobs)) {
      const can = doc.runs ? publishes : canPublish(doc, job);
      const uses = [job?.uses, ...(job?.steps ?? []).map((s) => s?.uses)].filter((u) => u != null).map(String);
      for (const u of uses) {
        // `.paddock` is the second checkout of this repository in the release jobs.
        const local = /^\.\/(?:\.paddock\/)?(\.gitea\/(?:workflows|actions)\/[\w.-]+)$/.exec(u)?.[1];
        if (local) visit(/\.ya?ml$/.test(local) ? local : `${local}/action.yml`, [name], can);
        else if (u.startsWith('.') || u === job?.uses) throw new Error(`not measured: ${name}, job ${id}, calls ${u}, which this check does not follow`);
        else if (/artifact/i.test(u) && !/^ChristopherHX\/gitea-upload-artifact@[0-9a-f]{40}$/.test(u)) found.push(`${name}, job ${id}: ${u}`);
        else if (can && /^actions\/cache(\/restore)?@/.test(u)) found.push(`${name}, job ${id}: ${u} (the shared cache, in a job that can publish)`);
      }
    }
  };
  visit(`.gitea/workflows/${workflow}`, [], false);
  return found;
}

/**
 * Throws unless `./dev ci verdict` (spawnSync's result) said full green. Exit 5 is red or partial runs only, 6 is not measured,
 * anything else (the tool missing, killed, unreadable output) is also not measured: nothing here ever turns a failure into a pass.
 * Returns the deciding run's id.
 */
export function checkVerdict(res) {
  let out = null;
  try {
    out = JSON.parse(String(res.stdout ?? '').trim().split('\n').pop() || 'null');
  } catch {
    out = null;
  }
  const detail = out?.detail ?? out?.error;
  if (res.status === 0 && out?.verdict === 'green') return out.run;
  if (res.status === 5 || res.status === 6) throw new Error(`${detail ?? `./dev ci verdict exited ${res.status}`}; then request the tag`);
  const why = res.error?.message ?? detail ?? String(res.stderr ?? '').trim().split('\n').slice(-3).join(' ');
  throw new Error(`not measured: ./dev ci verdict did not answer (exit ${res.status ?? 'none'}${why ? `: ${why}` : ''}); check ./dev builds on main and GITEA_TOKEN can read the Actions runs`);
}

/** Runs every check; returns `[{ name, ok, detail }]`. It stops at a wrong request and at an app without an installer; then all failures are reported. */
export async function runChecks({ tag, sha, read, git, verdict, dryRun = false }) {
  const results = [];
  const step = async (name, fn) => {
    try {
      results.push({ name, ok: true, detail: String((await fn()) ?? 'ok') });
    } catch (e) {
      results.push({ name, ok: false, detail: e.message });
    }
  };
  let parsed;
  await step('tag name', () => {
    parsed = parseTag(tag);
    return `${parsed.app ?? 'shared packages'} ${parsed.version}`;
  });
  await step('sha format', () => {
    if (!SHA_RE.test(sha)) throw new Error(`"${sha}" is not a full 40-hex commit id; pass the whole sha`);
  });
  if (!parsed || !SHA_RE.test(sha)) return results;
  // First, and alone: the checks below would name a missing version source or workflow, which is not the reason.
  await step('the app has an installer', () => checkInstaller(parsed.app, read));
  if (!results.at(-1).ok) return results;
  await step('commit is on origin main or release/*', () => {
    const on = git(['branch', '-r', '--contains', sha]).split('\n').map((l) => l.trim()).filter((b) => b === 'origin/main' || /^origin\/release\/\S+$/.test(b));
    if (!on.length) throw new Error(`commit ${sha.slice(0, 10)} is on neither origin/main nor an origin/release/* branch; land it there and let CI build it first`);
    return on.slice(0, 3).join(', ');
  });
  await step('not a skip-ci commit', () => {
    checkNotSkipCi(git(['log', '-1', '--format=%B', sha]), sha);
  });
  await step('tag does not exist', () => {
    // The one named difference of the tag rehearsal: it asks for the tag of the version already released, which exists.
    if (dryRun) return 'skipped (dry run: the rehearsal names the current version\'s tag, which may exist; a real request checks this)';
    const have = git(['ls-remote', '--tags', 'origin', `refs/tags/${tag}`]).trim();
    if (have) throw new Error(`${tag} already exists on origin; a tag is never moved: bump the version and request a new tag`);
  });
  await step('version matches the tag', () => `version ${checkVersion(parsed.app, tag, read)}`);
  await step('the changelog has the notes of the release', () => checkNotes(parsed.app, tag, read));
  // Read at the tagged commit, so a commit from before the repair stays refused.
  await step('the release unpacks no artifact', () => {
    const bad = unpackingSteps(releaseWorkflow(parsed.app, read), read);
    if (!bad.length) return 'no action does; what a `run:` line unpacks is not read';
    const missing = parsed.app ? 'the signing job of its own (decision 819 of 2026-12-20), which brings the repair for this app' : 'the repair of these downloads (fix/release-downloads)';
    throw new Error(`the release unpacks files it did not make with an action, so one of them could replace a script that gets the release token: ${bad.join('; ')} (what a \`run:\` line unpacks is not read). Missing at this commit: ${missing}. Until it has landed this check is red for every tag of this app, in the tag rehearsal too, and that is expected. Next step: land it (each download through conformance/ci/receive-artifacts.mjs), then tag a commit that has it`);
  });
  await step('CI is green on exactly this commit', async () => {
    const wf = gateWorkflow(parsed.app, read);
    // An app's tag names the app: the deciding run must have planned it (docs/ci-active-apps.toml; `./dev ci verdict --app`).
    return `${wf} full run ${checkVerdict(await verdict(wf, sha, parsed.app))}`;
  });
  // A product app's tag needs its full rule 54 on exactly this commit (user decision 431): while the foundation phase builds no app
  // in a landing, nothing else has built the app's installers on the commit, so its own release workflow must have a full green run on it.
  // An app whose gate workflow is its release workflow (Debrief's debrief.yml) is checked above already.
  const release = parsed.app && `${parsed.app}-release.yml`;
  const text = release && read(`.gitea/workflows/${release}`);
  if (release && text != null && release !== gateWorkflow(parsed.app, read)) {
    await step(`full rule 54 of ${parsed.app} on exactly this commit`, async () => `${release} full run ${checkVerdict(await verdict(release, sha, parsed.app))}`);
  }
  return results;
}

/** Markdown for the job summary. */
export function summary(tag, sha, results, dryRun = false) {
  const bad = results.filter((r) => !r.ok).length;
  return [
    `## ${dryRun ? 'Tag rehearsal (dry run, no tag is made)' : 'Tag request'}: ${tag}`,
    `Commit \`${sha}\`. ${bad ? `**${dryRun ? 'Failed' : 'Refused'}: ${bad} check(s) failed.** No tag was made.` : 'All checks passed.'}`,
    '',
    '| Check | Result | Detail |',
    '| --- | --- | --- |',
    ...results.map((r) => `| ${r.name} | ${r.ok ? 'pass' : 'FAIL'} | ${r.detail.replace(/\|/g, '/').replace(/\n/g, ' ')} |`),
    '',
  ].join('\n');
}

if (isMain(import.meta.url)) {
  const o = {};
  const argv = process.argv.slice(2);
  for (let i = 0; i < argv.length; i += 2) o[argv[i].replace(/^--/, '')] = argv[i + 1];
  // An absolute path: `join('.', 'dev')` is `dev`, which spawnSync looks up on PATH (run 8384 refused dyno-v1.2.0 with ENOENT).
  const root = resolve(o.root ?? '.');
  const fail = (m) => {
    console.error(`::error::request-tag: ${m}`);
    process.exit(1);
  };
  if (!o.tag || !o.sha || !o.api || !o.repo) fail('usage: request-tag.mjs --tag <tag> --sha <40 hex> --api <url> --repo <owner/name> [--root .]');
  const git = (args) => execFileSync('git', ['-c', 'core.hooksPath=/dev/null', ...args], { cwd: root, encoding: 'utf8', maxBuffer: 64 << 20 });
  // The target tree is data: a file of the commit, read with git, never checked out and never run.
  const read = (p) => {
    try {
      return execFileSync('git', ['-c', 'core.hooksPath=/dev/null', 'show', `${o.sha}:${p}`], { cwd: root, encoding: 'utf8', maxBuffer: 64 << 20, stdio: ['ignore', 'pipe', 'ignore'] });
    } catch {
      return null;
    }
  };
  // The verdict is `./dev ci verdict` of the trusted checkout (cwd = root); the job's read token reaches it as GITEA_TOKEN.
  const server = o.api.replace(/\/+$/, '').replace(/\/api\/v1$/, '');
  const verdict = async (workflow, sha, app) =>
    spawnSync(resolve(root, 'dev'), ['ci', 'verdict', '--json', '--tag', ...(app ? ['--app', app] : []), '--workflow', workflow, '--sha', sha, '--repo', o.repo, '--server', server], {
      cwd: root,
      encoding: 'utf8',
      maxBuffer: 16 << 20,
      timeout: 20 * 60 * 1000,
    });
  // --dry-run true: the tag rehearsal. The same checks; this script never pushes in either mode (the bot's push is tag.yml's own job).
  const dryRun = o['dry-run'] === 'true';
  const results = await runChecks({ tag: o.tag, sha: o.sha, read, git, verdict, dryRun });
  const md = summary(o.tag, o.sha, results, dryRun);
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, md);
  console.log(md);
  for (const r of results.filter((x) => !x.ok)) console.error(`::error::request-tag: ${r.name}: ${r.detail}`);
  process.exit(results.some((r) => !r.ok) ? 1 : 0);
}
