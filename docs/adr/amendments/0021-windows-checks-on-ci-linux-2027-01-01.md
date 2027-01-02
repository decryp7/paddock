# Amendment to ADR 0021 (2027-01-01): Windows' code checks also run on CI's Linux machine

- Status: Proposed (roadmap 2062).
- Amends: decision 3 of [ADR 0021](../0021-portable-tests.md) ("The Microsoft CRT/SDK licence is accepted for local use") and its risk "A CI job using xwin would need its own decision."
- Enforcing checks, all built in this branch: `scripts/ci-image.test.mjs` and `ci-image/verify.sh` (no file of Microsoft's in an image), `tools/paddock-dev/src/ci_windows_files/tests.rs`
  (one place, fixed versions, never half files), `tools/paddock-dev/tests/it/windows_files_in_ci.rs` (no job of `app-release.yml`, `publish.yml` or `tag.yml` calls it, and no step that packs
  an installer gets the folder), `tools/paddock-dev/tests/it/contracts.rs` (where each check runs).

## What changes

Microsoft's SDK and C library may also lie on CI's Linux machine, in one folder of their own in a fixed version, fetched from Microsoft by CI. They never go into an image, an artifact or a store.

Clippy for Windows and the look for dropped errors by type run on Linux in landings and trials, in the tool, `crates`, the kit (with both sets of features) and the active apps that ask for it.
Tried on 1 January 2027 in run 15406: green in the tool, `crates`, the kit and Dyno, and Clippy saw a planted fault in each
([benchmarks](../../benchmarks.md#2027-01-01-clippy-for-windows-on-cis-linux-machine-roadmap-2062)). At night and for a release they run on Windows, as before, and not on Linux.

## Why the folder may be shared

ADR 0111 forbids a shared folder that jobs write. This one is made once under a lock, named after its versions, renamed into place, and then read. It holds no build output, so it is not what
roadmap 2004 dropped. The tests themselves always run on Windows.

## When

Windows loses the two checks in landings and trials after three green trials in which both sides ran and agreed (runs: to be filled in).

## What it gives up

A difference between the two systems' compilers shows up at night, not in the landing. A build script that behaves otherwise on Windows is then seen first by the tests' own build there.

## Way back

Take back the one commit that removed the steps.
