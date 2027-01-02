# 0126. A train's Windows `./dev` is built once, early, and published to a CI tier the launcher reads after main's store

- Status: **Accepted** (user, 28 December 2026). Proposed 2026-11-29. Written for the user's decision of 2026-11-29 (in chat): publish a per-tool-hash Windows `./dev`
  binary so the Windows CI legs download it instead of building it. Numbered 0126 when train al landed.
- Date: 2026-11-29
- Related: ADR [0022](0022-rust-developer-and-ci-tool.md) §3.3 and its amendment of 2026-11-09 (the content-addressed tool, the
  `paddock-dev` generic package written only by `main`), ADR [0111](0111-no-writable-folder-is-shared-between-concurrent-ci-lanes.md)
  and [0115](0115-every-cache-step-reports-what-it-restored-and-saved-from-its-own-outputs.md) (the Linux tool cache, the plan job as its
  one producer), ADR [0123](0123-the-ci-job-model-lives-in-one-pure-crate-and-every-reader-asks-it.md) (the job model), ER-20, ER-27,
  ER-33, ER-37, ER-44, ER-51.
- Evidence heads (ADR 0091), read 2026-11-29 and re-read before the commit: `origin/main` = `76d63f857` (also
  `origin/train/2026-11-28-ag`); `origin/fix/windows-leg-time` = `13a0a0a5f` (the "Windows legs" benchmark entry, not on main). Code was
  read in a worktree of `76d63f857`. Nothing was built or run; the job timelines of runs 9412 and 9403 and the package listing were read
  from the Gitea API.
- Shipped code: no claim here is about released code (`git tag --contains 76d63f857` is empty). Mechanisms relied on (ADR 0096), all on
  origin/main: the launcher's prebuilt download (`dev`, `download_prebuilt`), its host build lock (`dev`, the `perl` `flock` block,
  `$PADDOCK_DEV_HOME/locks/build-<binroot>-<hash>.lock`), the kit's shared tool folder on host runners (`conformance/ci/kit.sh`
  `tools_home`), the publish script (`conformance/ci/dev-tool-publish.sh`), `dev-tool.yml`. Prerequisites this ADR adds: the prebuild job
  (WP-1), the CI tier's store and writer (WP-2), the launcher's read of it (WP-3). A user step is a prerequisite of WP-2 (an organisation,
  a bot token and a secret; agents never write secrets).

## Amendment, 2 January 2027 (accepted by the user on 2 January 2027; roadmap 2144): the early build and the CI tier are gone

