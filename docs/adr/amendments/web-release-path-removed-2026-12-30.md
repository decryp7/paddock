# Amendment to the ADRs that assume an app's web installers (2026-12-30): no app releases until its GPUI version

- Status: Proposed (roadmap 1706). The order "web removal first, then the GPUI kit, then Dyno" is decided there; how the release path is taken out is proposed here.
- Amends: ADR [0085](../0085-release-builds-never-consume-caches-branch-runs-can-write.md) (release builds), ADR [0039](../0039-release-gates-inspect-the-artifacts.md) (release gates inspect the artifacts),
  ADR [0080](../0080-ci-at-the-speed-of-the-critical-path.md) D13 and rule 54 of `docs/rules.md`. Their decisions stay; they have nothing to act on until an app has a release path again.
- Enforcing checks: `tools/paddock-dev/tests/it/contracts.rs` (an app either declares the proof of its release or says why it has none), `conformance/test/request-tag.test.mjs` (a tag request for an app
  without an installer is refused before its CI run is asked for), `tools/paddock-dev/src/ci_runs/rule54/tests.rs` (rule 54 names the app and the reason), `tests_installers.rs` beside it (a list of apps in release preparation needs a workflow that builds installers).
- Evidence head (ADR 0091), read 2026-12-30: `origin/main` = `b97b5c4985`. No claim here is about released code.

## Why

The apps move from Angular and Tauri to GPUI. Their installers were built by `tauri build`, so the workflows that build, sign and publish them can't build the next versions. No app is in release preparation
(`release_preparation = []`), so nothing ran them but a tag.

## What changes

- An app that has a workflow of its own (Debrief) says in its contract that it releases nothing: `"releaseProof": {"none": "<why>"}`. Rule 54 and the landing read it there. The other apps are legs of ci.yml and
  have no release workflow. A tag request for any app is refused before its CI run is asked for, because no app has the file that describes an installer.
- Deleted: the five release paths, the tag rehearsal, and the actions and scripts that only they used.
- Deleted too, with their tests: the scripts that signed, notarised and checked (`conformance/ci/tauri-bundle.sh`, `tauri-tools.mjs`, `updater-key.sh`, `tag-node-caches.sh`, `rehearse-release.mjs`,
  `conformance/release/*`). They hold what earlier faults taught us, so whoever builds the next release path reads them first: `git show 83564d5af6:<path>`. The list of what each one checked belongs to
  roadmap 1597.
- What stays forbidden without a release workflow: a signing key or the release token in a job that does not publish (C141, `job_credentials.rs`, `write_jobs.rs`).

## Cost

| What | Value |
|---|---|
| Removed | 6 workflows, 8 actions, 18 scripts, the `ui` job of ci.yml, 5 jobs of debrief.yml, the installer jobs of the nightly |
| Added | one value in the contracts (`none`) and the refusal of a tag |
| Later | the first GPUI release brings a release path and a rehearsal of its own |
