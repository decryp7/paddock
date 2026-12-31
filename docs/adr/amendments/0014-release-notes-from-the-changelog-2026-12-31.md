# Amendment to ADR 0014, section 4 (31 December 2026): the release notes are the version's section in the changelog

- Status: Proposed (roadmap 1695).
- Amends: ADR [0014](../0014-monorepo-under-paddock.md), "Release notes": git-cliff no longer writes them from the commits.
- Enforcing checks: `conformance/ci/request-tag.mjs` (`checkNotes`, tested in `conformance/test/request-tag.test.mjs`) refuses a tag for a version without its section, and
  `paddock_updater::release::notes` refuses to finish such a release.
- Evidence head (ADR 0091), read 31 December 2026: `origin/main` = `d093c4598d`.

## Why

- A branch lands as many commits, tests and repairs included. git-cliff can't tell what a person will notice from the steps on the way, and the shared folders bring the commits of the other apps in.
- Dyno 1.1.0 was already published with the section of its CHANGELOG.
- The section is also what the app shows under "What's new". So both say the same.

## What changes

- The notes of a release are the section `## [<version>] - <date>` of `apps/<app>/CHANGELOG.md`, written by hand for the people who use the app.
- Below them, the release's page tells how the app is opened the first time (`docs/blocks/first-launch.md`), as before. `latest.json` holds the notes alone: whoever updates
  has opened the app before.
- Dyno has no `cliff.toml` any more. Another app keeps its own until its first release with a window made with GPUI; it goes with that release.

## Cost

| What | Value |
|---|---|
| Removed | git-cliff in a release, Dyno's `cliff.toml` |
| Added | one check at the tag request, which reads one file |
