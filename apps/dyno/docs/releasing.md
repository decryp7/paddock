# Releasing Dyno

A `dyno-v*` tag on `main` starts [.gitea/workflows/dyno-release.yml](../../../.gitea/workflows/dyno-release.yml). That file only calls [app-release.yml](../../../.gitea/workflows/app-release.yml), which is the same for every app: it tests, builds, signs, checks and publishes.
Started by hand, the same workflow is a rehearsal: it has a throw-away key, publishes nothing, and builds in the folders that other jobs use as well. With `as_tag=true` it builds the packages as a tag does:
in new, empty folders and with a `./dev` that main published, or one made in the same job when there is none (rule 78). Both compile from the shared compile cache. Without `gates=true` it leaves out the first two jobs of this list.

| Job | What it does | What it lacks |
|---|---|---|
| `gates` | Dyno's tests on the three systems (`ci.yml`) | any key |
| `setup-windows-tests` | tests on Windows what `paddock-setup` refuses, the program that works as an administrator | any key |
| `bundle` | builds the packages of one system; on macOS it seals them with our own certificate | the key for updates |
| `sign` | signs every package with the key for updates, with `minisign` and nothing of ours beside the key | our code |
| `check` | looks at every signed file with the code that an installed Dyno uses, and writes the notes and `latest.json` | a key, a right to write |
| `publish` | makes the release's page, hidden until every file is there; `latest.json` comes last | the key |

Each job names its files by their SHA-256 for the next one, and a file that was changed on the way is refused.

**When a job of a release is red:** if the cause is a machine, a secret or the server, repair that and run the failed jobs of that same run again. If it is in the code, this version isn't published: a tag
never moves, so repair the code and release a higher number. A release starts from its tag alone; started by hand on a tag, the workflow
refuses. A page that people have seen is never changed: a run that built other files ends red and says so. Then release a higher number.

**The Mac:** one run at a time seals there. The job locks the keychain again and closes its disk images however it ended. When the runner itself was killed, do it by hand; the two commands
stand in the workflow beside that step.

## What a release contains

- **Windows:** `Dyno_<version>_x64-setup.exe`, installed for everybody on the computer.
- **macOS:** `Dyno_<version>_aarch64.dmg` to install from, and `Dyno.app.tar.gz` for updates.
- **Linux:** `Dyno_<version>_amd64.deb`, `Dyno_<version>_amd64.AppImage` and the sources of the AppImage's starter, for its licence.
- A `.sig` file beside each of them.

Each package holds the window, the agent, the command `dyno`, the two benchmark programs and the helper. [bundle.toml](../app/src-tauri/bundle.toml) says what goes in. The bundler
(`crates/paddock-bundle`) opens each finished package, compares it with that file and starts the programs in it. The AppImage can't install the helper: Dyno says so and names the .deb.

**A package to try,** made by hand: `./dev bundle make` builds Dyno for the system it runs on, and `./dev bundle tools` fetches what that needs. It needs no key. Its
name has `.dev` in it, and it can't update itself. Only `./dev bundle make --release` makes packages for everybody; that needs the public key, the
commit in `PADDOCK_BUILD_COMMIT` (`git rev-parse HEAD`) and, on a Mac, our seal.

**macOS: the seal.** Dyno is sealed with our own certificate, which lives in the keychain of the Mac that builds ([dev-setup.md](../../../docs/dev-setup.md)). Every version has the same
seal, so macOS keeps the rights that a person gave Dyno when it updates itself. A release without this seal is refused. Apple doesn't know the certificate, so the first start needs
the steps under "First launch" below.

**macOS: the helper.** The password prompt copies it to `/Library/PrivilegedHelperTools`. The agent knows the helper's SHA-256 from its own build and refuses any other file.

## How Dyno's updates work

