# Releasing Dyno (and signed updates)

> **Dyno can't be released yet.** The packages can be built and compared, but the release workflow is missing: the one that builds them with
> the key for updates, signs them and publishes them with `latest.json` (roadmap 1706). "What has to be there first" lists it. The steps
> below it are those that stay the same.

## What the packages are

`./dev bundle make` builds Dyno and makes its packages for the system it runs on, from one file:
[`app/src-tauri/bundle.toml`](../app/src-tauri/bundle.toml). It compares each package with that file and starts each program in it. Each system
makes its own packages; `./dev bundle tools` fetches what that needs. No key is needed.

| System | Package | For updates |
| --- | --- | --- |
| Windows | `Paddock Dyno_<version>_x64-setup.exe`, installs for every user of the PC in Program Files | the same file |
| macOS | `Paddock Dyno.app`, sealed "ad hoc" | `Paddock Dyno.app.tar.gz` |
| Debian, Ubuntu | `Paddock Dyno_<version>_amd64.deb` | the same file |
| Other Linux | `Paddock Dyno_<version>_amd64.AppImage` | the same file |

- **A package to try** says `updates = false` in `bundle.toml`. Its name then has `(no updates)` in it, it has no key and can't update
  itself. The bundler refuses to make a release from it.
- **The version** stands in one place, `[workspace.package]` of [`Cargo.toml`](../Cargo.toml).
- **macOS:** the app isn't notarised, so people open it once through Privacy & Security > Open Anyway. While it is sealed "ad hoc", the
  hardened runtime stays off (Paddock rule 23).
- **Beside the app** each package brings `paddock-dyno-agent`, `dyno`, `paddock-dyno-bench`, `paddock-dyno-bench-gpu` and
  `paddock-dyno-helper`. The AppImage can't install the helper.

## What has to be there first

