# Amendment to ADR 0014, section 4 (1 January 2027): no app holds its release notes

- Status: Proposed (recorded in entry 2078 of the roadmap).
- Amends: ADR [0014](../0014-monorepo-under-paddock.md), "Release notes", and one sentence of
  [its amendment of 31 December 2026](0014-release-notes-from-the-changelog-2026-12-31.md): "The section is also what the app shows under "What's new"". ADR
  [0028](../0028-about-and-deps-crates.md) loses its part about What's New: the small record and the move of `whats_new_seen` are not built.
- Enforcing checks: none of its own. `paddock-updater` and the kit have nothing left that takes a changelog, so an app can't show one.
- Evidence head (ADR 0091), read 1 January 2027: `ca36605f2c` (the branch `feat/small-savings-with-1.2.3`).

## Why

- The release's page shows the same text, and a word in `CHANGELOG.md` no longer builds the app anew.

## What changes

- "What's new" in the menu and in About opens the page of the running version's release in the browser. Nothing opens by itself after an update.
- The address comes from the one that the updater reads: the same repository, and the tag `<app>-v<version>` (`paddock_updater::release::page`). A build without the update
  key belongs to no release and offers nothing.
- For the planner a changelog is prose, and a word in it builds no app. Only Pitwall still compiles its own in, until it moves (`changelogs` in `docs/repo-graph.toml`).
- A copy that can't install an update offers a button that opens the page of the version that was found, such as "Open the page of 1.2.4". It is the same function with the other version.
- `CHANGELOG.md` stays the source of the release's page and of `latest.json`. The message about a new version shows its notes from `latest.json`, as before.

## Cost

| What | Value |
|---|---|
| Removed | the window "What's new", the memory of what was seen, the decision at the start, the changelog in each program |
| Added | one function that makes the address |
| Lost | without a connection to our server nobody can read what is new |
