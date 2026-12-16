# NEW. Tests take their temp folders from TMPDIR and their sockets from one short socket folder; the nightly moves TMPDIR to find tests that assume where it is

- Status: **Accepted 2026-12-16, option A (status synced to the decisions, ADR audit D6)**. The user approved writing this ADR on 2026-12-04 (decision 262, ER-21, the class was seen twice) and,
  after reading it, approved building option A the same day (decision 265, in chat: `paddock_testkit::socket_dir()` over `PADDOCK_SOCKET_BASE`, Debrief's `short_scratch` and `confined_tmp` removed,
  a nightly Linux run with a padded TMPDIR, about 1.5 to 2 agent-days; D2 keep the 60-byte TMPDIR cap, D3 Linux only, D4 no size cap on test-tmp; it builds after `perf/fseventsd-churn` lands). History: Proposed 2026-12-04. The number is assigned at landing (the `NEW-` convention of AGENTS.md): the next free number on
  origin/main is 0128, and `docs/adr-worktree-ready` (`22a1f47a1`, `NEW-worktree-ready.md`) is ahead of this one, so this takes 0129 if
  that lands first.
- Landed on main 2026-12-16 (ADR 0096: an accepted text lands on main), copied from `origin/docs/adr-test-scratch-root` at `cb406485679bcbcface73d314cac32d720fc78eb` (ADR 0091 evidence head); the evidence heads below are those of the text's own date.
- Related: ADR [0021](0021-portable-tests.md) (portable tests, its C38 trimmed), ADR [0025](0025-ci-job-isolation.md) (the job's
  TMPDIR and socket folder), ADR [0091](0091-design-documents-pin-their-evidence.md), ADR
  [0096](0096-accepted-decisions-land-and-their-work-is-tracked.md); `docs/research/fseventsd-growth-2026-11-30.md` WP-1; ER-12, ER-14,
  ER-21, ER-22, ER-29, ER-33, ER-37, ER-41, ER-44, ER-51, ER-52, ER-62; rules 42, 97.
- Evidence heads (ADR 0091), read 2026-12-04: `origin/main` = `c4d4c92893c3bfa0f884c0e4e4c228695b85beaf` (every path without a branch
  name); `origin/perf/fseventsd-churn` = `acf1ee2ab80f39e1cf2567132b51ee543122b30a` (the instance fix, commits `7adf4cbaa`, `f21b054ec`,
  `acf1ee2ab`). Shipped code: none of the instances is in a release (`git tag --contains acf1ee2ab` is empty; they are test code).
- Mechanisms relied on (ADR 0096). **Built on origin/main:** Clippy's `disallowed-methods` ban of `std::env::temp_dir`
  (`lint/clippy.toml`, tests and production); C176 (a test joins onto the shared temp parent; report-only, review 2026-12-11); C171 (a
  Unix-literal absolute path in a Rust test; a gate for added lines); `paddock_testkit::{tempdir, private_tempdir, canonical_tempdir,
  Scratch}` (all read the captured TMPDIR); `conformance/ci/job-tmpdir.sh` (CI's TMPDIR and the short `PADDOCK_SOCKET_BASE`,
  `/tmp/pd-XXXXXXXX`, removed at job end); the kept-folders test in `tools/paddock-dev/src/kept_folders/tests.rs`. **Held on
  `perf/fseventsd-churn`:** the per-worktree test TMPDIR `<dev-targets>/tt/<8 hex>`, `TEST_TMP_MAX_LEN` (60) and its refusal, its
  `docs/kept-folders.toml` entry `test-tmp`. **Prerequisites (not built):** WP-1 to WP-3 below.

## The class and its instances

**A test assumes where its temp folder or fixture lives: its length, its volume or its parent.** It passes while TMPDIR has one shape
and fails when TMPDIR moves. `perf/fseventsd-churn` moved the local test TMPDIR from `/var/folders/...` to the dev volume, and four tests
failed:

1. `tools/paddock-dev/tests/it/host_steps.rs`: `tree()` compared files of 400 bytes or more by length only; a fixture holding its folder
   twice crossed 400 bytes under the longer TMPDIR (403 against 411). Fixed in `7adf4cbaa`.
2. `conformance/test/playwright-browsers.test.mjs` (Node's test runner): asserted the result has no `/Volumes/` in it, and the fixture root
   itself was now under `/Volumes`. Fixed in `f21b054ec`.
3. Unix sockets over macOS's 104-byte `sun_path`: debrief-ipc `endpoint::tests::a_failing_step_after_making_the_folder_removes_it_again`,
   dyno-helper `setup::tests::a_stale_socket_and_its_empty_folder_are_removed_but_a_file_that_is_not_a_socket_is_not` (binds
   `<private_tempdir>/run/dyno-helper/helper.sock`), and debrief-plugin-dotnet's real-runtime EventPipe test (the .NET runtime puts its
   diagnostic socket in TMPDIR, `eventpipe/transport.rs` `ipc_dir_from`). Fixed by shortening the folder (`acf1ee2ab`).

