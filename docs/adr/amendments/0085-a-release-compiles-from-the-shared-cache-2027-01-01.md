# Amendment to ADR 0085 and ADR 0022 (2027-01-01): a release compiles from the shared compile cache

- Status: Proposed. Decision of 1 January 2027, roadmap 2064: releases may compile from the shared cache, although developers' machines and every CI run can write into it.
- Amends: ADR [0085](../0085-release-builds-never-consume-caches-branch-runs-can-write.md) §4 item 2, §5 item 3, D9 and D10; ADR
  [0022](../0022-rust-developer-and-ci-tool.md), what it says of a release's compile cache ("Release and tag jobs bypass every cache", "releases build from source without shared
  caches", and the amendment of 2026-12-24, "no S3, no lane of the kept mount, no cargo downloads linked from it"); the two amendments of 2026-11-22 about the store,
  [0014](0014-rustfs-s3-default-sccache-2026-11-22.md) item 3 and [0111](0111-rustfs-s3-default-sccache-2026-11-22.md) ("Release, rule 54 and tag builds stay on the local disk"), and
  [0022, the publish token of 2026-12-20](0022-dev-tool-publish-token-2026-12-20.md) ("Release and tag builds read the same folder, without the S3 store"); rule 78.
- Enforcing checks: `tools/paddock-dev/tests/it/setup_rust.rs` (`a_release_uses_the_shared_compile_cache_as_every_run_does`) and conformance C141 (each job that sets up Rust, and each
  workflow that calls `ci.yml`, hands the key of the store on).
- Evidence head (ADR 0091), read 2027-01-01: `feat/small-savings` = `2979dbb0aa`, not on main. No claim here is about released code.

## What holds

A run for a tag and a rehearsal `as_tag` read and write the same sccache as every other run: the disk of the job's slot or lane first, the store behind it, in the packages, in the last
look and in the release's tests, on all three systems. There is no switch. On Linux they also take the crates that the lane keeps, each compared with the SHA-256 in `Cargo.lock`.

Unchanged: the new, empty build folder, `./dev` in the job's own folders and, when it is built there, without that cache ([where it comes from](0022-a-release-takes-the-finished-dev-2027-01-01.md)), the signing in a job that builds nothing, every check of a hash, and that
the store's key reaches only the step that starts the cache. The shared test-result cache and `actions/cache` stay out of a tag run.

## What is accepted

Two writers could put a wrong entry under the key of a right one:

- **any branch's job in CI**, which has the store's key;
- **any build on a developer's machine.** `./dev sccache` uses the same store under the same names, with the same flags, so that CI and the machine reuse each other's work. Branches `measure/*`, with
  guards taken out on purpose, are compiled there too: their changed sources have names of their own.

sccache doesn't check what it gets back, so such an entry would go into a package that we
then sign; §2.6 of ADR 0085 shows it with an invented crate. sccache names an entry by the compiler, the flags and the sources, so nobody gets a wrong one by accident. Accepted because the repository, the
server and the apps are one person's. If others may push branches one day, this is decided anew.

It departs from two rules of the engineering playbook. ER-8 says that a tag runs every check fresh: the checks still run fresh, what they run is compiled from the cache. ER-51 says that a shared
cache never replaces a trusted entry with an untrusted one: here nobody checks who wrote an entry.

## The check that goes

Decision of 1 January 2027: `./dev ci release-isolation setup|record|verify` (§5, work packages WP-1a and WP-2; [amendment of 2026-11-10](0085-2026-11-10-rust-tool.md)) is taken out. No workflow ever
called it, and it would have refused the compile cache. What it was to prove is held in this way:

- new, empty folders for the build and for `./dev`: `./dev ci build-folder` and `dev` make them and refuse one that holds something (rule 78, each with its test);
- the kept crates of a Linux lane: compared with `Cargo.lock` before a build reads them (`ci_cargo_downloads.rs`);
- on macOS and Windows nothing compares them. A release takes the crates and their unpacked sources from the Cargo folder of the runner's user, where every job can write, and §2.6 shows that
  a changed source there is built without an error. The check was made to find that, and nothing else does. It gets no worse, because the check never ran. A Cargo folder of its own would
  close it for a release, and every crate would be downloaded again. Decision of 1 January 2027, 21:09, with this risk named: it stays as it is;
- nothing checks any more that no cargo, git or npm settings come from outside the tag. Nothing did before either, because the check never ran.

## What it saves, and what it doesn't yet

The release's job on Linux took 52 minutes on 1 January 2027, its tests 4 of them (roadmap 2064); the rest is mostly compiling. Not measured yet with the cache: the first rehearsal
`as_tag` after the landing shows it. On macOS and Windows a release finds little: what an earlier release, such a rehearsal or a
build on a developer's machine with the same flags stored. CI's other jobs add nothing there, because jobs with a kept build folder compile with
another value of `CARGO_INCREMENTAL`, which is part of sccache's key.