Landings and trials have no Windows jobs any more (the user's decision of 2 January 2027), so nobody waits for the tool that this job built. The nightly and the run after a landing
stand on main, whose store `dev-tool.yml` fills. What is left is a full run by hand on a branch: it builds the tool once on Windows, about 80 s later than before.

Gone with it: the job `dev-tool-prebuild`, the store `paddock-build-ci` as a place that anybody writes or reads (`PADDOCK_DEV_CI_PACKAGES`, `dev-tool-publish.sh --ci-tier`), and one
place where a write token stood beside foreign code. The host build lock and the amendment below stay.

- **The user's part:** delete the secret `DEV_TOOL_CI_PUBLISH_TOKEN`, its bot's token and the packages of `paddock-build-ci`. Until then conformance C141 goes on refusing that secret
  anywhere in a workflow or an action.
- **Way back:** revert the one commit that took it out.

## Proposed amendment, 27 December 2026 (roadmap 1778): the host build lock is Windows' own

This text counts on one build per host: whoever comes second waits "on the host build lock" (Measured, Context, Options, Decision 1 and 7). On Windows
that did not hold. Git's Unix layer keeps a `flock` in a list of its own copy of Git, and since the action `git-private` each job may use a copy of its
own. Two jobs held the lock at once and built the same tool twice (run 12351; measured in run 12361). The lock is now made with Cygwin's
`F_LCK_MANDATORY`, so Windows keeps it and it holds between copies. Then the text above is right again as it stands.

- **Failure:** "another run holds it" is waited out, at most 60 minutes. Every other error ends the run. Where there is perl, nothing is built without the lock;
  a machine without it builds unlocked, and cargo's own lock on the folder is what is left.
- **Checked by:** `tools/paddock-dev/tests/it/dev_lock.rs`, on Windows with the holder and the waiter in different copies of Git.

## Measured

(Changed 28 December 2026: branches land one at a time now, and there are no trains any more. The Decision and D2 say "landing". The other
sections keep "train", because they tell how it was on 29 November 2026.)

From the Windows legs entry (`fix/windows-leg-time`, 13a0a0a5f) and the critical-path entry of 2026-11-29 in
[benchmarks](../benchmarks.md#2026-11-29-where-the-windows-dev-build-sits-on-a-train-runs-critical-path-docsadr-dev-binary-per-hash):

- Every first run of a tree that changes the tool's inputs builds `./dev` on Windows: `::notice::./dev: paddock-dev <hash> is not
  published for x86_64-pc-windows-msvc (HTTP 404 ...)`, then `built paddock-dev <hash> in 143 s (not downloaded)` (run 9412), 128 s (run
  9403). The `build-jobs` step, where it happens, took 133 to 171 s in five first runs and 3 s in the two re-runs.
- Both Windows legs (`paddock-dev`, `crate`) lose it: one builds, the other waits on the host build lock (`another run is building
  paddock-dev <hash> on this host`).
- The Windows legs are the critical path: in 9412 they end 96 to 106 s after every other job, in 9403 73 to 83 s after.
- The legs start after the plan job: at 83 s (9412) and 80 s (9403); the plan job takes 72 to 81 s.
- A train hash is never in `main`'s store: `dev-tool.yml` publishes only from `main`, after the train lands. `main` fast-forwards to the
  train's head, so `main`'s hash is usually the hash the train's last run already built on the same Windows host.
- Volume: 8 ci.yml runs on `train/*` on 2026-11-28; the `paddock-dev` package gains 5 to 9 versions a day.

So the cost is not that the binary is missing from a store. It is that the one Windows build starts only when the legs start, after the
plan job, on the critical path.

## Context

The launcher looks for the tool in this order: the per-user cache (`$PADDOCK_DEV_HOME/bin/<hash>/`; on a host runner the CI home's
tools folder that every job on the host shares, `kit.sh` `tools_home`), the prebuilt download from the `paddock-dev` generic package
(ADR 0022 R0b, only when `GITHUB_ACTIONS=true` or `PADDOCK_DEV_DOWNLOAD=1`), then a local build under the host build lock. A release
or tag run (`PADDOCK_DEV_DOWNLOAD=0`) never downloads and keeps its tool in `bin-source/`.

Trust levels that exist today, from the code:

| Tier | Written by | Read by |
|---|---|---|
| Source build (`bin-source/<hash>`) | the job itself, from source, no download | release and tag jobs only |
| Main store (`paddock-build-inputs/generic/paddock-dev/<hash>/`) | `dev-tool.yml` on `main` only, fresh folder, no compiler wrapper, the only holder of `DEV_TOOL_PUBLISH_TOKEN` | every job that may download |
| CI tier: the host runners' shared tool folder, the Linux runner store (`/sccache/paddock-dev-tools/<hash>`), the Actions cache | any CI job on any ref (host folder), the plan job on any ref (runner store, Actions cache) | every job on that host or runner, `main`'s jobs included |

The CI tier already holds binaries built from train and branch refs, and `main`'s jobs on the Windows host already run them. The main
store is the one shared store that no train or branch code can write. This ADR keeps it so.

## Common practice (ER-37)

| Who | How a per-build binary is published | Trust | Retention |
|---|---|---|---|
| GitHub Actions cache ([docs](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching)) | a key per job; "Workflow runs can restore caches created in either the current branch or the default branch", and "cannot restore caches created for child branches or sibling branches" | scope by ref: a branch never feeds main or a sibling | entries unused for 7 days go; 10 GB per repository, oldest first |
| Rust's per-commit compilers ([rustup-toolchain-install-master](https://github.com/kennytm/rustup-toolchain-install-master)) | CI uploads every merge build to `ci-artifacts.rust-lang.org/rustc-builds/<40-digit commit>/rustc-<channel>-<target>.tar.xz`, apart from the release channels; bisecting tools download them | keyed by commit, which another ref cannot produce; never used for releases | not stated on that page (not checked) |
| cargo-binstall ([SIGNING.md](https://github.com/cargo-bins/cargo-binstall/blob/main/SIGNING.md)) | release assets at a URL template | minisign signature checked when the crate's `Cargo.toml` declares a `pubkey` ("no autodiscovery here"); without it, unchecked | the release host's |
| sccache's own releases ([releases](https://github.com/mozilla/sccache/releases)) | one GitHub release per tag, a `.sha256` per asset (our `setup-rust` checks it) | transport only: the checksum comes from the same place | forever |
| Gitea generic registry ([generic](https://docs.gitea.com/usage/packages/generic), [cleanup](https://docs.gitea.com/usage/packages/storage)) | `PUT .../{package}/{version}/{file}`; "You cannot publish a file with the same name twice" (409); delete per version or per file | per owner (user or organisation): a token writes the owners its user can write | cleanup rules per owner and package type: keep the N most recent, keep or remove by regex, remove older than N days; run "periodically" (interval not documented) |
| Ours today (`dev-tool.yml`) | `main` only, each runner kind, `<hash>/paddock-dev-<target>[.exe]` plus `.sha256`, binary first, checksum last | main-only writer; checksum and embedded hash checked by the reader | ADR 0022 says a rule keeps the 30 newest; the API listed 48 versions on 2026-11-29 (the rule is not holding, or the listing counts otherwise: not checked) |

Two lessons apply. First, every one of them keeps per-build binaries of branches apart from the trusted ones (GitHub by ref scope, Rust
by commit key and a separate host). Second, none of them speeds a first build by publishing it: the saving comes from building once and
early, then reading it. A signature (cargo-binstall) protects only when the signing key is out of reach of whoever can write the store;
a key held by the same CI jobs adds nothing to a checksum.

## Options

Where the binary is built:

- **(a) The plan job, moved to Windows.** Rejected. Every job needs the plan; on the slow, 3-slot host it would delay all of them, and
  the Windows build would still come first inside it, so nothing would overlap.
- **(b) A dedicated Windows job at the start of ci.yml that the legs `need`.** Rejected. It saves nothing over (c): the legs would wait
  for the same build. And a queued or failed prebuild would hold the legs, which breaks "never blocks".
- **(c) A dedicated Windows job at the start of ci.yml with no `needs`, which the legs do not `need`.** Chosen. It starts with the plan
  job and builds under the host build lock. The legs, 80 to 83 s later, meet it at that lock and use its binary (this already happens
  between the two legs today). Queued, slow or failed, it costs the legs nothing: they build as today.
- **(d) Also macOS and Linux, for symmetry.** Rejected (YAGNI). Linux's build is in the plan job, which is first anyway and is already
  the one producer of the Linux runner store. macOS is not critical: in 9412 its legs end 165 s before the Windows legs, and its build
  took 47 s (run 9248). One matrix entry adds macOS if that changes.
- **(e) Earlier still: start the Windows build when the train head is made** (`./dev merge member`, or the train's fast rows). It
  could hide the whole build, about 50 to 60 s more than (c). Deferred (D3): it changes the integrator flow, and intermediate heads of a
  train would build hashes that never run.
- **(f) Cross-compile on Linux or the Mac with `cargo xwin`.** Rejected, as ADR 0022 §3.3 did: its output is linked differently from
  what the Windows runners build and test.
- **(g) A cheaper build (ER-20).** The Windows build runs in a kept, warm build folder and still takes 128 to 170 s. The tool's own
  crate is about 156,000 lines of Rust, and the Linux measurements (2026-11-27 entry) put most of a warm build in that one crate, which
  a compile cache always misses after an input change. Which crates the Windows build recompiles is not measured (it runs with
  `--quiet`). Not chosen now; WP-1 records `cargo build --timings` once, so the question has a number.

Where it is published:

- **(p) No store: the host's shared tool folder only.** This is what (c) alone gives, and it is the common practice of a runner's tool
  cache. With one Windows host, it captures nearly all of the measured saving.
- **(q) The main store (`paddock-build-inputs`).** Rejected. A ci.yml job on a train ref would need `DEV_TOOL_PUBLISH_TOKEN`, so train
  code could write the store that `main` trusts (ER-51; ADR 0022's "written only by main").
- **(r) A CI-tier store: the same generic registry under a separate owner, written by train runs only, read by non-`main` jobs after
  the main store.** Chosen, as the user decided. The separate owner is what keeps the main store's write token out of train jobs (Gitea
  permissions are per owner). The tier is the same trust as the host folder and the Linux runner store that hold train-built binaries
  today.
- **(s) The Actions cache on Windows.** Not chosen. Gitea's ref scoping of the cache server is not checked here, and it would be a second
  Windows mechanism beside the host folder.

What (r) adds over (p), honestly: nothing on a first run while there is one Windows host. It saves a whole build (128 to 170 s) only
when the host folder lacks a hash that a train already published: after the host's cache is pruned or reset, on a second Windows host,
or on a Windows machine outside CI (`PADDOCK_DEV_DOWNLOAD=1`). How often that happens is not measured.

## Decision

1. **Build: a job `dev-tool-prebuild (windows-latest)` at the start of ci.yml.** No `needs`, and no job `needs` it. It runs on every
   ci.yml run except a tag, a release run and a push to `main` (`dev-tool.yml` serves `main`). Its steps are the Windows legs' own first
   steps, in the same order (the sparse checkout, Git bash on PATH, `build-jobs`), so it computes the same hash, uses the same shared
   tool folder (`kit.sh` `tools_home`) and takes the same host build lock. Then one step runs `./dev self hash`, which finds, downloads
   or builds the tool exactly as a leg would. A test holds that step list equal to the legs' prefix (WP-1).
2. **Publish: a CI tier in the registry.** A new organisation `paddock-build-ci` holds a generic package `paddock-dev`, version
   `<hash>`, files `paddock-dev-<target>[.exe]` and `.sha256`: the same layout as the main store, so the launcher's one download
   function serves both. The prebuild job uploads the binary it now holds (built in this job, or found in the host folder) only when the
   run is a landing run (`./dev ci role` says so, never a branch name) and neither store has the file. `dev-tool-publish.sh` gains a CI mode that uploads a given file instead of
   building. Write token: a new secret `DEV_TOOL_CI_PUBLISH_TOKEN` (a bot that can write only `paddock-build-ci`), given to that one step.
   The ref check and the step-scoped secret are a guard rail, not a boundary: a repository writer can edit ci.yml (the same stance as the
   `tag` workflow; single-user repository).
3. **Read: the launcher tries the CI tier after the main store.** `PADDOCK_DEV_CI_PACKAGES` names it; ci.yml sets it on non-`main`
   refs only. A job on `main`, `dev-tool.yml`, and every job with `PADDOCK_DEV_DOWNLOAD=0` never read it. The read token is the existing
   `BUILD_INPUTS_TOKEN`, whose bot gets read access to the new organisation (user step).
4. **Trust (ER-51).** Nothing from the CI tier ever reaches the main store or `bin-source/`: no promotion, no copy. `dev-tool.yml` still
   builds `main`'s binary from source in a fresh folder, even when the CI tier holds the same hash. Within the CI tier, entries are write
   once: the registry refuses a second file of a name (409), and the writer then compares bytes and never replaces a complete entry. The
   one exception is a half entry (a binary with no `.sha256`, which no reader ever uses): the writer may delete that version and upload
   again, since it replaces nothing a reader trusts. The reader keeps today's checks: the `.sha256` matches the bytes, and the binary
   reports `embedded <hash>`. No signature: a key would sit with the same CI jobs that can write the store, so it would add nothing to
   the checksum (see Common practice). Revisit if the CI tier ever serves a release (it must not).
5. **Retention and eviction.** A cleanup rule on `paddock-build-ci`, type generic: keep the 25 most recent versions, remove versions
   older than 7 days (GitHub's unused-entry rule; set by the user on 2026-11-29). At about 8 hashes a day the count alone keeps about 3 days, and the age rule ends a quiet week. The binary's size is measured in WP-2
   (the Linux binary was 5.4 MB in run 7721). An evicted hash costs one build, never a failure. The host folder keeps its own pruning
   (`prune_cache`).
6. **Failure behaviour: never blocks, always says why (ER-27, ER-33).**

   | Case | What happens | Logged |
   |---|---|---|
   | No free Windows slot, prebuild queued | the legs reach the lock first and build as today | the prebuild then finds the binary and ends in seconds |
   | Prebuild's build fails | the step ends with `::warning::` and exit 0; the legs build and fail with the real compiler error (one source of red) | the cargo exit code, the hash, the next step |
   | Prebuild and legs compute different hashes | the legs build; nothing is lost but the overlap | both print `explain_hash`; the step-list test of WP-1 prevents it |
   | CI tier returns 404 | the launcher builds | `::notice::` naming the tier and the hash |
   | CI tier slow or down | connect timeout 10 s, then a build | `::warning::` with HTTP code, seconds, tier |
   | Checksum or embedded hash wrong | the file is refused, the launcher builds | `::warning::` naming the tier and both checksums |
   | Upload 401/403/5xx | `::warning::` and exit 0 | the HTTP code and its usual cause |
   | Upload 409 with other bytes | not replaced; `::warning::` | the version to delete by hand if it is wrong |

   The prebuild's last line, and the job summary, state one outcome: `source kept | main store | ci tier | built in N s | failed: <cause>`
   and `published yes | already | skipped: <reason> | failed: <cause>`. The job model (ADR 0123) marks the job optional (`continue-on-error: true` on the job; a model field `optional`, which `expected_of` and the job-model conventions read), so a skipped or
   cancelled prebuild never makes a run incomplete for `ci verdict`.
7. **Scope.** Only `x86_64-pc-windows-msvc`. The per-app workflows' Windows legs gain through the same host folder and lock when they run
   at the same time; they get no prebuild job of their own.

## Cost and saving

| WP | What | Agent-days |
|---|---|---|
| WP-1 | the prebuild job (Decision 1, 6, 7) | 0.75 |
| WP-2 | the CI tier writer (Decision 2, 4, 5) | 1.0 |
| WP-3 | the launcher's read of the CI tier (Decision 3, 4, 6) | 0.75 |
| WP-4 | ADR 0022 amendment, docs, the benchmark record after the first three train runs | 0.25 |
| | **Total (the user's decision, (c) + (r))** | **2.75** |
| | Common-practice option ((c) + (p): WP-1 and WP-4) | 1.0 |

Expected saving, from the table in Measured: about 70 to 80 s of wall time per train run that is the first run of a tool hash
(Windows stays critical, so the run shortens by the overlap, capped by the 73 to 106 s margin). At about 8 such runs a day, that is
about 10 minutes of train critical path a day. No CPU is saved: the one build still happens, only earlier. WP-2 and WP-3 add no saving
on a first run with one Windows host. They save a whole build (128 to 170 s) per host-folder miss that the CI tier covers, at a rate
not measured. The user's step for WP-2 (organisation, bot, token, secret, cleanup rule) is about 15 minutes.

ER-37: the chosen design costs 1.75 agent-days more than the common-practice option, so it needs the user's yes on D1.

## Decisions for the user

- **D1. Scope.** (A) WP-1 and WP-4 only: the early build and the host folder (1.0 day, about the whole measured saving). (B) All four
  WPs: also the CI tier (2.75 days). Recommended: B, as decided on 2026-11-29, landed in order, with WP-1 first so the saving arrives
  after 0.75 days. Take A if the resilience a store adds is not worth 1.75 days while there is one Windows host.
- **D2. Writers of the CI tier.** Landing runs only (recommended: the branch passed its push check), or every run that is not on `main`.
- **D3. An earlier start (option e)** from the train's fast rows: later, after WP-1's measurement shows how much wait is left.

## Work packages

Each WP is one branch (ER-56), with tests first.

- **WP-1, the prebuild job (0.75 d).** ci.yml job `dev-tool-prebuild`, its outcome line and summary, the job model entry (optional),
  a `cargo build --timings` artefact on one manual run (option g's number). Tests: (1) a contracts test in `tools/paddock-dev/tests/it`
  reads ci.yml through the job model and fails when the job has `needs`, when any job `needs` it, when it runs on a tag, a release run or
  a push to `main`, or when its steps before `./dev self hash` differ from the Windows legs' first steps; positive controls: a copy of
  ci.yml with each of these broken goes red. (2) The job-model check accepts the new job and `ci verdict` reads a run whose prebuild was
  skipped or failed as complete (a replay shape recorded with `./dev ci record-fixture`, decision 96). (3) The step ends 0 with a
  `::warning::` when the launcher fails (a test of the step's script with a failing stand-in). Measurement: the first three train runs'
  leg wait and run wall time, recorded in docs/benchmarks.md.
- **WP-2, the CI tier writer (1.0 d; after the user's step).** `dev-tool-publish.sh` CI mode: upload a given file, refuse a ref that is
  not `train/*`, refuse a dirty checkout, check the embedded hash, binary first and `.sha256` last, 409 compared by bytes, a half entry
  deleted and uploaded again. The secret given to one step; the conformance secret-scope check (as C141 does for the S3 key) extended to
  `DEV_TOOL_CI_PUBLISH_TOKEN`. Tests in `tests/it/dev_tool_publish.rs` against the existing stand-in server: upload, already published
  (no upload), 409 identical (notice), 409 different (warning, nothing replaced), half entry (deleted, uploaded), main ref refused, the
  main store's URL refused in CI mode (a test that the CI mode can never write `paddock-build-inputs`), token never in a trace.
- **WP-3, the launcher reads the CI tier (0.75 d).** `download_prebuilt` takes a base URL and a tier name; the main store first, then
  `PADDOCK_DEV_CI_PACKAGES`. Tests in `tests/it/wrapper_download.rs`: main 404 and CI 200 downloads, verifies and logs `ci tier`; main
  200 never asks the CI tier (a request count, ER-20); a CI checksum or embedded-hash mismatch builds; `PADDOCK_DEV_DOWNLOAD=0` and an
  unset `PADDOCK_DEV_CI_PACKAGES` never ask it; a download from the CI tier never reaches `bin-source/`; a CI tier that never answers
  ends at the connect timeout and builds; the token never in a trace.
- **WP-4, docs (0.25 d).** An amendment to ADR 0022 §3.3 (the three tiers, "written only by main" kept for the main store),
  docs/dev-setup.md (the new variables), the benchmark record.

## Not checked

- Whether Gitea's runner honours a job with no `needs` starting at the same moment as the plan job when a Windows slot is free (Gitea
  schedules by `needs`; the timing is not measured).
- Whether a skipped or failed optional job is read as complete by `ci verdict` and `landing-held` today (WP-1 records the shape).
- The binary size on Windows, the cleanup rule's run interval, and why 48 versions of `paddock-dev` are listed against ADR 0022's 30.
- Gitea's scoping of the Actions cache by ref (option s).
- The retention of Rust's per-commit CI artifacts.
- How often the Windows host folder misses a hash a train already built (the value of WP-2 and WP-3).
- Which crates the Windows self-build recompiles (option g).
