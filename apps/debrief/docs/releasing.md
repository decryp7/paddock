# Releasing Debrief (and signed updates)

> Releases nothing until its GPUI version (roadmap 1706). The `bundle` and `release` jobs of `debrief.yml` that built, checked and
> published the installers are gone; the bundler of the GPUI apps brings the checks back. This page tells how it was done.
> The scripts of `scripts/ci` that it names, the start-up benchmark among them, are gone too.

A `v*` tag on `main` runs `.gitea/workflows/debrief.yml (repo root)`: the `bundle` jobs build the installers on Linux,
Windows and macOS, and the `release` job publishes a Gitea release with the installers, release notes
(`RELEASE_NOTES.md`, from git-cliff), SBOMs and `latest.json`, the release information Debrief's updater reads.
Installers are built only for tags, the nightly run of `main` and manual runs (*Run workflow* on `build`,
`workflow_dispatch`); pushes and pull requests check the code without them. To try installers before tagging,
start the workflow by hand or take them from the latest nightly run's artifacts.

```sh
git tag v1.2.0 && git push --atomic origin main v1.2.0
```

Push the release commit and its tag together (`--atomic`): the `plan` job of the push-to-main run asks the server
whether a `v*` tag points at the commit and, if so, skips that run (notice: "commit is tagged vX; the tag run is the
gate"), because the tag run checks the same commit and is the gate for the release. If the tag is pushed later, the
main run has already started and simply runs as before. The nightly runs (`build`, `bench`, `corpus`, and the weekly
`mutants`) skip while `main` is unchanged since their last fully green run: a green run saves a cache key
`<workflow>-green-<sha>` that the next scheduled `plan` looks up. Manual runs, tags, pull requests and untagged pushes
always run; fuzzing runs every night (each run explores new inputs).

The version in the tag must match `app/src-tauri/tauri.conf.json` / `Cargo.toml` (it is what Debrief compares
against). Pre-releases are not offered to users: updaters read `latest.json` of the *latest* release.

## What an installer contains

Besides the app, every installer ships the helper processes Debrief starts (built by `node app/scripts/build-sidecars.mjs`,
which `tauri build` runs): the store worker, the plugins binary, the AI worker, and the official prebuilt
**libduckdb** next to the store worker (a `lib/` resource folder). The release jobs fetch libduckdb from the pinned,
SHA-256-checked download in `crates/debrief-store-duck/scripts/fetch-libduckdb.sh`; the sidecar build does the same
through `app/scripts/libduckdb.mjs` when `DUCKDB_LIB_DIR` is not set. If the library is missing at run time, Debrief says
so in a clear message instead of failing to start the store. Third-party plugin packages are signed with their
publishers' own keys, not with the updater key (see [plugin-sdk.md](plugin-sdk.md)).

## How updates work

- **Opt-in.** Debrief never checks on its own unless the user turns on Settings ▸ Updates ▸ "Check for updates
  automatically" (off by default). Help ▸ Check for updates… always works.
- **One endpoint.** A check is one HTTPS GET of
  `https://dev.decryptology.net/decryp7/paddock/releases/download/debrief-latest/latest.json`
  (`plugins.updater.endpoints` in `tauri.conf.json`; the moving `debrief-latest` release that every `debrief-v*` tag
  run replaces). Releases are signed with the Paddock family's updater key only; copies installed before Debrief moved
  to the monorepo cannot verify it and are reinstalled once by hand (every release's First launch notes say so). It carries no
  identifier or usage data; the server sees the IP address and the user agent `tauri-plugin-updater/<version>`.
- **Signatures are mandatory.** Every update is verified with the minisign public key built into the app
  before it is installed, and `requireSignedVersion` binds each signature to the version it was made for
  (GHSA-j38x-g3m3-95fr). A build made without the public key shows "Updates are not available in this build"
  and never checks; nothing unsigned is ever installed.
- **Flow.** Check → version, notes and size → download (progress, cancel) → verified → "Restart to update"
  or "Install when Debrief quits". The install runs after Debrief has closed its windows and plugins.

`latest.json` (written by the shared `conformance/release/latest-json.mjs`):

```json
{
  "version": "1.2.0",
  "notes": "…RELEASE_NOTES.md…",
  "pub_date": "2026-10-17T12:00:00Z",
  "platforms": {
    "windows-x86_64-nsis": { "url": "https://…/releases/download/v1.2.0/DEBRIEF_1.2.0_x64-setup.exe", "signature": "…", "size": 41234567 },
    "windows-x86_64":      { "url": "…/DEBRIEF_1.2.0_x64-setup.exe", "signature": "…", "size": 41234567 },
    "darwin-aarch64-app":  { "url": "…/Debrief.app.tar.gz", "signature": "…", "size": 39000000 },
    "darwin-aarch64":      { "url": "…/Debrief.app.tar.gz", "signature": "…", "size": 39000000 },
    "linux-x86_64-deb":    { "url": "…/DEBRIEF_1.2.0_amd64.deb", "signature": "…", "size": 38000000 },
    "linux-x86_64-rpm":    { "url": "…/Debrief-1.2.0-1.x86_64.rpm", "signature": "…", "size": 38000000 }
  }
}
```

These are Tauri v2 updater artifacts (`bundle.createUpdaterArtifacts: true`): the installers themselves plus
a `.sig` each, and `Debrief.app.tar.gz` on macOS. Debrief does not use v1-compatible zip bundles (the updater is built
without its `zip` feature). `size` is Debrief's addition, shown before downloading. The app re-validates the file
(semantic version, https URLs, minisign signatures, bounded notes) and refuses it otherwise.

## One-time set-up: the signing key

1. Generate a key pair (on a trusted machine, with a strong password):

   ```sh
   cd app
   npx tauri signer generate -w ~/.tauri/debrief-updater.key
   ```

   This writes the private key `debrief-updater.key` (encrypted with the password) and the public key
   `debrief-updater.key.pub`.

2. Set three **repository secrets** in Gitea (Settings ▸ Actions ▸ Secrets):

   | Secret | Value |
   | --- | --- |
   | `TAURI_SIGNING_PRIVATE_KEY` | the contents of `debrief-updater.key` |
   | `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | its password |
   | `TAURI_UPDATER_PUBKEY` | the contents of `debrief-updater.key.pub` |

   The bundle jobs then build with `createUpdaterArtifacts` and the public key (passed as
   `tauri build --config`, and as `TAURI_UPDATER_PUBKEY` for `option_env!` in `updater.rs`). Without the
   secrets (forks, pull requests) the installers are built unsigned for updates and the app reports
   "Updates are not available in this build"; the release job then publishes no `latest.json`.

   The committed `tauri.conf.json` keeps `pubkey` empty and does not set `createUpdaterArtifacts`, so local
   `npx tauri build` works without the private key. To build an updatable app locally, export the three
   variables above and pass the same `--config` as CI.

3. **Back up the private key and its password** (e.g. a password manager plus an offline copy). Never commit
   it, never put it in a `VITE_`/`NG_` variable or anything bundled into the UI.

**If the private key is lost**, no further update can be signed for the key built into existing
installations: users must download and install the next version by hand (it carries the new public key).
**If it leaks**, generate a new pair, publish a release signed with the new key, and tell users to reinstall
from the releases page; revoke the old secrets.

## Before tagging (rule 54)

- [ ] **`debrief.yml` dispatch with bundles green** (Actions > debrief > Run workflow, `bundles` on): open the run and check that the three `bundle (...)` jobs ran and passed (Debrief has no verdict job yet). A green run whose `bundle` jobs were skipped proves nothing about the release path (rule 54).

- [ ] **macOS start-up benchmark, run by hand** (Paddock rule 16; user decision 2026-11-25). CI no longer runs it: the CI Mac
  is a LaunchDaemon with no window server (ADR 0120), where the app cannot start. On a Mac with a login session (not over
  SSH), with no heavy build running, from the repository root at the commit to be tagged:

  ```sh
  npm ci && npm run build -w ui
  (cd apps/debrief/app && DEBRIEF_CARGO_PROFILE=debug npx tauri build --debug --bundles app --config src-tauri/tauri.sidecars.conf.json)
  cd apps/debrief
  app=$(find target/debug/bundle/macos -maxdepth 1 -name '*.app' | head -n 1)   # or <your build.target-dir>/debug/bundle/macos
  node scripts/ci/startup-bench.mjs "$app" --runs 5 --out startup-timings.json
  ```

  It checks the medians against `scripts/ci/startup-budgets.json`. Exit 0 passes; 1 means a mark is over its budget (fix it
  before tagging); 6 means not measured (the app did not start or logged no timings), which is never a pass. The same
  checkout can run the other half of the macOS smoke: `bash scripts/ci/macos-smoke.sh "$app"` (launch and quit within 10 s).

Debrief builds its installers in `debrief.yml` (not through `app-release.yml`), so there is no verdict job there yet: read the `bundle` jobs of the run instead.

## Checking a release

- `latest.json` is attached to the release and lists every platform; `cat` output is in the release job log.
- An installed older version: Help ▸ Check for updates… shows the new version, notes and size; download,
  then Restart to update.
- `node --test scripts/release` tests the manifest generator; `cargo test -p debrief-app --lib updater` tests the
  client side (parsing, typed errors, the state machine, the "not available" build).

## macOS bundles must be ad-hoc sealed

Every Tauri app in the suite needs `bundle.macOS.signingIdentity: "-"` (Debrief: `app/src-tauri/tauri.macos.conf.json`)
and a CI step that verifies the result. Without it the bundle is only linker-signed (`flags=0x20002(adhoc,linker-signed)`,
`Sealed Resources=none`), and Gatekeeper reports a quarantined download as "Debrief.app is damaged and can't be opened"
(v1.0.0 shipped like this; fixed in 1.0.1). `scripts/ci/macos-verify-bundle.sh` runs after the macOS bundle step and
fails the job unless `codesign --verify --deep --strict` passes on the `.app` and on the `.app` inside the DMG, the
signature is not linker-signed only, resources are sealed and every nested Mach-O (sidecars, `libduckdb.dylib`) verifies.

### Hardened runtime is off for ad-hoc builds

`tauri.macos.conf.json` sets `bundle.macOS.hardenedRuntime: false`. Reproduced on 1.0.1: an ad-hoc binary signed with the
hardened runtime enforces library validation, and dyld then refuses the bundled `libduckdb.dylib` ("code signature ... not
valid for use in process: mapping process and mapped file (non-platform) have different Team IDs"; the store worker aborts
three times and is quarantined). Re-signing the library ad hoc (`app/scripts/build-sidecars.mjs`, `adhocSign`) removes the
Team ID mismatch but is not enough: library validation also rejects an ad-hoc library. Without the hardened runtime the
ad-hoc worker loads it. A hardened runtime brings nothing to a build that cannot be notarized.

When `APPLE_SIGNING_IDENTITY` names a Developer ID, the CI bundle step passes `{"bundle":{"macOS":{"hardenedRuntime":true}}}`
as a config override (required for notarization); then every bundled library must carry the same Team ID, which
`macos-verify-bundle.sh` checks. The script also runs `debrief-store-worker --self-test` and `debrief-plugins --manifests`
from the built `.app` and the DMG copy, so a load failure fails the job.

## First launch note

The apps are not signed or notarized: updates are protected by the family update key, and paid certificates would be needed to remove the OS warnings (decision 2026-11-05). The release workflow appends a "First launch" section to every release's notes (and so to `latest.json`) explaining **Open Anyway** (macOS) and **More info > Run anyway** (Windows SmartScreen).

<!-- paddock:block releasing rev=b41eea16 -->
## Releasing from a tag

Releases are made by CI from the tag `debrief-vX.Y.Z`, never from a workstation (rule 9). A local build for you to try is
fine; it is never published.

1. Make sure `main` is green in CI and the version in `tauri.conf.json`, `Cargo.toml` and `package.json` agree. The release
   notes are generated from the commits since the previous `debrief-v*` tag (git-cliff); there is no committed changelog
   file to update.
2. Before tagging (rule 25): `cargo deny check advisories`, one CI build with bundles (the workflow's manual run), the
   icon check, signing secrets stripped of whitespace, and the release notes' "First launch" section (until the apps are
   signed).
3. Request the tag, never push it: run the `tag` workflow (`.gitea/workflows/tag.yml`, `workflow_dispatch` with `tag` =
   `debrief-vX.Y.Z` and `sha` = the full commit id; API: `POST /api/v1/repos/decryp7/paddock/actions/workflows/tag.yml/dispatches`
   with `{"ref":"main","inputs":{"tag":"...","sha":"..."}}`). It checks that the commit is on origin, is not `[skip ci]`, that
   the tag is new, that the version matches and that the app's workflow is green on exactly that commit, then the release
   bot pushes an annotated tag. Tag protection refuses any other pusher. This is a guard rail against mistakes, not a security boundary: any repo writer can
   dispatch from their own ref and repo secrets reach non-fork runs (single-user setup, ER-37). Only a full CI run counts (a
   push to main, or a run whose plan job logged `plan mode: full=true`), and the commit must be on `main` or `release/*`. The tag workflow runs the gates
   again, builds the installers on all platforms, verifies the macOS bundle (`codesign --verify --deep --strict` on the .app
   and the DMG), publishes the release with its notes and `latest.json`.
4. After the release: install the published build (not the CI artifact) and run the app's installed-app verify script.
<!-- /paddock:block releasing -->

<!-- paddock:block first-launch rev=e18d3f38 -->
### First launch

Debrief is not code-signed yet, so your system may warn the first time you open it.

- **macOS:** first drag Debrief from the disk image to Applications and open it from there. The first time, macOS says "“Debrief” Not Opened": choose **Done** (not Move to Trash). Open System Settings > Privacy & Security, scroll down to "“Debrief” was blocked to protect your Mac." and choose **Open Anyway**. macOS asks once more, "Open “Debrief”?": choose **Open Anyway** again, then enter an administrator's name and password. You do this once; later starts open normally. If the button is missing, open Debrief again first.
- **Windows:** if SmartScreen says "Windows protected your PC", choose **More info > Run anyway**.
<!-- /paddock:block first-launch -->
