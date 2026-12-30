# Amendment to ADRs 0006, 0012 and 0123 (2026-12-30): the shared crates are released without npm

- Status: Proposed. It follows from roadmap 1706: the web part and Tauri go.
- Amends: ADR [0006](../0006-rollout-versioning-consumption.md) (its status line: one `v*` tag releases the shared packages), ADR
  [0012](../0012-paddock-app-shell.md) section 8 (one tag releases everything; the npm packages carry its version) and ADR
  [0123](../0123-the-ci-job-model-lives-in-one-pure-crate-and-every-reader-asks-it.md) section 6 (what `./dev packages publish` does). All
  other decisions stay: one tag, only CI publishes, and each crate has a version of its own that rises only when the crate changes.
- Enforcing checks: `a_release_of_the_crates_needs_no_ui_folder_and_only_the_tag_of_the_shared_version_starts_it` and
  `the_version_of_a_tag_is_the_workspaces_own_line_and_a_missing_one_is_said` in `tools/paddock-dev/tests/it/packages.rs`, and the version
  cases in `conformance/test/request-tag.test.mjs`. The first two run in CI in every plan that reaches `tools/paddock-dev`.
- Evidence head (ADR 0091), read 2026-12-30: `origin/main` = `b97b5c4985d91a8a9c4d44fb70d86b1b852e9dcd`. No claim here is about released code.

## Why

- `@decryp7/paddock-ui` has no user outside this repository, and it goes with the web part. Nobody needs a newer version of it.
- The version of a `v*` tag stood in that package. Without the package nothing would say which version a tag has.

## What changes

- The version of a `v*` tag stands in `crates/Cargo.toml`, under `[workspace.metadata.paddock]`. The request for a tag
  (`conformance/ci/request-tag.mjs`) and the publisher both read it there. A missing line is an error, not a default.
- `./dev packages publish` handles crates only. `--pack` and `--skip-build` are gone. `--versions` names what a tag would publish.
- `publish.yml` needs no Node and no build of the UI.
- The publisher no longer asks that `paddock-shell` carries the version of the npm package. A test of the crate still does, because the window compares
  the two at its start; it goes with the UI package.
- `@decryp7/paddock-ui` 0.3.0 stays in the registry as it is.

## Rejected

- The version of one crate as the version of the tag: no crate changes in every release, so a tag would sometimes have no new number.
- A last npm release: there is nobody who would install it.
