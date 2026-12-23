# Report of the GPUI proofs (G1), state 23 December 2026 afternoon. Proof 2 is open: its runs wait for the landing.

Words: "shown" = a run or test showed it; "not shown" = nothing showed it. Evidence: `results/` (logs `ci-*-<run>.log`, `proof-<n>.txt`).

| Proof | Machine | Result | Agent time | Evidence |
|---|---|---|---|---|
| 1 Linux | d-gtr9, paddock-ci:v3, runs 11757, 11759, 11763, 11769 | Shown: lockfile with exactly the 14 approved crates added; cargo deny bans, licences, sources ok; build, 71 unit/window tests, 5 leak tests green; 200 window-test seeds, 0 red (11759); pictures; X11 (Xvfb): window, dialogs, pop-out, 4500 colours, llvmpipe; tray against a stand-in host green (after a fix of our test and a hardening of show_main); planted faults go red; blank-screen control repaired. Not shown: Wayland (headless weston has no seat, GPUI panics at gpui_platform_linux platform.rs:380; weston 13 has no fake seat), a real desktop, a real tray, a graphics card | about 6 h | proof-1.txt |
| 2 update jump | deb, AppImage (run 11818), NSIS (run 11819) | STOPPED by the user decision of 23 Dec (the Tauri apps are uninstalled, GPUI versions installed new; no jump needed). SHOWN on Linux: old Tauri demo 0.1.0 updated itself to the trial 0.2.0 at exit as deb (dpkg 0.2.0, no old file, clean uninstall, settings kept) and AppImage; wrong signature refused, old version stays. SHOWN on Windows: silent per-user setup with /S /UPDATE, download, verify, new setup started with /P /UPDATE /R /ARGS, its window opens, new files land. NOT SHOWN: the Windows setup ending (stayed open; the old program restarted with --update-now and kept re-downloading; cause not proven), one uninstall entry (query wrong), .app, GPUI to GPUI. | agent | ci-linux-11818.log, ci-win-11819.log |
| 3 Windows tests | Windows runner, runs 11758 to 11770 | Shown: 71 unit/window and 5 leak tests green (WARP, D3D11) in every run. 200 seeds: step written, not run on Windows yet (shown on Linux only). Pictures NOT MEASURED (0.3.0) | about 1 h | ci-win-*.log |
| 4 gpui-fast | this Mac | Builds with a Cargo.toml-only change; 49 of 50 ui tests pass; dyno::the_page_scrolls_under_a_widget_held_at_its_edge red 10 of 10 on gpui-fast, 0 of 10 on 0.3.0 (cause not searched; which matches macOS native not decided). Memory comparison invalid (read-back inside it) | about 2 h | proof-4.txt |
| 5 timeline memory | this Mac | Instance-buffer-pool lead refuted. The 300 MB is the headless capture_screenshot read-back (122 blocks up to 19.8 MB) kept by libmalloc; without it 100 to 130 MB RSS, bounded over 20 rounds, under the 200 MB limit. Real lit window not shown | about 4 h | proof-5.txt |
| 6 crash | this Mac | Shown headless: view, worker, thread and dialog panics each write one report (message, place, thread, version, adapter, stack), exit 101; next start says it once and sets the layout aside; planted fault red. Lost graphics device not shown | about 2 h | proof-6.txt |
| 7 lit screen | this Mac, user away | left to main (lit-cost.sh) | - | - |
| 8, 9 | user | sheet ready: Paddock trial/SHEET-proofs-8-and-9.md (12 steps, 15 minutes, a box each; Windows zip of run 11768 beside it). No multi-line editor in the trial: single-line fields only | about 1 h | sheet |

## Stays useful for our own bundler and for updates from one GPUI version to the next
- SHOWN: the Windows updater starts the NSIS setup as `/P /UPDATE /R /ARGS <args>`; `/S /UPDATE` installs silently per user without the WebView2 download; Git bash turns `/S` into a path (use MSYS2_ARG_CONV_EXCL).
- SHOWN: on deb, Depends leaves the package unpacked and not configured when a dependency is missing; Recommends does not stop the install (dpkg in an empty root, run 11818).
- SHOWN: the update key must reach every step: the build needs TAURI_UPDATER_PUBKEY at compile time; without it the download verifies but the install fails with "Invalid encoding in minisign data" and the log gives no reason (roadmap 1637). The signature must name the version (`--app-version`).
- SHOWN: the AppImage needs the pinned bundler tools in `.tauri` (name carries a commit); a build must stop when an expected package is missing.
- SHOWN, cause not proven: a repeated start of the program during the setup (the old program restarted with --update-now) kept the setup window open for 240 s.
- READ IN THE CODE: paddock-setup's arguments, exit codes, checks (section below).