What a person sees is in the [user guide](user-guide.md#updates). The code is `crates/paddock-updater`, `crates/paddock-setup` and the kit's page (`kit/paddock-desktop/src/updates.rs`).

- **On, with a switch.** Dyno looks by itself a minute after the start, then daily, until the person turns that off (decided on 3 November 2026: useful network features are on, each with a
  switch and a note of what goes where). "Check now" always works. A check is one HTTPS request for
  `https://dev.decryptology.net/decryp7/paddock/releases/download/paddock-dyno-latest/latest.json`. It says nothing about the computer or the person.
- **Nothing without asking.** Download and install are a click each.
- **Signatures are mandatory.** Every package is checked with the public key built into the app, once after the download and again before it is installed. The signature names the file and the
  version: a package of another app, another version or another kind is refused, and so is a version that isn't newer.
- **Each package replaces its own kind.** The app and the AppImage are replaced in their folder, without an administrator. For the `.deb` `pkexec` asks for the password, and `paddock-setup`
  checks the file again with raised rights before `dpkg` gets it. On Windows `paddock-setup.exe` does the same behind one permission prompt and starts the installer.
- **Nothing of Dyno runs while its files are replaced.** Before an install the agent ends, the service's too, and an end that isn't proven refuses the update. The new version starts the
  service again; Dyno does it itself when it stays. After an install at a quit it registers the new agent with macOS; if macOS refuses, the next start of Dyno does it.
- **A failed install changes nothing.** The old version starts again and says why.
- A version like `1.2.0-rc.1` gets a page to download it from. No installed copy updates to it.
- To take a bad release back, release the old code under a higher number.

## The key for updates

All apps of the family share one key. It stands in the secrets of the repository `decryp7/paddock`:

| Secret | What it is |
|---|---|
| `PADDOCK_TAURI_SIGNING_PRIVATE_KEY` | the private key: minisign's key file in base64 |
| `PADDOCK_TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | its password |
| `PADDOCK_TAURI_UPDATER_PUBKEY` | the public key: minisign's `.pub` file in base64 |
| `BUILD_INPUTS_TOKEN` | reads our package store (packing tools, `minisign`) |

Only the step "Sign the packages" sees the private key, and only in a run for a tag. Before the first package it signs a small sample and checks it with the public key.

The key is kept in the password manager and in a copy without a network, never in a repository or a test VM. **If it is lost,** nobody can sign an update for the installed copies any more:
people install the next version by hand. **If somebody else may have it,** make a new pair, set the three secrets, publish a release, tell people to install it from the releases page and
revoke the old secrets.

## Once, before the first release: the page that installed copies read

Without it, `publish` stops before anything is published. Dyno has it. For an app that has none, the `tag` workflow makes it before the app's first tag. If the server refuses that, the workflow
makes no tag and says so. Then a person makes the page once, about 2 minutes, and starts the workflow again:

1. On the server, open the repository's "Releases" and choose "New release". Tag: `paddock-dyno-latest`, target: `main`, title: "Dyno: the newest version", marked as a pre-release.
   Publish it without a file.
2. When the server refuses the tag, allow yourself this one name in the repository's settings under "Tags", do step 1 and take the permission back.

## Before tagging

In this order. What people look at comes first, because every later change is a new commit with new runs. "The branch" is the one that brings the release.

1. In [CHANGELOG.md](../CHANGELOG.md), join `[Unreleased]` with the version's section: `## [1.2.0] - <date>`. It becomes the text of the
   release's page and of "What's new". Somebody who didn't write it reads it, and compares it, the feature list and the manuals with the code. It
   names no roadmap number and no name that only the code knows. `./dev branches open` shows no repair of Dyno that hasn't landed.
2. Set the version in `apps/dyno/Cargo.toml` and run `./dev locks sync`, then `./dev locks guard`: they take every lock file, those of the fuzz programs too, which
   Dyno's own build doesn't touch. `active` in [docs/ci-active-apps.toml](../../../docs/ci-active-apps.toml) names `dyno`; without it CI
   does nothing for Dyno, and the release ends red. The last nightly is green.
3. **Dress rehearsal:** `./dev ci dispatch dyno-release.yml --ref <branch> --input gates=true --max 30m`. Every job but `publish` has to be green.
   In the first release after a change to how a tag builds (rule 78) add `--input as_tag=true`: otherwise the tag itself is the first to build that way, and a fault there uses up the version number.
   A rehearsal never gets the key for updates, its password or the public key, so it can't show that these three arrive: only a tag reads them. A test compares their names on the whole way
   (`tools/paddock-dev/tests/it/app_release.rs`). If one is missing on a tag all the same, nothing is published, and the next try needs a new version number.
4. Go through the checks by hand below, with the packages of that rehearsal. A failure blocks the tag. Measure the overhead numbers in [architecture.md](architecture.md) again on a quiet
   machine (roadmap G13), and look whether the pictures in `docs/screenshots/window` still show the pages as they are.
5. **The release commit.** The branch holds the newest `main`, and `docs/gates.toml` has no `[[register_growth]]` block that `main` has too (`./dev land` would take it out in a commit of its own). Set the
   day of the tag in the changelog and renew the status line of the README. From here until step 7 nothing else lands.
6. **Two runs on exactly this commit,** started by hand, side by side. The tag asks for both:
   - `./dev ci dispatch ci.yml --ref <branch> --input os_full=true --max 30m`: every test on every system. The run that `./dev land` starts by itself tests only what the branch changes, and the tag refuses it.
   - the rehearsal of step 3 once more.

   A test that passed only at its second try (FLAKY) counts as red for the tag. When the landing accepts the run all the same (`./dev ci verdict --landing --workflow ci.yml --sha <commit>`), land first
   (step 7), because the landing waits for every unfinished run of its commit. Then run the failed tests (`--input since_run=<run>`), and after them the whole run again. A rehearsal starts again, whole.
   When a machine was the cause and not a test, run the failed jobs again once. The tag accepts that only for a few causes, so ask before you land:
   `./dev ci verdict --tag --app dyno --workflow ci.yml --sha <commit>`. Without "full green" the whole run is due again.
7. When the run of `ci.yml` is green, land with `./dev land <branch>@<commit>`. It takes that run and adds no commit.
8. With the packages of the second rehearsal: the commit, one start and one quit on each system. The checks of step 4 still count when only texts and `docs/gates.toml` changed since; after a change of a program, those that it can touch are due again.
9. Ask for the tag on that same commit ("Releasing from a tag" below).

### Checks by hand

- **Install and update:** the rows with 24 of [testing-manual.md](testing-manual.md#install-and-update-in-a-throwaway-vm).
- **macOS, rights after an update** (10 minutes): install one version, give Dyno Full Disk Access, update to the next one, and see that it still has the right.
- **macOS, the agent's view** (ADR [0026](adr/0026-macos-sockets-from-the-kernel-list.md)), in your own login session, because CI's Mac has none (ADR 0120, ER-60): install Dyno, let the
  start at login start the agent, open Network and see a connection of a program other than Dyno, and no "only its own sockets" message. Only this proves that the installed agent sees the
  whole list; a start from a terminal doesn't count.
- **The commit:** with each installed package, `dyno agent --version` and Dyno's About window name the rehearsal's commit. Where `dyno` lies on each system: [cli.md](cli.md).
- **Starts and quits**, on each system: start Dyno, open a few pages, choose "Quit and stop measuring". No program of Dyno is left, and the next start reports no crash.
- **Benchmarks on Linux:** the benchmark unit check on Linux, by hand on a Linux machine with a user session (CI skips it: no CI container has a systemd user manager; user decisions 159, 2026-11-29, and 293, 2026-12-07, in chat). Before a Dyno tag, on a Linux machine where you are logged in (`systemctl --user is-system-running` prints `running` or `degraded`; on a headless machine run `sudo loginctl enable-linger $USER` first and set `XDG_RUNTIME_DIR=/run/user/$(id -u)`), in `apps/dyno` of the tagged commit: `cargo test -p dyno-agent --test bench_units -- --ignored --test-threads=1` (ADR 0030 D5). All three tests must pass. A failure blocks the tag: set `LINUX_UNITS_VERIFIED` to false in `crates/dyno-agent/src/bench.rs` or fix it.
- **Benchmarks on real hardware:** Release items that need hardware this repository's agents do not have, for the benchmark tool (ADR 0030): run each benchmark (processor, memory, disk, graphics) in each installed build: every one ends with one result, done or unavailable with a reason, its numbers are above zero, and the disk test leaves nothing in its folder; verify direct I/O on a **Windows** and on a **Linux** runner (the disk test must report "Direct I/O: yes" on the system drive, or say why not, and leave no scratch file). A failure blocks the tag.
- **Power:** Run the power checks of [ADR 0032](adr/0032-power-keep-awake-wake-on-lan-idle-actions-energy.md) (P12) on those packages, in the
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

## Windows Security false positives (`paddock-setup.exe`)

The apps stay unsigned (decision 2026-11-05, kept 2026-11-08). Windows Security's machine-learning model has flagged `paddock-setup.exe` once
(`Trojan:Win32/Bearfoos.A!ml`, one VM install in six of the 1.1.0 release candidate, 2026-11-08, with the signatures of 2026-11-02; the research note is not in the tree, so the facts used here are stated inline). A verdict is per file hash, so the program is built
to keep its bytes:

- **Its own version.** `paddock-setup` has the version of its crate (`crates/paddock-setup/Cargo.toml`), not the app's. `FileVersion` and the
  installer's `check-version` use it (read from the embedded file at compile time, include v5). Change the crate version only when the program's
  code or constants change; an app release alone leaves the hash as it was.
- **Deterministic link and paths.** `build.rs` links with `/Brepro` and `/DEBUG:NONE`. In every program that people get, the bundler gives other names to the folders of the build
  (`--remap-path-prefix`: `/cargo`, `/rust`, `/paddock`, `/paddock-target`), and it refuses a program that still holds the name of a person's folder on the computer that built it. It also compares the
  finished program's version and product name. **Nothing compares its bytes from release to release today.**
- **What was measured (2026-11-08).** On a Mac with `cargo xwin` (rustc 1.99.1, cargo-xwin-xwin 0.23.1; the toolchain is the floating `stable` channel, so the hash changes
  whenever the toolchain does): the same commit built three times from clean target folders, with app versions 1.1.1, 1.2.0 and 1.3.0, gave the same
  sha256 (see the commit body of the change). One of the three was built from a second checkout path. **Not measured:** the Windows runner
  (rust-lld via plain cargo), and equality between that build and the Mac's. Do it before the first release that relies on it: build it twice
  from two checkout folders and compare the SHA-256 of the two programs; then fill
  `crates/paddock-setup/released-hashes.json`.

**After each tag** (once per release, from the tag's installer):

1. Take `paddock-setup.exe` out of the installer with 7-Zip. Compute its SHA-256: `certutil -hashfile paddock-setup.exe SHA256`. If the value equals the previous release's, the earlier verdict carries over: record
   that and stop here for `paddock-setup.exe`; still submit the installer (step 3).
2. Submit `paddock-setup.exe` (the file of step 1) at <https://www.microsoft.com/wdsi/filesubmission>
   as a **software developer**, choosing "Incorrectly detected as malware/malicious", with the detection name seen in the evidence, the file's
   sha256 and a one-line description ("per-machine installer helper of the Dyno desktop app, built from a public tag").
3. Submit the setup installer (`Dyno_<version>_x64-setup.exe`) the same way.
4. Add the sha256 of step 1 to `crates/paddock-setup/released-hashes.json` under the app's identifier and the program's version. It is a record for
   people: no program reads the file today.
5. Record the submission ids, the date and Microsoft's determination in the release log (the release's engineering notes, as `release-1.1.0-engineering-notes.md` was) when
   it arrives (days, not hours). Also read VirusTotal's tags for both files ("obfuscated", "detect-debug-environment") and note them.

<!-- paddock:block releasing rev=c34b99ba -->
## Releasing from a tag

Releases are made by CI from the tag `dyno-vX.Y.Z`, never from a workstation (rule 9). A local build for you to try is
fine; it is never published.

1. Make sure `main` is green in CI and the version in `Cargo.toml` is the new one. The release notes are the section
   `## [X.Y.Z] - <date>` of the app's `CHANGELOG.md`. Write it for the people who use the app. Without it the tag is refused.
2. Before tagging (rule 25): `cargo deny check advisories`, one CI build with bundles (the workflow's manual run), the
   icon check, signing secrets stripped of whitespace, and the release notes' "First launch" section (until the apps are
   signed).
3. Request the tag, never push it: run the `tag` workflow (`.gitea/workflows/tag.yml`, `workflow_dispatch` with `tag` =
   `dyno-vX.Y.Z` and `sha` = the full commit id; API: `POST /api/v1/repos/decryp7/paddock/actions/workflows/tag.yml/dispatches`
   with `{"ref":"main","inputs":{"tag":"...","sha":"..."}}`). It checks that the commit is on origin, is not `[skip ci]`, that
   the tag is new, that the version matches, that the changelog has the version's notes and that the app's workflow is green on exactly that commit, then the release
   bot pushes an annotated tag. Tag protection refuses any other pusher. This is a guard rail against mistakes, not a security boundary: any repo writer can
   dispatch from their own ref and repo secrets reach non-fork runs (single-user setup, ER-37). Only a full CI run counts (a
   push to main, or a run that covered what a push to main does), and the commit must be on `main` or `release/*`. The tag workflow runs the gates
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
