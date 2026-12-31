## Releasing from a tag

Releases are made by CI from the tag `{{app}}-vX.Y.Z`, never from a workstation (rule 9). A local build for you to try is
fine; it is never published.

1. Make sure `main` is green in CI and the version in `Cargo.toml` is the new one. The release notes are the section
   `## [X.Y.Z] - <date>` of the app's `CHANGELOG.md`. Write it for the people who use the app. Without it the tag is refused.
2. Before tagging (rule 25): `cargo deny check advisories`, one CI build with bundles (the workflow's manual run), the
   icon check, signing secrets stripped of whitespace, and the release notes' "First launch" section (until the apps are
   signed).
3. Request the tag, never push it: run the `tag` workflow (`.gitea/workflows/tag.yml`, `workflow_dispatch` with `tag` =
   `{{app}}-vX.Y.Z` and `sha` = the full commit id; API: `POST /api/v1/repos/decryp7/paddock/actions/workflows/tag.yml/dispatches`
   with `{"ref":"main","inputs":{"tag":"...","sha":"..."}}`). It checks that the commit is on origin, is not `[skip ci]`, that
   the tag is new, that the version matches, that the changelog has the version's notes and that the app's workflow is green on exactly that commit, then the release
   bot pushes an annotated tag. Tag protection refuses any other pusher. This is a guard rail against mistakes, not a security boundary: any repo writer can
   dispatch from their own ref and repo secrets reach non-fork runs (single-user setup, ER-37). Only a full CI run counts (a
   push to main, or a run whose plan job logged `plan mode: full=true`), and the commit must be on `main` or `release/*`. The tag workflow runs the gates
   again, builds the installers on all platforms, verifies the macOS bundle (`codesign --verify --deep --strict` on the .app
   and the DMG), publishes the release with its notes and `latest.json`.
4. After the release: install the published build (not the CI artifact) and go through the hand list of the release.