## Plan impact
- Decision 935 (installed Tauri versions can update to the first GPUI version): reachable in principle (feed, signature check and download shown for deb); install over the old version shown on no system yet.
- Linux works for the kit and the trial; Wayland needs a real session or a compositor with a seat (not shown).
- Kit behaviour list: a window can always go without our close path; show_main must open a new one (test added, red without the fix).
- gpui-fast is not a drop-in until the scroll difference is explained.

## Linux branches written
system.rs memory (/proc), selftest_linux.rs and host.rs (self-tests, tray host), main.rs wiring, pictures dir and not-blank check, shell.rs show_main hardening.

## Planted faults
Blank-screen control, crash report (CRASH_PLANT=no-report), vanished window (fix removed: red), tray test, seeds loop (red seed printed).

## Local, committed, not pushed (waiting for main)
Commit ffcd693a94 and later on throwaway/gpui-trial-win: update proof 2 reports each part, only_update dispatch mode, dpkg dependency check inside the job, Windows setup with /S /UPDATE, Windows 200-seed step, Mac runner job gpui-trial-mac.yml (dispatch only).

## Dyno's Windows path: what a GPUI installer must supply (READ IN THE CODE, tag dyno-v1.1.0; nothing of it shown)
- Dyno 1.1.0 installs per machine on Windows through ElevatedHandoff: `$INSTDIR\paddock-setup.exe apply-update --file <download> --signature <base64 text> --version <v> [--size n] --restart`, elevated by one UAC prompt (apps/dyno/app/src-tauri/src/lib.rs install_with; crates/paddock-updater/src/install.rs).
- apply-update (crates/paddock-setup/src/apply.rs): holds mutex `Global\<identifier>.setup`; makes `$INSTDIR\updates\run-<pid>-<time>\` (Administrators and SYSTEM only); opens the download once (local fixed disk, regular file, one hard link); copies it (at most 1 GiB and the announced size); verifies the COPY with the minisign key compiled into paddock-setup (signed version equals --version, no downgrade, signed file name ends `-setup.exe` and belongs to this product); starts it with the fixed arguments `/P /UPDATE /R` and TEMP/TMP in the run folder; hands the mutex to the installer (hold-installing).
- Exit codes (exit.rs): 0 ok, 1 not same folder, 2 blocked by a per-user copy, 3 bad install folder, 4 usage, 5 failed, 11 a listed program still runs, 12 version mismatch, plus the refusal codes (no key, busy, install dir, source not local, too large, io, wrong key/signature/version), each with a sentence the app shows.
- A GPUI installer must supply: `paddock-setup.exe` in the install folder (Program Files rule), those arguments and codes, the key compiled in, the `-setup.exe` file name suffix, the per-machine uninstall entry and the behaviour of crates/paddock-setup/nsis/paddock-per-machine.nsh, and a FileVersion equal to the app version (versioncheck.rs).
- Acceptance test of our own bundler (accepted by main, not built): (a) the pure sequence and exit codes over the UpdatePort fake; (b) apply-update in a throwaway folder under the job's temp dir with a test seam that skips only elevation and the Program Files rule (off in shipped builds), real copy and verify (right key, wrong key, wrong version, downgrade, wrong file name), a fake installer that records `/P /UPDATE /R`; (c) the NSIS per-machine harness crates/paddock-setup/nsis/test. Open for one try on the user's Windows VM: the UAC prompt, a real per-machine install, the HKLM entry.

## installer_kind (READ IN THE CODE, SHOWN on the old side)
A Dyno 1.1.0 deb has no installer_kind, so the plugin takes the AppImage entry of the feed, downloads it and fails at install ("The signature verification failed", shown in run 11818); the app keeps its old version and the user must install the new deb once by hand (roadmap 1114, question 1626). The log gives no reason for the failed install (roadmap 1637; shown: the reason was found only by a throwaway print).