The socket half was already known: CI gives every Unix job a short `PADDOCK_SOCKET_BASE` because the runner's TMPDIR is long, and Debrief
has two copies of "a short folder for a socket" (`debrief-ipc/src/endpoint.rs` `short_scratch`, `debrief-ipc/src/testing.rs`
`confined_tmp`), while `paddock-ipc/src/endpoint/unix.rs` falls back to `/tmp` past 100 bytes. Locally nothing sets
`PADDOCK_SOCKET_BASE`, so those helpers use `/tmp` or the TMPDIR.

## Common practice (ER-37)

- **Rust `tempfile`**: `tempdir()` makes its folder "inside of `env::temp_dir()`", i.e. under TMPDIR, deleted on drop; `tempdir_in` and
  `env::override_temp_dir` choose another parent ([docs.rs/tempfile](https://docs.rs/tempfile/latest/tempfile/)). The root is the
  environment variable, not an API.
- **nextest** sets no per-test temp folder; its runtime variables are run, test and slot ids
  ([nexte.st env vars](https://nexte.st/docs/configuration/env-vars/)). Each test makes its own folder in code.
- **Go `t.TempDir`**: a unique folder per call, removed when the test ends, under `GOTMPDIR` when that is set
  ([pkg.go.dev/testing](https://pkg.go.dev/testing#T.TempDir)). Its socket problem is open upstream:
  ["TB.TempDir paths can be too long for Unix socket paths"](https://github.com/golang/go/issues/62614) (darwin, openbsd, freebsd cap
  104 bytes); the suggested answer is a separate short path for sockets, `nettest.LocalPath`, "a local path that can be used for
  Unix-domain protocol testing" ([x/net/nettest](https://pkg.go.dev/golang.org/x/net/nettest#LocalPath)).
- **Socket limits**: Rust's `SocketAddr::from_pathname` "Returns an error if the path is longer than `SUN_LEN`"
  ([std docs](https://doc.rust-lang.org/std/os/unix/net/struct.SocketAddr.html)); macOS declares `char sun_path[104]`
  ([xnu `bsd/sys/un.h`](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/un.h)); Linux 108, and "some implementations
  have sun_path as short as 92 bytes" ([unix(7)](https://man7.org/linux/man-pages/man7/unix.7.html)).
- **Playwright** `testInfo.outputPath(...)` is a path inside the test's own `outputDir`, which "Guarantees that tests running in parallel
  will not interfere"; a path outside it throws ([TestInfo](https://playwright.dev/docs/api/class-testinfo#test-info-output-path)).

So common practice is: **one root, set by the environment (TMPDIR or the runner's output folder); each test owns a folder under it;
sockets get their own short path.** No well-known tool routes every temp path through a project API.

## Options

| | A. TMPDIR is the root, one socket helper, a moved TMPDIR in the nightly (recommended) | B. The brief's proposal: one testkit root API for every test, TS helper, lexical check | C. Instance fix only |
|---|---|---|---|
| What | Keep `perf/fseventsd-churn`'s TMPDIR as the local root (CI keeps the job's); lift `confined_tmp` into `paddock_testkit::socket_dir()`; `./dev throttle` and the push gates set `PADDOCK_SOCKET_BASE` locally as CI does; the nightly's Linux Rust and Node tests run under a moved TMPDIR | Every temp path from `paddock_testkit::scratch_root()` / a `@decryp7/paddock-e2e` helper; migrate the sites; a check for `temp_dir`, `/tmp`, `/Volumes`, literal lengths | Land `perf/fseventsd-churn`; nothing else |
| Common practice | Yes (tempfile, Go `GOTMPDIR`, `nettest.LocalPath`, Playwright `outputDir`) | Beyond it: no project API owns the root elsewhere | Yes, but the class stays open |
| Finds the next instance | Yes, by running it (a length or volume assumption fails under the moved TMPDIR, as these four did) | Only the shapes the regexes know; a length threshold such as `>= 400` is not lexically a temp-path assumption | No |
| Cost (agent-days) | about 1.5 to 2 | about 6 to 9: 2,254 `tempfile::tempdir()`/`TempDir::new()` sites and 480 testkit sites on main would gain nothing (they already follow TMPDIR), plus the check and the TS helper | 0 |

B is more than 1 agent-day beyond A, so it needs the user's yes (ER-37); it buys nothing A lacks, because TMPDIR already is one root for
`tempfile`, the testkit, Node's `os.tmpdir()` and child processes (the .NET runtime included). The parts of B worth keeping are in A: the
socket helper and a check, made behavioural.

## Decision (proposed): option A

1. **The root is TMPDIR.** Locally `./dev throttle` and the push gates' heavy rows set it to the worktree's owned folder
   (`<dev-targets>/tt/<8 hex>`, held on `perf/fseventsd-churn`); in CI `job-tmpdir.sh` sets the job's. Tests keep using `tempfile` and the
   testkit, which read it; Clippy's ban of `std::env::temp_dir` and C176 stay as they are. No new API.
2. **Sockets take `paddock_testkit::socket_dir()`**: a private folder (0700, removed on drop) in `PADDOCK_SOCKET_BASE`, failing with
   its cause when the base is missing or a probe path `base/<10 chars>/<name>` would exceed 100 bytes (the margin `paddock-ipc` uses
   under 104). Locally the base is the same `tt` folder (already capped at 60 bytes, no new kept folder); in CI the job's `/tmp/pd-*`.
   A test that starts a program which puts its socket in TMPDIR (.NET) gives that child `TMPDIR=socket_dir()`.
3. **The nightly moves TMPDIR.** In `nightly.yml`'s Linux Rust and conformance/Node legs, `job-tmpdir.sh` (the one place that sets TMPDIR)
   makes TMPDIR a padded subfolder of the job's temp folder whose length changes per run from a printed seed (between about 100 and 160
   bytes, a `Volumes` component included), as ER-29 shuffles order. `PADDOCK_SOCKET_BASE` stays short. A test that fails only there
   assumes where its folder is. Positive control (ER-33): a fixture test that compares a temp path's length with a constant passes under
   the normal TMPDIR and fails under the moved one. Report-only until its first green nightly (ER-41).

**Windows and Linux CI (ER-62).** No machine path is written anywhere: the local root comes from `paddock.worktreeRoot` / dev-targets
configuration, CI's from the runner (`$RUNNER_TEMP`). Linux CI already has a short `/tmp/pd-*` socket base; Linux's limit is 108. On
Windows `job-tmpdir.sh` sets `TMP`/`TEMP` and no socket base (named pipes have no `sun_path`); `socket_dir()` is `cfg(unix)`. The moved
TMPDIR runs on Linux only (ER-52: the assumption is OS-independent); a Windows leg is left out because a padded `TMP` would also test
`MAX_PATH`, a separate question (decision D3).

**ER-14.** Nothing here reads or writes HOME or user data: the local root is under dev-targets, CI's in the job folder, the socket base is
the same owned folder or the job's; `EnvLock::hermetic` still points HOME into a `Scratch`.

**ER-51.** Owned: the `tt` folder has an owner record linked to the worktree (`docs/kept-folders.toml` `test-tmp`); CI's socket base has
`.owner` and is removed by `job-tmpdir.sh remove`. Evicted: `./dev worktree drop`, `clean`, `clean --landed`, and `./dev disk clean` for
an orphan. Size: the `test-tmp` entry has no per-folder cap (tests remove their own folders; the disk thresholds bound a leak); D4 asks
whether to add one.

## One in, one out

- **Adds:** `paddock_testkit::socket_dir()` (one helper); two variables set by `./dev throttle`/push gates (`PADDOCK_SOCKET_BASE` beside
  the TMPDIR it already sets); a seed-padded TMPDIR in the nightly's job-tmpdir step; one fixture test as its control.
- **Removes:** the two Debrief copies (`short_scratch`, `confined_tmp`, which become calls to the testkit helper); the `/tmp` fallback in
  those test helpers (a test never writes to the shared `/tmp`); option B's lexical check and its migration, which are not built.
  `TEST_TMP_MAX_LEN` stays (D2).

## Work packages

- **WP-1** (implementer, 0.5 to 0.75 d): `paddock_testkit::socket_dir()` with tests (fits, too long, missing base); the debrief-ipc and
  dyno-helper socket tests and debrief-plugin-dotnet's EventPipe test use it; delete `short_scratch` and `confined_tmp`. Starts with the
  failing test: dyno-helper's socket test under `PADDOCK_SOCKET_BASE` set and TMPDIR 90 bytes long.
- **WP-2** (implementer, 0.25 to 0.5 d): `heavy_cmd.rs` and `pre_push/exec.rs` set `PADDOCK_SOCKET_BASE` to the `tt` folder next to
  TMPDIR, with the heavy-row test extended. Lands after `perf/fseventsd-churn`.
- **WP-3** (implementer, 0.5 to 0.75 d): the moved TMPDIR in `job-tmpdir.sh` behind a nightly-only input, the seed printed, its control
  test, a `docs/gates.toml` report-only entry with a review date.

## Decisions for the user

- **D1.** Option A (recommended), B, or C.
- **D2.** Keep `TEST_TMP_MAX_LEN` (60) and its refusal after WP-1 (recommended: yes; the .NET runtime and any other child that puts a
  socket in TMPDIR still need a short TMPDIR).
- **D3.** The moved TMPDIR on Linux only (recommended), or Windows too.
- **D4.** A size cap for the `test-tmp` kept folder (recommended: no; tests remove their folders, and the disk thresholds bound a leak).
