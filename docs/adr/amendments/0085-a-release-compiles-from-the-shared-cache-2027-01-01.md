# Amendment to ADR 0085 and ADR 0022 (2027-01-01): a release compiles from the shared compile cache

- Status: Proposed (roadmap 2064, which records the user's words of 1 January 2027: speed first, and why a release doesn't compile from the cache).
- Amends: ADR [0085](../0085-release-builds-never-consume-caches-branch-runs-can-write.md) §4 item 2, §5 item 3, D9 and D10; ADR
  [0022](../0022-rust-developer-and-ci-tool.md), what it says of a release's compile cache ("Release and tag jobs bypass every cache", "releases build from source without shared
  caches", and the amendment of 2026-12-24, "no S3, no lane of the kept mount, no cargo downloads linked from it"); rule 78.
- Enforcing checks: `tools/paddock-dev/tests/it/setup_rust.rs` (`a_release_uses_the_shared_compile_cache_as_every_run_does`) and conformance C141 (each job that sets up Rust, and each
  workflow that calls `ci.yml`, hands the key of the store on).
- Evidence head (ADR 0091), read 2027-01-01: `feat/small-savings` = `2979dbb0aa`, not on main. No claim here is about released code.

## What holds

A run for a tag and a rehearsal `as_tag` read and write the same sccache as every other run: the disk of the job's slot or lane first, the store behind it, in the packages, in the last
look and in the release's tests, on all three systems. There is no switch. On Linux they also take the crates that the lane keeps, each compared with the SHA-256 in `Cargo.lock`.

Unchanged: the new, empty build folder, `./dev` built from source in the job's own folders and without that cache, the signing in a job that builds nothing, every check of a hash, and that
the store's key reaches only the step that starts the cache. The shared test-result cache and `actions/cache` stay out of a tag run.

## What is accepted

Any branch's job has the store's key and could write a wrong entry under the key of a right one. sccache doesn't check what it gets back, so such an entry would go into a package that we
then sign; §2.6 of ADR 0085 shows it with an invented crate. sccache names an entry by the compiler, the flags and the sources, so nobody gets a wrong one by accident. Accepted because the repository, the
server and the apps are one person's. If others may push branches one day, this is decided anew.

## What it saves, and what it doesn't yet

The release's job on Linux took 52 minutes on 1 January 2027, its tests 4 of them (roadmap 2064); the rest is mostly compiling. Not measured yet with the cache: the first rehearsal
`as_tag` after the landing shows it. On macOS and Windows a release finds only what an earlier release or such a rehearsal stored, because jobs with a kept build folder compile with
another value of `CARGO_INCREMENTAL`, which is part of sccache's key.
