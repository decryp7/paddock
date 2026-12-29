# Shared CI actions

Composite actions and reusable workflows of the Paddock apps (plan X10). An app's workflow is its own test jobs plus a few
`uses:` lines. Pin them by release tag; Renovate bumps the tag together with the crates and packages (`renovate/app.json`).

```yaml
- uses: decryp7/paddock/.gitea/actions/setup-node@v0.3.0
- uses: decryp7/paddock/.gitea/actions/tauri-bundle@v0.3.0
  with: { bundles: "deb,appimage", signing-private-key: "${{ secrets.TAURI_SIGNING_PRIVATE_KEY }}", updater-pubkey: "${{ secrets.TAURI_UPDATER_PUBKEY }}" }
```

| Action | What | Replaces |
|---|---|---|
| `app-gates` | one app's matrix leg in the monorepo: its `paddock.ci.json` commands and the Rust gates of its Cargo workspace, only the halves the change reaches (ADR 0014 §6); on Windows and macOS legs only the Rust gates that one OS cannot decide for all | the per-app `shell-demo-app`/`workbench-demo-app` jobs and, at import, each app's `build.yml` |
| `plan` | skip a nightly while main is unchanged since a green nightly; skip a main push whose commit is tagged | Debrief's `plan` job |
| `nightly-mark` | record a fully green nightly (the marker `plan` looks up) | Debrief's `nightly-mark` job |
| `schedule-skip` | a scheduled run ends early while a landing's `workflow_dispatch` run is queued or running (`./dev ci schedule-skip`; one `::notice::` and a summary line; fails open when the API or `./dev` cannot be read); the run's jobs and its green mark gate on `skip` (ADR 0093 amendment 2026-11-12) | new |
| `release-verdict` | state in the job summary whether a release run built installers; fail a nightly, manual or tag run that built none | (new: rule 54, issues research 2026-10-30 pattern E) |
| `setup-rust` | toolchain with components and targets, sccache when the runner has it (the local disk first with the RustFS S3 store behind it by default, `sccache-backend: s3`, falling back to the disk alone with a `::notice::` naming the cause; a release, rule 54 or tag run always the plain local disk; ci.yml's dispatch input `sccache_backend` overrides one run, no repository variable; Redis only when chosen, with the endpoint and database passed by the caller; the S3 endpoint and bucket passed by each caller from `vars.PADDOCK_SCCACHE_S3_ENDPOINT`/`_BUCKET`, beside the key, the two secrets (a composite action reads neither `vars` nor `secrets`: gitea runner 6.1 refuses an action.yml that names one, run 9416; C141 checks the callers); in CI sccache is `RUSTC_WRAPPER` itself, never a script around it (the local `./dev sccache env` uses a shim named `sccache`: docs/dev-setup.md); a job with a build folder outside its checkout sets it with `--config build.target-dir=...`, not `CARGO_TARGET_DIR`, which sccache hashes; on Windows also cargo's legacy build-dir layout, because sccache 0.19 expands cargo's `@argfile` and cannot start rustc past 32,767 characters, run 8027), the Tauri Linux libraries; sccache's local folder is the job's slot or lane on every OS (a Linux job takes a lane of the `/sccache` mount with the slot holder: `<mount>/sccache-<lane>`, never the mount itself, ADR 0111); on Linux the `./dev` binary comes first from the runner-local store (`/sccache/paddock-dev-tools/<hash>/`, a folder of the `/sccache` volume the lanes already mount; copied into the job's own tool folder, written only by the plan job through `./dev ci dev-tool-store publish`) and then from `actions/cache` (key: the launcher's hash, OS, architecture and the salt `PADDOCK_DEV_TOOL_CACHE_VERSION`; verified for its hash; `conformance/ci/dev-tool-cache.sh`) and the job summary says hit or miss and whether the save is there | `dtolnay/rust-toolchain` + apt lines |
| `job-record` | the job's own result record (user decision 172, 2026-11-29): the last step of every graded job of ci.yml, `if: always()`. `./dev ci job-record write` writes a small record (the job's name, the run and attempt, `job.status`, every step by its number with its outcome (the runner's `steps` context), the time) and the pinned v4 upload fork publishes it as the artifact `job-record-<job>-a<attempt>` (retention 14 days, as `plan-record`). The verdict, landing and trial readers read it when the server marks a job failed but its log is missing, or its log and its step records show every step passed: success is a proven lost report, a failing step is red, no record is not measured (ER-33). Of a cancelled job the server takes no artifact: there `write` prints the start and end of each recorded step into the log, for `./dev runs log`. The caller passes `job-name` (its `name:`, a test keeps them equal), `status` and `steps` as inputs: a composite action gets no `vars`, `secrets`, `needs` or `env` context (C184). It never fails a job | nothing: a lost report failed the run (runs 9501, 9502) |
| `run-page` | the page of a CI run (roadmap 1704): the last job of every run (run-page.yml, which the others call), after every other one and also after a red or cancelled one. `./dev ci run-page` reads the run, makes `run-page.html` and `run-page.json`, sends them as artifacts and writes one line with the link into the job's summary. What it can't read or send it says there; it never makes the run red | new |
| `job-isolation` | a host job's slot and its own temp folder (see Job isolation below): `acquire` first, `release` last with `if: always()`; nothing in a container | each job's ad hoc `~/.paddock-ci` paths |
| `stable-workspace` | host runners: moves the checkout to a fixed folder of the job's slot (`src/<name>-<slot>` in the CI home) and links the old path to it (where the folder cannot move, as under act on Windows, keeps a clone there at the same commit), and sets `PADDOCK_WORKSPACE` for the cargo steps' `working-directory`, so sccache sees the same working folder every run (the work folder is hashed per job) | new |
| `kept-clone` | host runners: after a SPARSE, PARTIAL `actions/checkout` (the bootstrap folders of `conformance/ci/checkout-profiles.txt`), keeps ONE git clone per job slot in its kept folder (`src/<name>-<slot>`), brings it to the job's exact commit by a fetch (only what changed crosses the network), cleans it (`reset --hard`, `clean -ffdx`), leaves out the paths of the job's `profile` (`lean`: screenshots, review and design sheets; `full`: nothing), verifies commit and tree, sets `PADDOCK_WORKSPACE`; macOS: the work folder becomes a link to it, Windows: it stays the bootstrap and later steps read the tree through `PADDOCK_WORKSPACE`. Replaces `stable-workspace` in ci.yml's host jobs; a clone that cannot be made is one warning (ADR 0025, Kept clones) | new |
| `build-folder` | a job's Rust build folder as cargo configuration: `target/` in a Linux container, the slot's kept `target-<name>-<slot>` on a host runner, written to the workspace's `.cargo/ci.toml` (included by its `.cargo/config.toml`), so every cargo command and `tauri build` use it; the same file remaps the build folder to `/paddock-target` (`--remap-path-prefix`, user decision 142) so slots compile the same bytes; sets `PADDOCK_BUILD_FOLDER` | `CARGO_TARGET_DIR` in the app workflows, Debrief's own script |
| `host-tools` | the pinned cargo-nextest: kept in the CI home's shared `tools` folder on the host runners (checksum-verified, downloaded only when that version is missing), the image's on Linux; fails when the runner has another version | `taiki-e/install-action` in the crate job |
| `gitleaks` | the secret scan of the checked-out tree with a pinned, checksum-verified gitleaks and the root `.gitleaks.toml` (an allow-list only for known test fixtures, each with a reason); one `::error::` per finding with file, line and rule, never the value | the conformance job of ci.yml |
| `old-versions` | after a `filter: blob:none` checkout (every commit and listing, only HEAD's file contents) and after `./dev` is there: `./dev ci old-versions --base <rev>` (`tools/paddock-dev/src/ci_old_versions.rs`) fetches the older file versions the job reads (the branch's commits, both sides; what the base had where HEAD differs; every version of `docs/gates.toml` along the base's first parent) in ONE request, the job's token (`GITEA_TOKEN`) in the step's environment only, and one `::error::` when an object is still missing afterwards (a test of tools/paddock-dev holds that every `blob:none` job with the whole history has this step, after `./dev`; the gitleaks job keeps every file version on purpose) | `fetch-depth: 0` with every file version (1,951 MiB a job, measured 2026-12-17) |
| `node-caches` | npm's download cache and the Angular build cache kept between runs (hosts: the slot's `npm-<slot>` and `angular/<name>-<slot>` kept folders; Linux containers: the job's own folders under `$RUNNER_TEMP/node-caches`, filled and saved by `actions/cache` (npm keyed by OS, Node and the lockfile with restore-keys; Angular by the lockfile and the app's sources, none); the `/sccache` mount is never written, ADR 0111; the job summary gets each key and hit or miss) | nothing kept them before |
| `job-tmpdir` | the job's own temp folder (the runner's `$RUNNER_TEMP`) as `TMPDIR` (`TMP`, `TEMP` on Windows) and `PADDOCK_JOB_TEMP`, and on Unix a short private socket folder `PADDOCK_SOCKET_BASE` (`/tmp/pd-XXXXXXXX` from mktemp); `mode: remove` (last step, `if: always()`) removes the socket folder. One implementation, `conformance/ci/job-tmpdir.sh`: job-isolation's `acquire`/`release` run it on the host runners, `build-jobs` runs this action as its first step on a macOS or Windows host (so the job has its own folder before any script: Git bash's `/tmp` on Windows is the runner user's shared folder, which vanished in run 11070), and a job with neither (a Linux container that checks for temp leaks, `dev-tool-prebuild`) uses this action itself. Nothing else sets `TMPDIR`, `TMP` or `TEMP` (a conformance test) | jobs writing to the runner user's temp folder, which local runs on the same host use too (ER-14) |
| `git-private` | Windows only, the first step of every Windows job that runs bash: a private copy of the installed Git (found by `git.exe` on PATH or the registry, never a fixed folder) with its own `/tmp` (the `usertemp` line of its `etc/fstab` taken out), first on PATH. Git's bash keeps one mount table per Git install and user, built by the first bash that starts and lost when that job's folder is deleted, so every other running job's bash then printed `could not find /tmp, please create!` (nightly 11848). `scope: kept` (default) shares one copy of the runner (`<runner folder>/paddock-git/<key>`, made once under an exclusive lock, never changed, its `used` file touched at each job start); `scope: job` makes a fresh copy in the job's own folder and is what a release, signing or publishing job uses (ADR 0085, ER-51). A copy that cannot be made is one warning and the job goes on with the installed Git. The logic is beside the action: `git-private.cmd` finds Git, holds the lock and starts each step of `git-private.sh`; no PowerShell, whose script files the runner refuses. Its clean-up (`./dev ci isolation tmpdir sweep`, `ci_isolation/git_copies.rs`) reads the owner file `paddock-git-owner` of each copy. A conformance check holds that every Windows job uses it before its first bash step and that no workflow names Git's folder | the step that put `%ProgramFiles%\Git\bin` on PATH, in 12 places |
| `sccache-stats` | `sccache --show-adv-stats` in the job log, or that nobody answered (last step, `if: always()`; composite actions have no post step) | new |
| `setup-node` | Node from `app/.nvmrc`, npm cache | `actions/setup-node` blocks |
| `strip-signing-keys` | whitespace out of the Tauri keys for the following steps (rule 25, C06) | inline `tr -d` |
| `cache-report` | Reports one `actions/cache` step in the job summary and in the fixed `cache-report:` log line (`conformance/ci/cache-report.sh`, ADR 0115): the restore as exact, partial or miss from the step's own `cache-hit` and `cache-matched-key`, and the save (`pending` in a combined step's post step, `n/a` when this job saves under another key or never, or a save step's own outcome). Every `actions/cache` step of the repository has one right after it (a conformance test); `./dev ci cache-audit` reads the lines and names keys never saved | a hit or miss guessed from log text, or nothing |
| `dev-tool-cache` | `./dev`'s own binary, Linux only: first the runner-local store (`/sccache/paddock-dev-tools/<hash>/`, user decision 109: a folder copy in under a second, no network; the plan job, input `producer: true`, is the one writer, `./dev ci dev-tool-store publish`: atomic, locked with an owner note, at most 6 entries and 1 GiB, least recently used evicted), then `actions/cache` (the runners' RustFS S3) as the fallback: key = the launcher's input hash, OS, architecture and the salt `PADDOCK_DEV_TOOL_CACHE_VERSION`, no restore-keys; a restored binary is verified for its hash; a verified binary is saved when the restore found nothing under the key, and the save is confirmed by a lookup. The restore, hit (exact, partial, miss) and save come from `actions/cache`'s own outputs (`conformance/ci/cache-report.sh`, ADR 0115), in the job summary. It runs before the first `./dev` call of the job (`setup-rust`, `node-caches` and `build-jobs` use it first; a `./dev` call before the restore builds the tool and leaves nothing to save, run 8576); the first use does the work, later ones do nothing | `./dev` built from source in every job (130-176 s each) |
| `build-jobs` | On a macOS or Windows host first the job's own temp folder (the `job-tmpdir` action; not in a Linux container). Then the host's load and memory available at the start of the job, logged (`sccache-stats` logs the same reading again at the end, with the job's own memory peak; on Linux the OS's memory figure inside a container is the outer machine's) (`./dev ci build-jobs`, on every run: a tag, release or rule 54 run builds `./dev` from source in this step, since the shell twin is gone (670); `tests/it/build_jobs.rs` holds the rule). It sets **no** job, thread or worker number (user decisions 605 to 607, 612, 613, 652): `CARGO_BUILD_JOBS`, `NEXTEST_TEST_THREADS`, `RUST_TEST_THREADS` and the Vitest and Playwright worker variables are left to each tool's own default, the operating system shares the machine, and the runner's own capacity is the only number of jobs. A variable the runner or workflow sets itself reaches every step as it is. `split` is accepted and ignored. An early step of every job that runs cargo (before `job-isolation`, which builds paddock-dev); `setup-rust` runs it too. A conformance test fails when a CI file sets one of those variables or passes a fixed cargo `-j` | `CARGO_BUILD_JOBS=4` (macOS) and `=8` (Windows) in each workflow; thread arithmetic from `docs/ci-fleet.toml` |
| `build-env` | `PADDOCK_BUILD_COMMIT` and `PADDOCK_BUILD_DATE` for the About page (`option_env!`) | nothing set them before |
| `tauri-bundle` | `tauri build` with or without updater signing (hardened runtime on only with a real Apple identity), `npm ci` at `root`, installers in `dist/`, version check; for NSIS, no shipped .exe or .dll imports the VC++ runtime (ADR 0032) | Pitwall `scripts/ci/tauri-bundle.sh`, Pitcrew's bundle step |
| `macos-verify` | `codesign --verify --deep --strict` on the .app and the DMG, sidecars with `--self-test` (rule 23) | `macos-verify-bundle.sh` copies |
| `install-test-browser` | the pinned Chrome for Testing (SHA-256 checked), `<APP>_REQUIRE_TEST_BROWSER=1` | Debrief's `install-test-browser.mjs` |
| `keychain` | conformance C99 (no macOS Keychain, ADR 0057): the one command of ci.yml's `c99` job and of every release path, `scope` = the app's folder on a release (ER-31) | new |
| `conformance` | `paddock-conformance` with the Paddock checkout, summary in the job | new |
| `publish-release` | release notes with the First launch block (and an app's `notes-extra`), `latest.json`, the Gitea release for `v*` or `<app>-v*` tags, `latest.json` also on the moving `<app>-latest` release | the release job's steps |
| `host-cleanup` | this job's stray processes (patterns anchored on `{tmp}`, `{build}` or `{slot}`), temp folders and build outputs on a host runner, never another job's | Pitwall `macos-cleanup.sh` |
| `prune-build-folder` | drops the uploaded installers (`drop-bundles`) of the job's kept build folder (of its own slot) on a host runner; it applies no size cap by default (`max-gb: none`): the folder's size is `./dev health`'s (the `build-folder` action runs `./dev health check`: warn at 70% disk, prune the oldest build output at 85%) | Dyno `ci-prune.sh` |

Reusable workflows: `app-release.yml` (bundles on three platforms, verify, publish; in the monorepo called from `<app>-release.yml`, see below) and
`app-fuzz.yml` (cargo-fuzz in shards for a fuzz folder; `nightly.yml` calls it for the shared crates). The repositories that once called
`app-mutants.yml`, `app-never-panics.yml`, `app-e2e.yml` and `app-licences.yml` were merged into this one (ADR 0014), so those four workflows and
the `licences`, `cache-restore` and `cache-save` actions behind them were deleted (ADR 0060: a check no reachable CI line runs is deleted or
registered); `git log` has them.

Scripts the actions run live in `conformance/ci/` and `conformance/release/` (tested with `node --test`); the actions only wire
inputs to them.

## Moving an app onto the kit (pattern, pilot: Pitcrew, WP-C1 of docs/research/2026-10-nx-vs-scripts.md)

An app on the kit has no gates workflow of its own and no copy of a kit script. What it keeps is its facts:

1. **`apps/<app>/paddock.ci.json`** is the contract of its legs in `ci.yml` (`./dev plan` plans them, `app-gates` runs them with `./dev ci run <app> <phase>`: `prepare`, `checks`, `rustChecks`, `hostRustChecks`, `ui`, `e2e`, `e2eWebkit`). The root projects (`crates`, `ui`, `conformance`, `tools`, `icons`, `eslint`) have a `paddock.ci.json` of their own in the same style: every top-level array of command lines is a phase, and ci.yml's steps run them (`./dev ci run ui tokens`); `conformance/paddock.ci.json`'s `conformance` object is the one list of the checks Paddock runs on itself.
   Fields: `cargo` (the Cargo workspace, relative to the app), `os` (default Linux only; add `windows-latest` and `macos-latest` for
   the code that differs there: those legs run the Rust gates only), `nextestConfig`, `nextestArgs` (the cargo build flags of every nextest run of the workspace's tests, such as `--all-features`: CI's test legs, the gates' `tests` row and `run-test.yml` all take them from `./dev ci nextest-args`, ER-62; `crates/paddock.ci.json` has one too), `prepare` and `checks` (always, Linux), `rustChecks` (Linux, only when the change reaches the Rust half), `hostRustChecks` (the same on the Windows and macOS legs, run after their clippy and tests: for a check that needs a build the tests do not make, such as a non-test `cargo check`), `ui`
   (the UI half: audit, lint, build, tests; one `cd` holds for the lines after it), `angularDir` (the Angular cache kept between runs), `lastPackages` (packages tested apart and last on Linux, left out of host legs), `hostTests` (OS-scoped tests, `docs/research/2026-11-22-os-scoped-tests.md`: `{ packages, skip, modules, only }`, which packages and test-name prefixes the Windows and macOS legs build and test, everything else Linux only; `./dev plan --ci` turns it into each host leg's `host_packages` and `host_filter`, `crates/` and `tools/paddock-dev` declare theirs in their own contract, conformance C155 reads the sources and flags OS code outside it; the nightly, a tag and a release's gates run every package on every OS), `notices` (`{ name, manifests, npm, out }`: the app's THIRD_PARTY_NOTICES.md, Rust through cargo-about and npm through the root lock; `app-gates` checks it is up to date on the Linux leg, `scripts/notices.sh <app>` regenerates it; paths are relative to the app) and `windowsClippy` (true: clippy also on the Windows leg, which skips it by default; for Windows-only code such as a service) and
   `e2e` (commands of the end-to-end legs, run once per shard with `$E2E_SHARD`/`$E2E_INDEX`), `e2eShards` (how many run at the same time), `e2eWebkit` (commands of a WebKit leg of its own, on tags, the nightly and a dispatch with `webkit`; an e2e leg runs only when the change reaches the UI half, a Rust-only change adds none), `e2eArtifacts` (the failure report folder uploaded `if: failure()`), `testBrowser` and `display` (a real browser in the tests: the pinned Chrome for Testing, a virtual display on Linux) and
   `processPatterns` (`pkill -f` patterns for the test processes `host-cleanup` ends on a host; each is anchored on a folder of the job: `{tmp}` its own temp folder, `{build}` its build folder, `{slot}` its slot in a kept folder's name, e.g. `{build}[/\\]debug[/\\]pitwall-fake-engine`, never a bare program or runner name; there are no exact process names, which would match every job on the host). `graph` (the repository model's declarations, ADR 0117 §3, in every contract including the root projects' and `tools/paddock-dev/paddock.ci.json`: `tests` maps a runner to the globs of its test files and `helpers` to the globs of test-only helpers, relative to the project; `smoke` names the `phases` and the `nextest` filterset a plumbing-only change runs; read by `tools/paddock-dev/src/repo_model/decl.rs`). `releaseProof` (user decision 307; only for an app that has a release workflow, a `workflow` here or `<app>-release.yml`): what a pass of that workflow must show, read by `./dev ci rule54` and `landing-held` (`tools/paddock-dev/src/ci_runs/rule54/proof.rs`): `gates.jobs` (exact names of jobs that must have passed when the gates are on: the `gates` caller, or an always-on job of the workflow), `gates.legs` (name prefixes, one passed job each: `app dyno (`), `bundles.legs` (name prefixes of the installer jobs: `bundle (`). A `success` run that does not show them is not measured; `tools/paddock-dev/tests/it/contracts.rs` checks that every release app declares it and that each named job exists. Remove `workflow`: an app with a `workflow` is not a leg.
   `textAudits` (`[{ package, test, reads }]`, user decision 270: the app's tests that read the source text of files outside the app, with the files (paths or globs, repository-relative) they read; read through `tools/paddock-dev/src/text_audits.rs`. The planner puts the ones a change reaches into the plan, `./dev plan --ci` names each one of an inactive app NOT MEASURED, the push check runs them in the `text-audits` row, and conformance C189 finds an undeclared one.)
   An app with host legs needs `include = [{ path = "ci.toml", optional = true }]` in its `.cargo/config.toml` and `.cargo/ci.toml`
   in its `.gitignore` (`build-folder` fails the leg otherwise).
2. **`.gitea/workflows/<app>-release.yml`** is the thin caller (copy `pitcrew-release.yml`): triggers (`<app>-v*` tag, manual; no push to main and no schedule: `nightly.yml` builds the installers), a `plan` job (the shared `plan` action with `app`, `tag-pattern: <app>-v*`: ./dev plan for the app), a `gates` job that
   calls `ci.yml` with `app: <app>` for a tag (every leg of that app, both halves, nothing else), and a `release` job that runs only when `needs.gates.result == 'success'` (`skipped` is allowed only when there is no tag: `!startsWith(github.ref, 'refs/tags/')`, so a tag never publishes past skipped gates) and calls
   `app-release.yml` with the app's facts (`app-dir`, `cargo-dir`, `tag-prefix`, `latest-tag`, `sidecars` (empty: every `bundle.externalBin`, with `--self-test`), `setup-node` (false in the Paddock CI image), `cliff-config`, `cliff-paths`,
   `notes-extra`) and maps the family's `PADDOCK_TAURI_*` secrets to the names the kit declares. The workflow's name marks only that
   app in the plan (`appOfWorkflow`).
3. **Delete the copies**, after checking each is the kit's (diff it; port any behaviour the copy has and the kit lacks into the kit as a
   parameter or a default, with a test in `conformance/test/`, never keep the copy): `scripts/release/*` (`conformance/release/`),
   `scripts/ci/macos-verify-bundle.sh` (`conformance/release/macos-verify-bundle.sh`), `scripts/commit-lint.mjs`
   (`paddock-conformance commit-lint`, run by the push gate and by C23 in `ci.yml`'s conformance job), `scripts/export-diagrams.sh`
   (`diagrams/scripts/export-diagrams.sh`, run from the app folder with an absolute source), `scripts/check-index.mjs`
   (`conformance/ci/check-index.mjs`, called from `tauri.conf.json`'s `beforeBuildCommand`), and the old workflow.
4. **Keep what is the app's own**: `sidecar.mjs` (it uses the shared `cargoTargetDir`), bootstrap and verify scripts for the service
   (launchd, systemd, Windows), checks of its own as `checks` entries or small scripts.
5. **Update the pins**: `conformance/test/ci-actions.test.mjs` (`KIT_APPS`), the app's docs (releasing, development, macos) and its
   `AGENTS.md` test command.
6. **Verify before the deletion merges**: the local checks (`node --test scripts/*.test.mjs conformance/test/*.test.mjs`), then on the
   branch: a dispatch of `ci.yml` (everything or a base), a dispatch of `<app>-release.yml` (installers, no release; with `gates: true`
   for the app's legs), and, for the first release, a tag on a throw-away fork or the real tag.

### Changes to the kit that affect callers

- `app-release.yml`: **`cargo-dir` is now required** (the Cargo workspace whose `.cargo/config.toml` includes `ci.toml`; the build folder is the
  `build-folder` action's, `CARGO_TARGET_DIR` is gone). New inputs: `root`, `tag-prefix`, `latest-tag`, `notes-extra`, `cliff-config`,
  `cliff-paths`, `setup-node`, `bundle-check` (an app's own script run on Linux and macOS with the bundle folder, e.g. Dyno's run paths); new optional secret `APPLE_SIGNING_IDENTITY`. The release job runs for `<tag-prefix>v*` tags (was `v*`); the tag's version is checked against the app's version source when the tag is requested
  (`tag.yml`, through `conformance/ci/request-tag.mjs`). Artifacts are uploaded
  from `$PADDOCK_WORKSPACE/dist` (a contract test pins this for every job that uses `stable-workspace`).
- `plan` action: inputs `app`, `tag-pattern`, `nightly-marker`, `token`, `release`, `full`, `workflow`. It declares the run's scope after it decided
  (`./dev ci scope`, the line `plan scope: {json}` of ADR 0113: what the run ran against what a push to main does; a run with
  `run` false or `full` not `'true'` is not complete; the app workflows with a `since_run` input do not use this action);
  a release workflow passes `workflow:` (its own file) and `full:` equal to the condition its `gates` job runs under (conformance `ci-verdict-reader.test.mjs`
  checks it). `./dev ci verdict` reads the plan job of a run as the first job named `plan` or `plan ...`; `ci.yml`'s inner
  `plan (affected projects)` job prints a line too (exact-name matching is left until a real run is recorded). `macos-verify`: `tauri-conf`. `host-cleanup`: `process-patterns`
  (`pkill -f`; scope each to the app's own temp path, never `gitea-runner`, which is the real runner). `publish-release`: `tag-prefix`,
  `latest-tag` (skipped for a pre-release tag), `notes-extra`. `tauri-bundle`: `root`, `apple-signing-identity`.

## Job isolation (ADR 0025)

Any number of jobs may run on one host at once: Pitcrew's pool of capacity-1 runners (Pitcrew ADR 0021: `mac-1` ...
`mac-N`, each its own runner folder and `.runner`), all running as one user and so sharing **one CI home**. No job may
touch another's folders, processes or ports; the job's slot derives its folders and ports. `./dev ci isolation` (run through
`bash dev ci isolation`; the `dev` script (ADR 0022) builds or finds the tool first)
is the one way to them; a conformance test (`conformance/test/job-isolation.test.mjs`) fails when a workflow, action or CI
script spells a CI-home path itself, or when a host job does not take and release a slot. Do not raise a runner's
`capacity` instead: add runners to the pool.

**The runner's job folder** (verified 2026-10-28 on the Mac's `gitea-runner` v5.2.3, host mode, `workdir_parent:
~/gitea-runner/work`, and from the Windows runner's job log: v5.2.2, `C:\gitea-runner\work\<16 hex>\{hostexecutor,tmp}`):
every job gets `<workdir_parent>/<16 random hex>/` with `hostexecutor/` (the checkout), `tmp/` (`$RUNNER_TEMP`),
`tool_cache/` and `act/`, distinct for concurrent jobs and removed when the job ends
(sources: [act/runner/run_context.go](https://gitea.com/gitea/runner/src/branch/main/act/runner/run_context.go),
`startHostEnvironment`: the folder from 8 random bytes, `CleanUp` removes it;
[act/container/host_environment.go](https://gitea.com/gitea/runner/src/branch/main/act/container/host_environment.go),
`GetRunnerContext`: `"temp": e.TmpDir`, so `RUNNER_TEMP` is the job's own `tmp/`, and `Remove` ends the job's process
group before deleting the folder). The Mac's `config.yaml` sets no `runner.timeout`, so a job may run 3 h (the runner's
default, and Gitea's own job timeout:
[config.example.yaml](https://gitea.com/gitea/runner/src/branch/main/internal/pkg/config/config.example.yaml)). The
Windows runner's `runner.timeout` is not verified. Linux jobs run in a container on a Docker network of their own
(`GITEA-ACTIONS-TASK-<n>-...-network`, created and removed per job: the Linux job logs), so their ports never collide.

**What goes where, and why:**

| State | Where | Why |
|---|---|---|
| Test temp folders, the clean-up's temp sweep, `{tmp}` process patterns | the job's `$RUNNER_TEMP` (acquire sets `TMPDIR`, and `TMP`/`TEMP` on Windows, and `PADDOCK_JOB_TEMP` to it through `conformance/ci/job-tmpdir.sh`, and a short socket folder `PADDOCK_SOCKET_BASE` that release removes) | it need not outlive the job; the runner gives each job its own and deletes it after |
| Build folder (`target`), stable checkout (`src`), Angular cache, npm's cache, test browser, libduckdb, Debrief's Windows `node_modules`, sccache's disk cache | kept folders of the job's **slot**: `<ci-home>/<layout>-s<n>` (process patterns name one as `[/\\]<kept folder name>-{slot}`, at the end of the pattern; `{slot}` becomes `s<n>([^0-9]\|$)`) | a stable absolute path keeps them warm (cargo fingerprints and sccache keys hold absolute paths); one slot per concurrent job means no two jobs write one. sccache's local storage takes one server at a time ([docs/Local.md](https://github.com/mozilla/sccache/blob/main/docs/Local.md): "Multiple concurrent servers will race and cause spurious build failures"), so each slot has its own, sized `PADDOCK_CI_SCCACHE_GB` (40) / `PADDOCK_CI_SLOTS` |
| pinned tools, the paddock-dev binary | **shared** kept folders | safe for concurrent writers (renamed into place) |
| sccache server port, the WebKit job's ports | `./dev ci isolation port <name>`, declared in `conformance/ci/ports.txt` (base, width, stride) | one block per slot; a test checks no two blocks overlap each other or any end-to-end port, for every slot up to `PADDOCK_CI_SLOTS` |

**Host steps in Rust (WP-4).** `stable-workspace`, `node-caches`, `host-tools`, `sccache-stats`, `build-folder`, `prune-build-folder` and
`host-cleanup` run `./dev ci <step>` (`tools/paddock-dev/src/ci_host`) through `bash dev ci <step> <args>` on every run, a tag and a release included (670: there is no
shell form any more; the release jobs build `./dev` from source (a host takes its kept source-built copy until `fix/kept-tool-not-writable`), which the `dev` script keeps); the answers `tools/paddock-dev/tests/it/host_steps.rs`
records are in `tests/golden/host-steps`. Every deletion in
them goes through one guarded remove (`ci_host/safe_remove.rs`): under an explicit root, never a home folder or a drive root, a link
removed as a link. A process is ended through `paddock_proc` after the identity check.

The kept folders are declared once, in `conformance/ci/kept-folders.txt` (kind, layout, `slot` or `shared`). A new cache is
one line there and `bash dev ci isolation path <kind> [<name>]` where it is used.

**Slots.** The `job-isolation` action (`acquire`, the first bash step of a host job: after Git bash on Windows, before
`stable-workspace`, `build-folder` and any kept folder) runs `./dev ci slot acquire` (ADR 0022's `paddock-dev`, built once
per host and input hash into the shared `tools` kept folder): a detached holder process takes the first free
`s1..s$PADDOCK_CI_SLOTS` (default 4) as an OS file lock on `<ci-home>/slots/s<n>.lock` and keeps it until the job's
`RUNNER_TEMP` is gone or the release asks it to stop. The kernel drops the lock when the holder dies, so there is no
stale lock and nothing is ever reclaimed. The action exports `PADDOCK_CI_SLOT` and `PADDOCK_CI_SLOT_TOKEN`. The job's last
step is `job-isolation` with `mode: release` and `if: always()` (after `host-cleanup`, `prune-build-folder` and
`sccache-stats`, which use the slot's folders and port); it fails the job when the holder died before the job ended (its
isolation was then not guaranteed). A full house waits about 2 minutes, then fails and lists the holders. Linux containers
take no slot (one job per Linux host today): acquire and release do nothing there and everything uses `s1`. Without a slot
a host job's `build-folder`, `setup-rust` and `node-caches` fail and `stable-workspace` builds in place with a warning.

**Stalled holder.** `./dev ci slot status --max N --root <ci-home>`
lists each slot, the job folder its holder watches and the holder's pid. A holder whose job folder still exists after its
job ended (the runner did not delete it) keeps its slot until its cap (`DEFAULT_MAX_HOLD_SECS`: the 3 h job timeout plus 30
minutes): delete that job folder (the holder ends within a second) or end the holder's pid to free it sooner. Never delete `slots/*.lock` by hand while a holder runs.
`dev ci slot status` shows under `unread` what a holder cannot find out and why it therefore keeps its slot (`slots/sN.unread`).

**The CI home** is `ci-home.sh`'s (`PADDOCK_CI_HOME`, else `~/.paddock-ci`); a relocated home that is missing stops the job.
Every runner of a host uses the same CI home (same user, or the same `PADDOCK_CI_HOME`).

**Adding runners to a host:** merge the change that adds this; set `PADDOCK_CI_SLOTS` in every runner's `runner.envs` to
the pool's maximum (only above 4); then register the extra runners (Pitcrew, capacity 1 each). Keep each runner's
`capacity: 1`: the runner's own capacity is the only number of jobs a host runs at once (no job count is copied into the repository).

**How disk is bounded.** A slot's kept folders are deleted only under `./dev ci slot idle-run`, which holds that slot's
lock for the whole deletion, so no job can take the slot meanwhile and a held slot is never touched. At every acquire and
release: the folders of idle slots above `PADDOCK_CI_KEEP_SLOTS` (default `PADDOCK_CI_SLOTS`), and kept folders no job
asked for in `PADDOCK_CI_ORPHAN_DAYS` (default 14; `path` renews a folder's time stamp, so folders no workflow names any
more age out, old-layout ones too). At acquire, with less than `PADDOCK_DISK_REFUSE_GIB` (default 50) free on the CI home's disk,
idle slots' folders go from the highest slot down until that much is free, and last those of the job's own slot; if that is not
enough, `./dev disk check` refuses the job. Each build folder's size is judged by `./dev health check`, which the `build-folder` action runs at the start of the job (decision 805; no fixed cap: it warns at 70% disk and at 85% removes the job's own incremental data); what bounds the runners' disks is the slot acquire (it sweeps folders unused for 14 days, evicts idle slots under 50 GiB free and refuses the job when that was not enough, `ci_isolation/slotflow.rs`). The first job of a day that uses a build folder also looks which build files no job used on the last 3 days before today on which the folder was used (`ci_isolation/unused.rs`); its log says how many and how large. They go only with `delete=on` in `conformance/ci/kept-folders.txt`, which is `off` today; `prune-build-folder` only drops uploaded installers. The first job in slot
`s1` renames a kept folder of the old unslotted layout (`target-<name>`, `src/<name>`, `angular/<name>`,
`test-browser-<name>`, `libduckdb/<name>`, `sccache`, `npm`) to its `-s1` name, so the switch keeps the caches warm and adds no
copy. Left for a one-time manual removal: the crate job's old `test-browser` folder and Debrief's old `~/.debrief-ci` on
Windows (other names now).