1. `updates = false` goes out of `bundle.toml`, and the release builds with the public key. Then `app::spec()` has `updates`.
2. A workflow for the tag `dyno-v*` that builds on the three systems with the key, signs the packages and publishes them with `latest.json`.
3. The macOS helper is signed (roadmap 1597), see [below](#the-helpers-signature-macos-and-how-to-test-it-locally).
4. The rows about updates in [testing-manual.md](testing-manual.md#install-and-update-in-a-throwaway-vm) pass on each system.

## How Dyno's updates work

What a person sees is in the [user guide](user-guide.md#updates). The code is `crates/paddock-updater`, `crates/paddock-setup` and the kit's
page (`kit/paddock-desktop/src/updates.rs`).

- **On, with a switch.** Dyno looks by itself a minute after the start, then daily, until the person turns that off (decided on 3 November 2026:
  useful network features are on, each with a switch and a note of what goes where). "Check now" always works. A check is
  one HTTPS request for `latest.json`. It carries nothing about the person or the computer.
- **Nothing without asking.** Download and install are a click each.
- **Signatures are mandatory.** Every package is checked with the public key built into the app, once after the download and again before it is
  installed. The signature names the file and the version: a package of another app, another version or another kind is refused, and so is
  a version that isn't newer.
- **Each package replaces its own kind.** The app and the AppImage are replaced in their folder, without an administrator. For the `.deb`
  `pkexec` asks for the password, and `paddock-setup` checks the file again with raised rights before `dpkg` gets it. On Windows
  `paddock-setup.exe` does the same behind one permission prompt and starts the installer.
- **Nothing of Dyno runs while its files are replaced.** Before an install the agent ends, the service's too, and an end that isn't proven refuses
  the update. The new version starts the service again; Dyno does it itself when it stays. After an install
  at a quit it registers the new agent with macOS; if macOS refuses, the next start of Dyno does it.
- **A failed install changes nothing.** The old version starts again and says why.

## Signing: the family updater key

Dyno's updates are signed with the **Paddock family key**, not a key of its own. The secrets live once, in the **paddock** repository
(`decryp7/paddock`, Settings > Actions > Secrets):

| Secret in `decryp7/paddock` | Value |
| --- | --- |
| `PADDOCK_TAURI_SIGNING_PRIVATE_KEY` | the family private key |
| `PADDOCK_TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | its password |
| `PADDOCK_TAURI_UPDATER_PUBKEY` | the matching public key; a build reads it as `PADDOCK_UPDATE_PUBKEY` |
| `RELEASE_TOKEN` | a Gitea access token with `write:repository`, used to publish the release. It is a **user-level secret of `decryp7`** (Settings > Actions > Secrets of the user), so it does not appear in the repository's list |

The key is generated, backed up (password manager plus an offline copy) and rotated for the whole family, never per app and
never in this app's folder. It is never committed and never in a test VM. Tests use throwaway keys.

**If the private key is lost**, no further update can be signed for the key built into installed copies: users install the
next version by hand. **If it leaks**, generate a new pair, publish a release signed with the new key, tell users to
reinstall from the releases page, and revoke the old secrets.

## Before tagging

In this order, on one commit:

1. Bump the version in `[workspace.package]` of `apps/dyno/Cargo.toml` (and the lock file). In the same commit update the README's status and
   date the section of `CHANGELOG.md` (`## [1.2.0] - <date>`, never "Unreleased"). `main` is green.
2. Build the packages of that commit in CI on all three systems, with the key, and see that each one was made and compared. A green run that
   made no package proves nothing about the release (rule 54).
2c. The benchmark unit check on Linux, by hand on a Linux machine with a user session (CI skips it: no CI container has a systemd user manager; user decisions 159, 2026-11-29, and 293, 2026-12-07, in chat). Before a Dyno tag, on a Linux machine where you are logged in (`systemctl --user is-system-running` prints `running` or `degraded`; on a headless machine run `sudo loginctl enable-linger $USER` first and set `XDG_RUNTIME_DIR=/run/user/$(id -u)`), in `apps/dyno` of the tagged commit: `cargo test -p dyno-agent --test bench_units -- --ignored --test-threads=1` (ADR 0030 D5). All three tests must pass. A failure blocks the tag: set `LINUX_UNITS_VERIFIED` to false in `crates/dyno-agent/src/bench.rs` or fix it.
2d. The agent-launch check on macOS, by hand in your own login session (CI can't measure it: its Mac has no login session, ADR 0120, ER-60). Install
   the built app, let the start at login start the agent, open the page Network and see that it lists a connection of a program other than Dyno
   and no "only its own sockets" message ([ADR 0026](adr/0026-macos-sockets-from-the-kernel-list.md)). Only this proves that the installed agent sees the whole list; a start from a terminal doesn't
   count. A failure blocks the tag.
2e. Release items that need hardware this repository's agents do not have, for the benchmark tool (ADR 0030): run each benchmark (processor, memory, disk, graphics) in each installed build: every one ends with one result, done or unavailable with a reason, its numbers are above zero, and the disk test leaves nothing in its folder; verify direct I/O on a **Windows** and on a **Linux** runner (the disk test must report "Direct I/O: yes" on the system drive, or say why not, and leave no scratch file). A failure blocks the tag.
3. Run the install and update plan, the rows with 24 of [testing-manual.md](testing-manual.md#install-and-update-in-a-throwaway-vm),
   on those packages.
3b. Run the power checks of [ADR 0032](adr/0032-power-keep-awake-wake-on-lan-idle-actions-energy.md) (P12) on those packages, in the
   release VM matrix and on real hardware. These three could not be verified with the test VMs, so they block the tag until done:
   - **Windows tray menu:** the Keep awake submenu (durations, display, While busy, Until a program quits), its header line, and the
     countdown entries ("Will sleep in 0:48", Cancel, Snooze 30 minutes) with the notification, in the real tray, with the Keep awake
     tray item on and off (Cancel must show with it off).
   - **Real sleep:** Sleep and Hibernate through the countdown on real hardware (the Windows VM has no sleep states, `powercfg /a`
     shows none): the computer sleeps and wakes, the idle rule re-arms only after new activity, and where a system cannot (hibernation
     off) the page says why. Windows `SetSuspendState`, macOS `pmset sleepnow`, Linux `systemctl suspend`.
   - **Real audio detection:** with a sound playing, `dyno idle` says audio is playing and the rule waits (Windows WASAPI sessions on
     the default playback device, macOS `coreaudiod`'s assertion, Linux "Playing audio" inhibitor); with it stopped the countdown
     starts. The Windows VM has no audio device, so only silence was seen there.
   Test VMs: revert the Windows VM to the `gui-session-tools` snapshot (not `clean-baseline`) and delete Tart clones afterwards.
4. Re-measure the overhead numbers in `docs/architecture.md` on a quiet machine (roadmap G13) and look whether the pictures
   in `docs/screenshots/window` still show the pages as they are.
5. Check that the section of `CHANGELOG.md` reads well.
6. Tag **that same commit** (below). Any later commit means steps 2 and 3 are run again.

## Cutting the release

1. *Before tagging* is done on the commit to release.
2. Request the tag `dyno-v<version>` for that commit; [below](#releasing-from-a-tag) says how. Never push it yourself, never build or upload a release
   from a workstation (ER-15), and never tag a commit whose message has `[skip ci]`.
3. Watch the run. It has to publish the packages, their signatures and `latest.json`, which the installed copies read.

## Windows Security false positives (`paddock-setup.exe`)

The apps stay unsigned (decision 2026-11-05, kept 2026-11-08). Windows Security's machine-learning model has flagged `paddock-setup.exe` once
(`Trojan:Win32/Bearfoos.A!ml`, one VM install in six of the 1.1.0 release candidate, 2026-11-08, with the signatures of 2026-11-02; the research note is not in the tree, so the facts used here are stated inline). A verdict is per file hash, so the program is built
to keep its bytes:

- **Its own version.** `paddock-setup` has the version of its crate (`crates/paddock-setup/Cargo.toml`), not the app's. `FileVersion` and the
  installer's `check-version` use it (read from the embedded file at compile time, include v5). Change the crate version only when the program's
  code or constants change; an app release alone leaves the hash as it was.
- **Deterministic link and paths.** `build.rs` links with `/Brepro` and `/DEBUG:NONE`; the bundle step (`scripts/stage-paddock-setup.mjs`, gone, last at commit `d4a3f7b985`) remapped the home folder,
  cargo home and checkout with `--remap-path-prefix` for this one build. The gate (`check-per-machine-installer.mjs`, gone too) failed a program without the
  full version resource (CompanyName, FileDescription, FileVersion, InternalName, LegalCopyright, OriginalFilename, ProductName), without the
  `asInvoker` manifest with `supportedOS`, with a different `FileVersion` than the crate's, or with a build path in it.
- **What was measured (2026-11-08).** On a Mac with `cargo xwin` (rustc 1.99.1, cargo-xwin-xwin 0.23.1; the toolchain is the floating `stable` channel, so the hash changes
  whenever the toolchain does): the same commit built three times from clean target folders, with app versions 1.1.1, 1.2.0 and 1.3.0, gave the same
  sha256 (see the commit body of the change). One of the three was built from a second checkout path. **Not measured:** the Windows runner
  (rust-lld via plain cargo), and equality between that build and the Mac's. Do it before the first release that relies on it: build it twice
  from two checkout folders and compare the SHA-256 of the two programs; then fill
  `released-hashes.json`.

**After each tag** (once per release, from the tag's installer):

1. Read the `paddock-setup.exe sha256` line of the bundle job's log. If it equals the previous release's, the earlier verdict carries over: record
   that and stop here for `paddock-setup.exe`; still submit the installer (step 3).
2. Submit `paddock-setup.exe` (extract it from the installer with 7-Zip, check the sha256) at <https://www.microsoft.com/wdsi/filesubmission>
   as a **software developer**, choosing "Incorrectly detected as malware/malicious", with the detection name seen in the evidence, the file's
   sha256 and a one-line description ("per-machine installer helper of the Dyno desktop app, built from a public tag").
3. Submit the setup installer (`Paddock Dyno_<version>_x64-setup.exe`) the same way.
4. Add the sha256 of step 1 to `crates/paddock-setup/released-hashes.json` under the app's identifier and the program's version. The next release's gate
   reads the program version at the previous `dyno-v*` tag: the same version without a record **fails** ("not measured"), a new version only warns.
5. Record the submission ids, the date and Microsoft's determination in the release log (the release's engineering notes, as `release-1.1.0-engineering-notes.md` was) when
   it arrives (days, not hours). Also read VirusTotal's tags for both files ("obfuscated", "detect-debug-environment") and note them.

## First launch note

The apps are not signed or notarized: updates are protected by the family update key, and paid certificates would be needed to remove the OS warnings (decision 2026-11-05). Every release's notes (and so `latest.json`) need a section "First launch" that explains **Open Anyway** (macOS) and **More info > Run anyway** (Windows SmartScreen).

## The helper's signature (macOS) and how to test it locally

The scripts went with the web page (30 December 2026); commit `968897dd93` still has them. The bundler will sign the helper (roadmap 1597).

The macOS helper that the one password prompt copies into `/Library/PrivilegedHelperTools` is verified by the elevated install
against a minisign signature made with the family update key (security review of the helper install; ADR 0027 amendment).

- The signature is made over the final, ad-hoc sealed helper under the file name `paddock-dyno-helper-<version>-<target triple>`. Its trusted comment
  carries that name, and the helper accepts only its own version and architecture.
- The key must be the same for the signature and for the build that gets `PADDOCK_UPDATE_PUBKEY`, or the install says the helper does not match its
  signature.
- The unit tests use the fixtures in `crates/dyno-helper-service/tests/fixtures/` (a throwaway key). To try a whole install without the family key,
  build and sign with a throwaway pair of your own, and keep both out of the repository.

<!-- paddock:block releasing rev=e85faa9d -->
## Releasing from a tag

Releases are made by CI from the tag `dyno-vX.Y.Z`, never from a workstation (rule 9). A local build for you to try is
fine; it is never published.

1. Make sure `main` is green in CI and the version in `Cargo.toml` is the new one. The release
   notes are generated from the commits since the previous `dyno-v*` tag (git-cliff); there is no committed changelog
   file to update.
2. Before tagging (rule 25): `cargo deny check advisories`, one CI build with bundles (the workflow's manual run), the
   icon check, signing secrets stripped of whitespace, and the release notes' "First launch" section (until the apps are
   signed).
3. Request the tag, never push it: run the `tag` workflow (`.gitea/workflows/tag.yml`, `workflow_dispatch` with `tag` =
   `dyno-vX.Y.Z` and `sha` = the full commit id; API: `POST /api/v1/repos/decryp7/paddock/actions/workflows/tag.yml/dispatches`
   with `{"ref":"main","inputs":{"tag":"...","sha":"..."}}`). It checks that the commit is on origin, is not `[skip ci]`, that
   the tag is new, that the version matches and that the app's workflow is green on exactly that commit, then the release
   bot pushes an annotated tag. Tag protection refuses any other pusher. This is a guard rail against mistakes, not a security boundary: any repo writer can
   dispatch from their own ref and repo secrets reach non-fork runs (single-user setup, ER-37). Only a full CI run counts (a
   push to main, or a run whose plan job logged `plan mode: full=true`), and the commit must be on `main` or `release/*`. The tag workflow runs the gates
   again, builds the installers on all platforms, verifies the macOS bundle (`codesign --verify --deep --strict` on the .app
   and the DMG), publishes the release with its notes and `latest.json`.
4. After the release: install the published build (not the CI artifact) and go through the hand list of the release.
<!-- /paddock:block releasing -->

<!-- paddock:block first-launch rev=e18d3f38 -->
### First launch

Dyno is not code-signed yet, so your system may warn the first time you open it.

- **macOS:** first drag Dyno from the disk image to Applications and open it from there. The first time, macOS says "“Dyno” Not Opened": choose **Done** (not Move to Trash). Open System Settings > Privacy & Security, scroll down to "“Dyno” was blocked to protect your Mac." and choose **Open Anyway**. macOS asks once more, "Open “Dyno”?": choose **Open Anyway** again, then enter an administrator's name and password. You do this once; later starts open normally. If the button is missing, open Dyno again first.
- **Windows:** if SmartScreen says "Windows protected your PC", choose **More info > Run anyway**.
<!-- /paddock:block first-launch -->
