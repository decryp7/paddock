# Paddock lessons

Lessons from Debrief and Pitcrew (2026-10-22). Apply in every app from the start. Source: the Paddock brief.

Build and bundle
- Anchor ignore rules (`/logs/`, not `logs/`): an unanchored rule silently kept `app/src/app/features/logs/` out of git.
- Angular production build: `"inlineCritical": false` (optimization.styles). Tauri adds a CSP nonce for inline
  `<style>`/`<script>`, which makes the webview ignore `'unsafe-inline'` and blocks Angular's runtime component styles.
  Add a bundle-time check that index.html has no inline elements (Pitcrew scripts/check-index.mjs).
- macOS: `signingIdentity: "-"` (ad-hoc seal) when there is no Developer ID — SMAppService/launch agents refuse a
  linker-signed bundle (-67056). Put `macos-private-api` in the main tauri feature list AND `macOSPrivateApi: true` in
  the shared tauri.conf.json (tauri-build checks both ways per target).
- An overlay/frameless title bar moves only through drag regions, which need `core:window:allow-start-dragging`
  (+ `allow-internal-toggle-maximize`) in the capability; keep a unit test that the capability grants them.
- Native libraries next to helpers: set rpath (`@executable_path/../Resources/lib`, `$ORIGIN`) and check it in CI.

Window, service and session behaviour
- Tray apps: closing the window destroys it (frees the webview); tray "Open" and macOS Dock Reopen rebuild it from
  config; only an explicit Quit exits; with no tray (some Linux desktops) closing quits. Hidden WKWebViews came back blank.
- Every backend request has a timeout and an inline error with Retry — never a skeleton that waits forever.
- Services started by launchd/systemd get a minimal PATH: pass the user's login-shell PATH (bounded, timed out,
  cached) to anything they start, plus a validated per-item env override.
- A service restarts itself when its own binary changed (app update), only when idle; launchd KeepAlive /
  systemd Restart=always bring it back.
- Windows: the user's session is not the console session when they work over Remote Desktop — enumerate sessions
  (WTSEnumerateSessionsW), prefer active, then console, then lowest id. WebView2/UI work needs the user's session.
- Windows console programs get a `conhost.exe` child: process counts and trees differ from Unix; never treat a
  helper started with the parent as the child's work.
- sysinfo on Linux lists threads as processes: filter `thread_kind()`; never adopt or signal a TID.
- Pure functions that take a target OS must build and check paths with that OS's rules, not the host's `Path`.

Native feel and UI quality
- Port Debrief ADR 0028 (selection opt-in, own context menu, browser keys blocked, OS font) — fix noted:
  offer Copy only when the right-click is inside the selection's rectangles.
- Run the units/format guard and the coverage guard before every push (raw numbers in templates broke main 3×).

Tests and measurements
- Tests never leave processes behind (kill children on harness Drop) and never touch real user folders
  (temp dirs / env overrides; a test once created ~/Library/Application Support/playbooks).
- Tests are timezone-independent (run the suite once with another TZ).
- A test of a runner's time limit starts the limit's clock only after the helper it needs has reported (2026-12-05, ER-12/ER-28):
  `input_hash::tests::a_program_that_reads_its_input_but_never_ends_...` re-executes the test binary as a grandchild and failed on
  Linux in ci.yml run 9767 (a release gate loading the runner) because the 500 ms limit, started at spawn, fired before the binary had
  loaded and reported. The hook `run_bounded_with_input_noting` runs before the clock starts, so the test waits there for the report.
  The same race in `ci_tool`'s waited-run test is fixed the same way, through `ToolCall::on_start` (`run_waited_noting` already ran its hook
  before the clock). The two are the only tests that use `test_sleeper`.
- Memory/speed budgets are measured on release builds, in CI on the target OS, and only at low machine load
  (check `sysctl -n vm.loadavg`); report the load next to every number.
- Give real-process tests generous deadlines (Windows `ping -n N` ≈ N s; loaded CI runners are slow).
- PowerShell scripts in strict mode: read optional properties via `$obj.PSObject.Properties[...]`.

Process and workflow
- Agents: merge origin/main before finishing; ADR numbers are allocated at merge time (renumber on clash);
  one Playwright worker and CARGO_BUILD_JOBS=2 on the shared Mac; at most 5 agents at once.
- Never install over a running CI job: check idleness by the runner's exact path (test runners match too).
- No plugin systems unless third-party code/untrusted parsing/privilege separation needs one (user decision).
- Docs like Debrief: architecture.md, design.md with C4/UML draw.io + exported SVGs, user guide, features,
  roadmap, manual tests, README in Debrief's structure — and regenerate screenshots/diagrams at the end.
- When CI fails, fix and re-run only the failed tests locally, push once, then run the full suite locally and in CI in
  parallel as the final gate. A full CI round is 40–50 min; never push fix by fix to see what CI says.
- Run only the tests affected by a change while working (touched crates with `cargo test -p`/nextest filters, touched
  specs with `ng test --include`, related Playwright files); never full-workspace runs inside a branch. The full suite runs
  once on the combined result before a local build or release, plus CI (user rule).
- Lint and type-check the touched files before every push: a quoting typo in two e2e skip reasons cost a whole CI run.
- Agents stop and remove only the Docker containers, images and volumes they created (unique name or label), never
  `docker ps -q | xargs docker stop`: a blanket stop once destroyed a user's long-running container.

Releasing (Pitcrew, Pitwall and Spotter 1.0, 2026-10-23)
- Ship the approved icon set from `paddock/icons/<app>/tauri` and guard it in CI: Pitwall 1.0.0 shipped a placeholder
  whose artwork covered 10% of the canvas (the rest opaque white), so the app showed a blank icon. Check that the
  artwork's bounding box (alpha > 0 and not near-white) fills the canvas (Pitwall `scripts/ci/check-icons.mjs`).
- Strip whitespace from `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_UPDATER_PUBKEY` before bundling: a trailing newline in
  the secret fails with base64 "Invalid symbol 10".
- `[skip ci]` commits are unverified: run one CI build with bundles before tagging, and never tag a `[skip ci]` commit
  (Gitea skips the tag run too).
- Verify the artifact, not only `latest.json`: install the DMG/installer and look at the icon and the first launch.
- Without a Developer ID and notarization, macOS shows "Apple could not verify…" (Open Anyway in Privacy & Security);
  Windows SmartScreen needs a code-signing certificate. Say so in the release notes until the apps are signed.
  Decision 2026-10-23: Apple notarization and Windows code signing are deferred until after the releases settle. Every app's
  release notes carry a "First launch" section (macOS **Open Anyway**; Windows **More info > Run anyway**), appended by the
  release workflow after git-cliff (Debrief, Pitcrew, Pitwall, Spotter, Dyno).
- Seal the macOS bundle ad-hoc (`signingIdentity: "-"` in tauri.macos.conf.json) and verify it in CI with
  `codesign --verify --deep --strict` on the .app and on the .app inside the DMG: Debrief 1.0.0 shipped linker-signed
  only (no sealed resources), and a downloaded copy said "Debrief.app is damaged". Release verification runs codesign on
  the published DMG, not only a look at the icon and version.
- A valid signature is not enough on macOS: hardened-runtime ad-hoc sidecars refuse a bundled dylib that keeps its vendor's
  Developer ID ("different Team IDs"), so Debrief 1.0.1's store worker could not load libduckdb. Re-sign bundled
  third-party libraries ad-hoc before sealing; the verify step checks one TeamIdentifier across all Mach-Os and actually
  starts each sidecar from the built .app; CI runs a macOS real-app smoke test.
- `cargo deny` advisories can turn red overnight (a RUSTSEC advisory for a transitive crate blocked Spotter's release):
  run `cargo deny check advisories` right before tagging and update the crate (`cargo update -p <crate>`) in every app
  that has it.
- Read the version from its single source in tests (changelog / backend status) and assert only its shape: a hard-coded
  `0.1.0` broke the What's new e2e at the 1.0.0 bump and cost a release build, and a hard-coded "Debrief 0.1.0" in the
  status bar shipped. Mocks derive the app version from the same source.
- A tag that has not been published can be moved to the fixed commit; check that no release exists for it first.

Tests and CI environments (2026-10-23)
- Tests never launch the user's installed Google Chrome: every killed launch leaves a 0.7 GB code-sign clone in
  `/var/folders/…/X/com.google.Chrome.code_sign_clone` (620 clones filled 441 GB of the Mac). Browser tests use a pinned
  Chrome for Testing (installed by a script, SHA-256 checked) or an explicit env var, close it with CDP `Browser.close`
  before any kill, and fail instead of skipping when CI requires the browser (`*_REQUIRE_TEST_BROWSER=1`).
- Chrome refuses to run as root with its sandbox (CI containers run as root): pass `--no-sandbox` only through a
  test-only switch set in the Linux CI job; the product keeps the sandbox. Headful browser tests on Linux need a display:
  run them under `xvfb-run … dbus-run-session`. Capture the browser's stderr tail in launch errors so failures are
  diagnosable.
- sysinfo on Linux lists every thread as a process, and each reports its parent's full RSS: Spotter measured an idle
  Chrome as ~17 GB and its 2 GiB watchdog killed every render. Skip `thread_kind().is_some()` and measure PSS from
  `/proc/<pid>/smaps_rollup`. Check every place an app sums process memory.
- A test that relies on a background write finishing before a read is a race (Pitwall's cache expiry test): use fresh
  data per assertion or wait for the write explicitly; repeat a fixed flaky test 20–50 times before calling it fixed.
- Unit tests never open real windows (Tauri MockRuntime); agents pick test binaries from
  `cargo test --no-run --message-format=json`, never with `ls -t` (that picked the app executable and opened a blank
  window on the user's desktop).

Long operations, progress and parallelism (user, 2026-10-23; audit in docs/audits/2026-10-23-long-operations.md)
- Every operation that can take noticeable time shows live, phase-labelled progress from the first moment: a growing count
  ("Finding files… 12,345 found") when the total is unknown, never a static 0. Each phase has its own label and scale
  (Downloading → Checking → Unpacking); never restart one bar under the same label (Debrief's checksum pass looked like a
  second download).
- Hash while writing; never re-read a file you just downloaded. Cancel works in every phase and leaves state consistent
  (build new data, then swap; never delete first).
- The UI never times out a running job: it subscribes to progress events. UI call timeouts shorter than the engine's work
  showed errors while the work carried on (Pitcrew, Spotter, Dyno).
- Multi-stage work is a pipeline: producer threads → bounded queue → worker threads, with stage-specific thread counts
  (I/O stages few, CPU stages cores−1), back-pressure, cancel across stages and per-stage progress. Keep results
  deterministic with commit-time ordering: number only new items, in sorted canonical relative path order; existing IDs
  never change; a moved or renamed file is matched by path, then by fingerprint (paddock-jobs `pipeline_ordered`).
- Every operation runs on a background thread or worker pool, never on the UI thread, the Tauri main thread or an IPC
  handler's thread; commands return at once and report through events (user rule). Split work across threads wherever
  it can be split.
- Bulk file and data work is multi-threaded (bounded pools, parallel walks, parallel sniffing/hashing) and pipelined
  (process while discovery continues), deterministic, and within the app's CPU/memory limits. Shared mechanism:
  `paddock-jobs` (ADR in progress).

Configuration (user, 2026-10-23)
- Tunables (thresholds, intervals, limits, learning periods) are versioned Settings with defaults; knowledge lists
  (cleanup categories, detectors, known names and locations, catalogues, presets) are TOML packs: a built-in pack plus user
  packs in the data folder's `packs/`, parsed once with limits, never executing code, rejected whole with a named reason,
  only ever narrowing safety rules, and reloaded without a restart.

UX findings (2026-10-23)
- Every dialog is a real OS window (Tauri window owned by and centred on the main window, modal where the dialog was
  modal, remembered size and position, Escape closes), never an in-app overlay popup: setup wizards, Settings, managers,
  What's new, About, export/share wizards and confirmations alike (user rule, all apps). Menus, dropdowns, autocomplete
  and tooltips stay in-app.
- Modality is an explicit property of each dialog: modal for confirmations, credentials, unsaved changes and pickers
  that feed the next step (parent disabled, dialog above it); modeless for tools kept open beside the work (Settings,
  managers, viewers, wizards with their own progress), owned by the parent but leaving it usable, one window per dialog.
- Panes lay out by container queries, not viewport media queries: Debrief's Home cut off "Needs attention" and Health
  in a narrow pane. Paths and file names truncate in the middle with the full value in a tooltip and copyable; long words
  wrap; buttons wrap below text; no horizontal scroll at any width ≥ 320 px.
- Search finds identifiers however they are written: index whole names, their parts (dots, camelCase, `_`, `-`, path
  segments) and adjacent-part joins; phrases ignore separators and case. The AI resolves the user's words to concrete
  values first (an entity catalogue with typo-tolerant lookup), then queries, and broadens when nothing matches ("graphic
  builder" vs `CompanyA.Graphic.Builder.exe`).
- Fit checks must use the same calculation before and after download: weights + KV cache for the context actually used +
  compute buffer, against free VRAM / RAM in use now, with "fits this computer" vs "fits right now" shown with numbers.
- An app that needs an engine installs it itself on first start (Pitwall's llama.cpp was not installable because a
  not-installed engine was listed as "planned"); never a message that points at the page it is shown on.
- macOS service registration needs visible repair: detect a Login Item that is off or a stale registration, retry it,
  and show a notice with Open Login Items (Pitcrew, then Pitwall).

Agents and the shared Mac (2026-10-23)
- Work on one app at a time and finish it before starting the next (user rule); parallel agents only within that app.
  Juggling six apps at once overloaded the Mac and CI and left several releases half-done.
- Every agent that edits a repo works in its own git worktree; the main checkout stays on main. Two Debrief agents
  editing one checkout at once mixed their changes.
- Max ~5 heavy agents; check `uptime` before starting more (load 30–76 slowed every build to hours). Pause lower-priority
  work rather than overload; stopped agents' worktrees keep their work for a later resume.
- Every drawing, diagram and screenshot gets an independent review before release; every Paddock image or status change
  also refreshes the profile repo (decryp7/.profile).

More findings (2026-10-23, all apps)
- Service after an update (macOS): SMAppService keeps the old ad-hoc build's launch constraint (LWCR) while the launchd
  job lives, so after every update the agent fails with EX_CONFIG (78) and loops. Repair = unregister → `launchctl
  bootout` → wait until launchd drops the job → register (with retries), and do it proactively once per version change.
  Re-registering over the live job does nothing (Pitwall 1.0.3, Pitcrew, Dyno's agent).
- A control that repairs X must never depend on X: Pitwall's Settings ▸ Service rendered only after settings loaded from
  the server it was meant to start. Repair/install controls live in the app shell and always render; every "X is not
  running" message carries a working Repair button.
- Never list an installable thing as "planned": Pitwall's llama.cpp could not be installed because a not-installed engine
  fell into the read-only "planned" list. Not installed + installable = a card with Install (or install automatically).
- Parallel workers report progress out of order: a "found" count fed by several threads ticked backwards on Windows.
  Make each phase's `done` monotonic at the reporter (shared atomic or fetch_max) and test it with several threads.
- Race-free cancel tests: cancel from inside the progress callback (or a deterministic hook), not from a polling task
  that the operation can outrun on a fast runner.
- A fix branch must not share `CARGO_TARGET_DIR` with another checkout: Cargo fingerprints workspace crates by relative
  path, so a build in one worktree overwrote the other's artefacts mid-session. One target dir per worktree.
- Playwright `reuseExistingServer` silently tests whatever already listens on the port (another agent's app): give each
  worktree its own e2e port and check it is free before running.
- Regenerate i18n catalogs (`npm run i18n`) after merging branches instead of hand-merging messages.xlf.
- ADR numbers collide when branches add ADRs in parallel: allocate at merge time, rename the file and every reference.
- Stale e2e tests hide in suites nobody ran for a while (Pitcrew's Updates table, Resume menu, duplicate link): run the
  affected e2e files whenever a page changes.
- Local-only test failures can be environmental (plugin harness tests exit 71 under the agent sandbox's sandbox_init;
  macOS idle RSS above a Linux-tuned memory budget): check the same test on Linux CI and the previous release tag before
  calling it a regression; record environment-bound tests in docs/testing, don't skip them silently.
- Worktrees of a repo with a git-ignored local config that uses relative paths (Debrief's `.cargo/libduckdb.toml`) need
  absolute paths or env vars (DUCKDB_LIB_DIR/DUCKDB_INCLUDE_DIR) in each worktree.
- Model fit: a flat "file size + 1–2 GB" and "65% of total RAM" said "fits comfortably" for models that then spilled to
  the CPU; the shared fit check must use KV cache for the real context and free VRAM/RAM now (see UX findings).
- Engines and models go stale fast: the catalogue lists only current-generation models (verified on Hugging Face), and
  one engine (llama.cpp) installed automatically beats a menu of engines (llamafile caused the confusion).
- Segmented (multi-connection) downloads give ~4× on per-connection-throttled CDNs (measured 1→4 connections: 11.0 s →
  2.7 s for 64 MiB at 8 MiB/s per connection) while keeping one in-order checksum and per-segment resume; only for large
  files on hosts with Range support, with per-host caps and 429 back-off.
- Tests leak temp folders: 98k `debrief-*` folders (55 GB) piled up in $TMPDIR. Every test temp dir is a guard removed on
  Drop (also on panic), and a check after the test run counts leftovers. Time Machine local snapshots keep deleted
  space for about a day, so freed space shows up late.
- Every lesson goes here first, then into the apps' suite-lessons copies when each app is next touched.

## Platforms (user, 2026-10-22: "same thing for all apps, support linux, mac and windows")
Every app supports Windows, macOS and Linux as first-class platforms: the app, its service/agent/helper per OS
(Windows service, macOS launch agent via SMAppService, Linux systemd user service), installers (NSIS; .dmg; .deb +
AppImage), tray/menu-bar behaviour (Linux: appindicator, close quits when there is no tray), CI jobs on all three
(Linux container, the Windows runner, the macOS host runner), real verification on this Mac and in an OrbStack Linux
container (`--cpus 4`), Windows via CI and the user's VM. Platform-specific features degrade with a clear message
where an OS cannot do something (e.g. Dyno's Windows-only performance counters show the macOS/Linux equivalents).
- Never await IPC or the backend before the first paint: an app initializer that awaits a Tauri command with no timeout left Pitcrew's reopened window blank for good (the first IPC call in a freshly created window can go unanswered). Initializers start work in the background and return void; anything start-up must know gets a short timeout and a local fallback (e.g. platform from the user agent).
- Never show an empty window while the UI loads: put a plain splash (logo + "Starting <App>…") in index.html, styled from the global stylesheet (no inline style/script, CSP), replaced by Angular, fading in after ~400 ms. Do not create the window hidden and show it on "ready": macOS throttles hidden web views, so "ready" may never come.
- Tests never use the production names of anything: pipes, sockets, ports, data folders, keychain entries. The CI runner itself may run the installed app (Pitcrew supervises the runners), so a test that binds the real pipe fails with access denied. Derive names from the data folder (installed folder → production name; anything else → name-<hash>).
- Tests that pass on the Mac fail on Windows when they bake in the author's OS: `/tmp` and `/definitely/not/here` are not absolute there, CRLF checkouts change `\n`, 50,000 files time out on NTFS + Defender, hand-written JSON breaks on backslashes, `File::open` cannot set a file time, a wait equal to a 10 s product interval races it (CI 6419–6430; fixed one at a time on three branches plus two commits). **Rule:** ask `paddock-testkit` for paths, text comparison, quoting, fixtures, waits and tools; limits are parameters; C38 checks every test; `cargo xwin clippy` before push (ADR 0021).
- Tray/menu-bar popups must look native: frameless transparent window with rounded corners (~12 px macOS, 8 px Windows 11 via DWMWCP_ROUND), the OS material (NSVisualEffectView popover/menu; Acrylic/Mica), hairline border, soft shadow, height fitted to content (no empty gap), anchored to the tray icon, close on blur/Escape, quick fade (none with reduced motion). A square opaque web page in a box looks wrong (Dyno feedback).

## Angular and SignalStore (research 2026-10)
Source: [docs/research/2026-10-angular-and-signalstore.md](research/2026-10-angular-and-signalstore.md) (rules proposed there, awaiting approval).
The rules that came of it and were only about Angular (27, 29, 31 to 33, 36 to 38) are retired by the decision of 30 December 2026 (roadmap 1959).
- Angular 22 defaults components to OnPush and is zoneless by default; keep zone.js out and make state reactive (signals), because fields assigned in `subscribe` callbacks stop updating the view.
- `effect` is for side effects outside the signal graph; state derived from state belongs in `computed`/`linkedSignal`/`resource`. Debrief has 165 effects (156 `untracked`) that mostly re-implement derivations, which makes ordering bugs likely.
- `loading: boolean` + `error: string | null` can disagree; use one status union from a shared store feature (Debrief repeats the flags in 8 stores).
- Every Tauri window is its own webview and its own Angular bootstrap with its own stores; share state through the Rust engine (commands + events), never by sharing store instances, and give small dialog windows a small provider set instead of the whole `appConfig`.
- Stores are not registered by default; `providedIn: 'root'` everywhere (62 of 66 in Debrief) means every window pays for every store. Provide at the narrowest scope.
- `@defer` and lazy routes are the levers for webview start-up; measure the initial chunk before tightening budgets (Debrief uses one `@defer` in 918 files).
- `@Service`, `injectAsync` and the NgRx events plugin are new or experimental; do not adopt until documented stable.
- Angular's value is the first-party set (router, forms, DI, HTTP, i18n, CDK/Material, testing, CLI, `ng update`); reaching it elsewhere means 5-8 third-party packages with separate release trains. Performance is bound by the Rust engine and virtualised views, not DOM framework throughput.

## Recurring bugs (Debrief 1.0.x, 2026-10-24)
- One test round of Debrief 1.0.1/1.1 found the same bug kinds over and over: blank dialog windows (missing providers), a
  dialog denied the command it needed, dialogs too tall/short/tiny, missing Close buttons, three notifications for one
  store failure, and each layout fix squeezing the next pane (grid → Home → AI pane at 180 px → one-letter titles).
  Every instance was fixed on its own and the next one appeared, because each of the 51 dialogs and each pane was
  configured by hand with no shared contract. The fix is a design rule, not more patches: a dialog kind + declared
  contract per dialog in one checked registry, one notification and service-health model, and layout by declared
  min/preferred sizes and priorities. Rule 40: when a bug kind recurs, propose the redesign (ADR) that makes the class
  impossible or checked, then fix the instances through it.

## Problem catalogue findings (2026-10-24)
Added by the audit of all apps ([problem-catalogue.md](problem-catalogue.md), [audits/](audits/)). Each lesson names the check
that enforces it ([conformance-proposal.md](conformance-proposal.md)).
- A fix that lives on a side branch is not a fix: Debrief's macOS store-worker fix (and 85 other commits) sat on
  `fix/macos-store-and-dialogs` while main was already versioned 1.0.2. Merge a fix to main before the version bump, and let the
  tag preflight list every `fix/*` or `release/*` branch with commits newer than the last tag that are not in the tag (`C07`).
- While the bundle is ad-hoc signed, turn the hardened runtime off (`hardenedRuntime: false` next to `signingIdentity: "-"`):
  with the runtime on, library validation refuses a vendor-signed dylib even after an ad-hoc re-sign (reproduced with libduckdb).
  It is switched back on automatically when a Developer ID is configured. Applies to every app that bundles or loads a third-party
  library or ships helper binaries (`C04`).
- Start every bundled sidecar from the built `.app` in CI (`--self-test` or `--version`), on macOS too. Debrief's real-app smoke ran
  on Linux and Windows only, which is why the 1.0.1 crash on macOS reached users (`C04`).
- Test a service update as an update: install build N, then build N+1 over it, and assert the agent is running and not in
  EX_CONFIG. A unit test of the repair code does not prove the launchd state (`C21`).
- Quit must always end the process: arm an exit watchdog that ends it after a bounded teardown if the window close or a worker
  stalls (Debrief's session-0 hang; only Debrief has it). The real-app smoke asserts Quit exits within 10 s (`C20`).
- A release workflow separate from the checks workflow can publish from a red commit (Pitwall's `release.yml` had no gate). One
  workflow, `release` needs every gate; the preflight asks the Gitea API for a green run of this exact commit (`C07`).
- The postcard IPC cannot decode internally tagged enums, so a page worked against the mock and failed against the real agent
  (Dyno Network). Round-trip every IPC DTO through the real codec in a test, and have the mock return values decoded from the same
  fixtures (`C19b`).
- Mocks and specs derive the app version from its single source; a literal in a mock (`0.1.0`, `1.0.0`) is the same bug as one
  in a spec (`C16`).
- Build quirks seen on CI: `tauri-build` writes a placeholder over a sidecar of the same name (empty, non-executable engine
  binary); `copy_file_range` and hard links on the checkout volume can yield empty files; a `noexec` build mount blocks running
  a copied server. Check that every sidecar is a real, executable binary above a size floor (`C05`).
- macOS Finder stalls when a volume's free space is polled often: poll at most once a minute and put the poll cost in the
  benchmark budgets (Dyno, `a068435`).
- Playwright `retries` turn flakes green and invisible: list every retried test in the job summary and fail when the count grows
  against main (`C17`).
- Pasted logs from the user are confidential: never into samples, fixtures, docs or commits; invent same-shape data, and scan
  fixtures against a local denylist that is never committed (`C25`).
- Guards copied into each app drift (check-icons in three apps, key strip in four, codesign verify in three, nothing in
  Pitcrew): shared guards live in Paddock and are consumed by version, never copied (rule 39 applies to scripts too).
- macOS permission grants (Screen Recording, Accessibility) are tied to the code signature, and an ad-hoc re-sign on update
  changes it; verify in the first spike of Sighter and give the user a Repair that opens the right Settings pane (ADR 0010).


## External processes and windows (Debrief 1.1, 2026-10-24)
- "The browser is running" must include the page you drive: on macOS closing Chrome's last window does not quit Chrome,
  so a process-alive + socket-open check reused a dead session and research never worked again after the user closed
  the window. Every external process or window an app drives has one owner with an explicit lifecycle
  (none → launching → ready → closing → gone(reason)), detects exit, disconnect and page/target loss, and the next use
  starts fresh; a call on a gone resource fails at once with a plain message and Retry, never waits out a timeout.
- Folder names built from pid + clock collide when two launches start in the same microsecond on macOS; add a counter.
- Children of a SIGKILLed worker (e.g. llama-server) survive unless they die with their parent; kill the process group
  or watch for parent death.
- A webview's page process can be paused (e.g. App Tamer auto-stop) or killed: the window stays blank or dies.
  Every window reports ready, a watchdog reloads once and then shows a recovery state, and page errors go to the log.
  Debrief's contract: no initializer awaits IPC; startup calls retry (4 s × 4, first answer wins); each window sends
  `window_ready` after its first render; Rust reloads a window not ready in 10 s once, then asks natively
  (Reload / Safe Mode / Keep Waiting — not "Report": a stuck webview cannot run the in-app report); a paused app process
  (>3 s between watchdog ticks) restarts the timers instead of firing them all; uncaught page errors before ready go
  to the app log as one bounded line. Only the app process can notice a paused or dead webview.
- Dialogs on multi-display, mixed-scale Macs open on the wrong display or at the wrong size when position/size are
  absolute or converted with another monitor's scale; place relative to the parent, on the parent's monitor.
- Platform-only bugs hide when CI runs the Rust tests on one OS: every third-party plugin in Debrief failed to start on
  macOS (sandbox-exec resolves `/var` → `/private/var`, so profile paths and the IPC socket must be resolved and allowed
  exactly) and CI never saw it because the Rust tests ran on Linux only. Run the Rust test suite on every OS the app
  ships for (macOS host runner included). Also: don't run macOS tests under `nice` — it is SIP-protected and strips
  `DYLD_*` variables.
- Progress that can go backwards is fixed in the owner, not the callers: Spotter's parallel folder walkers reported the
  found count out of order; the Job now drops lower reports within a phase and calls its sink under the gate lock, so
  every caller with parallel reporters is fixed at once (rule 11). Replay the exact interleaving in a deterministic test.
- Every app's macOS verify script checks ad-hoc bundles for the hardened-runtime flag, one TeamIdentifier across all
  Mach-Os and a `--version`/self-test of every sidecar started from the built app; three of four apps had no macOS
  bundle check at all, and building the `.app` only when updater keys exist hid that.
- A stop/cancel token that is one-shot leaves a session unusable after the first Stop (Sighter POC: input stayed
  locked until a reconnect). Stop ends the run, not the session: give each run its own token and keep the session's
  input usable afterwards.
- When an app needs a shared component that isn't published yet, it vendors a copy and marks it (rule 39 debt):
  Sighter's POC copied paddock-ui's job view. Publish shared parts early (the shell's publish job) so apps never fork.
- Raw engine error strings reached the UI three times in one Sighter POC (connect failed, Python missing, Pitwall
  missing), each fixed per screen. Rule 40: one shared problem component (plain words, details folded, a working next
  step or Repair per rule 19, neutral styling for optional features) and a test that no page renders an engine string
  directly. The shell's notify entry (`PdServiceError`/`WaitingFor`) is the family's version; apps use it.
- Lime-vs-amber (and similar hue pairs) can be far apart for normal vision yet collapse under deuteranopia: check every
  accent against warning/success/danger in CVD simulation, and never let colour alone carry warning (icon + word).
- The CI image is x86-only, so on the Mac mini it runs under emulation: one container at `--cpus 6` is fine, but three
  at once plus native test runs drove the load to 107. Run at most one emulated CI container at a time, check
  `docker ps` before starting one, and keep it for the final local gate (rule 41). An arm64 build of the CI image would
  remove the emulation cost (CI-speed backlog).
- A fake that is kinder than the real thing hides bugs: Debrief's research browser never auto-closed because Chrome
  opens its own start tab and Debrief opened a second one, so "more than one tab" always meant "the user took part";
  the fake browser reported a fixed tab count and ignored `createTarget`. Fakes must model the real system's observable
  behaviour (start pages, created targets, recorded calls) and be checked against the real thing at least once; every
  keep/close style decision logs its reason, so a silent wrong branch shows up in the user's log.
- A Rust test binary that links `tauri-plugin-dialog` does not load on Windows (0xc0000139, STATUS_ENTRYPOINT_NOT_FOUND):
  the plugin imports `TaskDialogIndirect` from Common Controls v6, and Tauri embeds that manifest into app binaries
  only. Every crate whose tests can link the plugin embeds it in its `build.rs` (`/MANIFEST:EMBED` plus the
  Common-Controls `/MANIFESTDEPENDENCY`, windows-msvc only); `paddock-startup/tests/it/common_controls_manifest.rs` checks
  that on every OS, so a new crate fails locally instead of first on the Windows runner. Whether the binary needs it
  depends on what the linker keeps, so a crate can pass by luck (paddock-shell did) until a test reaches the dialog.
  Went with Tauri, roadmap 1706: no crate links that plugin any more, and the test is gone.
- An e2e assertion that matches a transient value passes on a fast machine and fails on a slow one: the narrow status
  bar test expected the bell's "1" while the demo's asynchronous commands were still posting, and the settled count is
  2. The fast native gate saw the "1" on its first poll; CI did not. Assert the settled state (exact values, full
  labels), never an intermediate one of asynchronous work.
- `cmd | grep -q pattern` under `set -o pipefail` can fail although the pattern matched: grep exits early, the writer
  gets SIGPIPE and the pipeline reports failure (the shell demo's macOS verify said "DMG is not signed" for a signed
  DMG). Capture the output first (`out=$(codesign …)`), then match. Debrief's and Pitwall's verify scripts use the same
  pattern and get the same fix when next touched.
- A SignalStore state key and a method of the same name shadow each other without a type error until a spec calls the
  wrong one: `withState({ save })` and `withMethods({ save() })` left `store.save` a function that is also a signal. Name
  state for what it is (`saveState`) and methods for what they do; members that start with `_` are private to the store
  (not on its type), so a spec drives them through the backend's events, as the window does.
- A scoped (thread-local) `tracing` subscriber does not see what a Tauri command logs: commands run on the async
  runtime's threads, not the test's, so the line vanished and the test read an empty file. A test of a command that logs
  installs the real log once, in a test binary of its own (`paddock-diag/tests/webview.rs`); `Logging::scoped` is for
  code that runs on the test's thread.
- Redaction cost grows with the input, so bound the input first: a section that handed over 100 MB was cut to the 4 MB
  limit only after every byte had been through the regexes (debug builds took 20 s for five such files). `Collected`
  cuts the content to the file limit before redacting and takes smaller `Limits` in tests.

## Tests that measure the wall clock fail under load (Debrief 1.1.1, 2026-10-25)
- Debrief's 1.1.1 release run failed on three tests that asserted wall-clock limits: a cancel seen within 578 ms, a chat
  cancel under 700 ms, and a "grandchild is gone" check polled for a fixed time. Each passed on an idle machine and failed
  on a loaded CI runner; each earlier instance had been fixed by raising its limit, and the next one appeared. Rule 40:
  time is a dependency. Code that waits, times out, throttles or retries takes a `paddock_jobs::time::Clock`; tests pass a
  `FakeClock`, wait until the work is blocked on it (`wait_for_waiters`) and advance it, so they assert outcomes and
  order, never durations. Promptness is counted in work (items after the cancel, `CANCEL_CHECK_ITEMS`), not in
  milliseconds; "gone" is waited for on an event (exit status, a closed pipe), not polled against a stopwatch. A real
  wall-clock limit in a test is only a hang guard (seconds to minutes, failing with a message), never the assertion. The
  conformance check C201 refuses clock reads in the folders it names.

## IPC (Paddock X13, 2026-10-25)
- Fuzz every decoder, also for round trips: a minute of fuzzing the frame codec found that a JSON number carried as text
  inside postcard changed by one unit in the last place each time it crossed (serde_json parses floats approximately
  unless `float_roundtrip` is on). A value must cross an IPC unchanged; the fuzz target asserts decode(encode(x)) == x.
- One oversized message must not take the connection down: read past it without allocating it (the length is in the
  prefix), and fail only the call its first bytes name. A length beyond the hard limit is garbage and ends the link.

## SMAppService on a fresh Mac (Paddock C21 VM smoke, 2026-10-25)
- `SMAppService.status` is `.notFound` for an agent the app has never registered: Background Task Management has no
  record of the app until the first `register()` (`backgroundtaskmanagementd`: "effectiveItemDisposition: record not
  found"; after `unregister()` it reads `.notRegistered`). paddock-service treated NotFound as "cannot be registered from
  here" and refused Install without ever calling `register()`, so the first install failed on every fresh Mac, not only in
  the VM (a drag-install to /Applications hits it too). NotFound is "not installed"; only a failing `register()` means
  "cannot register from here". The tart `exec` session, the helper (not the main executable) calling `register()`, ad-hoc
  signing and /Applications vs ~/Applications were all fine: a helper in `Contents/MacOS` registered at once from `tart
  exec`, which runs in the user's Aqua session (`launchctl managername` = Aqua).
- Read launchd's report by structure, not by `grep`: macOS 26's `launchctl print` adds `resource coalition` and
  `jetsam coalition` blocks with their own `state = active` after the job's `state = running`, so a line scan saw a
  stopped job and, with `has LWCR`, called a healthy agent "refused" (Repair offered for nothing). Only the job's own
  level counts. Pitwall's and Pitcrew's `service_repair.rs` have the same line scan; fix them when they are next touched.
- Before blaming the harness, look at what the OS was actually asked: the log had one `status` and no `register` call. A
  ten-line Swift probe in the bundle (`status`, `register`, `status`) answered in a minute what five harness changes had not.
- The simulation is only as good as its fidelity: the launchd simulation said "never registered = NotRegistered", so every
  scenario passed while the real first install failed. Fakes copy the real OS's answers, captured from a VM, including
  the odd ones.
- An update smoke needs both versions everywhere: the N+1 build bumped only the app's Cargo.toml, so the agent still said
  0.1.0 and could never report the new version. Check the built binaries' versions before booting a VM.

## Test and build speed (2026-10-24)

- Linking dominated the Rust test cycle: Debrief had 239 test binaries (181 integration). One `tests/it/main.rs` binary
  per crate (239 -> 99) cut "touch the engine, rebuild every test" from 145 s to 92 s and the nextest run from 301 s to
  196 s wall on the Mac mini. Tests that measure the process (resident memory, a global allocator) or install a
  process-wide logger keep a binary of their own; the rest serialise process-wide changes or re-run themselves in a child.
- Folding tests changes module paths (`scoped` becomes `it::scoped`), so any output that includes the target changes
  length: a log-budget test that passed by byte-count luck failed and exposed a real bug (a short line still fitted after
  the "only errors" notice). Assert the rule, not a byte count that happens to work.
- nextest needs every test binary to answer `--list --format terse`: a `harness = false` test answers it itself (a few
  lines in `main`) or nextest cannot list the crate.
- mold gains little in CI: x86_64 Linux links with rust-lld by default since Rust 1.90 (mold saves about 0.025 s per test
  binary), and an extra apt install costs more than it saves. It still pays on aarch64 Linux (GNU ld) and in jobs that
  already run apt.
- cargo-hakari must leave Tauri out: unifying its features puts the webview runtime (wry) into every crate, pure cores
  included. A workspace-hack crate also cannot be published; `cargo hakari publish` drops the dependency for the upload,
  which edits a manifest, so the lock file is checked separately instead of `--locked`.
- Measure under a quiet machine and in back-to-back pairs: at a 1-minute load of 30-50 the same build varied by 60%.
- Never put a `.cmd`/`.bat` between cargo and rustc on Windows (`RUSTC_WRAPPER`): cmd.exe caps a command line at 8191
  characters and rustc's arguments for windows-sys are longer ("The command line is too long", CI 6365). To keep a build
  folder out of sccache's key (it hashes every `CARGO_*` variable) set it as cargo configuration
  (`--config build.target-dir='...'`), not with `CARGO_TARGET_DIR`. nextest still writes its own store (junit) under the
  default `target/nextest`.
- Moving a suite from `cargo test` to nextest changes one thing tests can notice: every test is its own process. A static
  `Mutex` that made tests take turns on an outside resource (Spotter's real-browser tests, which starve each other when
  several Chromes start at once) serialises nothing any more; the turn-taking becomes a nextest test group
  (`max-threads = 1`) in the workspace's `.config/nextest.toml`. Grep for `static .*Mutex<()>` in tests before switching.
- Tests that need a build in a particular order (Pitwall: tauri-build copies a placeholder sidecar over
  `target/debug/pitwall-server`, which the server's tests start) stay two nextest runs, the shell's last.
- The imported apps' workflows (2026-10-25): installers, the real-app smoke and WebKit only on full runs (main, the app's
  tag, nightly, a manual run with `bundles: true`); the image's Chrome for Testing and Playwright browsers instead of a
  download per job; one port per e2e shard across every workflow (ci-actions.test.mjs checks it). `tauri build` asks
  cargo where the build is, so a `--config` flag on the cargo commands does not reach it; the shared build-folder action
  writes the folder to the workspace's `.cargo/ci.toml` (included by its `.cargo/config.toml`), which every cargo command
  and `tauri build` read, and nothing sets CARGO_TARGET_DIR.
- A live history view whose window ends at `now()`, exclusive, misses what was recorded in the same millisecond (Dyno's
  network timeline flake): a live window ends just after now. An accept loop with short windows must give a client that
  connected late the whole handshake time, or it drops the client unread and the client sees a reset (Dyno's helper).
- Socket I/O waits with `poll`, never inside the socket (2026-10-31, Dyno's agent tests, 1 run in 15 under load). On
  macOS, closing a copy of a socket while another process inspects that copy (`proc_pidfdinfo`: netstat2, lsof, Activity
  Monitor, Dyno's own socket lister) makes the kernel drain the descriptor, which sets `SS_DRAINING` on the SOCKET that
  every copy shares, for good. From then on every `read` or `write` that has to WAIT inside the socket fails at once with
  EBADF although the descriptor is open and healthy (`fcntl` and `SO_ERROR` fine, nothing of ours closed anything, "the
  same call again worked" only because data had arrived). Calls that do not wait, and `poll`, keep working. A listener
  marked this way hands every accepted connection the mark ("a fresh pair starts broken"). A `posix_spawn` child holds a
  copy of EVERY descriptor, `O_CLOEXEC` ones included, until its exec closes them, so any spawn is a chance for it. An
  immediate retry of the call cannot work (the mark never clears, and `F_GETFD` also passes for a reused number). So
  paddock-ipc and dyno-ipc streams are non-blocking and wait on `poll` (the read timeout is the poll timeout), and a
  partial write continues after `poll` says writable. The regression test puts a socket into the state on purpose.
  Agent tests also stopped running the real socket lister, counters and hardware readers (ER-14): the platform owns
  those ports and the fake supplies them. A forking test in a shared binary was a lesser trigger of the same thing.
- A just-released lock can look held (2026-10-31, Dyno restart flakes): on macOS ANY spawn, `posix_spawn` included, gives
  the child a copy of the descriptor table until it execs (measured: a thread spawning `true` in a loop against a thread
  taking and dropping an `InstanceLock` fails every run). Closing the spawn path does not close this, so the lock judges:
  `InstanceLock::claim` reports `Held` only after `HELD_CHECKS` consecutive checks a tick apart (a real holder stays held,
  a copy clears). Tests and callers no longer retry on "already running". Separately, `pre_exec` is out of the shared
  crates and the app preset (it forces fork+exec; priority is lowered on the held child after the spawn), and a test that
  forks on purpose lives in a test binary of its own: in a shared one its child copied its neighbours' locks and was a
  trigger of the random EBADF above (more copies of descriptors closed under inspection; see the entry on `poll`).
  The judgement belongs to one layer only: a supervisor that already judges the lock over its own paced looks (Dyno's
  link) probes it with `is_held_now`, one check and no wait. Probing with the re-checking `is_held` put a hidden 400 ms
  wall-clock wait into every look, so the link's looks no longer followed its pace (CI 7257: a counted wait of 50 looks took
  20-43 s, and a slow first look showed "the system is not answering" before the holder was known). No test caught the
  wrong choice (the link's tests only got slower), so the wrong choice is made impossible to write: Dyno has no waiting
  probe at all (`dyno_agent::instance::is_held` is gone, only `is_held_now`), and the shared one is named for its wait
  (`is_held_settled`). Rule: `is_held_now` only where a held reading leads to waiting and looking again; a one-shot
  decision uses `claim` or `is_held_settled`. When a fix is "pick the right one of two calls", make the wrong one fail to
  compile or carry its cost in its name; a test that only gets slower proves nothing.
  Second instance (2026-11-28): `filelock::real::a_child_started_while_the_lock_is_held_does_not_inherit_it` failed on macOS beside the
  other filelock tests, which spawn throttles on other threads: the lock is on the open file description, `std` opens it close-on-exec
  (the lock file is not inherited), and still a spawn on another thread holds a copy until its exec. The test now overlaps a spawner on
  purpose, judges the lock freed on the observation that it clears while the child still runs, and has a control that a really
  inherited description stays held. The product needs no change: a waiter that sees a slot held for that moment polls again.
  Fix for the class (user, 2026-11-28, in chat; twice is a class, ER-21): a test reads a lock's state through one shared wait,
  `paddock_testkit::lock::await_free(what, || probe_reads_held)` after a release, drop or exit and `await_held` for a holder
  (polls the caller's probe until it settles, bounded by the hang detector, no sleep of its own), never with one `assert!` on
  `is_held`, `try_lock().is_err()` or the like. Report-only check C181 (`./dev conformance --only C181`) flags a direct read in
  an assertion; every site it found that day was converted. Lexical by design: a read bound to a name first, or a helper under
  another name, is not seen; a Mutex `try_lock` has no descriptor to copy and needs no wait (Dyno writes it as `lock_is_held`).
  Seen again 2026-12-03 in the shape the check missed: `drop(holder)` then one `acq.poll()`, `try_hit` or `evict` (the product call reads the
  lock once, correctly; the test judged it too early). C181 now reads the statement right after a `drop` of a lock guard for those calls; five
  sites converted (throttle ported.rs and priority.rs, deps_cache tests).
- A Node script's "am I the main module" check must compare real paths: Node gives `import.meta.url` the resolved path
  and leaves `process.argv[1]` as given, so through a symlink (a CI work folder linked to a stable one, `node_modules`)
  `import.meta.url === pathToFileURL(process.argv[1]).href` is false and the script exits 0 doing nothing (the Chrome for
  Testing installer on macOS from CI 6353 on). Use `isMain` (conformance/src/util/is-main.mjs); a step that relies on a
  script's output also checks that the output is there.

- **`CARGO_TARGET_DIR` in the environment defeats sccache 0.19 (2026-11-16, feat/local-sccache).** sccache puts every `CARGO_*`
  variable into its cache key and cargo hands the variable to rustc, so a per-worktree build folder given as `CARGO_TARGET_DIR`
  (or `CARGO_BUILD_TARGET_DIR`) gives 0% hits across worktrees; the same folder as `--config build.target-dir='<dir>'` gives about
  82%. ADR 0014 §1's 6.5% was this, not the checkout path. The same holds for `CARGO_INCREMENTAL=0` set as a variable (see
  docs/benchmarks.md, "Local sccache"): put such a setting in cargo configuration, where it is not part of the key. Every tool
  that starts cargo now passes the folder through one accessor, `tools/paddock-dev/src/cargo_target.rs`, and drops the variables
  from the child's environment (the variable would outrank the configuration). A stand-in cargo in the tests fails when
  `CARGO_TARGET_DIR` reaches it, and a source audit (`tests/it/cargo_target_lint.rs`) fails when a tool sets the variable on a child
  outside its short list.
- **A server a tool starts is the machine's, not the test's or the job's (2026-11-16/17, feat/local-sccache).** Three review
  findings, one class. (1) A tool that starts the shared sccache server from a test starts it on the developer's machine (ER-45):
  the wrapper is prepared on first use by a cargo step (`local_sccache::Lazy`), never when the tool starts, and every test spawn of
  `paddock-dev` goes through `tests/it/dev_bin.rs`, which sets `PADDOCK_SCCACHE=off` (an audit fails on a direct use of the binary's
  path). (2) A server inherits the starter's `TMPDIR` and outlives it: builds failed once the starter's scratch folder was deleted, so
  the server now starts with a tool-owned `TMPDIR` and working folder. (3) Whether a running server is "ours" is decided by an
  exact comparison of the printed folder (`Local disk: "<dir>"`) or bucket and prefix, never by `contains`. CI keeps its per-slot
  sccache; a first version let the Mac runner join the agents' server, and the review found `CARGO_INCREMENTAL=0` (a `CARGO_*`
  variable, so part of the key) gave 4% hits against the agents' entries and that a shared server is one more thing that can stop a
  runner; the user dropped it.
- **sccache 0.19.0 latches a failed startup write check (2026-11-17, found for the RustFS cache).** At startup the server writes one test
  object (`RemoteStorage::check`); when that one PUT fails the server runs read-only for its whole life, every later write fails
  ("Cannot write to read-only storage") and the stats show 0 hits with a write error per compile (the first RustFS series: 138 of 138).
  The tool now reads `Effective cache mode` from `--show-adv-stats`, restarts a read-only server of its own cache once, and turns the
  wrapper off with the server's log path in the warning if it stays read-only. The server always logs its errors to a file in its run folder
  and never idles out; S3 without keys fails at once instead of waiting about 75 s in the metadata lookup.

## Linux VM guests (Paddock C21, 2026-10-25)
- Linux guests: `tart exec` (like `ssh` without a PAM login) has no logind session, so there is no `systemd --user`
  manager and no session bus; `loginctl enable-linger <user>` starts one, as a desktop login would. A desktop smoke
  needs no full desktop: Xvfb, stalonetray (XEmbed tray; libayatana-appindicator falls back to it when no
  StatusNotifierWatcher is on the bus), dunst (`dunstctl history` shows what reached the notification server) and
  xdotool for the tray menu. Start the app with `--hidden`: a focused window counts as "seen" and suppresses the toast.
- Build Linux test binaries in the guest's own release (ubuntu:24.04 arm64 container for the Ubuntu 24.04 guest), so
  glibc and WebKitGTK match; `cargo build --features tauri/custom-protocol` embeds the UI, without it a release binary
  loads `devUrl`.
- Step a fake clock on waits that are pending (blocked, not yet due, not cancelled), not on a count of waits started:
  another thread's short wait (a finished call's timer, its token already cancelled) bumps the count, the test advances
  before the wait it meant exists, and that wait never ends (plugin-host hang, CI run 6319; reproduced 1 in 192 under
  CPU stress, 0 in 384 with `FakeClock::wait_for_pending`).
  A count of pending waits is fooled too when the product gains a wait on the same clock (CI run 11672, 2026-12-22: the launch's
  hello wait moved onto the peer's clock, the test spent its advances on it before the Describe wait existed, and hung for the
  runner's 900 s): name the wait by its limit (`FakeClock::wait_for_pending_due_in`) while a child is still starting.
- WebKit (Safari, and WKWebView in the macOS apps) is a different engine, and its failures are macOS bugs, not test noise.
  (1) It has only `-webkit-user-select`: the unprefixed property is a separate one it ignores, so a rule that says only
  `user-select: text` cannot opt back in under the shell's `-webkit-user-select: none`; every rule sets both
  (`scripts/webkit-prefix.test.mjs`). (2) A click does not focus a button, so a key recorder that listens on the button
  hears nothing: focus it in the click handler. (3) Tab skips buttons and links unless macOS "Keyboard navigation" (full
  keyboard access) is on, Playwright's WebKit follows that default, and a test of what a keyboard user reaches presses
  Option+Tab there (`pressTab`, `tabKey` in paddock-e2e). Tauri's WKWebView takes the same system setting, so on a Mac
  without it a user also needs Option+Tab (or the setting) to reach buttons and links; Paddock keeps every action reachable
  by menu and shortcut for that reason. (4) `transition-duration: 0.01ms` is a real transition in WebKit: inherited colours
  arrive about 250 ms late after a theme change (axe saw the old scheme's colours); reduced motion sets `0s`. Run the three
  ui projects in WebKit before a build: `PADDOCK_WEBKIT=1 npx playwright test --project=gallery-webkit
  --project=shell-demo-webkit --project=workbench-demo-webkit` (in `ui/`).


## A CI job container whose PID 1 is `sleep` never reaps orphans (2026-10-25, Debrief 1.1.1)

Gitea's Linux job containers run `sleep` as PID 1. A process killed after its parent died is reparented to PID 1 and
stays a zombie for ever, and `kill(pid, 0)` still reports it. A test that checks "the grandchild is gone" passed only
when the shell happened to reap it first. **Rule:** "process gone" checks treat a zombie as gone (read the state from
`/proc/<pid>/stat` on Linux, `proc_pidinfo` on macOS); `paddock_proc::is_alive` already does.

The same holds for a group: Linux's `killpg(group, 0)` counts zombies too (macOS's does not), so a guardian that waited for a
SIGKILLed group to "empty" looked its whole bound (10 s) per group in such a container, and its test passed at 32 s
(2026-11-10, run 7904). **Rule:** "group gone" checks read the members' state too (`paddock_proc::tree::group_exists`
reads `/proc/*/stat` on Linux), and a test of a bounded wait asserts the outcome the wait logs ("emptied", not "still had
members"), because a hang guard longer than the bound cannot tell.

## Build a command line in one function (2026-10-25, Debrief 1.1.1)

Chromium's arguments were assembled in three places; after two branches merged, `--no-sandbox` landed after the start
page on Linux as root (only CI runs as root, so the macOS gate never saw it). **Rule:** one function builds the whole
command line, puts positional arguments last, and is tested for every combination of options on any OS (inject
"is root"/sandbox as a value).

## On macOS, an accepted socket inherits a non-blocking listener's flag (2026-10-25, Debrief)

A blocking test fake used a non-blocking listener; on macOS each accepted connection inherited the flag, so a request
that arrived a moment late read as "would block" and the fake dropped the connection — a client then saw "not
running". Linux does not inherit the flag, so only the Mac flaked. **Rule:** a blocking fake sets every accepted
connection back to blocking, and its test sends the request only after the fake has started reading.

## Compare mechanisms in tests, timings in benchmarks (2026-10-25, Debrief)

"Four connections are faster than one" failed 30 of 30 times under load. **Rule:** a test asserts the mechanism (four
requests held open at once), and the speed comparison lives in a benchmark with a budget (rule 16, `paddock-bench`).

## Many agents waiting on "load below N" start together (2026-10-25)

With a dozen agents each told to build only while the 1-minute load was under 20, they all waited, saw the load drop,
and started at once — load swung between 10 and 70 all night. **Rule:** heavy steps take a slot from one machine-wide
semaphore (a few mkdir-lock slots under the shared build volume, stale slots reclaimed by pid) instead of each watching
the load; the slot count is the rule-41 cap. Load watching stays for deciding how many agents to run, not when to build.

## Resident size counts freed pages on macOS (2026-10-27, Debrief)

A Debrief store worker with a physical footprint of 535 MB showed 1,965 MB of resident size (RSS) and was killed at its
2 GiB cap. mimalloc gives freed pages back with `MADV_FREE_REUSABLE` and tags them (vmmap: "IOAccelerator", tag 100);
they stay in the resident size until the kernel needs them, and are not in the footprint. Rule 26 only covered Linux
(PSS), so macOS fell back to RSS. **Rule:** every cap, budget and display uses `paddock_proc::process_memory` /
`tree_memory` (Linux PSS, macOS `ri_phys_footprint`, Windows private working set), never `sysinfo`'s `memory()`; a test
frees pages the way mimalloc does and asserts the figure is far below the resident size and the child survives a cap
between the two.

## `net::ERR_ABORTED` from `Page.navigate` names no cause (2026-10-28, Spotter)

A Windows CI run failed `a_missing_element_times_out_as_failed` with "the page did not load: net::ERR_ABORTED"; 20 earlier
Windows runs and 240 stressed local renders never showed it, and the error said nothing about why. Measured on Chrome for
Testing 156: Chrome answers `Page.navigate` with `ERR_ABORTED` for every load it cancels before the page commits: a
response that is a download (`isDownload: true`) or a 204, and a load that another navigation in the same frame replaced.
A dead renderer is reloaded, not aborted; a closed or reset connection is `ERR_EMPTY_RESPONSE`. The replacing navigation's
`Page.frameStartedNavigating` arrives just *after* the cancelled one's reply, so a check right at the reply misses it.
**Rule:** the driver turns `errorText` into a reason (download; replaced by a navigation to <url>, found after one more
browser-side call as an ordering barrier; otherwise the code), so the next failure names its cause instead of being
retried or guessed at.

**Follow-up (same day):** Windows run 6563 failed the same test with the plain code again, so the cause is neither a
download nor a replacement the driver saw. It still does not reproduce on the Mac. Two findings while instrumenting it:
(1) an unexplained abort now carries what the browser reported about the tab from its creation on (lifecycle steps, the
document request's `Network.requestWillBeSent`/`responseReceived`/`loadingFailed` with `canceled` and `blockedReason`,
requested and started navigations, crashes, detaches), and the real-browser tests write Chrome's net log
(`--log-net-log`) and print its page-load, cancellation and error events in a failed assertion. `Network.enable` sent
while a `Page.navigate` is unanswered gets no answer within 10 s, so it is enabled once when the tab is attached, and
the connection keeps only documents' network events. (2) The net log showed the "hermetic" test browser talking to the
internet: Chrome for Testing 156 with `--disable-background-networking` still connected to www.google.com,
accounts.google.com, update.googleapis.com and clients2.google.com. **Do:** give a test browser
`--no-proxy-server` and `--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1` (the rule also
maps IP literals, so loopback must be excluded), and assert from the net log that it connected to loopback only, so
"no real hosts" is checked rather than assumed.

**Likeliest cause, now guarded:** Chrome's `Page.enable` reports a navigation of the tab that is still running as
`Page.frameStartedNavigating` before its reply (Chromium's PageHandler::Enable, read 2026-10-28). A new tab's own first
navigation (`about:blank` from `Target.createTarget`) can still be running on a loaded Windows runner when the first
`Page.navigate` is sent. **Do:** note the navigation `Page.enable` reported, and let the first load wait (within the
caller's timeout, on events, no sleep) until that navigation committed or stopped loading. Both drivers
(paddock-chromium and Spotter's copy) now do this; the fake browser's `SlowStartPage` reproduces the abort.

## A local model over every item turns a background task into a machine hog (2026-10-28, Debrief)
Debrief's background "Learning human names" ran the local model over up to 2,000 names after every import. It held about
8 GB on the Mac and made a Windows PC sluggish for the whole run, for a result that rules, a names pack and the logs' own
metadata match or beat. **Rule:** work over many items never calls an LLM automatically or once per item; it uses
deterministic rules, TOML packs and static embeddings, and an LLM only answers bounded requests the user starts (rule 46).

## Rule 1 allows small releases alongside a large app (2026-10-28)
Consolidating CI, Dyno 1.0.0 and Spotter 1.0.0 had to run together, which "one app at a time" forbade, though the two
releases are small, finished apps in their own folders with their own tags. The rule's reason is attention and machine
load, and a release prep of a finished app costs little of either. **Rule:** one *large* app at a time; small,
independent releases (separate app folders, serialized tags) may run alongside it (rule 1, amended 2026-10-28).

## Rule 1 is one release at a time, not one app (2026-10-28)
Even "one large app at a time" held back work that cost the release nothing, while the real limits that day were two
single-job CI runners, the machine's load and conflicts in shared code (Dyno and Spotter both wait on the shared dialog
API). **Rule:** one release at a time; release-critical work first; other apps progress in parallel only while load and
CI capacity allow and only if they don't change shared code the release depends on (rule 1 and ER-1, amended
2026-10-28).

## A turn budget in a test wait is a timeout in disguise (2026-10-28, paddock-ui, Debrief)
The boot-every-dialog harness gave a dialog window 200 macrotask turns to become stable, and Debrief's dialog spec 400
render rounds to leave Loading. On a busy CI runner a first `import()` of the settings screen took longer, and both
reported "never leaves Loading" for a dialog that was fine. **Rule:** a test waits on the condition itself (the promise the
code awaits, `whenStable` over pending tasks), never on a count of turns, rounds or milliseconds; a wait that can hang is
left to the runner's test timeout, which names the test (rule 5).

## Material first, because it is tested (2026-10-28)
Hand-rolled components (for example `pd-table`'s sticky header over virtual scroll) cost us bugs that the Angular
Material and CDK equivalents already solve and test. **Rule:** use a Material component wherever one fits and CDK for
the behaviour Material lacks; hand-roll only what neither provides, with the reason in the doc comment (rule 47, retired
by the decision of 30 December 2026, roadmap 1959).

## aws-lc's jitter entropy aborts on Windows VMs; build with AWS_LC_SYS_NO_JITTER_ENTROPY=1 (2026-10-28, Spotter)

Spotter's one test that completes a TLS ClientHello died twice on the Windows runner (a VM) with 0xc0000409, no panic
and an empty stderr (runs 6457 and 6628). The probable cause: the first random draw in a process seeds aws-lc's
generator from CPU Jitter Entropy, which calls `abort()` when the jitter source fails its health tests three times
(aws/aws-lc-rs#1072, open, seen on Windows VMs and at early boot), and the MSVC CRT turns `abort()` into a fast fail
with that code, which reads like a stack overrun. Not caught in a dump; on the Mac 8,680 fresh processes under load
never failed. The shipped app takes the same path for mail and HTTPS. **Rule:** an app that links aws-lc (rustls'
default provider, reqwest's `rustls`) sets `AWS_LC_SYS_NO_JITTER_ENTROPY = { value = "1", force = true }` in its
`.cargo/config.toml` `[env]`, with a test that reads it through `option_env!`, and never sets the target-suffixed
variant, which the build script reads first. Windows 0xc0000409 is any self-triggered abort (`abort()`, `__fastfail`,
`/GS`), not proof of a buffer overrun: look for a C `abort()` first.

## Per-host CI state keyed by app and job breaks with two jobs on one host (2026-10-28, CI kit)

Planning several jobs at once on one host (more runners per host) showed that every kept folder of the kit was named
after the app and job only: a second run of the same job would have replaced the first one's checkout
(`stable-workspace`), killed its test processes and deleted its temp folders (`host-cleanup`), pruned its build folder,
and stopped its sccache server (one fixed port). The runner already gives every job a folder of its own
(`<workdir_parent>/<16 hex>/`, `RUNNER_TEMP` in it, removed after the job). **Rule (ADR 0025):** what need not outlive the
job goes in the runner's job folder; what must stay warm is a kept folder of the job's slot, declared once in
`conformance/ci/kept-folders.txt` and reached only through `conformance/ci/job-isolation.sh`; process patterns are
anchored on `{tmp}`, `{build}` or `{slot}`, never on a shared name.

## A lock that can be reclaimed races; take an OS lock and act while holding it (2026-10-28, CI kit)

The first job-slot lock was a `mkdir` with an owner file and a reclaim when the owner looked dead; the review found two
jobs could both hold a slot (rename away, check, move back), and the disk sweep checked "slot idle" and then deleted, so a
job could take the slot in between. **Rule:** a lock between processes is an OS file lock held by a process that lives as
long as the owner (`paddock-slots`, `./dev ci slot`: the kernel frees it when the holder dies, so nothing is reclaimed),
and work that needs "nobody holds X" runs while holding X's lock (`./dev ci slot idle-run`), never after a check.

## A CI script tested only on the Mac's bash 3.2 can break in bash 5 (2026-10-28, CI kit)

`job-isolation.sh` passed every test on the Mac and failed in CI's containers (bash 5.2): `patsub_replacement` made a
backslash in `${v//p/r}`'s replacement an escape (every scoped process pattern became an invalid regular expression), and
command substitutions dropped `-e` (a missing CI home became an empty one). **Rule:** a CI shell script never puts a
computed value into `${v//p/r}`'s replacement (concatenate instead), sets `shopt -s inherit_errexit`, checks a value a
substitution must produce, and its tests are also run under the container's bash before pushing (`docker run node:22`).

## A fake clock next to real processes must not run away from the real one (2026-10-28, Pitcrew)
Pitcrew's supervision tests drive the supervisor with a fake clock but real runner processes, and failed or timed out
only on a loaded CI runner (run 6628): (1) a test took the runner's "task started" line for the job's process, then
jumped the clock 120 s with no look at the processes in between, so the job counted as over (its process started
after the line under load); (2) the job's start is the fake clock's time while its processes' start times come from
the real clock, so a clock that ran ahead while the machine was slow put the leftovers outside the job
(`ATTRIBUTION_SLACK`, 10 s) and they were never found; (3) a 60 s clock step during a leftover's stop passed the stop
timeout before a slow process could exit; (4) real-time job lengths (`sleep 3`) and 80 clock steps, each a full
process-table read, scaled with the load. **Rule:** a test double's job lasts until the test releases it, never a real
time; a test waits for what the system under test has *seen* (its usage, its list), not for the input it was given;
while the system compares the fake clock with real OS timestamps, the clock follows the real one (`until_real`) and
holds still while a real process reacts to a signal (step it only where the product needs time to pass, such as a
job's end after `IDLE_CONFIRM`); a tool's timeout ends its whole tree: on Unix its own session (`setsid`, so an
interactive login shell gets no `SIGTTIN` either) and `killpg`, on Windows a kill-on-close job object, which also holds
helpers that left the tree (`taskkill /T` misses those); otherwise `cmd /c`'s and a login shell's children outlive it
(nextest's "leaky"). A test of a timeout gives up on a condition (the tree is complete), never on a time budget.
Reproduce with a delay knob in the fake (`spawn_delay_ms`), not by hoping for load.

## Unrecorded benchmark conditions made 182k and 1.3M events/s look like a contradiction (2026-10-29)
Two quoted ingest numbers, about 182k and 1.3M events/s, were argued over as if one was wrong. Neither came with machine,
load, build profile, corpus or command, so nobody could tell whether they differed by a release build, a quiet machine, a
different corpus or a real regression, and stale figures kept being quoted from ADRs and old job logs. **Rule:** record
every benchmark you quote as a results block (date, commit, machine, load, build, corpus and generator, exact command,
runs, numbers with budget and verdict, physical-footprint memory) in the owning `docs/performance.md` or
`docs/benchmarks.md`, and link it from wherever the number is quoted; a number without a block is not evidence (rule 48).

## A sticky header needs a z-index above everything that scrolls under it (2026-10-28, all apps)
"The cell covers the header when scrolling": a `position: sticky` header with `z-index: auto` paints in tree order with the
rows, so a later cell that is positioned or makes a stacking context (opacity on muted rows or hover actions, a relative
badge, a transform) paints over it, and a sticky column at the header's own z-index wins the tie. Fourteen tables in three
apps and the shared shell had it (ADR 0027 lists them); none showed with the mock data, so a run-time sweep alone would not have found them.
**Rule:** every sticky header sets a z-index from the table ladder (`--pd-z-table-header` above sticky columns above row
actions) and an opaque background; C43 checks every instance and `expectHeaderOnTop` checks a grid at run time (ADR 0027,
rule 40).


## Stale servers and stale builds (e2e and screenshots, 2026-10-28)

Three times in one night tests and screenshots ran against old code: (1) `reuseExistingServer: true` on fixed ports
(4300 to 4302 and the apps' own) silently reused another worktree's or an old dev server, so the tests "passed on the old
code"; (2) `ui/dist` and the generated, untracked `ui/projects/paddock-ui/css/*.css` were older than their sources, so
screenshots showed old text and a reviewer reported a bug that existed only in stale CSS. **Rule:** one mechanism in `@decryp7/paddock-e2e`
(ER-21, rule 42), not another warning. A running server is reused only with `PW_REUSE_SERVER=1` (default never, and
never on CI; `reuseServer()`, `paddockConfig`); `e2ePort` derives the local default port from the worktree (`20000 +
(hash(git top level) mod 160) * 100 +` the config's last two digits: disjoint blocks) and still refuses a default on CI
(`e2ePortOrCiDefault` keeps the apps' fixed CI ports); and the config checks, at load and so before any server starts,
that what it consumes of ui is built from the current sources. The build writes a content stamp (`css/.source-hash` by
`npm run build:css`, `ui/dist/.source-hash` by `npm run build -w ui`); the check recomputes the hash of `scss/**` (and
every file of the package for the dist, except tests, bin/ and the generated css) and fails with "rebuild ui: npm run build -w ui" on a mismatch, a missing stamp or
a missing css entry. A content hash, not mtimes: unchanged rebuilds, checkouts and touches never false-fail. Which
guard: `paddockConfig({ buildGuard: 'none' | 'ui' | 'ui-dist', uiRoot })`; an app's own config calls
`appBuildGuard(__dirname, uiRoot)`, which picks `ui-dist` only when the app's tsconfig maps `@decryp7/paddock-ui` to
`ui/dist` (today Spotter), else nothing. `PW_SKIP_BUILD_GUARD=1` skips it. The ui config checks the css only with `PW_REUSE_SERVER=1` (its webServers run `build:css` themselves). Dot-files (`.DS_Store`) are ignored; README and doc edits under `projects/paddock-ui` mark the dist stale on purpose (every non-test file counts). A direct `ng build paddock-ui` leaves `ui/dist` unstamped, so the guard fails: build with `npm run build -w ui`. Tests: `build-guard.test.ts`, `env.test.ts`
(including every app config on a fresh checkout). Proposed binding rule (the user decides): every Playwright config
uses these three, and `scripts/new-app.mjs` templates do.

## 2026-10-29: a harness that stands in for a plugin must stand in for its routing and its ACL

The ADR 0026 real-window probe ended "no report within 90s: the dialog page never became ready" on macOS, and it looked like
a product fault (a hidden window that never readies). It was the harness: the page sends the shell's commands as
`plugin:paddock-shell|dialog_take_input`, but the probe registered them as bare app commands and had no ACL, so Tauri
refused every call ("paddock-shell.window_pong not allowed. Plugin not found") before the probe's handler saw it. The page
booted fine (the DOM was there, and the ready of ADR 0026 §4.2 took about 10 ms once the calls arrived). "Refused" was told
from "never made" only by silence in the probe's own log, and confirmed by calling a command from the webview by hand; the
probe could not tell them apart. **Rule (guidance):** a probe or test that replaces the app's plugin registers a plugin of
the same name and an ACL resolved from the app's real capability file, so a wrong capability fails it; it prints every call
it receives, with its time, and the calls seen when it gives up. A refusal itself shows only in the webview console or as a
`RuntimeAuthority` check, so a harness that needs to name it asks the authority, not the log. C48 checks the capability file
of every app on the shared shell.

## 2026-10-29: a row's actions must fit their own box, or the tooltip anchored to it covers them (Dyno)

A row-action cluster got one tooltip on its container, placed left of the container. In the active-alarms table the cluster's
cell was 40 px wide for three 28 px buttons that overflowed to the left, so the tooltip opened over the buttons, took the
pointer (a `mouseleave` after 30 ms) and the second and third actions never showed one. The reverse also happened: widening
the cell pushed the buttons past the clipped edge of the grid at 1280 px, out of reach. **Rule (guidance):** a cluster's box
holds all its buttons (a column as wide as the actions), and the row-actions e2e (every action must show its tooltip, whose
text is its name, and the tooltip must overlap no other action) is the check; a tooltip on an icon-only button is never left
to a per-button `matTooltip` inside a cluster.

## Chromium tests compared a loaded machine with a product timeout (2026-10-28, paddock-chromium)

Three `paddock-chromium` tests failed on CI runs of several branches and never on a quiet machine: (1) `a_real_browser_reads_a_page_and_closes_cleanly` and `a_cancelled_load_says_whether_it_was_a_download_or_replaced` asserted `Browser.close()`, whose 5 s grace (`CLOSE_GRACE`, the product's bound before it kills the tree) is a fine product choice but a time budget as a test assertion: a loaded runner let Chrome take longer (macOS 6662, Windows 6726, 13 s test); (2) `a_page_is_read_snapshot_by_snapshot` pushed a 16 MiB page (`MAX_HTML` + 1) through the fake browser in a debug build to see the size cap refuse it, which outlasted the 10 s call timeout on a macOS runner and gave `Timeout` instead of "larger". **Rule:** a test asserts the mechanism (the browser exits by itself and is not killed; the cap refuses a page one byte over it), never that it happened within a product timeout; give the code under test the cap as a parameter so a few bytes prove it; wait on the condition (`close_gracefully` returns the moment Chrome exits) with a hang guard that only stops a browser that never exits. A failing wait names what the thing it waited for reported (the load's own result), so the next failure carries its cause.

This is the same lesson as "A turn budget in a test wait is a timeout in disguise" for assertions on a product's own grace period: wait on the condition, and let a generous hang guard (never an expectation) stop only a thing that never ends. A third cause was found in the same test by review: its server took one connection at a time with a blocking read, so an idle socket Chrome opened (a preconnect or backup connect) could hide the real request; each connection now has its thread and a failed wait prints what the server saw. C30 now flags a non-negated `assert!` over a bare `.close()` or `.close_gracefully(..)` (the calls that wait out a grace). Waive `close_gracefully` with `// conformance: hang-guard` and a grace of at least 10 s, or either call with `// conformance: grace-free — <why>` when the thing had ended already; a forced end (`assert!(!b.close_gracefully(Duration::ZERO))`) is not flagged.

## 2026-10-29: the Tauri template's crate types cost more than the linker (all apps)

An incremental debug rebuild of Debrief spent 0.61 s linking the binary, but about 1.5 s writing a 1.0 GB static archive
(about 1.25 s) and linking an unused cdylib (0.24 s), both from Tauri's template
`crate-type = ["staticlib", "cdylib", "rlib"]`, which only iOS and Android use. `rlib` alone cut the rebuild by 25%
(Debrief) and 38% (Dyno); lld was slower than ld-prime and cannot read the macOS 27 SDK. Dropping the crate types also
changes release output, though not its behaviour (verified function by function on Dyno): cargo hashes each unit's LTO
mode into `-C metadata`, so the dependencies are compiled bitcode-only under new hashes (other `TypeId` values, folding
and inlining). Also: cargo fingerprints the linker, so a timing wrapper set as the linker after a build recompiles
everything. **Guidance:** app crates build an rlib only; measure link time with a linker wrapper
(`scripts/perf/link-time/cc-timed.sh` at commit `d4a3f7b985`) set before the first build, and compare
release binaries function by function (`classify.py` beside it), not by checksum.
Results: [Debrief](../apps/debrief/docs/performance.md#2026-10-29-incremental-rebuild-and-link-time-docslink-time),
[Dyno](../apps/dyno/docs/performance.md#2026-10-29-incremental-rebuild-and-link-time-docslink-time),
[Dyno release identity](../apps/dyno/docs/performance.md#2026-10-29-release-identity-of-the-rlib-only-crate-type-docslink-time);
details: [research/2026-10-29-link-time.md](research/2026-10-29-link-time.md).

## Test isolation (Debrief, 2026-10-29)
- `import-range.spec.ts` failed now and then ("expected undefined to be ImportRangeDialog") in full `ng test` runs only.
  `ImportRange` opens its dialog through `openLazy`, whose chunk arrives after an unknown number of event-loop turns; the
  spec waited `settle(undefined, 2)`. On a loaded machine the dialog was not open yet. Earlier the same day `live/components.spec`
  (commit a78de2d86) had patched `FakeDock.prototype.setTitle` and restored it only on the last line, so a failing `expect` leaked the patch.
- **Wait on the condition, never on a count of event-loop turns.** `openDialog(dialogs)` (`testing/helpers.ts`) waits with
  `vi.waitFor` and fails when no dialog opens. To prove a fix, model the slow case (a chunk that takes 25 turns) so the
  old wait fails every time, not now and then.
- **An optional chain never performs a test's action.** `dialogs.stack().at(-1)?.ref.close()` does nothing when the
  dialog is missing, so the test passes or hangs on the next `await`.
- **A prototype patch is always a `vi.spyOn` under `restoreMocks`,** also restored after each test by a global
  `afterEach(vi.restoreAllMocks)` in `test-setup.ts` (specs share a page, `isolate: false`). Assigning to a prototype, or
  `Object.defineProperty`/`assign` on one, is banned in specs by ESLint (rule 49, ER-21).
- **Known gaps of the lint (Debrief only, today):** a prototype reached through a variable (`const proto = X.prototype;
  proto.y = …`) and a patch on a shared object (`Object.defineProperty(navigator, …)`, `document`, `window`,
  `globalThis`) are not flagged. **Follow-up branch (planned):** move the selectors into the shared
  `@decryp7/paddock-eslint` preset, add a shared-object rule (fix: `vi.spyOn(obj, name, 'get')` or `vi.stubGlobal`) and
  convert Debrief, Dyno and Pitcrew.
  Non-dialog optional-chain actions (about 54 in Debrief specs, e.g. `buttons[1]?.click()`, `handlers[0]?.(…)`) are not
  flagged yet; the follow-up bans `ExpressionStatement > ChainExpression` in specs, keeps cleanups such as
  `getSelection()?.removeAllRanges()` with a disable comment, and converts the rest to `!` or `el()`. It also catches
  `menu?.items[0]?.run()`.

## 2026-10-29: a "global" input must mean every build, or the branch runs everything (affected planner)

`scripts/affected.mjs` treated the whole of `.gitea/`, the planner's own files, `.cargo/`, `lint/` and `conformance/(ci|release)/`
as global, so a branch that added one id to the conformance `--only` list in `ci.yml` (feat/icons-mat-registry) or one line
to `affected.test.mjs` (dyno/shell-1.0) ran every app, crate and UI job, against the rule that branches get affected runs
and the full gates run once on main. **Guidance:** a file is global only when every build reads it (`rust-toolchain`, the
root `package.json`, `.npmrc`, `.nvmrc`, `tsconfig/`). Narrow the rest to what it reaches and write the reasoning as a table
next to `GLOBAL`: the planner's files mark tools, ui and paddock-dev (the `plan` and `tools` jobs run `affected.test.mjs`), `ci.yml` marks the jobs whose text changed (line-based split; everything when it cannot
be split or the header changed), a shared action marks the jobs and workflows that use it, `.cargo/` and `lint/` the Rust
builds. Anything that cannot be narrowed still fails safe to everything.

Review found six places where the first narrowing selected too little: a second implementation of the same rules (the Rust
port in `tools/paddock-dev`, compared by a golden test) kept the old list; `--files` mode diffed HEAD with a working tree that
equals it, so a committed change looked unchanged; the shared scripts under `conformance/` reach the crate job through the
actions that run them; the `plan` job wires every other job; a line-based YAML split is only safe if it refuses anything it
does not understand (comments on keys, flow mappings, anchors); and mutants survived because tests asserted `every(...)` over
possibly empty lists. **Guidance:** when narrowing a trigger, grep for every consumer of the old list, make a narrowing fail
safe to everything on any input it cannot model, and assert exact lists in tests, never `every` on a list that may be empty.

## Stale, duplicate and global-trigger CI runs wasted the runners (2026-10-29)
One day of CI went on runs for superseded branch heads, the same head dispatched twice, runs for branches already merged
into another branch, and global triggers in the affected planner that made every run build everything (fixed in
b618b5c97). **Rule:** cancel older queued runs before dispatching, dispatch once after the last review fix, give merged
branches and docs-only changes no CI, and keep branch runs on the affected plan (rule 50).

## Slow imports hid cheap wins in threads and per-item cost (2026-10-29)
Debrief's import was bound by 2 Tantivy writer threads and a single-threaded catalogue, and regex was 38% of parse time.
Nobody asked whether more workers or a cheaper operation would help until the numbers were read by accident. **Rule:** for
any slow operation, measure both: can more threads or workers run it (bounded by the kind of work), and can each item cost
less? Make thread counts Settings with an "Auto" default, and give long or bulk designs a "Parallelism and cost" section
(rule 51).

## Long work in an agent needs the shell's job mechanism, not a poll of our own (2026-10-29, Dyno)
Dyno's first jobs (6c73efd75) polled the agent for their status with a runner of their own: the shell's Jobs view stayed empty,
the pages had two mechanisms, every UI request still had a 15 s timer, and a log read could be cancelled only between logs.
**Rule:** work that runs in another process pushes its `paddock_jobs::wire::WireSnapshot`s, the shell relays them as
`paddock://jobs`, and the pages follow with `JobsStore` and `JobFollow`; the UI has no timer at all (the shared
`uiTimeoutProblems` check runs over the app's sources as a test). A tool that streams its output is read line by line with
`OnCancel` killing the child, so Cancel does not wait for the next line, and the reading happens on a thread of its own: a
killed shell's own children keep its pipe open. Anything that waits for another read waits on a `Condvar` that Cancel also wakes.
**Also:** a store that every dialog window shares must not ask for the shell's jobs store at construction (it sends a request the
dialog's contract may not declare); resolve it when a job starts.

## 2026-10-29: a window built inside a plugin hook deadlocks the main thread (Spotter, Dyno, Pitcrew, the demos)

Spotter 1.0's release build never opened a window: the process kept running, `sample` showed the main thread waiting
on a mutex and nothing reached the log. Symbolised (a debug build in a throwaway Tart VM), the main thread was in
`tauri::Builder::build` → `AppManager::initialize_plugins` → the shell plugin's `setup` → the app's set-up closure →
`paddock_window::tauri::start` → `create_main` → `WebviewManager::prepare_pending_webview` →
`Mutex<PluginStore>::lock`. Tauri 2 holds its plugin store while it runs every plugin's `setup`, `on_event`,
`on_page_load`, `on_window_ready` and `on_webview_ready`, and building a webview locks that store again on the same
thread. Not VM-specific: the same deadlock reproduces on Tauri's mock runtime. Five apps had the same mistake (Spotter,
Dyno, Pitcrew's shell branch and both demos) and the shell's run-event hook a sixth (Dock click, Finder "Open with").
**Rule (ADR 0029):** the shell opens the start (`Builder::tray`, `Builder::launch`, `Builder::add_to`); apps never call
`paddock_window::tauri::start`; window work a hook triggers runs after it (`after_plugin_hook`); every shared plugin
marks its hooks with `plugin_hook_scope`, and Paddock's window builders refuse to build inside one. Each app tests its
composed start with `paddock_shell::testing::start` (C50). Neither Spotter nor Dyno installed a backend for the `log`
crate, so every shared crate's line (the start's error among them) was lost: every app installs `paddock-log` first
(`paddock_shell::logging::install`). Also: a start-up hang with an empty log is checked first with a symbolised stack,
not by guessing at the VM.
The rule of ADR 0029 and the check C50 went with Tauri, roadmap 1706: there are no plugin hooks any more. That each app tests
its composed start is now roadmap 1928's; the log rule holds as before.

**2026-10-30, Pitwall 1.1 on the shell.** Three things the move found. (1) The shared updater had no Offline switch: an app
with a fail-closed Offline mode (Pitwall) would have let About's Updates and the daily check reach the network, and Dyno's
and Spotter's update checks have no Offline switch at all. Local first means every network path takes the app's Offline
predicate and fails closed when the app does not know (`UpdatesBuilder::offline_mode`); a shared crate that opens a
connection without one is a bug. (2) An app's command may share a name with a shell command (`job_cancel`,
`open_login_items`): the plugin prefix keeps them apart at run time, but the generated names and the guard do not; the
shell's `Builder::problems` reports it, so every app's tests call it. (3) Hiding a "constant" column across two rows hid a
key's dates and a preset's defaults that no other place showed: a column is constant only across three or more rows (UI
review 2 rule 5), and a row's own facts (its dates, its settings) are never hidden.

## A work-stealing test picked its victim by position (2026-10-29, paddock-download)
`a_slow_range_is_split_so_neither_the_tail_nor_the_hash_waits_on_it` made the range at offset 0 slow and expected it to be
split. On a loaded Windows runner (CI 7110) its worker was descheduled before sending the request, and the other workers
split the unstarted range below the split threshold, so nothing was left to split. **Guidance:** a test about work stealing
must not pick the victim by its position; gate the fake so the victim is in flight before a stealer can run (ADR 0031,
rule 49).

## 2026-10-29: a host runner's temp folder is the user's temp folder (CI hermeticity, ER-14)

On the Mac host runner, `os.tmpdir()` and Rust's `temp_dir()` are the runner user's `/var/folders/.../T`, the same folder
the agents' local test runs on that Mac use. Debrief's leak check snapshotted and checked it, so a local run that died
during a CI job made the job fail with leaks it did not cause, and the CI tests wrote there too. **Guidance:** every job
on a host runner that runs tests or checks a folder gets a folder of its own first: the shared `job-tmpdir` action
(`RUNNER_TEMP/t` as `TMPDIR`, `TMP`/`TEMP` on Windows; removed as the last step), and checks name that folder explicitly
(`--dir "$PADDOCK_JOB_TEMP"`). A conformance test holds every job that runs `check-temp-leaks.mjs` to it.

Review of the fix (2026-10-29): a job's own temp folder is not enough. **Sockets fall back to `/tmp`** when the temp path is
too long (the runner's per-job folder is), so the leak check and the tests still met other runs there. A short socket
folder per job (`PADDOCK_SOCKET_BASE`, `/tmp/pd-XXXXXXXX` from mktemp) comes before `/tmp`; scanning all of `/tmp` (`--shared`) is only
right in a Linux container, where `/tmp` is the job's. **One owner:** job-isolation's acquire already pointed `TMPDIR` at
the runner's folder; two mechanisms would disagree, so `conformance/ci/job-tmpdir.sh` is the only code that sets
`TMPDIR`, `TMP` or `TEMP` (a test fails on any other writer), and every host job gets it through acquire. **macOS'
bash 3.2** (what `shell: bash` runs on the Mac host) cannot parse an apostrophe inside `${var:?word}`, `${var:-word}`,
`${var:+word}` or `${var:=word}` within double quotes, nor a `case` with unparenthesised patterns (`a)`) inside `$(...)`:
write `(a)`. A `$(...)` inside a case branch is fine (an earlier version of this lesson said otherwise). `bash -n` does not
always catch the second, so a conformance check greps every CI script for both and also runs `/bin/bash -n` where it exists.

## A fake server's polling timeout belongs after the handshake (2026-10-29)
Spotter's and `paddock-chromium`'s fake DevTools servers set their 10 ms polling read timeout before
`tungstenite::accept`, so on a loaded runner a client whose upgrade request came a tick late was dropped mid-handshake
(Windows os error 10053). Debrief's copy had hit the same bug earlier ("Handshake not finished") and was fixed alone.
**Rule:** a fake server completes its protocol handshake under a read bound far above any scheduling delay (seconds,
not ticks) and only then sets its polling timeout; the
regression test keeps the client quiet for many ticks before it shakes hands. A fix in one copy of duplicated code is
searched for in the others the same day.

## An unexplained browser abort needs its cause in the message (2026-10-29)
`net::ERR_ABORTED` covers every load Chrome cancels before commit: a download, a replacing navigation, the tab's own first
navigation, and a restart of the browser's network service. Fixing them one guess at a time cost three rounds of Windows
CI. Ending the network service locally reproduced the Windows trace exactly. **Rule:** a driver error that can have
several causes says which ones it ruled out (the trace, the network service's process), and a real-browser test drives
each named cause on purpose (ADR 0030). Diagnostics land before a fix that would hide the cause.

## 2026-10-29: `ControlOrMeta` follows the test machine, the app follows the page (Dyno's WebKit leg)

Dyno's WebKit e2e on the Linux runner failed every shortcut test (command palette, Settings with `Mod+,`, and the axe
pass over the palette): `devices['Desktop Safari']` gives the page a Mac user agent, so the shell's `currentPlatform`
binds `Mod` to Cmd, while Playwright's `ControlOrMeta` resolves on the host (Linux) and pressed Ctrl. The branch runs are
Chromium-only and the macOS runner has a Mac host and a Mac page, so only the WebKit-on-Linux leg (main pushes) saw it,
and the Settings tests had been red there since that leg began. **Rule:** e2e tests press the app's shortcuts with
`pressMod(page, 'Mod+…')` from `@decryp7/paddock-e2e`, which reads the page's navigator; never `ControlOrMeta` for an
app shortcut. The selftest `mod-key.shot.ts` makes the mismatch on any host by giving the page the other platform.

## 2026-10-30: CI runners have the VC++ runtime, so only a clean PC or an import check shows a missing one (Dyno, all apps)

On a clean Windows 11 VM, Dyno 1.0's `dyno-agent.exe` exited with 0xC0000135 (`STATUS_DLL_NOT_FOUND`) until Microsoft's
VC++ redistributable was installed: it imported `VCRUNTIME140.dll`. Every app with a sidecar shipped the same import.
Tauri's `staticVCRuntime` covers only the main binary, and each sidecar is a crate of its own. No CI job could see it:
the Windows runners have Visual Studio's build tools and therefore the redistributable, so every build, test, smoke
run and installer test passed. **Rule (ADR 0032):** every Windows binary links the C runtime statically (`+crt-static`
in the root `.cargo/config.toml`; every app sets Tauri's `staticVCRuntime` to false, because the two together do not
link), and every Windows installer build runs `conformance/release/windows-crt-imports.mjs` over the files it ships. More
generally, a dependency that the build machine has and a user's PC may lack (a runtime, a framework, a font, a driver)
is checked on the artifact, with an import or bundle check, or on a clean machine, never inferred from a green CI.

## A pid is not a process: one test's close could kill another test's browser (2026-10-30)
`paddock_proc::kill_tree` read the process table, ran `taskkill /T /F`, then killed every pid from that table again. By then
those pids were free, and Windows hands a freed pid on at once: with four real-browser tests in parallel, the next owner was
likely another test's Chrome helper, and killing its network service gives exactly the `ERR_ABORTED` trace of the Windows
flake. That was the suspected cause, and **the suspected cause was disproved by run 7158; the flake has another cause
(WP-4)**: run 7158 failed with `ERR_ABORTED` on Windows with every identity fix in place and none of the ADR 0030 code
(handled apart, with a local Windows reproduction). Do not call a cause confirmed until a run shows it, and keep the fix
for a real mistake apart from the hunt for a flake's cause. The sweep
found the same mistake in four shapes across the family: a snapshot killed later, a tree built from parent pids (which outlive
their processes on Windows; an "explorer orphan" then joins a browser's tree and its memory cap), a `killpg(child.id())`
after `try_wait` had reaped the child, and a pid trusted from a file. The first fix had a gap of its own: macOS's
`proc_pidinfo` refuses a setuid child (EPERM), so such a child had no identity and ran unsupervised; the start time comes
from `sysctl(KERN_PROC_PID)` instead, which answers for every process.
**Rule 53 (ADR 0033):** never act on a reusable OS name (pid, port, temp path) read earlier: hold it (handle, job, listener)
or verify its identity (`paddock_proc::ProcessId`, pid plus start time) right before acting; trees follow parents by age or
job membership. Clippy's `disallowed-methods` and check C53 enforce it. **Also:** when a flaky test fails right after
another test in the same binary ended something, suspect the ending before the failing test; and test an identity source
with a process of another user, not only your own.

## 2026-10-30: a caller that waits on macOS `BACKGROUND` threads waits as long as the machine is busy (Debrief)

`debrief-cli`'s `the_report_is_written_as_html_and_never_overwritten_silently` took 3 to 9 s on the Mac runner most of
the time, 36 s, 63 s and 102 s (timed out) on busy runs, and timed out again in debrief.yml run 7150; on Linux it never
passed 10 s. The report's analyses run on Debrief's shared mining pool, whose threads
`debrief_core::threads::lower_priority` put in macOS's QoS class `BACKGROUND`, the lowest class: it is kept to the
efficiency cores and runs only after default and utility work, with its I/O throttled. While the shared Mac was loaded,
the CLI's foreground thread waited on workers that barely ran. Measured on the Mac mini with 14 `nice -n 20` CPU hogs,
which normal-priority threads preempt: the report build went from 0.16 s to as much as 12.7 s while the import beside it
did not change; with `UTILITY` the same build stayed at 0.09-0.33 s
([performance.md](../apps/debrief/docs/performance.md), 2026-10-30 block). **Lesson, now rule 52:** work a caller may
wait for (a report, an analysis, an import blocked on a lock, a download) never runs at an OS's starvable background
level; lowered means `UTILITY` on macOS, nice 10 on Linux and below-normal on Windows. Family ADR 0020 was amended the
same day: its `Background` class uses those levels, and only `Idle` work, which nobody waits on, may use the starvable
ones (check C54).

## A launchd `Background` job is DARWIN_BG as a whole: thread QoS cannot lift it (2026-10-30, Dyno)
After Debrief's report waited on `QOS_CLASS_BACKGROUND` pool threads (100 s instead of 3 s on a loaded Mac), Dyno's disk scan
had the same class, and the agent itself ran as a launch agent with `ProcessType Background`. launchd spawns such a job as
`POSIX_SPAWN_PROC_TYPE_DAEMON_BACKGROUND`; xnu makes that task DARWIN_BG "always, no exceptions" and clamps every thread of it
to the `BACKGROUND` band (`osfmk/kern/task_policy.c`, `thread_policy.c`; `ps -M` shows priority 4 on every thread of such an
agent). Every request of Dyno's app is answered inside the agent, so the whole UI waited on starvable threads, and a thread set
to `UTILITY` there stays clamped.
**Rule:** a process that answers requests somebody waits for is never a launchd `Background` (or `Adaptive` without XPC) job;
use `Standard` and lower individual threads instead, at the gentle levels of rule 52 (`QOS_CLASS_UTILITY`, nice 10,
`THREAD_PRIORITY_BELOW_NORMAL`). Tests read the class back (`pthread_get_qos_class_np`) and the plist's `ProcessType`.
On Linux the same goes for the idle I/O class: Dyno's systemd unit now says `IOSchedulingClass=best-effort` with
`IOSchedulingPriority=7`. **Follow-up (ADR 0020):** Dyno's `dyno_platform::priority::lower_current_thread` copies Debrief's
`debrief_core::threads::lower_priority`; both go once the shared `paddock_jobs::exec::priority::apply_current(Class)` exists,
and the shared `paddock-service` renderer's `low_priority()` output moves off the starvable levels then: the systemd
text (`IOSchedulingClass=idle`) to best effort 7, and the launchd text's `LowPriorityIO` (I/O throttled like the background
band), both still in its golden files.

## 2026-10-30: on Windows a `BELOW_NORMAL` thread does not run while normal threads are ready (Dyno)
The batch that lowered every Dyno agent thread to `THREAD_PRIORITY_BELOW_NORMAL` (rule 52's gentle Windows level) turned
three Windows CI tests red (runs 7166 and 7168): the baselines test found no sample because the sampler had not ticked
yet, and the counters listing passed its 10 s deadline (2.5 to 7.4 s at normal priority on main). Windows schedules
strictly by priority: a ready thread of a higher priority always runs first, and a lower one is preempted the moment one
becomes ready ([Scheduling Priorities](https://learn.microsoft.com/en-us/windows/win32/procthread/scheduling-priorities)).
The dynamic boosts are for foreground windows, input and finished waits
([Priority Boosts](https://learn.microsoft.com/en-us/windows/win32/procthread/priority-boosts)); the anti-starvation boost
for a ready thread that has not run comes only after seconds. That figure is from Windows Internals, not checked against
Microsoft Learn: its [Priority Inversion](https://learn.microsoft.com/en-us/windows/win32/procthread/priority-inversion)
page (fetched 2026-10-30) describes AutoBoost, priority floors for the owner of a lock a higher thread waits on, not a
timed boost. None of this shares the CPU the way macOS QoS or Linux nice do, so on a machine whose cores are busy with
normal work, a lowered thread waits seconds at a time. A review then found more threads a person waits on that ran
lowered: the pinned counters reading (it holds one of the two slots the Counters page's requests use, so stalled readings
would make a request come back Busy), the reverse DNS behind Look up names, the Network page's traffic refresh and the
deadline probes at the start of a scan. **Rule (rule 52, amended):** every thread has a role. Live work is what a person
waits on within a deadline or for a screen to fill (requests, probes with a deadline, a sampler, a page refresh) and stays
at `THREAD_PRIORITY_NORMAL` on Windows; bulk work is long work with progress and Cancel (walks, scans, compaction,
exports), is lowered on every OS, and on Windows accepts stalls of seconds. Dyno decides the level in one place,
`dyno_platform::priority::level(ThreadRole, Os)`, and a test per call site reads the role back
(`priority::current_role`).

## 2026-10-30: newer Windows 11 builds list a listener with `dwState` 0; the table says it listens (Dyno)
Dyno's Windows socket tests failed on the CI runner from 2026-10-29 on, with the same commit that had passed hours before.
A first fix assumed a short-lived BOUND state (100) and re-read the tables for ten seconds; the real value, printed only
after the reader kept undocumented states as `UNKNOWN (n)` (CI job 22533), was 0, which `MIB_TCP_STATE` does not define,
for the test's own listener, while the accepted connection on the same port was ESTABLISHED. The runner had just
installed the optional preview update KB5127653 (Windows 11 26H1, build 28000.3365, 2026-10-28); its release notes say
nothing about the TCP tables
([Release Preview build 28000.3351](https://learn.microsoft.com/en-us/windows-insider/release-notes/release-preview-26h1/build-28000-3351)),
and another project saw the same on build 26340.9596
([Hyact/workbuddy-switch-plus#2](https://github.com/Hyact/workbuddy-switch-plus/pull/2)); a build 26300 VM still reports 2.
**Rule:** never decide what an OS record is from an undocumented or drifting field when a documented source says it:
Windows documents `TCP_TABLE_OWNER_PID_LISTENER` as all listening endpoints
([TCP_TABLE_CLASS](https://learn.microsoft.com/en-us/windows/win32/api/iprtrmib/ne-iprtrmib-tcp_table_class)), so Dyno
reads the listener and connections tables and keeps a value it cannot name as `UNKNOWN (n)`. And when a test fails on
a value nobody can see, first make the product report the raw value, before guessing a fix.

## 2026-10-30: a stored UTC offset nobody filled in made every "local" day a UTC day (Dyno)
The Issues e2e test failed on CI at 00:07 UTC: it ran on the wall clock against mock issues dated relative to it (the newest
35 minutes ago), so there was nothing "Today" in the first 35 minutes after midnight (a test bug, fixed by pinning the clock
and zone). The audit behind it found a real one: the engine took local days from a setting, `utcOffsetMinutes`, that defaulted
to 0 and that nothing in the product set, so today's score, quiet hours, "until tomorrow", maintenance windows, baseline words
and Time Machine dates were all in UTC while the UI showed local days. **Rule:** local time is a port read from the OS for each
instant (daylight saving included), never a stored offset; every day boundary goes through one set of day functions; and a test
of anything with "today" in it pins both its clock and its time zone, and runs once in a zone far from UTC (Dyno ADR 0024).

## Read the failing environment's own logs before building a reproduction (2026-10-30)
Windows CI failed one real-browser load in nearly every crate job with `net::ERR_ABORTED` and no connection at the test
server. Four rounds guessed at the driver (first navigation, pid reuse, a network-service restart during the load), and
the local Windows VM never reproduced it: it is Arm, and Chrome never sandboxes the network service on Arm, so the VM
cannot take the code path CI takes. The Chrome logs that CI had already kept as artifacts showed what differs on Windows:
in every browser the testing config's sandboxed network service could not start (Chrome for Testing in a user folder
grants app containers nothing) and was started again unsandboxed. The lost loads came 3 to 4 s later, when the profile's
own requests failed too, so the restart was a lead, not a proven cause, until CI run 7170 (testing config off) ran 25
Windows browsers with no second start, no failed profile request and no lost load. **Rule:**
for a flake, read the evidence the failing environment already wrote (logs, artifacts, the program's own counters) before
building a local reproduction; check that a reproduction can take the same code path (architecture, feature flags,
sandbox); and write a cause down as confirmed only after a run without it. Test the suspected cause directly (the
browser's own count of failed helper starts is zero), so the check fails on every run, not only on the unlucky ones.
**Follow-up:** the apps' runtime store keeps Chrome for Testing under the user's local app data, which grants app
containers nothing either; granting S-1-15-2-1 and S-1-15-2-2 read and execute there at install time is still to do.

## A count of a queue's contents is a reservation, never a separate copy (2026-10-30, Debrief)
The Event Log follower kept its queue length in an atomic counter beside the bounded channel: readers added after a send,
the writer subtracted after taking a batch. The two updates were never atomic with the channel, so the count raced both
ways: first it dipped below zero and showed 18446744073709551615 (7d38d47a0 clamped it, which hid the cause), then it
showed 5 queued with a capacity of 4 when a reader refilled the slots the writer had freed before the writer counted them
out (debrief.yml run 7175, at load 40; fixed in b935d03a6). This is the second instance of one pattern (ER-21). **Rule:**
a count of a queue's contents is a reservation taken before the send and given back after the take, never a separate copy
updated after; then it stays between what the queue holds and its capacity by construction, needs no clamp, and doubles
as the back-pressure. Test such a race by stalling one thread at the hand-over point (a probe or barrier), never by load.

## An unbuilt UI hid a broken installer build because tests passed (2026-10-30, Dyno)
Dyno's release workflow had no `prepare: npm run build -w ui`. Every test passed, but every installer build failed on a
clean runner; a leftover `ui/dist` in the working trees had hidden it. **Rule:** a change to an app's release path
(release workflow, shared app-release workflow, bundle and prepare steps, Tauri config, imports of shared packages) is
proved by building that app's installers (`<app>-release.yml` with gates on and the bundle built) before it lands on
main (rule 54). The ci-actions test now checks that every release workflow whose app imports `@decryp7/paddock-ui`
builds the UI.

## A discovery file is a hint, never proof (2026-10-30, Dyno)
Dyno's `agent.json` (the file that names the agent's pid and port) outlived its agent. The app read it, took it for a
live agent, showed a false "Agent stopped" and looped on exit code 3. Separately, `Plan::Replace` deleted a
file it no longer owned: it had read the file earlier and removed it later, after a newer agent had written its own.
**Rule (53, amended):** a file that names a pid or port is only a hint. Act on it after a held lock or a live connection
proves the process is there, and remove it only if it is still the same file (same pid and start time). This is rule 53's
reusable-name rule applied to files.

## A bug-fix review runs a mutation check (2026-10-30)
Rule 5 asks for a failing test first, but a reviewer reading the diff cannot tell whether the new test would have
failed without the fix: a test written after the fix may never have failed. **Rule (5, amended; user, 2026-10-30):**
the reviewer of a bug fix runs a mutation check on the fix (`cargo mutants --in-diff <diff>` for Rust where available,
otherwise, and for TypeScript, revert the fix and run the new test), in the reviewer's own worktree with a bounded run
(`-p <crate>`, `--timeout-multiplier`, `CARGO_BUILD_JOBS=2`), and reports whether the test fails. **Follow-up, not
built:** a CI job that runs `cargo mutants --in-diff` over the shared crates' changes, to be added after the releases.

## A start window on a wall clock doubled Dyno's agent on a cold disk (2026-10-30, Dyno)
In a fresh macOS VM (a 32 MB binary took 50 s to read) the first launch of Dyno 1.0 ran two `dyno-agent run` children
on one `dyno.db`; after Quit one stayed as an orphan. The app's log showed the cause: the link gave up on its agent after
a fixed 5 s (`SPAWN_WAIT`), started another after a 2 s backoff, and its launcher dropped the first process's handle when
it stored the second, so Quit stopped only the newest. Nothing stopped a second agent either: no lock on the data folder,
and a busy database looked damaged to the store, which moves a damaged file aside. **Rule:** a single-instance process
holds an OS lock for its whole life (a file lock on its data folder) and a second one exits before it opens anything; a
host waits for a child it started on the child's run state (ADR 0031), never starts another while it holds one, and ends
it through the handle it holds (rule 53). Reproduce with a start gated by the test, not with load.

**Follow-up (review of the hand-over, 2026-10-30):** a wait judged on run state still needs a way out the user can see.
Three waits could show only "Starting..." forever: a service that "supervises" on paper (switched off in Login Items,
job dropped), a child that runs but never writes its discovery file, and another agent holding the lock after its file
was deleted. **Rule:** every wait without a time limit reports a cause and a Retry once it is long (ER-19), a "ready"
discovery file must be newer than the wait or answer (a stale file caused exit-3 launch loops and a false "Agent
stopped"), and a supervisor's claim is checked against the lock, which nothing can fake. Open: kickstart after hand-over,
re-probing `RequiresApproval`, the `is_held` probe rate, the `/tmp/Dyno` fallback (ADR 0010 §11).

## Five fixes in two days meant a supervisor with no owner and no state (2026-10-30, Dyno)
Dyno's agent link needed five rounds of fixes on the release path (a fixed wait that doubled the agent, endless silent waits,
a stale discovery file taken as ready, a launch before a Windows lock was released, a quit outcome read twice), each approved in
review and each followed by a failure on another OS. The cause was not any one interleaving: the supervisor had no single
owner and no explicit state. Five threads wrote 12 flags, "which wait are we in" was the function being executed, and each
decision was assembled from several reads that other threads and the OS changed in between. **Rule:** a supervisor of a
process (start, find, hand over, stop) is a pure `step(event) -> commands` machine with one owner thread; its phase says what
it waits for; every answer from the world carries the number of the thing it is about (look, connect, child generation,
connection) and a stale one is dropped; a child is held until its end is reported; a decision that must not change (the quit
outcome) is taken once, in `step`, and stored; the owner never blocks (slow ports answer as events); every transition is
published and tests wait on it, not on flags or sleeps. Prove the machine with a bounded model check of every interleaving,
and prove the check by making each historical bug a mutant it must catch (Dyno ADR 0025). Two things the first prototype got
wrong and a review caught: releasing the child before it is gone (a second agent while the first still runs), and an event
without the generation it is about (an old child's exit taken for the new one's).

## A fix in the shared crate reached nobody; the app copy had the bug (2026-10-31, family)
Dyno 1.0's login blocker B4 (the app replaced its healthy launchd agent four times at every login) came from Dyno's
`service_repair.rs`, ported from Pitwall. `paddock-service` already had the fix (its parser skips launchd's nested blocks),
but no app used that part of it, and the copies in Pitwall and Pitcrew had the same defect. In the same week the Windows
network-sandbox switch went into `paddock-chromium`, which no app depends on, and the EBADF fix turned out to be needed in two
IPC endpoints. 37 of the 51 shared crates had no direct dependency from any app. Rules 42 and 43 said what to do once code is
shared; nothing tracked the copies in between, the freeze sent quick fixes to the app copy only, and "deleted later" had no
date. **Rule (55, ADR 0034):** every mechanism that exists more than once is listed in `docs/known-copies.toml`; a fix goes to
the canonical implementation and every copy in the same change (a freeze does not stop it) or a copy is waived with a reason;
each copy has an owner and a tag by which it is deleted, and that tag is refused while the copy exists. Before fixing a bug in
any service, IPC, driver or UI helper, look it up in the register first.

## The fixed start wait hid in a helper named `connect` (2026-10-31, Debrief chromium-driver)
Debrief's `chromium-driver` real-browser tests failed three times on the loaded Mac runner (CI 7213, 7250 and the run after)
with `launch: Timeout("the browser start")` after 20 s: two Chrome for Testing cold starts side by side, beside the heavy
suites, did not write `DevToolsActivePort` within the fixed 20 s of `launch.rs`'s `connect`. ADR 0031's start judge had
already replaced the same limit in `paddock-chromium` (the canonical), but the fix never reached the copy (rule 55), and C51
did not flag it because it looks for fixed waits only inside functions named `start*`, `spawn*`, `launch*` or `boot*`.
**Rule 55 and ADR 0031 applied:** a start's readiness wait is judged by `paddock_proc::StartWatch` wherever it lives,
whatever the helper is called; a fix in a canonical implementation goes to every copy in `docs/known-copies.toml` in the
same change, or the copy is waived with a `Copies-waived:` trailer (a register note is not a waiver). Real-browser tests take
turns in a nextest `real-browser` group (max-threads 1) in every workspace that runs them, with a CI budget waiver longer
than the spin patience.
**Endpoint folders leak a third way (CI 7278):** a test process that ends normally while a plugin still starts leaves
`debrief-plugin-<hex>` behind, because the exit clean-up of the test helpers removed their own folders but not the live
endpoints. Each fix so far armed one more path (lifeline exit, SIGTERM, now normal exit); the class ends when
`debrief_ipc` registers its own `atexit` removal when the first endpoint is made, so every binary has it, not only those
that arm the helpers.

## Asking the kernel about another program's descriptors can break that program (2026-10-31, Dyno)

Dyno's macOS socket list called `proc_pidfdinfo` on every socket of every process (`netstat2`, and `lsof -p` / `lsof --` for
the details page and "what locks this file"). Each call holds an I/O reference on the other program's descriptor; if that
program, or a child it spawned that still holds a copy of the descriptor until its exec, closes it meanwhile, XNU drains
the descriptor and marks the shared socket `SS_DRAINING` for good, and every later waiting read or write on it fails with
EBADF (12 in 100 loaded runs with the sweep, 0 in 100 without). A monitor must not change the thing it watches, and a read
that takes a reference on a descriptor is a change. **Lesson:** read other programs' sockets from the kernel's own lists
(`sysctl net.inet.{tcp,udp}.pcblist_n`: nothing is held), and ask about another process's descriptors only for files, whose
file operations have no drain (`fo_no_drain`; sockets, pipes and kqueues do). Never `lsof` on macOS (Dyno ADR 0026). Three
things found on the way: (1) the kernel hands the whole list only to some processes (macOS 27.2: a code-signing identifier
with a dot), so a list is checked against its own announced count and owners, and a cut-down list is an error with the fix,
never an empty page; (2) Tauri re-signs sidecars and resets a file's identifier, so the identifier comes from an embedded
Info.plist and the built bundle is checked; (3) the header count includes dead entries, so it can only be used together
with something else (here: no socket of another process in the list).

## tauri-build copies every sidecar over the binary cargo just linked (2026-11-01, Dyno)

Dyno's signing-identifier test for the dyno command failed in a release run and passed in CI on the same commit and
runner: codesign named the copy `dyno-da39a3ee…` (the SHA-1 of nothing), `Format=generic`, 0 code pages. The app's
build script writes empty sidecar placeholders (`binaries/<name>-<triple>`) so tauri-build accepts `bundle.externalBin`,
and tauri-build then removes `target/<profile>/<name>` and copies each sidecar there: the 0-byte placeholder replaced the
`dyno` and `dyno-agent` that cargo had just put there. Whether a test saw the real binary depended on whether the build
script ran before or after cargo placed the binaries in that cargo run (20 of 20 failures in a loop that reruns the build
script with the binaries fresh; 0 of 50 with the fix). Causes ruled out: a concurrent rewrite by another job (each slot has
its own build folder), `std::fs::copy` truncating (the source itself was 0 bytes), codesign racing the linker (the
binary was not relinked). **Lesson:** a build script must never write into the build folder next to cargo's own outputs;
while the sidecars are placeholders, Dyno hides `externalBin` from tauri-build (a `TAURI_CONFIG` merge patch), and a test
that copies a built program first checks it is not empty. Pitwall and Pitcrew wrote the same placeholders; the mechanism now lives
once in `paddock-build` (the next lesson), and Dyno's local copy goes after its 1.0 tag.

## A build script that tauri-build follows must not leave placeholders where cargo puts programs (2026-11-01, shared fix)

tauri-build 2.7.4 copies every `bundle.externalBin` file to `target/<profile>/<name>`, replacing the program of that name that cargo
linked. The apps' build scripts write empty placeholders (`binaries/<name>-<triple>`) so tauri-build accepts the list for tests and
`cargo check`, so whenever the build script ran after cargo placed the sidecar, the program in the build folder was 0 bytes (Dyno's
signing test saw `dyno-da39a3ee...`, the SHA-1 of nothing, in one of two runs of the same commit). Pitwall and Pitcrew had the same
build script and the same bug: with `pitwall-server` / `pitcrew-service` built first, `cargo test -p <app>-app` left them empty (the new
`tests/sidecar_placeholders.rs` failed before the fix). **Lesson:** this is a mechanism, so it lives once, in `paddock-build`
(`sidecars` module: hide `externalBin` from tauri-build while a sidecar is a placeholder, delete empty copies of older builds), and an
app's `build.rs` is `paddock_build::Build::new().sidecars([..]).run()`. A third app with sidecars gets it by calling that, never by
copying Dyno's or Pitwall's lines. Dyno's local copy is replaced by the helper after its 1.0 tag.
Went with Tauri, roadmap 1706: nothing copies sidecars over cargo's programs any more, and `paddock-build` is gone.

## What the browser e2e cannot see: three Dyno 1.0 features that passed it and failed in the real app (2026-11-01, ER-21)

The Dyno 1.0 VM tests found three tray/Settings features that were green in the browser build and the Playwright e2e and broken in the installed app:
(1) a click on the tray icon did nothing: the shell's `toggle_popover` looks up a `Popovers` spec that Dyno never registered (the browser build
never calls it; unit tests used a `Popovers` they built themselves); (2) Settings' "Popup widgets" and menu-bar editors loaded for ever: the
`pd.settings` dialog contract did not declare `widget_layout`, `widget_choices` and `popover_preview`, which the shell refuses to a dialog window
(the mock backend has no command names); (3) "Customize widgets…" did not re-target an open Settings window: the new inputs travelled on a
`BroadcastChannel`, which the browser e2e shares between its pages and the other webview of the real app did not hear. The pattern: **the browser build
replaces the part of the app that is the real contract** (Tauri state, command contracts, native events), so a feature can be complete there and
unwired in the app. Fixes through the class, not the instances: a Rust start test that the app's builder registers the tray popover
(`the_start_registers_the_tray_popover_a_click_opens`); a spec that runs the Settings widget editors over the real `TauriBackend` with a recording
`invoke` and checks every command against the generated `pd.settings` contract (`settings-dialog-commands.spec.ts`; a new command used by those pages now fails
it until the contract names it); and a native window-system event (`paddock://dialog-inputs`) for re-targeting, with a unit test of both ends. What is still
open: ADR 0026's recorder-based `dev check dialog-commands` (every command a dialog calls against its contract, in every app) does not exist yet, and a
tray click is only tested up to "a popover is registered", not "a window opens". Before calling a window, tray or dialog feature done, read the log of the
installed app once (the three above were each one line of the app's own log).

## A warm module made a chart draw before teardown, and dispose threw on jsdom's missing canvas (2026-11-01, Dyno)

Dyno's `widgets-ui.spec.ts` board test failed now and then in full runs on a busy machine with "1 fixture threw errors
during cleanup": the test body passed, then `dy-chart`'s destroy called ECharts' `dispose()`, which cleared a canvas layer
whose 2D context was null (jsdom has no canvas) and threw. That needs ECharts to have loaded and painted a frame before the
fixture is destroyed. Alone, the dynamic `import('./echarts-setup')` is cold and the test ends first; with `isolate: false`
an earlier spec in the same worker (`chart.spec.ts`) leaves the module warm, so it loads in a turn, and a loaded machine
stretches the test's `vi.waitFor` polls long enough for a frame. Reproduced every time with one worker and the victim last
(`chart.spec` then `widgets-ui.spec`: red; `format.spec` then `widgets-ui.spec`, or alone: green). Causes ruled out: leaked
fake timers (the AnimatedNumber block restores them; the error is a canvas TypeError), a waitFor bound (the assertions had
passed), an unawaited effect in the store or edit path (the layout and edit counts were right). **Cause in product code:**
the chart contained a failed draw but not a failed dispose, and drew on a canvas with no 2D context (WebKit gives none when
canvas memory runs out), where ECharts also throws from its frame loop. The chart now checks for a 2D context before it
starts ECharts (otherwise it shows "This chart could not be drawn") and logs, instead of throwing, a failed dispose.
**Lesson:** a component's destroy never throws; specs that render a real third-party renderer depend on module warmth and
load under `isolate: false`, so the renderer's missing-platform path must be a designed state (rule 49, ER-29).

## A test that copies the current status inherits whichever state the race left (2026-11-01, Dyno)

Dyno's disk-map ghost test failed now and then in full shuffled runs under load (seeds 207 and 221 of 22): the "Not counted
yet" arc was drawn, but so was "Hidden space". The test pushed `{ ...store.status(), seq: 70, state: 'running' }`, and only a
finished scan carries `hiddenBytes`, so the copy was of the finished status: the mock's step timers (faked) had already run
when it was taken. Whether they had depended on timing, not on the code. Letting the scan finish first made it fail every
time with the same message; pushing a complete running status (no hidden space, no scan time) made it pass in both orders.
The jobs test in `mock-backend.spec.ts` had the plain form of the same thing: a fixed 30 ms wait for chained timers.
**Lesson:** a test builds the state it pushes from scratch, or after waiting for a known state, never by copying whatever is
current. `vi.waitFor` also moves faked timers on every poll, so a fake-timer spec cannot use it to hold a moment still.

## A spy on a faked timer outlived the clock and froze every later spec in the worker (2026-10-31, paddock-ui)
`panel-snapshot.spec.ts` timed out at 5000 ms in CI runs 7257, 7274 and 7276 (with the notify reference app in 7276),
though the whole spec takes 0.4 s alone and a snapshot 1 to 4 ms. Measured inside full `ng test paddock-ui` runs, the page
CSS was not the cause (one style sheet, 46 to 118 characters, at every file start; every phase under 0.5 ms). The cause
was a dead `setTimeout`: a new spec on that branch (`settings-close.spec.ts`) made `vi.spyOn(globalThis, 'setTimeout')`
under `vi.useFakeTimers()`, its own `afterEach` then called `vi.useRealTimers()`, and the kit's `restoreAllMocks()` put
back what the spy had wrapped: the fake, bound to a clock that was gone. Vitest 5.0 keeps a spy's restore in its registry
after `mockRestore()`, so this happens even when the spec restores its spy itself. Specs share one window per worker
(`isolate: false`), so every later spec in that worker that waited on a real timer (the snapshot's 5 ms "too slow" case,
the notify reference app's two repair tests in run 7276) hung until the test timeout; with one worker, 16 tests in 8 files
failed. Which spec failed depended only on which files the scheduler put after it. **Kit behaviour (no new rule):** the
test kit (`installTestKit`) restores spies before switching to real timers, records the real timer globals at the first
install in a worker, puts back any it finds replaced around every test, and fails the test that left one replaced by
something other than a spy, after every `afterEach` (a throw inside the hook chain skipped Angular's TestBed clean-up and
failed the next TestBed test too). Never `vi.spyOn` a timer while fake timers are on; count timers with
`vi.getTimerCount()`. Measure inside the failing run before fixing the suspected cost: the leading hypothesis (CSS piling
up) was wrong.

## Pitcrew 1.1 could download an update it could never install (2026-10-31, family)
Pitcrew 1.1 built the shared `UpdatesBuilder` with a public key but no `.installer(..)`. The update checked and downloaded; then
"Restart to update" failed with "this build has no installer", and "Install when the app quits" recorded a failed install the user
saw at the next start. A second app had the same wiring, and Dyno, Pitwall and Spotter had wired it by hand. The builder allowed
the state and nothing but a reviewer's memory prevented it. **Rule (ER-21, no new number):** a shared builder makes the wiring
choice explicit and refuses the unchosen one at the app's start, independent of the CI's secrets (`tauri::install` returns
`InstallerUndeclared` unless `.installer(..)` or `.no_install()` was called), the status says what the build can do
(`canInstall`) so the UI offers only that, and a conformance check (C59) covers every app.
The builder and C59 went with Tauri, roadmap 1706. The type holds the rule now: `Updater::new` asks for `Installs::With` or
`Installs::OnlyTells`, so an app without the choice does not compile.

## A detached chart host resized to 0 stayed at height 0 (2026-11-03, Dyno; open question)

Dyno 1.0.0: switching the history range left the chart empty until the view was reopened. The panel's skeleton detaches the
projected `dy-chart` between two answers; the `ResizeObserver` then resized ECharts to 0 px. After the host came back the
canvas kept `height="0"` (width 982) although the observer saw the 0 to N change, and ECharts warned "Can't get DOM width or
height". **Why the later resize did not restore the height is not explained** (not reproduced outside the gated e2e, only in
Chromium). The fix avoids the cause instead of explaining it: `fit()` ignores a container with no size and resizes only
when the size differs from the chart's own. **Lesson:** do not resize a third-party renderer to a size of 0; if it happens
again with the fix in place, find the ECharts/zrender step that skips the restore before adding more guards.

## "Day 1 of 7" on the second day: elapsed 24-hour periods shown as a calendar day (2026-11-03, Dyno)

A user installed Dyno 1.0.0 on a Monday and, after Tuesday's boot, the "Is this normal?" card still said "day 1 of 7", which
read as a reset. Suspected first: a different data folder for the Windows `Run` entry's agent than for the app's child, so each
start saw a fresh database. The code refuted it: both run `dyno-agent run` as the same user with no extra environment or
working folder, and `Dirs::current` reads only `DYNO_DATA_DIR` and `%LOCALAPPDATA%`; `firstSeen` is never deleted or rewritten.
The cause was the rule: the engine counted complete 24-hour periods since the first sighting (0 for the first 24 hours, 1 for
the next 24) and the card showed `max(1, daysDone)`, so both of the first two days said "day 1", and with an evening install
a morning boot two calendar days later did too. A restart test over one database file on a fake clock reproduced it (Tuesday
shown as 1, expected 2). Contributing: `firstSeen` was stored lazily on the first Baselines request, so an agent started at
logon without a window did not start the count, and nothing in the log said what the learning counted from. **Lesson:** a
progress count shown to people is defined once in the engine in the unit people read (local calendar days, 1-based) and sent
as such; the UI never clamps or offsets it, and the start of the count is recorded and logged when the process starts.
The decided rule (user, 2026-11-03): the card counts local calendar days, and Ready also needs 7 times 24 hours since the
first sighting; on the last day the card says when it will be ready, and the engine sends that time (`ready_at`), so a clock
change moves it by exactly the hour the clock moved.

## A sidebar spec counted the links once and indexed past the end (2026-11-03, shell-demo; CI run 7452)

`shell-demo-framenav.spec.ts` read `links.count()` right after the frame opened and later asked for `links.nth(count - 1)`; one run
found the list shorter by then ("element(s) not found" at index 9, light theme only, passed in the runs before). The spec now uses
`links.last()`, which is resolved against the page when it is asserted. **Lesson:** never freeze a locator's count in a number and
index with it later; use the locator that names the position. (Same day, run 7453: the Angular dev server of the Dyno chromium
shard 2 died with `lmdb` "Cannot read properties of null (reading 'refCount')" in its build cache before the first test; the cause
is not found, the job passed on the other shard and in earlier runs; if it repeats, set `NG_BUILD_CACHE=false` for e2e.)

## A stall test read the runner's log right after the exit event (2026-11-03, Pitcrew; CI run 7459)

`a_stalled_runner_is_stopped_gracefully_and_restarted` failed once ("the runner shut down by itself after the stop request", 434 of
435 passed, nothing in Pitcrew changed). Candidates and what refuted them: the supervisor treats a self-exit after a graceful stop
differently (no: the `Exited { expected: true }` event the test had already seen is that path); the fake never logs the line (no:
it logs before it exits; 100 stress runs under four busy loops at nice 19 all passed); the log file is flushed late (no:
`write_line` runs in `line()`). The cause: the runner's output reaches the supervisor through a reader thread and a channel, the
exit through a probe of the process, so the exit can be handled before the last line; the test waited for the exit and then read
the log once. Confirmed by putting the cause back: a temporary 300 ms delay per line in `read_lines` failed the old test with the
reported message every time, and the waiting test passes 10 of 10 with it. The test now waits on the line with the real clock.
**Lesson (class: two event sources, one assumed order):** a test that waits for event A on one path never reads state fed by
event B on another path without waiting for B; to measure a rare order race, inject the delay on the path that is assumed fast.

## A baseline read after an async step hides what changed during it (2026-11-03, Dyno dialogs)

Dyno 1.0.0's Updates window showed a scrollbar beside one line. `DialogFrame.watch()` took its "last measure" from a fresh
measure read after the `dialog_ready` round trip, so content that arrived during the round trip was taken as already sent and
never refitted. **Confirmed on Windows 11 (VM, 2026-11-03, 100 % and 150 %):** the 1.0.0 code ended at inner 105 px (the first,
loading state) with the scrollbar of the user's screenshot, and the change at 195 px. Ruled out by the new fit log:
frame rounding (the frame matched `AdjustWindowRectExForDpi`, the inner size is rounded up), the viewport delta (0) and
fonts (same content height in the later fit). Found on the way: tao resizes the window itself after `ScaleFactorChanged`,
so a refit inside that event is overwritten (now scheduled); and a hand-resized window must stop being fitted. **Lesson:** a change detector's baseline is what was last sent, never what
is measured now; and a fix for a user report is claimed only after the report's own scene (Windows, 100 % and 150 %) is run.
Follow-up: Spotter and Pitwall have no dialog-fit e2e like Dyno's and the shell demo's.

## `maxminddb` `Reader::verify` never returns on a search tree with a cycle (2026-11-03, Dyno)

Dyno's location databases are downloaded, so their bytes are untrusted. A byte-damage scan over a tiny valid file (every
position, four values) hung on one case: the first record of the root node set to 0, which makes the root its own child.
`Reader::verify` (`maxminddb` 0.27.3) then loops and grows memory until the process is killed (SIGKILL after 5 minutes); a
property test showed the same as a test that "ran for over 60 seconds" with nothing printed. In debug builds the same crate also
panics on arithmetic overflow in `resolve_data_pointer` for a damaged pointer (release wraps and its next bounds check rejects
it). **Fix** (`dyno-agent/src/geo_db.rs`): before `verify`, a bounded walk of our own proves the tree is acyclic and no deeper
than 128 bits (one byte of state per node, `O(nodes)`); opening and lookups run under `catch_unwind`; tests pin both; a fuzz
target (`apps/dyno/fuzz`) runs the open-and-verify path. **Lesson:** a library's "verify" is not a safe parser for untrusted
bytes; scan single-byte damage of a valid file with a time limit per case, and do not trust a green proptest that never
finishes.

## A window's size is a state with one owner, not a sequence of events (2026-11-04, ADR 0043)

Sixteen dialog-size fixes in two weeks each closed one gap between two baselines (a handshake measure, a watch started later, a
scale-change hook). The class is "nothing states what the size should be at any moment". ADR 0043 makes the size a pure state
machine (`paddock_dialogs::size`) fed by numbered measures `(epoch, seq)` and the OS's own events, carried out on the main
thread; the page has one measure loop with a last-sent baseline and a guard of two sends per change. **Lessons:** (1) an
echo of our own `set_size` is told from the user's resize by a queue of what was asked, and by the OS's signal where it has one
(`WM_SIZING`, live resize), never by comparing sizes alone; (2) anything that touches a native window (`ns_window`) must be
left out under the mock runtime, which hands out a dangling pointer (SIGSEGV, not an error); (3) an e2e that fixes the
viewport to a width other than the contract's asserts the wrong thing: at another width the content wraps differently and
the loop rightly measures again.

## Tests never wait on `requestAnimationFrame`; they wait on a state the page exposes (2026-11-04, ADR 0043)

The dialog size e2e declared the page quiet after two animation frames. WebKit withholds frames from an occluded window, and
with four parallel workers a window can get none for seconds: 32 of 200 runs saw one height sent and the loop already quiet,
then hung waiting for frames that did not come. Refuted first: an oscillating loop (the height history was a single value)
and load alone. **Fix:** the page exposes `data-fit-pending` (the follow-up frames still owed) and `quiet()` waits for 0
pending and a sequence number that moved past its value before the change and then held (0 of 200). **Lesson:** a test
that waits on a rendering callback depends on whether the browser renders that window; wait on a condition the page states
itself (ER-12), and measure the failure rate before and after (ER-28).

## A fix to a cfg-gated test file went out unformatted (2026-11-04, Dyno; CI runs 7475 and 7476)

I rewrote three lines of `apps/dyno/crates/dyno-agent/tests/bench_units.rs` (a `#![cfg(target_os = "linux")]` file) and checked it with clippy and nextest on the Mac, which skip the file, and never ran `cargo fmt --all --check` after the edit; the local gates I ran were clippy, tests and conformance, not the formatter. The Linux job's fmt step found the long command chains. **Lesson:** after editing a Rust file, run `cargo fmt --all --check` in that workspace (rustfmt formats cfg-gated files too); a green local clippy or test run says nothing about a file the host does not compile.

## land-f's first CI run: eight causes, none visible on the Mac (2026-11-04; runs 7485 and 7486)

Everything below passed locally on the macOS dev machine and failed on the Linux or Windows runners. **Lesson:** a Mac-only local run
proves little for code that depends on the user id, the path separator, the font or the rasteriser; the checks that would have
caught each one are named.
- `paddock-dialogs` `any_interleaving_keeps_the_size_rules` (proptest, seed `ef445c8e`): the OS echoes requests A, B, A in order, but the
  echo of the first A matched the newest A (`rposition`) and took B and the second A off the queue, so B's echo arrived with nothing
  pending and was read as the user resizing. The state now remembers the requests an equal-sized echo took off the queue (`late`) and
  explains their own echoes. Regression: `the_late_echo_of_an_older_request_after_an_identical_newer_one_is_not_the_user`.
  A proptest with a random seed is a flaky test until its counterexample is a fixed test; run it with `PROPTEST_CASES=30000` after a change.
- `paddock-ipc` `a_client_finding_no_folder_...`: the second half assumed the test user is not root; the CI containers run as root,
  where a folder the client owns is the service's folder. Guarded as the test above it already was (`geteuid() != 0`).
- `paddock-service` and `dyno-agent` tests built paths with a hard-coded `/` (`"/Library/LaunchDaemons/x.plist"`, `rsplit('/')`),
  which differ from the code's `Path::join` on Windows: use `Path::join` and `file_name` in tests that compare paths.
- `dyno-plugin-host`: a plugin that exits at once may be gone before the bootstrap line is written ("exited before it took its
  bootstrap") or after ("exited before it connected"): a race, so the test accepts both.
- Clippy `assertions_on_constants` (Linux-only `edge/linux.rs`), `-webkit-user-select` missing on one rule (`webkit-prefix` test),
  `THIRD_PARTY_NOTICES.md` out of date for Dyno (`scripts/notices.sh dyno`): run the CI's cheap checks (`notices.sh <app> --check`,
  `node --test scripts/*.test.mjs`) before pushing a batch that adds crates or CSS.
- Dyno e2e at 500 and 900x600: the "Is this normal?" sentence ended in an ellipsis with its tooltip on the parent, and the network
  row's `flagged` and country chips could not shrink inside a clipping cell. The sentence now wraps and both chips ellipsize with their
  titles. Both pass on the Mac with the old CSS (narrower font): layout checks need the Linux run.
- `widget-grid.spec` "frame budget": ADR 0044 §7 sets 16.7 ms for the CI Mac; the Linux runner's software rasteriser measured 31.6 ms
  for the same drag. The budget is now asserted on macOS and only recorded (annotation) elsewhere.

## The real-window probe is outside the coverage gate (2026-11-04, paddock-dialogs)

`paddock-dialogs/src/probe.rs` (feature `probe`, 554 lines) is the ADR 0026 section 6 harness that opens real webview windows. It runs only
with `PADDOCK_REAL_WINDOWS=1` where there is a window system, so the line-coverage gate of the `crates` job (98.67% with it, over the 99%
line) never sees it, like the other harnesses it joins in the ignore regex (`paddock-proc` test child, `paddock-chromium` fake browser,
`paddock-ipc` test child). Its check is the `dialog-window-probe` job instead. **Lesson:** a harness is excluded by name with its reason beside
the regex, never by lowering the gate; and a job that stops at its first failing step (here coverage, before `cargo deny check`) hides the
steps after it: read a red job's later steps as not run, not as passed.

## Windows-only assumptions in tests that came in with land-f (2026-11-04, Dyno gates run 7494)

Five Dyno tests failed only on the Windows leg (2147 passed, 5 failed); each was a Unix assumption in the test, and one was a real checkout bug.
- `dyno-helper-service` unit, maintainer-script and polkit tests read `app/src-tauri/linux/*`; `* text=auto` checked them out with CRLF on
  Windows (`#!/bin/sh\r`, a unit that differs from its render). The packaging files are now `text eol=lf` in `.gitattributes`
  (`/apps/*/app/src-tauri/linux/**`, the macOS plists). The same files built on a Windows checkout would ship scripts that sh cannot run.
- `bench::export::tests::the_destination_is_checked_before_anything_is_written`: `/Users/x/results.csv` is not absolute on Windows (no drive). The product
  is right; the test now builds its paths from `std::env::temp_dir()` and adds a real `C:\...` case and a drive-less one on Windows.
- `the_helper_installs_and_removes_itself_on_linux_from_the_package` models Linux paths with the fake system's string keys: `Path::join` spells them
  with backslashes on Windows. `#[cfg(unix)]`, with the reason beside it.
- `helper_counters::a_sysfs_tree_...`: the fake sysfs tree has `intel-rapl:0`; a colon is not valid in a Windows file name. `#[cfg(unix)]`, with the reason.
**Lesson:** a test that builds a fake Linux or macOS tree runs on all three runners: build paths from the OS (`temp_dir`, `Path::join`), keep
test inputs LF in `.gitattributes`, and gate a test by `cfg` only with the reason (never `#[ignore]`). The check before pushing is `cargo xwin clippy
--all-targets` (an import used only by a gated test is an unused-import error on Windows).

## The macOS runner's stable-workspace step copies the checkout across volumes (2026-11-04, Dyno gates run 7501, job 28671)

`stable-workspace` timed out after 300 s on the Mac runner and its message blamed "a process left from an earlier job holds a file or lock". That guess
was wrong for this run: the step `mv`s the checkout from `/Users/decryp7/gitea-runner/work/...` to `/Volumes/d7sst7/ci/home/src/...`, and across volumes
`mv` is a full copy, which is slow while other jobs copy their checkouts at the same time (the same `mv` was running for another leg when this one timed
out). **Lesson:** a timeout message that names one cause needs the step to log the other likely one (bytes and time of the move, the source and target
volume); until then read "did not finish within N s" on the Mac runner as "check for a cross-volume copy under load" first. Runner fix: with the user.

## Two Dyno vitest specs that lose to a loaded runner (2026-11-04, Dyno gates runs 7494 and 7501)

- `widget-choosers.spec` "disables every add button once the menu bar holds its 32 items" added 28 items through the page, re-rendering a growing list
  of 5 to 32 rows of Material fields each time (5254 ms against the 5 s limit on the runner). The engine now takes items 5 to 31 directly and the
  page's button adds the last one: work that scales with the item count belongs in the arrangement, not in the step under test.
- `processes-page-actions.spec` "opens the row menu with Shift+F10 ...": the row's context menu is disabled while a row has no actions
  (`matContextMenuTriggerDisabled`) and live updates redraw the rows, so one key press sent at that moment is lost and a `vi.waitFor` after it never
  succeeds. The test now sends the key again to the row that is there, inside the `vi.waitFor`, until the menu is open. A real person's key press may be lost
  in the same way (the focused row replaced by a redraw, or a row whose actions have not arrived): **unverified, a follow-up** to check that live updates keep
  the focused row's DOM node and that Shift+F10 on a row without actions says why instead of doing nothing; not fixed here.
Proof, honestly (Linux, OrbStack `paddock-gate-arm`, 6 cores, 12 busy loops started and stopped by pid, 50 runs of each test):
- 32 items: the old test passed 50 of 50 but took 94.97 s (1.9 s a run); the fixed one passed 50 of 50 in 23.5 s (0.47 s a run). It was **not reproduced as a failure**
  (the CI runner needed 5.25 s), but the old test costs four times the work, which is what the 5 s limit trips on; the cause is the cost that grows with the item count.
- Shift+F10: old and fixed both passed 50 of 50 (15.4 s and 15.7 s); the failure was **not reproduced and the lost-key cause is from reading the code and the CI log, not proven**.
  The resend is harmless to keep, but if this spec fails again the cause is something else: record the row's `disabled` state and the actions at the moment of the key before guessing again.

## A CDK virtual viewport measures its height once; a body that grows later is blank (2026-11-04, paddock-ui `pd-table`, Dyno 1.1.0 RC)
Dyno's Processes page (458 rows) showed blank space under the last drawn row. `CdkVirtualScrollViewport` measures its own
height at start and on a window resize only; `pd-table`'s body height follows its frame (`maxHeight`) and its rows, so a body
that grew after the first measure drew only the rows its old height plus the buffer cover. Confirmed: a gallery spec grows
the body to 1600 px and found an 800 px gap before the fix and none after. **Rule:** whatever sizes a CDK viewport from
outside re-measures it when it resizes (`pd-table` calls `checkViewportSize()` from its body ResizeObserver); a virtual
list spec asserts the last drawn row meets the body's bottom edge after the body changed height.

## A request's answer was visible before its slot was freed: a phantom Busy (2026-11-04, Dyno `counters::tests::requests_and_the_pinned_reading_run_as_live_work`)
The test failed once in a full nextest run in 0.010 s (so not a timeout) and passed 6 of 6 alone. Causes listed, each with what rules it out:
- Thread roles shared across tests (a global registry or a leaked thread-local): ruled out by reading `priority.rs`: the role is a `thread_local` set inside each spawned thread, and the test reads only its own three threads.
- Other tests creating threads the test reads: ruled out, the `Roles` source belongs to this test's own `CounterCentre`.
- An ordering assumption between tests: ruled out, the test shares nothing with the others.
- The hang-guard loop leaving early on a stale value: ruled out, the loop only runs after `poll_pinned` returned; the failure came before any sleep.
- **Confirmed:** `CounterCentre::start` sent a request's result (`within`'s channel, the listing's `notify_all`) inside the thread's closure, and freed the `Slot` after it. A caller that had its answer could still see `in_flight` at 1, so with the catalog thread and the values thread not yet released, `poll_pinned` met `MAX_IN_FLIGHT` and returned false. The real effect: the page's next request, or the pinned reading, can get a Busy right after another request answered.
Fix: `start` frees the slot first, then runs a hand-over closure that publishes the result. Failing-first test: `an_answered_request_has_already_freed_its_slot` (3000 calls, `in_flight` must be 0 after each).
Proof (macOS, 8 `yes` loops started and stopped by pid, built once, 100 runs of all `counters::` tests at 8 threads, 100 of the new test, 300 of the original): before the fix, the new test failed 100 of 100 with and without load, and the original test failed 0 of 300 without load and 18 of 300 under load; after the fix 0 failures in every row.
**Rule:** whatever tells a waiter "done" is published after the resource it counts is released. Class check: no other slot or semaphore in Dyno or the shared crates (`paddock-jobs`, `paddock-ipc` permits, `paddock-download` hosts, the disk engine queue) sends before it releases.

## A test counted every job as a finished one; the agent has its own start-up job (2026-11-04, Dyno gates run 7510, Windows)

`only_the_last_few_finished_jobs_are_kept_and_an_unknown_id_is_not_found` listed 17 jobs against `KEPT_FINISHED` 16 (1 of 2166 on the Windows leg).
The agent's network watcher starts a job of its own at start (`JobSpec::RebuildIntel`, the match index of the user's lists), and `Request::Jobs`
lists the jobs that have not ended besides the last 16 that have: on a slow machine that job is still running when the test counts. Code reading,
not a reproduction (0 of 60 on the Mac under load): the first line of defence in the test was the assumption that no other job exists. The test now
registers a job that has not ended on purpose (it failed first with the same 17 against 16), counts only the ended jobs against `KEPT_FINISHED` and
asserts the live one is listed. **Lesson:** a count over a shared list names what it counts (`is_terminal`), and a feature that starts work at
start-up (here the network watcher) invalidates every test that assumed an empty agent: arrange the other work instead of hoping it is done.

## A missing-folder test failed because the CI Mac's temp folder is on an external volume (2026-11-04, Spotter `folder::tests::missing_folders_files_and_shares_explain_themselves`)

Runs 7509 and 7515 (macOS): the test expected `NotFound` for `<tempdir>/nope`, got `Unreachable`. Not the permission problem it looked like: the runner's job
temp folder sits under `/Volumes/d7sst7/...`, and `is_network_path` treats everything under `/Volumes/` as a mount point, where a missing folder means "not
mounted" by design. The test now uses a path that is not under a mount point. **Lesson:** a temp folder's location is an environment input: a test of
path classification must not take its path from `temp_dir()`. (A re-run of an old macOS job after the runner's workdir moved failed differently: "failed to
read action.yml ... no such file": a stale `hostexecutor` path, so re-dispatch instead of re-running after a runner change.)

## TCC blocked self-responsible processes on the external work volume (2026-11-04, Mac runner)

With the runner's work folder on the USB volume `/Volumes/d7sst7`, Pitcrew's disclaim and supervision tests failed with
`getcwd: ... Operation not permitted` and Dyno's `check-bundle.sh` saw empty `launchctl submit` output files, which it blamed on
the code-signing identifier. The unified log showed the cause: macOS TCC (Removable Volumes) lets the runner read the job's temp
folder (`<workdir>/<hash>/tmp`, which `job-tmpdir.sh` used as `TMPDIR`) but denies any process that is its own responsible
process: shells spawned with responsibility disclaim, and `launchctl submit` jobs (xpcproxy cannot open the `-o`/`-e` files).
Full Disk Access for the runner does not help, because the denied process is not the runner. **Lesson (class: a permission
belongs to the responsible process, not the parent):** keep the work folder and caches on the external disk if wanted, but put
each job's `TMPDIR` on the internal disk (`job-tmpdir.sh` now does so on macOS when `diskutil info -plist` says Internal=false),
and a check that finds empty output from a launchd job prints `launchctl print` and the exit state before it guesses a cause.

## A check that could not see the thing passed, and a wrong cause was called confirmed (2026-11-05, Dyno 1.1.0 VM checks)
The tray diagnosis for Dyno 1.1.0 was confirmed in 12 of 12 runs and then retracted: the VM had no menu bar, so the probe
could not have seen a tray icon either way, and a tray count had matched the app's own window buttons. The audit of the
VM suites found the same shape elsewhere: the Windows autostart judge passed on the agent alone, Lifespan passed on
"helper did not answer", a reading row passed on a dead helper, and `renderResult` printed PASS on zero steps. What exposed
it was the user asking why iStat Menus, on the same Mac, did not have the problem: nobody had compared with a known-good
peer. **Lesson (class: a check that cannot fail):** before calling a cause confirmed or a check green, verify the
precondition (the menu bar exists, the helper runs, at least one step ran), give the probe a positive control (show it sees
a thing known to be there), and compare with a known-good peer. Otherwise the result is `not measured` or `check broken`
and the release does not pass (rule 71, ER-33).

## First-parent lint on main needs a pre-landing branch lint (2026-11-08, Debrief 1.2 batch 1)
A push to main lints only the commits main itself gets (`--first-parent`), so a branch's own subjects and trailers (two `wip:`
commits, five first lines over 100 characters) were never checked once the branch landed without a pull request.
**Lesson (class: a check that skips what it cannot see):** lint the branch before landing it (`commit-lint --range
origin/main..<branch>`, rule 50(g)); C23 in the conformance run is the backstop. Waivers for commits are exact per commit
(`commit <10 or 40 hex>`, no patterns) and expire.

## A delayed service looked like a broken one (2026-11-04, Dyno helper after a Windows restart)

After a restart the Dyno helper card said "installed but did not answer, Repair" until the person ran Repair (UAC), though nothing was damaged. By the code, four things added up: the service was `delayed-auto` (it starts a minute or two after the boot), the agent turned "program present, pipe absent" straight into Silent and Repair, nothing started a stopped service although its security descriptor already lets interactive users start it, and the card read the state once and never again. A start that is merely late, or a service that is merely stopped, is not damage. **Lesson (class: a state that fixes itself is not a fault):** a status that can be transient is polled with a backoff and says "starting", an unelevated start is tried before an elevated repair is offered, and Repair is for a service that stopped with an error, with the service's exit code and reason in the detail. `paddock_service::start::revive` is the one implementation; a refusal at the service's start leaves its reason in the Event Log and in its service-specific exit code (ER-27), because a service that stops silently can only be repaired by guessing.

## The Linux "Turn off" reported done and nothing proved it: a result dropped at the OS edge, a removal with no read-back (2026-11-04, ADR 0054 RC-2 and E-3/E-4)

The Dyno 1.1.0 review found `Systemd::unregister` running `let _ = self.ctl(&["disable", "--now", ..])` and returning `Ok(())` for a packaged unit
without looking, and `plan_uninstall_self` (the daemon removing itself after the `Uninstall` request) with no `ConfirmGone`: the app was told `Bye`
whatever systemd did afterwards. Both are defects in the code and each now has a test that failed first (`cargo nextest run -p paddock-service --lib -E
'test(packaged_unit) | test(service_removing_itself)'` on `a391ebda5` plus the tests: 7 run, 3 failed). The reported symptom (75 s later still `active`
and `enabled`, restart counter 1, `/var/lib/dyno-helper` left) was **not reproduced** (ER-28): on the OrbStack `paddock-gate-arm` machine (Ubuntu 24.04,
systemd 255) the base code with the real hardened unit, the real `dyno-helper serve` and the real `Uninstall` request, and the elevated
`dyno-helper uninstall`, both left the unit `inactive`/`disabled` with `NRestarts=0` and the data folder gone, and `disable --now` called from inside a
`ProtectSystem=strict` unit works (PID 1 edits `/etc`, not the caller). Plausible causes still open, each with the observation that rules it out:
`disable --now` failing on the Tart GNOME image (its journal line from the same run); the daemon exiting non-zero before the removal thread reached
`disable` (the unit's `Result=` and `ExecMainStatus`); the elevated path taken instead of the daemon's (the app log's "turning the helper off" line).
The fix makes every one of them visible: `unregister` fails with the tool's words or `StillPresent(inspection)` and logs the read-back, the self-removal
ends in `ConfirmGone`, and the next lifecycle run (ADR 0054 L7) shows which it was. **Lesson (class: errors discarded at OS edges):** a removal is
judged by what the OS says afterwards, never by the call's exit status or by a reply sent before the work; the check planned for it (C93) was
never built; since roadmap 1719 three things refuse a dropped error in the shared crates: the lint `let_underscore_must_use` (`let _ =`), a ban in `crates/clippy.toml` (`Path::exists`, `is_file`, `is_dir`, `is_symlink`; in the developer tool too since roadmap 1791) and C202 (`.ok()`, `let Ok(..)`, and since roadmap 1780 `Err(_)`, `Ok(..)` beside a bare `_`, `matches!(.., Ok(..))`, `unwrap_or`, `unwrap_or_default`, `is_ok_and` and `map_or` on a `Result`). An exception has its reason beside it. The helper-log race (`68889a16e`, a log thread
recreating `helper.log` between the unlink and the folder's removal) is on this line and its test passes.

## Retracted: A guessed fix made the missing menu-bar items worse; the measured cause was an activation gate (2026-11-05, Dyno 1.1.0, macOS 26)

Symptom: after a login start Dyno's menu-bar items were missing. First hypothesis (65c4c8fc4, "Verify"): the add was dropped, so check and re-make. It was refuted by the VM runs: the items were made every time, and the re-make after ControlCenter was up re-hid them and crashed Dyno with SIGTRAP 1 of 2 times on a fresh guest. Cause (12 of 12 runs red without it, 6 of 6 green with it, ER-28): on macOS 26 ControlCenter keeps status items an app makes after ControlCenter started off screen (`.ephemeral`) until the app has been active once in the session; a hidden login start is never active. Adopted at ControlCenter start: shown. The AppKit calls `activate()` and `activateIgnoringOtherApps` are refused for a background launch; an Apple event `activate` (osascript) works. Fix: activate once at a hidden start, give focus back, no re-make on macOS. The logs did not show it before: "created" was logged, never whether ControlCenter showed it; now a window-list test per autosave name, ControlCenter's pid/start and a diagnose line 5 s after creation say so. **Class:** a call that succeeds is not proof the OS shows the result; log the OS's own view, and never add a "repair" before the cause is measured.

**Retracted:** follow-up to the entry above (review of `fix/dyno-tray-login`): the sequence runs only on macOS 26 or later (`activate()` and `yieldActivationToApplication` are macOS 14+ and the minimum is 13: an unrecognized selector raises on the main thread; both are also guarded with `respondsToSelector`). It first looks about 2 s at whether ControlCenter already shows the items (window list matched by ControlCenter's pid, not its localized name) and activates only if they are parked, so a login where ControlCenter adopted the items keeps its focus. Focus goes back only to the same process (pid, launch time, bundle id), only if Dyno is still active and no Dyno window is open. Logs carry pids, never app names. **To look for on a real Mac** (the VM guest cannot show a TCC prompt): at a hidden login start, (1) the menu-bar items appear within a few seconds; (2) the menu bar and focus switch for about a second and return; (3) no "Dyno wants to control ..." Automation prompt - if one appears, the log line `tray activation: attempt apple_event: call failed (...)` says so, and the items stay hidden until Dyno is opened by hand; the Info.plist carries `NSAppleEventsUsageDescription` so such a prompt would at least explain itself. The `tray diagnose:` lines in the Dyno log give the rest.

## Retraction: the menu-bar activation "cause" was a guest without a menu bar (2026-11-05, Dyno 1.1.0, macOS)

The two entries above (2026-11-05, "A guessed fix made the missing menu-bar items worse…" and its follow-up) are **retracted**. They said ControlCenter keeps status items that an app makes after it started off screen until the app is activated, "12 of 12 runs red without it, 6 of 6 green with it", and the fix activated Dyno once at a hidden start. That claim was wrong, and the activation was removed.

What was measured: every failing run was in a guest session whose whole menu bar was off screen (0 Control Center windows and 0 Window Server `Menubar` windows; `AccessibilityUIServer` frontmost). The parked frame y=768 was the menu bar being away, not Dyno being held back. Activating any regular app, Finder included, brought the bar up, and with it Dyno's items, so the "green" runs showed that a menu bar appeared, not that activating Dyno helped. With a menu bar present, Dyno shows its items at a hidden start and at a login-item start without any activation, as Stats and a plain AppKit probe do. The user's real-machine symptom is **not reproduced**; the Tart guest's missing menu bar is unexplained and may not exist on a real Mac. The activation code, its tests and the `NSAppleEventsUsageDescription` plist key are gone. The autosave name set before the status item connects stays as housekeeping, with no measured effect.

What stays true: Verify's remove-and-re-make on macOS was removed (the check reads the local window, which is wrong while the menu bar or ControlCenter is not ready, and it re-made all four items one second after a good login; one test run then crashed after the re-make: a candidate for the real symptom, not a confirmed cause, no stack was captured). For the next real failing login the log now says: whether a `Menubar` window exists, ControlCenter's pid and start, the shown test by ControlCenter's pid with the status item's own window as a diagnostic fallback, a line before every icon removal, the start signal, and the system's crash reports for Dyno by name and time (Report a problem includes them too).

**Lesson (class: a cause confirmed against an unchecked precondition, ER-28):** before calling a cause confirmed, check that the failing state is the state under study (here: is there a menu bar at all?) and run a known-good peer (another status-item app) in the same state; a fix that "works" must be shown to work through the cause, not through anything else the step also does (activating an app also brings up the menu bar).

## The first run registered the login service after the app had started its own agent: three agents in 20 s (2026-11-05, Dyno 1.1.0 VM checks on build 7538)

The macOS cold-start check saw 2 to 3 distinct `dyno-agent` processes where 1 is allowed; the Linux check saw the agent under `systemd --user`, not the app. Hypotheses and what refuted them: a respawn loop in the supervisor (the app log shows one launch, one `Shutdown`, one launch, no loop); a duplicate from the login item (one `dyno-app` pid in every run); a check that counts wrongly (partly: see below, but the logs show the extra processes). Cause, from the app and agent logs of a 7538 run: start at login became on by default (`91d703d81`), and the first run registered the agent service from `settings_changed`, i.e. after the app had started and connected to its own agent. The registration started the service's agent at once, which exited 3 because the app's agent held the lock; the repair then saw a "stale" registration and re-registered it, the app asked its own agent to exit (the documented hand-over, Dyno ADR 0010 section 11), waited for the service (launchd's 10 s throttle, systemd's `RestartSec`), and on macOS fell back to its own agent after the fallback wait, with the service agent refused every 10 s until Quit. Fix: the first run is decided before the link starts any agent, from the settings file the app already reads (`login::apply_first_run_at_start`), so the link finds a supervising service and starts none. Verified on a macOS VM with a local build: one `Agent starting`, no `Agent refused`, no hand-over. Review follow-up (same day): the registration can open System Settings (SMAppService) or wait on `systemctl` for up to 40 s, so it does not run on the setup thread: `AgentLink::before_first_launch` runs it on a worker and the link begins when it returns (a test fixes the order, red against a link that begins first); one function (`login::run_first_run`) serves the start and the first sight of the settings, once per process (`FirstRunAttempt`), so a failed try is not repeated in the same run; a damaged settings file is logged. The Linux check on the updated vm-smoke checks (`00760d0e5`) was run against the 7538 package only: a package of this branch (CI) is needed to see the systemd side without the exit-3 restart.

Not product bugs, found on the way (the checks, branch `test/dyno-release-vm-checks-v2`): (1) `instancesOf` matches processes by the bundle path in `ps` args, but the agent that SMAppService starts shows as `dyno-agent run` without a path, so a service-started agent is invisible (cold start "not ready", discovery file "stale", Quit "agent.json still there" while the service's agent keeps running by design); (2) the Linux check expects the agent to be the app's child, but with Launch at login on (the default) systemd supervises it (`dyno-agent.service`, `ppid` of `systemd --user`) and Quit leaves it running (user guide: the agent keeps measuring until you stop it). **Lesson (class: an ordering decision taken after the thing it governs has started; a check written for a mode the default no longer is):** decide who supervises a process before the first one is started, and when a default changes, re-read every check that assumed the old mode.

## A report that cannot explain the failure it was made for: the Dyno bundle audit (2026-11-05, Dyno 1.1.0, ER-27)

An independent audit fed 38 invented hostile lines and a broken helper to Dyno's two bundles. Findings, with their class. (1) **Two bundles, two redactors (class: copies drift).**
The Diagnostics page's "Save bundle" used Dyno's own redactor and zip writer, which had none of the secret layer Report a problem has; the register already said
the copy should be gone by 1.1.0 (`personal-data-redaction`). Now there is one report: the agent hands over plain files, `paddock-diag` redacts, previews and zips.
(2) **A fix that reads the environment cannot work in a GUI app (class: the test machine is not the user's machine).** `Redactor::for_machine` read `HOSTNAME`, which
a macOS GUI app does not have; the host name now comes from the OS. (3) **A root-only log explains nothing to a user-run report.** `helper.log` is 0600 root, so a
broken helper left no evidence; the helper now writes a small world-readable lifecycle file with no user content, and the report adds the OS's view of the
service, the Event Log entries of its source and the helper's own status and detail. (4) **A partial failure said the wrong thing.** An unreadable log folder reported
"There are no log files yet"; a log tail with no newline was dropped; a crash marker was never cleared. Each now says what happened. (5) **A verdict for every hostile
line** (`crates/paddock-diag/tests/it/hostile.rs`): a line is either removed or listed as deliberately left, and a stale "left" fails, so the list the dialog shows
stays true. Deliberately left: file and folder names in paths, other machines' names and identifiers, text an app imported or showed. Not reproduced before the fix:
the red run of the hostile table is the audit's own probe log (20 of the lines leaked); the other new tests were written with their fix (ER-11 gap, noted in the PR).

## sysinfo's macOS available memory includes active pages, so "used" read 17 % for 54 % (2026-11-05, Dyno 1.1.0, macOS)

Dyno computed used as total minus `available_memory()`. On macOS sysinfo 0.39 defines available as active + inactive + free pages (`unix/apple/system.rs`), which counts memory apps are using, so used came out as roughly wired + compressed (4.3 + 6.2 of 64 GB) where Activity Monitor said 34.8 GB. sysinfo's `used_memory()` there is internal - purgeable + wired + compressor, which is what Activity Monitor shows. Fix: `split_memory` in `dyno-platform/src/sensors.rs` takes used from `used_memory()` on macOS and keeps total minus available elsewhere (Linux reads `MemAvailable`, Windows available physical memory: both right). Class: a library's "available" is not "not used" on every OS; check what a cross-platform figure means on each OS before subtracting. Other users of `available_memory()` (Debrief, Pitwall, `paddock-metrics`) have the same macOS reading; not changed here.

## A first import of an external package can time out whichever test is running (2026-11-06, Dyno 1.1.0, Mac)

Symptom: Dyno's `opens the shared chooser` spec reported "Test timed out in 5000ms" at 5569 ms and 6228 ms on a busy machine, then passed on repeat runs. First hypothesis: a real hang in the chooser or side sheet. The `vi.waitFor` limits (1 s each) and the late timeout refuted a pending promise, and CPU profiles of a failing run showed about 7.1 s of 8.1 s in the module loader's file reads.

Root cause: `dy-chart` runs `import('./echarts-setup')` on first render. The Angular test builder keeps packages external, so Node reads about 688 ECharts files (6.5 MB) synchronously in one event-loop turn, inside the running test. A slow disk or a starved CPU stretches that past the test timeout. The spec's `PD_ECHARTS` fake did not help, because `dy-chart` does not use that token.

Fix: `src/test-setup.ts` imports `echarts-setup`, so the read happens before any test starts. `chart.spec.ts` fails if a test run reads a module for that import.

Logs: the run output showed only the timeout, and the one clue was a duration well past 5000 ms. Class: lazy imports in specs are blocking disk reads, so preload heavy ones in setup. `PD_ECHARTS`'s default `import('echarts')` in `ui/projects/paddock-ui/chart` has the same exposure wherever a spec has no fake.

## Service repair was an undeclared state machine; three review rounds patched instances (2026-11-05, Dyno 1.1.0, ADR 0056)

Moving Dyno's macOS service code into `paddock-service` took three review rounds that each found the same kind of bug in a different entry point: a registration the OS accepted but had not answered was forgotten and replaced (a second "Background Items Added"); a quit during the 120 s wait left no record; a job that stayed refused was re-registered at every start; the resume marker could be lost behind a refused location; a crash between unregister and register lost the service. State was spread over a version file, an attempt counter, a marker file and a lock; five entry points decided for themselves; it was saved after long waits, not before. The cure is structural (ER-21): one persisted state with phases, written before each OS step; one pure transition function; one executor; holds derived from the attempts; the model explorer as the guard.

- Write the record before the OS call, never after the wait; a thread that waits dies with the app.
- Never hold a mutex across a wait the user can press a button during: `ServiceControl::run` and the health repair now try the manager and answer Busy at once, with words.
- Every hold names what happened and a next step that exists for that state: unanswered, refused and register failed are three facts with three messages, and a failed register is not "not installed".
- A start that cannot save its record changes nothing and tells the UI, with the way out (Repair goes on, loudly).
- Tests that only restate what the explorer proves are deleted, not rewritten; the ones that pin exact commands, files and words stay.

## A newer Dyno kept talking to an older agent of the same version (2026-11-07, Dyno 1.1.0)

Symptom: after replacing Dyno.app, an agent started on 5 Nov kept running and the new app used it; killing agents by hand then showed "crashed 3 times, Restart loop". First hypothesis: the app never asks an old agent to exit. Refuted: the link already asks an agent of another version or protocol to exit (`Request::Shutdown`), waits for the data folder and starts its own. Root cause: "another build" meant a different `CARGO_PKG_VERSION`, and a release candidate and the release carry the same version. Contributing: nothing watched the agent's own file, so an agent whose bundle was replaced ran on (on Linux a deb upgrade, on macOS a replaced bundle); the issue readers called any `.ips` report a crash, so a SIGKILL or SIGTERM counted toward the crash loop.

Fix: the discovery file carries a build id (SHA-256 prefix of the agent file), the app compares it with the id of the agent file it would start, and the agent exits (code 0, logged) when its own file was replaced or removed on two looks 30 s apart; signals others send are `StoppedFromOutside`, no crash and no stability points. Logs: the connect line now carries the agent's version and build and the app's key. Class: identity by a label that releases share; compare content.

- A test fake built from the real agent carries its self-healing (the discovery guard writes `agent.json` again at the 30 s watch): tests that tamper with a live agent's files must hold only the lock and start the agent when told (`SlowHolder`; CI run 7672, Dyno link test connected at 94 of 100 looks).

## One failed first read left "could not be read" up for good in 14 shell stores (2026-11-08, Dyno 1.1.0, ADR 0058)

Dyno's Jobs panel kept "The jobs could not be read" after the app started while its agent restarted, even while later
events listed live jobs. The 1.1.0 fix gave `JobsStore` its own retry; the search for the pattern then found eight more
shell stores whose event path never touches `requestStatus`, and six whose snapshot events clear it but which never read
again by themselves, so an engine that comes back unchanged leaves the error up.

- A status is state too: every path that brings data (an event, a command's reply) must say what it means for the status,
  or the store keeps an error that is no longer true.
- "An event clears it" is not enough: the engine that comes back may have nothing to announce. A read of engine state
  retries itself (bounded backoff on an injected clock), keeping the error up (no loading flash) until a read succeeds.
- Make the declaration part of the API (a required `ReadPolicy`) and check it with one spec that enumerates every call
  site from the sources, so a new store cannot opt out silently.

## A brief without a named scratch folder let an agent clobber the shared scratchpad (2026-11-08)

Symptom: an agent told to "clean up" its scratch files removed the shared scratchpad, including other agents' files (the same shape as the 2026-10-31 reviewer incident). Root cause: the brief named no folder, so the agent chose the root. Fix: every brief names the agent's own subfolder of the scratch area and tells it to touch nothing else; an agent never globs the root. Class: a cleanup without a named path deletes more than it made.

## Agents ran git in the main checkout after a failed cd (2026-11-08)

Twice, a `cd` into a worktree failed and the next git command ran in the main checkout: once a sparse checkout and a merge, once a fast-forward of local main. Root cause: the shell stays where it was when `cd` fails, and git does not care where it runs. Fix for now: check `git rev-parse --show-toplevel` before every git command and use absolute paths. A guard (a hook that refuses mutating git in the main checkout) is an ER-21 candidate, not built yet.

## A shared redaction default changed for one app silently changed another app's outgoing text (2026-11-08)

A redaction default in a shared crate was widened for one app's problem report. Another app's web-search text, which leaves the machine, then changed with it and nothing failed. Root cause: the shared default was the only switch. Fix: a shared behaviour change that alters what leaves the machine is opt-in per caller; the new behaviour is a parameter the one app sets, and each other caller keeps its test of what it sends.

## Gitea tokens cannot mint narrower tokens, and agents must not create bot users (2026-11-08)

An agent looking for a narrower CI token found that a Gitea token cannot create a token with fewer rights, and the only other route was creating a bot user. Agents must not create users. The user creates scoped CI tokens (one per purpose, least privilege) and the agent is given the one it needs; if none exists, the agent stops and asks.

## Two Debrief tests failed on main run 7697: a harness stall nobody could see and a click lost to a layout shift (2026-11-08)

Symptoms: `debrief-plugin-test::it harness::a_hung_import_is_cut_off_and_fails_the_cancellation_check` timed out at 90 s on the loaded macOS runner (30 s on Linux), and WebKit `live-tail.e2e.ts:66` failed with `resume-following` not found (also on green run 7581, with retry #2 hiding it).

Harness: first hypothesis a regression from the paddock-ipc merge, refuted (the diff of `peer.rs`, `launch.rs`, `handshake.rs` and `link/server.rs` only logs ignored results and adds lint attributes; 29.6 s alone, 30.5 to 31.4 s under 24 CPU burners). Slow 16 MiB read and slow start stayed open (0.94 s and 0.13 s unloaded). Root cause not isolated: the test ran the whole conformance set against a hung plugin, about 26 s of fixed waits in a 90 s budget, with a 300 s read guard and no phase output. Fix: phase lines with elapsed ms (CI, nextest or `DEBRIEF_PLUGIN_TEST_LOG`), a 20 s no-progress read guard that fails with the bytes read, `Launch::import_timeout` and `Launch::read_stall`, a fault hook that stops the fake host's reads, and a hang judged on the call's "did not answer" error instead of elapsed time. The next 90 s kill will name its phase.

Layout: first hypotheses (zoom ignored because the summary or view is null; the live window not yet resolved; the follow effect dropping the range) were each refuted by a log. Root cause, from document-level mousedown/mouseup/click logs plus the header children's boxes: the header row was full on a narrow pane, so a 22 px spinner appearing between mouse press and release moved the Zoom in button and the click never reached it. Rate 10 to 15 % in 6 workers under `taskpolicy -b`. The spinner slot alone left the class open (the paused chip alone moves Zoom in 107 px), so the header is now a `.lead` that takes the free space and clips and a `.tools` group that is `flex: none` and anchored right, with a geometry e2e that samples the buttons' edges every animation frame (it failed on the old layout). After the slot-only fix 1 of 120 runs still failed; no trace was kept, so whether it was the same symptom is unclassified. After the restructure 60 of 60 runs were green at the default workers and 60 of 60 under starvation; load 21 to 69. Known limit: while paused, or on panes narrower than about 1100 px, the headline's own width no longer fits and its end is clipped (still tabbable).

Why the logs did not show it: neither the harness nor the app logged the phase or the click; both were found by adding probes. Class: a test or control whose verdict or target depends on something that moves or waits (fixed waits in a budget, a control that shifts under the pointer). Debrief's Playwright retries were 2 on CI, so a failure could still go green; now 1 with `failOnFlakyTests`, and traces are kept on failure. Other apps' retry settings and Debrief's local nextest retries are left to a separate change.

## A rule that counts sites needs a baseline by text, not by count (2026-11-04, C71)

C71 (tests do not settle on real time, ADR 0041) found 654 sites on `main` the day it ran: 339 Rust sleeps in test code, 181
`setTimeout` waits, 57 `sleep`/`wait(n)` helpers, 35 `waitForTimeout`, 30 `requestAnimationFrame` waits and 12 `.count()`-then-`.nth()`
uses. They sit in `conformance/baselines/C71.json` as file plus a hash of the whitespace-collapsed line, so moving a line keeps it
known, editing it makes it new, and a second copy of a known line is new too (a per-file count would let a new site hide behind
a fixed old one). A shrink-only rule that only the baseline tool enforced was not enforced: the check itself now compares the file with
the merge base's and errors on an added entry, and the baseline has no expiry (the migration is open-ended, ADR 0041 WP-6). A Rust "test code" scope of
"everything after the first `#[cfg(test)]`" and a masker that kept string contents flagged 27 non-sites; scope the region to its item and blank strings.
**Lesson:** when a check is added to a codebase with existing violations, make the allowance a shrink-only list keyed by
what the line says, with a date, and say in the check's fix text how to waive a real case.

## Dyno helper_seam: the agent closed a client's connection in the handshake, cause open (2026-11-09, run 7763; resolved, see the next entry on file descriptors)

Run 7763 (train 1, Linux container): `dyno-agent::helper_seam the_cached_inventory_reads_the_memory_slots_again_when_the_helper_comes_up` failed after 5.25 s at `helper_seam.rs:138` (`connect(&self.dirs).unwrap()`) with "The agent in .../agent.json did not answer (the connection ended (the host closed the connection during the handshake))". It did not reproduce on macOS. A first change (a 100 ms poll cadence, aca067f7f) assumed the fast poll's connection rate was the trigger; the review measured 21,000 back-to-back sequential connect-and-ask calls on macOS (normal priority and starved), 0 failures, so that cause is unproven, and the change was reverted (9a08a1ca2). Candidate causes, none measured yet: the handshake watchdog thread failed to spawn (`bounded`, paddock-ipc `handshake.rs:104-114`, the stream is dropped without an answer); the server's read of the Hello failed and the host closed without a `Fail` frame; the 10 s watchdog fired (unlikely in 5.25 s); a rig artefact (the discovery file rewritten mid-test). The agent's own log line (`dyno-agent: refused a connection: ...`, `server.rs:75`) would decide it, but the rig does not show the agent log on failure. Resolved on `fix/dyno-agent-handshake-close`: the cause was the rig running the agent out of file descriptors; the lesson is the entry "A polling test ran its in-process agent out of file descriptors" below. **Lesson:** a test that fails because a product closed a well-formed connection is a product question first; do not slow the client until the cause is measured, and make the rig print the product's own log on failure.

## A test that kept every vCPU of the Windows test VM busy cut its SSH and left nothing to clean up with (2026-11-09)

To provoke a rare close race in paddock-ipc, an agent started one busy process per core (4 of 4) in the Paddock Windows 11
test VM over SSH, with the cleanup in the same PowerShell session. sshd stopped answering at once, the session dropped, and
the cleanup could not run; the VM was later powered off by someone else. The same series without the extra load had
already reproduced the race (1 in 2,000 runs). Rule of thumb: in the test VM, load at most cores minus one, run the load
from a scheduled task with its own time limit (not from the SSH session), and stop it by the process ids it recorded.

## A polling test ran its in-process agent out of file descriptors, and the handshake closed without a word (2026-11-09, Dyno 1.1.0)

Symptom: CI run 7763 (Linux), `helper_seam::the_cached_inventory_reads_the_memory_slots_again_when_the_helper_comes_up` failed after
5.25 s with "the host closed the connection during the handshake"; an independent reviewer could not reproduce it on macOS with
21,000 sequential connections. First hypotheses: a thread failed to start (container thread or pid limit), the server failed to
read the hello, or a rig artefact. Measured in the CI image (a synthetic in-process agent and a probe loop of connect, ask, drop): a `BodyPeer` that is dropped
without `close()` keeps its connection, so each poll leaked 6 descriptors and 5 threads (agent and client share the test process);
the train's new back-off poll made about 250 connections in 5 s, 1,500 descriptors. Under a 1,024 limit the agent's accept took the
last descriptor and the handshake's watchdog could not copy the stream: `IpcError::Io(EMFILE)` before the hello was read, the
stream dropped, the client saw the end of the stream. A thread limit (`--pids-limit 700`) instead failed after the welcome or on the
client side ("cannot start an IPC thread") in 5 of 5 runs, never with this message; CPU starvation with closed connections gave no
failure. Not measured: the CI container's own open-files limit (nextest does not raise it on Linux; the local image had 20,480).

Root cause: a test rig that dropped peers instead of closing them, plus a handshake that answered local resource failures with
silence. Fix: `paddock-ipc` answers a host that cannot start a handshake with `busy` naming the cause, a malformed hello with
`invalid`, and keeps one descriptor in reserve so a client the accept could not take (Linux queues it; it waited 10 s while the
host logged a refusal every 50 ms) is told `busy` too; the helper-seam rig closes each connection and prints the agent's log, the
open files and the limit when a test fails; a 120-connection stress test checks that the agent gives back what a closed
connection held.

- A test that starts the product in its own process shares its limits: a leak in the test's client exhausts the product.
- Logs explain the failure only if the rig shows them: an in-process agent's `log` lines went nowhere until the rig captured them.
- Class: a handle whose drop does not release its resource (`BodyPeer`, `Peer`); reported for an ER-21 decision.

## A background-lister test asserted a call count that a second trigger can change (2026-11-09)

Symptom: `disk::centre::tests::the_cached_volumes_never_list_on_the_request` failed in CI (`ci.yml` run 7767, Linux Dyno leg, nextest, twice): `a cached read within the
freshness window never asks the system again`, left 2, right 1 (`crates/dyno-agent/src/disk/centre.rs:1616`). It passed five times in a row on a Mac. The cause is **not yet
confirmed** (ER-28), so it is an open bug, routed by the coordinator, not a fix. Lesson so far: a test that counts calls into a fake after waiting for a background job must
wait for the job to end, not only for its first result, and must name every trigger that can start another job. Candidates and the observation that would rule each out:
(1) the first request and the mount-event thread's first trigger each start a listing: log each call's trigger and thread in the failing run; (2) the freshness window reads the
real clock somewhere while the test advances only the fake: grep the window's `Instant` and `SystemTime` use in `centre.rs`; (3) a second listing from the volume watcher
(`mount_events` has macOS, Linux and Windows adapters, so this is not Linux-only): run the test with the watcher stubbed out; (4) a shared static between tests in one process:
run it alone 200 times in the CI container. No sleep or raised timeout (ER-12).

## A popover test failed once under load: disk-space was missing before the volume cache was filled (2026-11-08)

Dyno's `widget_layouts::popover_values_answer_only_the_slow_kinds_the_layout_has` (apps/dyno/crates/dyno-agent/tests/agent.rs) failed once, right after a heavy build, with `disk-space` missing (`["active-alarms"]` instead of `["active-alarms", "disk-space"]`). Rerun alone it passed 3 of 3 times, it passed in the full run, and it passed on a clean origin/main. Not fixed here (ER-12: the fix is to wait on the condition, never a sleep).

Causes considered (ER-28), with what would rule each out:
- The test asks before the disk list is cached. `popover.rs` answers a disk widget only from `shared.disk.cached_volumes()` and treats an empty cache as "not yet", so the widget is left out. Rules out if: a run that waits for the cache never fails. Not measured yet; this is the leading candidate.
- The first volume listing was slow under the build's load. Same code path as above, one step earlier; rules out if the listing time in the failing run is short.
- The branch under test (the data-folder trust change) changed the answer. Ruled out so far: the popover code reads no folder, and the test passed 3 of 3 alone on the same tree.
Second sighting the next day, same code area: `disk::centre::tests::cached_volumes_refresh_once_they_are_older_than_the_freshness_window` (dyno-agent lib) failed once in a full run (left `Some(589000000000)`, right `Some(1256000000000)`: the refresh had not landed when the test looked) and passed 3 of 3 alone. It is the same shape: the test reads the cache right after asking for a refresh, without waiting for the refresh to finish. Both point at the volume-cache tests racing the background refresh under load.
Class: a test that asks a cached answer before its cache is filled.

## Debrief store tests remove a store folder while its index threads still write into it (2026-11-09)

Under a full nextest run two store-duck tests failed once each with "Directory not empty": `segments::reopening_recovers_from_a_crash_and_refuses_damage` (`tests/it/segments.rs:240`, `remove_dir_all` of the moved store) and `search::indexing_many_segments_in_batches_is_complete_and_repeatable` (`tests/it/search.rs:220`, `remove_dir_all` of the `index` folder right after `drop(store)`). Both passed 30 of 30 times alone under `--stress-count 30 -j 6`, on this branch and on the base, so the cause is not the temp-folder change. Probable cause (not measured): the store's index threads finish writing after `drop`, so the removal races them. Not fixed in the LINT-1 branch: a separate branch should make the store's drop wait for its index threads (or the test wait on the condition), not retry or sleep (ER-12).

## A Debrief test process crashed at exit: the catalogue's checkpoint ran outside the exit handler's count (2026-11-09, CI 7837)

- **Symptom:** `debrief-app ai::tests::use_cases_route_through_ipc_to_the_model_and_the_engine` printed "ok", then the process
  died with SIGSEGV (macOS, run 7837); the temp-leak check then failed on `debrief-test-stores-*` and `debrief-bundles-*`.
- **Evidence:** the runner's crash report (`~/Library/Logs/DiagnosticReports/Retired/debrief_app_lib-*-2026-11-09-213925.ips`): the
  main thread in `exit` -> `test_support::remove_process_scratch_at_exit` -> `remove_dir_all`, the faulting thread
  `debrief-catalogue` in `catalogue::settle` -> `CHECKPOINT` -> `QueryResult(ErrorData)`. Ten `debrief_app_lib` reports of
  2026-11-08/09 on the Mac have the same thread and `settle` or `commit` frames. The leaked folders are the ones only that
  `atexit` handler removes: it was the handler running when the process died (confirmed, not assumed).
- **Causes listed:** the catalogue thread's checkpoint at exit (confirmed); the fts thread (ruled out: every statement is in its
  guarded `step`); tokio or the AI fakes (ruled out: their threads idle in the report); a child or socket left (ruled out: the
  faulting thread is ours, in DuckDB); ADR 0072 endings and the orphan guardian (ruled out: not on the stacks, not on the train).
- **Root cause:** the exit handler (`shutdown.rs`) waits only for statements under an `Active` guard. `catalogue::step` took one,
  but `run` called `settle` (the `CHECKPOINT`) after the guard was gone, and `settle` did not check `down()`. So at exit the
  handler found nothing running, the checkpoint went on (or started after the interrupt), and C++ destroyed DuckDB's statics
  under it while the test helpers removed the store's folder.
- **Fix:** one `Active` per turn covers the step and the checkpoint; `step` and `settle` take `&Active`, so a statement outside
  the count no longer compiles; the thread ends when no guard is given (exiting). Regression test
  `catalogue::tests::the_exit_handler_waits_for_the_catalogue_checkpoint` (records, in test builds, whether each checkpoint ran
  under a guard): failed with "1 catalogue checkpoint(s) ran outside ...", then 30 of 30 green.
- **Reproduction:** the crash itself did not reproduce locally (the app test 40 of 40 green, a child process exiting mid-build
  20 of 20 green although a probe saw the unguarded checkpoint run after `down()` in every round); the invariant test is
  deterministic.
- **Open, same class:** `debrief-store-worker` crash reports of 2026-11-05 to 09 show the catalogue thread crashing inside a
  guarded `step` while the main thread still drains in `shutdown::at_exit`: DuckDB statics registered after the handler's
  last registration are destroyed before it runs. This is the second fix of "a background thread in DuckDB at exit" (CI 6734,
  CI 7837): a candidate for a redesign ADR (ER-21), for example stopping and joining the store threads before `exit`.

## ADR 0072 M0: an ending test is only as good as the OSes it ran on, and a reset is a race (2026-11-09)

The ending harness (`paddock_ipc::testing::endings`, register `docs/ipc-endpoints.toml`, ratchet `docs/ipc-endpoint-ratchet.toml`)
drove every listen site of the family through the ways a connection ends. What the first runs taught, with the measurements in
`docs/benchmarks.md` (2026-11-09, how a connection ends on each OS):

- **A green run on the developer's Mac hid eight of the ratchet's entries.** macOS does not reset an AF_UNIX socket closed with
  unread input and delivers the reason; Linux resets it (I8, I9, I10, I11 on `ipc-host` and the link server, the Dyno agent and
  Pitcrew), and Windows TCP loses the reason altogether. The ratchet has an `os` field for the faults that are not on every OS;
  the endings were run on the Mac, in the native arm64 Linux container as root with 1,024 open files, and (paddock-ipc) on the
  Windows 11 Arm VM. The Dyno, MCP and Pitcrew endings were not run on Windows (cross-built only: `cargo xwin clippy`).
- **"Reset or lost reason" is one fault, not two.** A close with unread input resets, and whether the reason reaches the client
  before the reset is a race (the MCP scenario read `reset` on one run and `no-reason` on the next, then both at once on Linux).
  Asserting either would have been a flaky test; the harness reports a missing reason of a client whose input was never read
  as `reset` (`Expect::unread_input`), and the ratchet records that.
- **A named pipe closed with `CloseHandle` keeps what was written** (200/200), so Windows pipes need no drain (ADR 0072 D4);
  `DisconnectNamedPipe` throws it away. Decided by measurement, not by the documentation alone.
- **The positive controls found a bug in the first harness.** The broken endpoint "drop without a reason" was not seen by the
  scenario meant to see it: the broken endpoint's reader thread kept a clone of the socket, so the socket never closed and the
  client waited for its guard instead of reading the end. A control that fails for the wrong reason proves nothing; each control
  asserts the fault kind it is meant to show (`hang`, `drain-not-eof`, `cancelled-after-owner-close`, `no-reason`).
- **A guard has a direction.** The reference endpoint failed once in the pre-push run of the committed tree while two other
  builds ran. Its output was not kept, so the cause is probable, not proven: the only 3-second wait on the reference path was
  the one meant to detect that a broken endpoint **never** waits on the clock, and a starved thread can miss 3 seconds. With
  that guard cut to 1 microsecond the reference fails in exactly that scenario with `hang`. A wait for something that will
  happen is a hang guard (30 s); a short wait to learn that something will not happen belongs to the positive control that
  expects "never" and nowhere else. Two more defects of the first harness, found by timing each control: it waited for an
  end line of a connection that was never accepted (30 s for nothing), and its raw client took a refused read timeout (macOS
  answers `EINVAL` on a reset socket) for the end of the stream instead of reading on and reporting the reset. Stress after all the fixes of this
  entry: 40 runs of all endings tests with 14 busy loops, 1-minute load 55 to 68 on 14 cores, 0 failures (25 runs before the
  accept fix: 1 failure).
- **A `connect` that returned is not an accepted connection.** At load 58 (14 busy loops) the control "drop without a reason"
  failed once in 25 runs with `unanswered`: the harness accepted "what is in the accept queue" right after the client's
  `connect` returned, and a loaded kernel had not yet moved the connection there, so nobody ever served the client. The
  endpoint now accepts exactly the expected number of clients (a bounded poll of that condition), and the listener-stop
  scenario says how many clients wait in the backlog. AF_UNIX connects are synchronous and had no such race.
- **Small traps met:** `Deadline::remaining()` is `Some(0)` once passed, not `None` (a cap loop that waited for `None` never
  ended); on macOS `set_read_timeout` fails with `EINVAL` on a socket the peer has already reset, so set it before anything can
  close; a Unix socket path under the macOS temp folder is near the 104-byte limit, so a test folder name must be short; the
  busy loops of a load test must be forked by a supervisor that leads its own process group (a child cannot join the group of a
  process in another session), or the load cannot be stopped as a group.
- **Rigs show the product's log now:** the Dyno agent's `agent.rs` harness prints the agent's log when a test fails, as the
  helper-seam rig does; the ending tests of the agent, the helper and the MCP listener print the product's lines under every
  scenario that has a fault. Rigs that start the agent without the harness (`extras.rs`, `jobs.rs`, `disk_map.rs` and others) do not
  yet: open.
- Class: ADR 0072 (a connection ends without the peer learning why, or in the wrong order); the register and the ratchet make it
  checkable, M1 to M6 remove the entries.

- **Second review round (2026-11-09):** the Windows 11 Arm VM ran the endings of paddock-ipc, paddock-mcp, the Dyno agent
  and Pitcrew (the MCP and ipc binaries aarch64, the agent and Pitcrew x86_64 under emulation). Only Pitcrew differed: at 32
  connections the named pipe's instance cap (33) is reached, creating the next instance fails (ERROR_PIPE_BUSY) and the
  service stops serving, so the 33rd client gets no answer there (ratchet entry I26, `os = "windows"`); on Unix it waits
  unanswered. The Dyno helper's ending test is Unix-only and was not run on Windows. A run through the VM must wait for host
  load under 22: at load 90 `vm-win.sh start` refuses.

## Local checks overlap with CI (2026-11-09)

Serial local-then-CI added a full local cycle to every landing, while CI found nothing the local checks could not. Fast static gates now run first and in parallel; CI is dispatched and the slower local checks (affected tests, the `train3-linux-dev:1` container, load runs) run alongside. A local failure cancels the CI run at once and everything is fixed in one push (rule 50h, ER-9).

## Fix rounds after a red CI run rerun only the fix (2026-11-09)

Each full re-run of a combined train cost about 35 minutes of every runner, while the fixes touched a few jobs. The user asked: keep running only the failed tests and builds, then the full CI once everything passed. Rule 50(i): fix rounds dispatch with `base` = the last tested commit; the full affected plan runs once on the final tree before landing. **Changed by 1994:** there is no separate round any more; the failed tests run first inside the full run (rule 50 (i)).

## Known instances for C103 and ADR 0089 WP-4: a failure read as "nothing to report" (2026-11-10)

Found by the review of the outcome type (`feat/outcome-type`). None is fixed one by one; each goes through the ADR's mechanism (the `Outcome` type and C103) in WP-4.
- `conformance/src/checks/C57-tracked-symlinks.mjs:33-34` treats any `git` failure as a clean tree.
  Fixed 2026-12-11 in the Rust port (`fix/c57-git-failure-not-measured`): C57 and C112 read the index through
  `check::util::tracked::git_listing`, which answers `not measured` for a git that fails inside a checkout and `not applicable`
  only for a folder with no `.git` above it. The port had kept the JavaScript behaviour for parity. Same shape, not fixed yet:
  `conformance/src/checks/C110-fixture-identity.mjs` (`catch { return [] }` around `git ls-files`), for its port.
- C34 (sidecar self-test) treats invalid JSON as "no sidecars".
- `conformance/src/util/keychain-graph.mjs:202` drops files it cannot read instead of reporting the check as not measured.
- `ctx.read(...) ?? ''` reads a missing file as an empty one in the checks that use it, so a missing input passes.
Fixed in the same change as the type: the runner's crash path (a `path = "*"` waiver hid a crashed check), a non-Error throw (which made `runChecks` reject and exit 2), a malformed finding and an unknown severity, and the stale-waiver warning for a crashed check.

## A Debrief store worker crashed at exit with two threads in `exit` and a live thread in DuckDB (2026-11-10, ADR 0076 exit-phase amendment, WP-X0)

The `debrief-store-worker` crash (21 reports in six days, all in the catalogue thread inside DuckDB while another thread ran
the exit handlers) had two candidate causes, listed under ER-28: (a) a native thread still alive during static
destruction (as `601858de8`, `5740cb6b6`, `e3f6cdead` before it), (b) two threads in `exit` at once. A deterministic
reproducer does not need DuckDB: a test-only `atexit` pair (a holder registered last, a witness before it) shows on macOS
that a second thread enters `exit` while the first is in the handlers, since libc marks the entry it runs as called and the
second thread runs the entries after it (`two_exits_never_run_the_handlers_together`, red 6 of 6 before the fix in
`debrief-ipc`, 20 of 20 in `paddock-ipc`; a first version of the probe registered only one handler and stayed green, because
the second thread skips the held entry: the probe has to watch the entries after it).

What the measurement said (`apps/debrief/docs/performance.md`, "Store worker exit"): with a thread held inside DuckDB, one exit
route alone still crashed (22 of 100), so (a) is a cause on its own; a join in `main` with both exit routes kept crashed
100 of 100, because the lifeline's `exit` runs the static destructors while `main` is still joining; both fixes together 0 of
200 where the unfixed code crashed 12 of 100. Without the hook the unfixed worker did not crash in 107 natural runs, so the
natural per-run rate could not be measured; the arms needed a hook that holds a thread inside a statement.

What changed: both lifelines (`debrief-ipc` and `paddock-ipc`, rule 55) close the peer instead of calling `exit`, so `main`
is the only exit (with a bounded fallback to `exit(0)` if the exit phase has not begun within the child's stop budget plus
a margin); the worker's `main` stops and joins the store threads within `STOP_BUDGET` (interrupting their statements) and
on overrun logs what it was waiting on and ends with `_exit`; Debrief's `KILL_GRACE` is the child's stop budget plus the
margin (1.5 s, was 150 ms, which killed a worker that needed a few hundred ms).

Lessons: (1) a test double for a race must watch the code that runs after the held point, not the held one; (2) a join does
not protect a process that has a second route to `exit`; fix the route before the join; (3) when the natural rate is
unmeasurable, hold the suspected cause in place with a hook and measure the arms against that, saying so in the record.
Open: the two repaired routes are checked by the barrier test only on macOS (std's `unique_thread_exit` hides a second exit on
Linux, and Windows' `ExitProcess` is a different mechanism); the shared `paddock_jobs::exit` phase (WP-X1) replaces the
hand-made pieces.
Class: a background thread in native code at process exit (CI 6734, CI 7837, instance 5 above).

Review round (2026-11-10): the worker's `stop_for_exit` stops the import sessions (cancel, then wait: dropping an `ImportSession`
detaches its `debrief-import` thread), the store threads and the stores; **open owners it does not stop, for WP-X1's ratchet:**
the threads of calls in flight (`spawn_blocking` work of the peer's handler is cancelled by the peer's close but not joined, and
its `DuckStore` clones keep the databases open), the plugin processes' threads, the IPC runtime's threads. The lifeline's
fallback claims the exit atomically (serving, main exiting, lifeline exiting; a late `main` waits at most `STOP_MARGIN`, then ends the process itself), and in `debrief-ipc` ends with
`end_without_destructors`. The D-E4 gate for instance 5 is not met (see `apps/debrief/docs/performance.md`).
For WP-X3: `BuiltinPlugins::shutdown` stops plugin processes one after the other, so two hung plugins can overrun the 3 s teardown;
stopping them in parallel is done now (`BuiltinPlugins::shutdown` and `WorkerPlugins::shutdown` run together, after the stores close). A child's kill grace must fit the parent's split (0.5 s per plugin by the amendment's §3.1), not the 1.5 s `KILL_GRACE`: a hung plugin still outlasts the 1.25 s budget, ends the worker with `_exit`, and is left to its own kill thread (WP-X3).
Two flakes seen, not fixed here: `debrief-ipc` `launch::a_locked_child_cannot_write_files_or_start_programs` on Linux (about 3 of 6
runs on the base tree, 5 of 6 in one container run; the "before the lockdown" note, probably the handshake thread still being
listed), and the store worker's client-RSS budget tests (`imports_and_queries_within_the_budgets`, `low_memory_mode_...`), which
measure the test process's own growth while other tests of the same binary run in it.

## An uncapped test container ran OrbStack out of memory, and restarting it took Docker down (2026-11-11)

A test container without CPU or memory limits ran OrbStack's VM out of memory; the agent then restarted OrbStack, which also
restarts every container of the user's, and Docker was down for about 15 minutes. Rule 7 now says: test containers run with
`--rm` and CPU and memory limits, and agents never restart, stop or reconfigure shared infrastructure; they stop and report.

## A 23-31-day design lost to a half-day warning that common practice already used (2026-11-11)

Debrief's elevated-helper amendment to ADR 0073 went through four review rounds and 22.75 to 31.25 days of estimate before
the user compared it with Visual Studio and VS Code and chose a half-day risk warning instead; several accepted process
ADRs were then cut as more than a personal tool needs (`docs/adr/trims-2026-11-11.md`). Rule 76 (ER-37): a design states
how comparable software and the platform vendor handle the problem, with sources and the cost in agent-days, and always
offers the cheaper common-practice option.

## A LocalSystem service trusted its pipe ACL and started any program a user process named (2026-11-11)

A survey found that Pitcrew's LocalSystem service (shipped in pitcrew-v1.0.1) starts any program a same-user process names
over its pipe, with no prompt, because ADR 0004 authorised by the pipe ACL alone; Dyno's helper already checked the caller
per connection. Rule 77 (ER-38): privileged services authorise changing requests by the caller's OS identity, and a
request that changes what runs elevated needs an administrator caller; user-chosen elevation needs only a risk warning.

## The user had to ask "any redesign?" three times in one morning (2026-11-12)

Every agent report carried a `Recurring:` line, yet the coordinator relayed reports and kept proposals for a later batch, so
classes seen twice reached the user only when they asked. Cause: relaying reports and batching proposals for later. Fix: rule
40 (ER-21) now asks for the proposal in the same reply that relays the report (a question, or a start under an earlier
approval); a Stop hook, `.claude/hooks/recurring-guard.sh`, is planned on `fix/scratch-root-guard-and-runner-busy`.

## A downloaded engine needed the VC++ runtime and no installer check could see it (Pitwall, 2026-11-11)

On a clean Windows PC the llama.cpp `llama-server.exe` Pitwall downloads (pin b11669) exits with `0xC0000135`
(`STATUS_DLL_NOT_FOUND`): its archive imports `vcruntime140.dll` and `msvcp140.dll` and ships neither, so the engine's `--version`
self-test failed and the install was discarded with "it could not start" or an empty `--version failed:`. Measured on the Paddock
test VM `clean-baseline` (speech spike 2026-11-11, section 6); shipped since pitwall-v1.0.3 (same pin, same self-test). The first
hypothesis, that the self-test or the pinned asset was wrong, was refuted by the same binary starting after Microsoft's
`vc_redist` was installed. Root cause: ADR 0032's import check (`conformance/ci/tauri-bundle.sh` runs it for every NSIS bundle) sees only
the binaries an installer ships, never one fetched at run time; CI runners have Visual Studio's runtime, so every run was green (the 2026-10-30 lesson
above, reached through a download). **Fix:** the Windows installer runs the pinned `vc_redist.x64.exe` (Microsoft recommends central
deployment because it services the libraries: redistributing-visual-cpp-files), the engine's exit status `0xC0000135` is
explained by `engines::exit_problem` with the next step, and a fresh install of the CI-built installer (run 7931 artifact, sha256 00bbd3a93b44c8927320f29ef45c7cb98449ef82f2e309b4690c5faa09c22291) on the Paddock test VM clean-baseline (Windows 11 ARM64 build 26300, 2026-11-11) ran the pinned vc_redist (exit 0, 25 s) and the engine self-test passed; the update over 1.0.3 is not yet proven. **Class:** a
dependency the build machine has and a user's PC lacks, introduced through a binary no build step sees (second instance after the
Dyno sidecar lesson); proposed for a redesign ADR: every downloaded or staged executable has a declared runtime-dependency check
at install time.
**Update over 1.0.3 (open, ER-28).** The silent 1.1.0 installer over an installed 1.0.3 hung in three early VM runs (4 to 13+ minutes; its
`vc_redist.x64.exe` children were alive with no `msiexec` yet, next to `MicrosoftEdgeUpdateSetup`). Plausible causes and what each
measurement showed: a busy Windows Installer (the `_MSIExecute` mutex or `msiexec`: not held in the later runs, and the redist
finished in 20 to 36 s while `TiWorker`, `TrustedInstaller` and `MicrosoftEdgeUpdate` were running); a pending reboot
(`PendingFileRenameOperations` after the 1.0.3 install, present in the runs that passed); Burn's package cache (the log shows it
caches and installs normally); the Edge update (running in the passing runs too). Four later runs did not reproduce it (the redist
directly right after the 1.0.3 install, the 1.1.0 installer right after it, and after a 5-minute wait): 20 to 36 s each. The hung runs
had a very slow VM (SSH ready after 6 to 20+ minutes, against about 1 minute later), so host disk contention is the best guess; it is
not confirmed. The installer therefore bounds its wait at 5 minutes and says what to do (the hook comment has the numbers).

## A test's disclaimed fake runner on an external TMPDIR prompted the user once per test (2026-11-11)

The Mac mini showed "gitea-runner would like to access files on a removable volume" again and again. The prompts looked
like the CI runners', but the tccd log (`AUTHREQ_PROMPTING`, matched to `AUTHREQ_ATTRIBUTION` by msgID) named one
subject for all 18 prompts from 06:06 on: `<TMPDIR on the external volume>/pitcrew-it-<case>-<pid>/runner/bin/gitea-runner`.
That is Pitcrew's ad-hoc signed `examples/fake_runner.rs`, which `tests/supervision.rs` copies as `gitea-runner` and the
supervisor starts disclaimed (ADR 0020), so it is its own responsible process. An agent had run the tests locally with
`TMPDIR` on the external volume, and each test's new path was a new TCC identity, so each test prompted once. CI was not
affected: `job-tmpdir.sh` already puts the job's `TMPDIR` on the internal disk (lesson of 2026-11-04). Chrome for Testing
and the build tools never prompted: they run with the runner (which has Full Disk Access) as their responsible process.
**Lesson (class: a permission belongs to the responsible process, not the parent; second instance after 2026-11-04):** a
test helper that launches a program disclaimed, or through launchd, keeps that program and its files off removable
volumes itself, and does not rely on the caller's `TMPDIR`. The mechanism is one shared rule (ER-21):
`conformance/ci/boot-volume.sh` (`diskutil` says the folder's volume, links resolved, is not internal; then `getconf
DARWIN_USER_TEMP_DIR`), used by `job-tmpdir.sh` and Dyno's `check-bundle.sh` and, for Rust tests, through
`paddock_testkit::boot_volume::boot_volume_temp()` (Pitcrew's supervision harness and its `launch.rs` and `disclaim.rs`
tests). Measure prompts with `AUTHREQ_PROMPTING` before you guess the binary from the prompt's title: the title shows the
file name, and a test fake can share the real program's name. Measured on the Mac mini (`log show` of `tccd`, which kept
entries from 06:06 that day): 18 prompts from 06:06 to 17:44 and 17 more at 17:46-17:47, all for this fake runner, one per
test path; 0 from the CI runners, the test browser or the build tools (Chrome for Testing's requests were attributed to
the runner or the terminal; 80 chrome-headless-shell requests were allowed from a stored consent; node's 8 went to the
runner or the terminal). After the change, two runs of the Pitcrew service tests with `TMPDIR` on the external volume
made 0 prompts and 0 requests for the test folder, while an unchanged run in the same window prompted.

## Start waits kept coming back as fixed budgets: wait for ready or exit, warm a fresh binary once (2026-11-11)

Tests on busy macOS runners failed because they gave a real process, browser or scan a fixed time: dyno-agent's start (CI
7918), Spotter's and paddock-chromium's real browser (7912, 7918, 7929, 7932), Debrief's store-worker test (the product's 15 s
connect window, "the store worker did not connect within 15 s", main 7919 and 7925) and paddock-dev's whole-repository live
scans (budgets only raised). The first run of a freshly installed binary is held by the OS for 42 s on an idle Mac and over
240 s under I/O load, with no CPU and no output, so neither a clock nor a CPU judge can tell it from a hang. What landed under
ADR 0071 (no new ADR): `paddock_proc::warm_up` (a first run paid before the start that matters, memoised by file identity, its
duration printed; macOS only for a browser, since `chrome --version` starts the browser on Windows), `WorkerConfig::for_tests`
and the plugin-test harness waiting until the child connects or exits (`UNTIL_CONNECTED`, ADR 0071 rows 2 and 4; the product
keeps its 15 s window, because the supervisor holds its lock while a launch waits and an exit already ends the wait at once),
and `paddock_testkit::guarded` for a slow job judged on units finished (the live scans). The shared wait `wait_ready_or_exit`
of ADR 0071 section 1 is NOT built yet: `paddock_proc::StartWatch` is the judge it is to drive, and a second wait beside it
would be a copy (rule 55). Still open: ADR 0071 row 13 (the 20-40 s receives and deadlines in the real-browser tests of
paddock-chromium, Spotter and Debrief's chromium-driver; only the first-run warm-up is done) and rows 1, 5-12 and 14-15.

Update 2026-11-12 (`fix/debrief-train5-waits`): `paddock_testkit_start::wait_ready_or_exit` is built (feature `start`, on
`StartWatch`), after Debrief's renderer real-browser tests failed with `navigate: Timeout` on the CI Mac (run 7963): the driver
copy still had the fixed 5 s and 10 s command deadlines that `paddock-chromium` had replaced in `8d8424805`. Debrief's
chromium-driver now judges the start's answers like the canonical, and its tests set `Answers::Judged` (every answer and page
load waited for while the browser is there, until the kit's hang guard); the renderer's real-browser tests take turns with the
driver's. A registered copy that falls behind its canonical's fix fails the same way later: port the fix to the copies or say
why not (rule 55), and a copy's `Copies-waived` reason "adopts the canonical later" does not cover a failure that is already
there. Row 13 of ADR 0071 is done for Debrief; paddock-chromium's and Spotter's real-browser tests still count polls.

## Every dispatch handed the updater key to npm ci, and bundler tools came unpinned (2026-11-12)

ADR 0085 found that `tauri-bundle.sh:55` ran `npm ci` with `TAURI_SIGNING_PRIVATE_KEY` set on every rule 54 dispatch, so
every install script of every branch could read the key that signs updates (not rotated: user, 2026-11-10), and that Tauri
fetched linuxdeploy, AppRun and NSIS at bundle time into a kept per-user folder. Rule 78: the key reaches `tauri build` only
and the real key only on a tag (other runs sign with a throw-away key made in the job; `conformance/ci/updater-key.sh`), and
the bundler tools come from pinned URLs and SHA-256 values into `<build folder>/.tauri` (`conformance/ci/tauri-tools.mjs`,
`useLocalToolsDir`). A secret given to a whole step reaches every program the step starts; hand it to the one command that
needs it.

A review of that fix (2026-11-12) found the key moved into `env`'s command line (`env K=V npx tauri build`), where the process
list shows it to every user of the machine, while the app's `beforeBuildCommand` still ran inside `tauri build` with it, and a
Debrief Windows tag still reused a branch-written `node_modules`. Hand a secret over by `export` and `exec`, never as an
argument; check what a tool starts on its own (a build hook) before calling a step "the one command"; and list every kept
input a tag reads, not only the one that was found.

## Process rules grew faster than the product: cap cost, retire what is not kept up (2026-11-12)

A cut review of all apps and the family rules found the same pattern as the elevated-helper design of 2026-11-11: each
rule and each review round was right alone, and nothing bounded the total. Debrief 1.2 had grown to about 656 raw days,
Pitcrew's 1-2 day caller check was in its 8th review round, and the wiki rule (ER-30) had a writer, a fact-check and a lint
for pages last ingested on 2026-11-09. **Lesson (class: process growth without a cost bound; first instance 2026-11-11):**
rule 76 (ER-37) now needs the user's yes above 1 agent-day beyond common practice, a budget line per release plan with
growth over 20% going back to the user, and one cut review per release. Rules 14, 15 and 51 merged into 13, rule 71 into
ER-33, ER-30 retired, rules 22 and 55 and 54 narrowed, and hooks that judge an agent's text only warn. The review's
proposed cap on review rounds was not adopted: security code keeps its rounds. Mechanism: text rules and the reviewer
line, no tool.

## Store threads still inside DuckDB when the process exits: stop them, do not only order the drain (Debrief, 2026-11-12)

CI 6734 (SIGSEGV) and CI 7997 (SIGBUS) were one class: a background thread of the store (the catalogue builder, the indexer)
still ran a statement while `exit()` destroyed DuckDB's statics. `9dba20d4b` made the exit drain run first of all (on the
main thread, from a thread-local destructor armed before `main`), which cured the order; the cause, threads nobody joined
(a worker thread's strong reference, a leaked store, a test that ended while the catalogue still built), stayed. Measured
on that fix: 6 crashes in 200 runs of the failing `debrief-app` test before it, 0 in 300 after it.

The fix for the cause: every store thread registers itself in `debrief_store_duck::shutdown` while it runs (the thread drops
the registration last); the exit drain asks every registered thread to stop and waits for the list to empty, in every binary
that opens a store; `stop_store_threads_when_this_thread_ends` (the app's `test_app`) does the same when a test ends. If a
thread stays, the test waits and names it on stderr, and nextest ends it as hung. Windows (reasoning, not measured): libduckdb is a DLL whose
statics die in `DLL_PROCESS_DETACH`, after `ExitProcess` ended the other threads, so the destroyed-static crash cannot happen
there; a thread ended inside DuckDB holding a lock is what stays open, and the same drain, run by `atexit` before
`ExitProcess`, now stops those threads first.

Rule of thumb: a destructor order that cures a crash is not the cause while a thread can still be running native code; look
for who owns the thread and make the owner end it.

## A toast's Show missed its click when the next live alert moved the stack (Debrief, 2026-11-12)

WebKit `live-tail.e2e.ts:100` failed on main run 8004 (job 36718) with the Error level's `aria-pressed` still "false" after
clicking an alert toast's Show, and `:121` failed twice on run 7941 (job 35690) with the Error spike toast still there after
"Mute this kind for 15 min". Hypotheses: (a) live follow re-applies the levels after Show; (b) the 5 s expect is too short on
a slow runner; (c) a WebKit-only event order. The failing traces refuted all three: `show()` never ran (no "Live alert
evidence shown" log, and live refreshes kept saying `Grid: follow`, which Show would have paused), so (a) and (b) had nothing
to act on. In all three failures a live alert was logged between "performing click action" and "click action done" (rule
alerts at +314 ms, +78 ms and +0 ms of clicks lasting 369, 80 and 116 ms). The stack is anchored at the bottom and
`visibleNotifications` puts a new or updated cause last, so the rule toast took the bottom slot under the pointer (run
8004's screencast shows the stack reorder mid-click; on 7941 the new rule toast pushed the error spike up): mousedown hit one
toast's button, mouseup another, and neither got a click. The spec installed Playwright's clock but let it run in real time,
so alerts every 1 to 1.5 s kept coming during the axe scan and the click. Rate on the Mac: 0 of 100 for both tests on WebKit,
also 0 of 100 with six CPU burners. Raised with a probe that holds Show down for 2 s of real time: clock running 20 of 20
failed (10 WebKit, 10 Chromium, the CI symptom), clock paused 20 of 20 passed. So (c) is refuted too: the race is the same in
both engines; WebKit's slower clicks only widen the window. Fix: the spec clicks toast buttons with the clock paused
(`clickInToast`: `pauseAt`, click, `resume`), the pattern of `timeline-header-geometry.e2e.ts`. The product still moves a
toast under the pointer when an alert arrives; holding the stack still while the pointer is on it is left as a decision.
Why the logs did not show it: the app logs alerts and Show, but not the click's target; the trace's console and screencast
were enough. **Class: a control that moves under the pointer during a click (second instance after the timeline header of
2026-11-08, run 7697).**

## A detached Windows child inherits every inheritable handle, not only the standard ones (CI kit, 2026-11-12)
Run 8019 (jobs 37039 and 37040): two Windows jobs shared slot s1 and the second removed the first's checkout mid-build. The
slot holder that `./dev ci slot acquire` starts had died 10 s after the acquire step ended. Cause, confirmed on the test VM
with the real binary (base: the step pipe stayed open; fixed: closed, holder alive): once `./dev ci isolation acquire` (Rust)
started `ci slot acquire`, the step's output pipe reached `acquire` as a plain inherited handle (std spawns with inheritance on),
and `acquire` cleared the inherit flag of its standard handles only, so the holder kept the pipe. The Gitea runner waits 10 s
for a step's pipe after the step ends and then ends every process of the step's job object (gitea/runner
`internal/pkg/process/treekill.go`). The shell path started `acquire` from Git bash, which passes no such handle. Fix:
`acquire` clears the inherit flag of every handle it has before it starts the holder, and refuses to start one when it cannot
(`tools/paddock-dev/src/fds.rs`). Lesson: a process meant to outlive its step must carry nothing of the step; on Windows that
means the whole handle table, and a check of the standard handles alone passes while the real chain fails.

## Eight combination failures on train 8 (2026-11-13, ADR 0098)
Train 8's integrator made eight fixes after the merges (run 8050: 13 failing tests or jobs, 12 new against main). Each branch
had passed its own checks against its merge base: a new rule met new code (`cd0c3aa14` canonicalize ban, `6394bc365` and
`b51ef0308` C71, `ecb6f33ad` the safe_remove allow list), or a test read another area's text or layout (`11c365fc4` a moved
file, `0308201b4` a span ended at a remembered comment, `bddd2947c` a `sed` over ci.yml while `ci_line::conformance_args`
existed, `be69a31f6` a hand list that had to equal `cargo metadata`). Three of the eight were siblings in review at the same
time, so a trial before approval onto the open train could not have seen them; only a check at the merge does. What changed:
the member gate at each merge (`./dev merge check --gates`), the blame command (`./dev ci triage --members`), the one-reader
rule 79 with C121 (report-only), and the trial dispatch (`./dev ci dispatch --trial`). **Class: train-time combination
failures (the queue's Q3 and ER-8 already named it; ADR 0098).**

## An agent killed another agent's process because it assumed the pid was its own (rule 53, 2026-11-14)
The train-11 integrator killed `lefthook run pre-commit` (pid 34522), which belonged to another agent's worktree: it took the
pid for its own hook run without checking the process's working folder or start time. Earlier instances of the same class: a
test's close killed another test's browser by a reused pid (2026-10-30, above), Dyno read `agent.json` and acted on a pid that
had outlived its agent, and Dyno's launcher dropped the handle of its first child and could end only the newest (both
2026-10-30). Rule 53 covers an agent's own process handling too, not only the product's code: a pid read earlier or found in
`ps` or `pgrep` is a hint, never an owner. **Rule for agents:** end only a process whose handle you hold (you spawned it and
kept the child), or, when you must act on a pid, check immediately before the kill that its cwd is inside your own worktree and
that its start time is later than your own command's start; if either is unknown or differs, do not kill: report it to its
owner or the coordinator. Never `pkill -f` or `kill` by a name pattern (`lefthook`, `cargo`, `node`) because every agent runs
the same tools. **Class: acting on a reusable OS name without identity (rule 53).** Enforced, once wired in the main checkout's
`.claude/settings.json`, by the blocking hook `.claude/hooks/kill-guard.sh` (with its `.test.sh`): an agent's `pkill`, `killall`,
`fuser -k`, `xargs kill` and `kill <pid>` are refused
unless the pid is a `%job`, `$!` from the same command, or a live descendant of this Claude session whose working folder is in
the agent's own worktree.

## A cached tool vanished under a long run, and a hard link's age is the file's age (2026-11-14)
CI run 7773's job-isolation release found its pinned paddock-dev gone, and on train 10 six generators of one `gen check` found
heavy gone: `./dev`'s prune of `~/.paddock-dev/bin` counted `heavy-*` folders as its own hashes and never knew a run still needed
an entry, and both `./dev` and heavy's resolver removed a cached binary whose `--version` probe failed (a slow probe on a loaded
machine is enough). The first fix held heavy only, and its sweep judged a hold's age by the file's modification time, which a
hard link shares with the cached binary: a fresh hold of a heavy built a week ago was removed by the next run's sweep (a failing
test showed it). Fix: one mechanism for every cached tool (`tools/paddock-dev/src/tool_cache.rs`): a run holds its own hard link
under `held/` (paddock-dev holds itself whenever it runs from the cache, and starts its children from that hold), a hold's age
comes from its name, a hit touches its entry, and `./dev`'s prune keeps five entries per tool and never removes one used within
a day or with a file linked more than once; a binary that fails its probe is replaced by an atomic rename, never removed first.
**Class: a shared cached tool binary is removed while a long run needs it (ER-21).**
Later instance (2026-12-08, feat/push-slow-rows-after-push): a detached child that outlived its parent lost the binary held under the
parent's pid (the first real push of 1bc8e7c88: the detached slow run ended exit 127); fixed in 920545437, so that a program started from
`held/<entry>/` holds itself again (after CI run 7773 and the train-10 `gen check`).

## Member gates passed, the train's own tests did not: run the full tool suites before a train push (ER-8, ER-36, 2026-11-14)
Every member of train 11 passed its member gate (fmt, Clippy on three targets, conformance, lockfiles), and the integrator ran the
tests of the modules its two merge ports touched (229 of them). A full paddock-dev nextest on the merged tree, first in a Linux
container and then on the host, still found three failures that only the combination made: the 0089 merge added C122 to the
check lists of both hosts but not to the registry test (`check_engine`) or the hand-kept ci-run golden, the Rust C122 lacked the
`root` scope its JavaScript host declares (the registry test compares them), and a test in `pre_push/heavy_tool.rs` (from
fix/gen-check-build-first) used `remove_dir_all`, which `safe_remove_lint` refuses under tools/ (resolved by merging feat/kill-guard-and-tool-hold, whose `tool_cache.rs` took that
test over without it). The ci.yml run had not started
yet, so no runner time went on it. A member gate runs no tests by design (ADR 0098); the train's one test run was meant to be CI.
**What changed:** before a train is pushed, the integrator runs the full nextest of `tools/paddock-dev` and of `crates` on the
merged tree (through the heavy slot), fixes what fails in one combination commit, and pushes once; touched-module tests are not
enough for a merge that changes shared lists (check registries, goldens, lint allow lists). **Class: train-time combination
failures (ADR 0098; train 8's eight fixes, above).**

## The guards kept a disk path that no longer existed (2026-11-14)
After all dev data moved to `/Volumes/vault-dev`, `worktree-guard.py` still defaulted its main checkout to the old `d8sst7` path
and `docker-guard.py` its allowed folders to the old `d8sst7`/`d7sst7` dev-targets, and no env override was set. The worktree
guard stopped recognising the real main checkout, so the ER-2 protection (no subagent git write in main) was silently off; their
tests hard-coded the same paths, so they stayed green. Fix: the guards derive the main checkout from git (the common dir of
`$CLAUDE_PROJECT_DIR`, else of the hook's own folder) and the allowed folders from `git config paddock.worktreeRoot`, keep their
env overrides, and refuse with a `Blocked: ... Next step: ...` message when they cannot derive
(`.claude/hooks/lib/paddockpaths.py`). Tests build temp repos at run time. **Rule:** a path that can be derived (from git, a
config key or the script's own location) is never a literal default, and a guard whose input is missing fails closed.
**Class: stale machine paths after a move** (earlier: the tart symlink and plists in paddock-bench/RESUME-AFTER-REBOOT.md).

## A test child that inherits the machine's environment reads the machine (tests, 2026-11-13)
Twice in one day a new environment lookup in a tool reached real machine state through tests: the pre-push integration tests ran
the real heavy steps (`PATH` found `heavy.sh`), and on `fix/precommit-heavy-slot` the helper `dev()` found the real
engineering-playbook `heavy.sh` through `ENGINEERING_RULES` and the checkout beside the repository, and took machine-wide slots in
`~/.cache/heavy-slots` (ER-14). Patching each test (`2ff5f5072`) leaves every other spawn site open for the next lookup, because
a deny-list never contains the variable that bites next. Fix (ADR 0100): `paddock_testkit::TestCommand` starts `./dev`, `cargo` and
`node` from an empty environment plus an allow-list (`allowed_names()`), with a private `HOME` and temp folder and a curated
`PATH`; check C123 (report-only) flags a test that starts one of them any other way. Two things the cleaner environment exposed
at once, both real: `lsof` lives in `/usr/sbin`, which a curated `PATH` must name, and `ps -o lstart=` prints another date format
in a clean locale, so a test that compares a stamp must start `ps` through the same builder as the program that reads it.
Lesson: give a test child what the test names and nothing else; Cargo's own test support removes a list of variables and
keeps the rest, which is the shape that failed here.

the same tools. **Class: acting on a reusable OS name without identity (rule 53).**

## Tests summed their steps under one bound and failed on the loaded Mac (2026-11-14, ADR 0103)
CI runs 8050, 8060, 8061, 8066, 8090 and 8099 failed tests that were never hung: the kept-clone parity tests ran 20-24 jobs one
after the other under nextest's 60 s (25.6 s quiet), a Debrief test made 50 001 files to reach a product limit (4.8 s quiet, 90 s
in CI), the crash model's CPU work slowed 9x under other jobs' load, and a VM lock test that failed partway left a detached
`slot hold` that failed nine tests after it. Each fix on train 11 was right and by hand. **Rule:** a test's verdict depends on each
step's progress, not on a sum of steps; independent cases run side by side (`paddock_testkit::both` / `run_cases`); a wait for
several steps is `wait_progressing` (`paddock_testkit`), which backs off; every process a test
starts goes through a `Reaper` (`paddock_testkit_start`), which ends detached grandchildren too;
a limit is tested with a small limit; a CPU-bound test gets a measured size class, not a raised default. C126 (ADR
0103) lists the shapes, report-only. **Class: tests time out on the loaded Mac (ADR 0102 is the machine side).**

## A red test of the Reaper ended other processes on the machine (2026-11-15, ADR 0103)
Writing the failing-first test for "a short marker is refused", the designer called `Reaper::marked("/tmp")` before the guard
existed. The red run (three runs between 00:12:04 and 00:12:40 +08, from file times) did what the guard was for: its drop ended every process whose command line contained `/tmp`, by identity,
three runs in a row; that included the agent's own shell and very likely other agents' running shell commands (their wrappers
name `/tmp/claude-…` files). **Rule:** a failing-first test must be safe in its failing state: when the missing behaviour is a
guard against a destructive action, the red test feeds an input that the action cannot harm (here a short marker that matches no
process), never the real dangerous one. A tool that ends processes never acts on a pattern match alone: the rebuilt reaper
(ADR 0103) acts only on its own children, what it saw below them, its groups, its token, and orphans naming a folder it made
with a random name. **Class: acting on processes by a name or pattern
(rule 53; the lefthook kill of 2026-11-14 above).**

## The local Linux gate could not judge a worktree, and amd64 emulation hid failed execs (2026-11-14)
Train 10's local Linux container run (the CI image, `--platform linux/amd64`, on the Apple Silicon Mac) failed in four ways that
also failed on main, none of them in the code: a worktree's `.git` file named a git folder the container did not have (about 35
paddock-dev tests: "not a git repository"); the read-only `/work` refused `dev check --pre-push`'s logs in
`<git common dir>/paddock-pre-push` (os error 30); under qemu-user a failed exec is not reported to the parent, so every
missing-program test failed (paddock-proc's six, heavy's exit-127 test, paddock-dev's slotflow, input_hash, slots and idle_run);
the kept-clone parity test ran past its one-second phase limits under emulation (it passes natively); and the prune parity test
differs on OrbStack's btrfs, where an empty folder has no blocks and a few bytes of length: GNU `du -sk --apparent-size` prints
0 for 18 bytes, the Rust port (`ci_host::prune::size_in_units`) rounds up to 1, so only the Rust side removes the folder at a
1 KB cap (CI's ext4 gives every folder a 4 KB block, which hides it; open, owned by paddock-dev). The emulation class had been seen twice before:
f08362a29 (Spotter's notifier, 2026-10-30) and feat/heavy-priority-lane (2026-11-13). What changed: `tools/linux-container.sh`
mounts a worktree's git folders read-only at their own paths with a tmpfs pre-push state folder, and `--ci-image` runs the CI
image natively (linux/arm64 on the Mac, built locally from `ci-image/Dockerfile` on `ci-image/garage-arm64.Dockerfile`: garage's
base tag and tool versions as recorded in `ci-image/garage-release.txt` and checked by verify.sh, paddock-ci's own pins on top;
apt packages float, and there is no Chrome for Testing or draw.io) and warns whenever amd64 is emulated. CI's Linux jobs stay on their native amd64 runners. **Rule for agents:** run the local Linux
gate with `--ci-image` and no `--platform`; a missing-program or timing failure seen only under emulation is not a finding.
**Class: environment-only failures of the local Linux gate (amd64 emulation on Apple Silicon).**

## The push gate ran out of budget on work, not on queue time; a local base would have hidden commits (ADR 0102 amendment, 2026-11-15)
Five pushes on 2026-11-14/15 were "not measured" by the 15-minute budget. The blamed cause was queue time; the logs said
otherwise (queued 0 to 194 s, run 766 to 815 s): branches stacked on a train that was built locally and not yet pushed (or only
partly) planned Clippy for every workspace the train touched (280 and 461 files), and a person's run always measured from
origin/main. The first fix measured such a branch from the local train; review found that this drops the train's unpushed
commits from the check while `git push` still sends them, and that any local ref named `train/*` could shrink a check. The fix
that landed uses one definition, git's own: check the commits the remote lacks (`rev-list <tip> --not --remotes`), from the
nearest commit of the remote the push contains, verified live; a person's run uses the same choice. Pass records name their
base commit and count only against a base the remote has. The queue keeps its own bound, now for the whole push, and heavy
steps of one push run one at a time while light rows go on.
**Rule:** before fixing "it ran out of time", read the run and queue time each row reports; and a check's scope is defined by
what the push sends, never by local names. Pushing a train before stacking work on it keeps the checks small.
**Class: the pre-push gate's scope differs from what the push sends (an old base measured more; a local base would have
measured less); earlier: the 2026-11-12 base choice from origin/main for train-based branches.**

## A zombie answers kill(pid, 0): CI's job container never collects orphans (2026-11-15, CI run 8110)
The VM lock test "a holder killed by its test leaves no `slot hold` process" passed on the Mac and failed in ci.yml's ui job:
the detached holder had exited, but in the job container PID 1 is `sleep 21600` (the runner's entrypoint), which never collects
an orphan, so the holder stayed a zombie under PID 1 and `kill(pid, 0)` still answered for it; the guard polled its whole 15 s
bound. Reproduced in `node:24-bookworm` with entrypoint `sleep`: stat Z, ppid 1, kill0 alive. **Rule for tests:** a process
check that means "has it ended" treats a zombie as ended (`running()` in scripts/vm-test-support.mjs: exists and `ps` stat is
not `Z`); a bare `kill(pid, 0)` is only "the pid exists". Tests that start detached processes run once in a container whose PID 1
is a plain `sleep` before a train push, as CI's is. **Class: a Linux CI container differs from the dev host (ER-9; run 7485's
root user and software rasteriser, above).**

## An open menu ran its neighbour's command after a lazy load hid a row (Debrief, 2026-11-15, CI run 8116)
`ux-demo-tour.e2e.ts:58` flaked (2 of 156): after a reload, File ▸ Close workspace ran Close window. The lazy share commands
loaded while the menu was open, `report.export` hid itself, and the rows below moved up; the list was rendered with
`track $index`, so the button Playwright had resolved kept its place and took over the next row's label and command (its
hit-target check passed, as it was the same element). First hypotheses (async tour state, shared storage, an overlay, a fixed
wait) were refuted by the trace: the Activity log named the command that ran. 14 of 100 failed in the CI image before, 0 of
100 after. **Rule:** `track $index` on interactive rows that can change while shown reuses a row for its neighbour; key by
identity (command id; position only for rows that run nothing), and keep ids unique per level. Fixed in Debrief's menu bar,
paddock-ui's `pd-menu-bar`/`pd-context-menu` and `pd-tray-popover`. **Class: stale element identity after a list changes
under an action** (earlier: the toast whose Show missed its click when the next alert moved the stack, above).

## A test took a helper's identity after the code under test had already ended it (2026-11-15, CI run 8118)
Spotter's `a_browser_that_exits_leaves_no_helper_behind` failed once on the macOS runner after 10.09 s with "timed out waiting
for the helper's pid file" and passed on its retry in 0.15 s. First hypotheses: the helper started late (a cold exec or a
first-launch scan, the "macOS host stalls a test" class), a torn pid file, a reused temp folder. Refuted: the stand-in and its
helper are `/bin/sh` and `/bin/sleep` (signed system binaries, no first-launch scan); with the timeout naming its last look, 10
of 200 runs under 6 CPU burners failed, and every one had read a complete pid file whose process had already ended. **Cause:**
the stand-in wrote the helper's pid and exited at once; `Chromium::launch` saw the exit within its 50 ms poll and ended the
tree, so a test thread that the loaded host kept off the CPU for that long took `ProcessId::of` of a pid that was gone, and
polled for a "pid file" that was there all along. **Fix:** the stand-in waits on a FIFO the test opens only after it has the
helper's identity (a real signal, no sleep, no longer bound); the pid file is written by temp file plus rename; the poll's
timeout says what it saw last. A second test makes the slow path certain (the helper announces itself a second late): red
before (the tree is ended before the helper writes), green after; 200 of 200 green under the same burners. **Rule for tests:** a test that must observe a process
the code under test is about to end holds the stand-in until it has observed it, and a wait's failure message names its last
observation. **Class: an observation raced the action under test (rule 53's "act on a name read earlier", seen from the test side).**

## The two hosts of a check gave different answers on error paths; a shared helper now owns them (ER-21, 2026-11-15)
C121, C124 and C125 read their allow lists through one shared helper, but each check still handled the helper's error paths
itself, and the Rust and JavaScript hosts handled them differently. The parity tests compared findings only on trees where
everything could be read, so the differences went unseen. C125 was fixed first (865498235). On train 12 the same bug showed in
C121 and C124. For a broken allow file, the Rust host reported an unmet precondition and went on scanning, while the JavaScript
host gave one check-broken finding. For an unreadable file, the Rust host marked the run incomplete, while the JavaScript host
skipped the file without a word. The fix (`fix/allow-list-shared-reader`) moves both outcomes into the helper, in both hosts
(`conformance/src/util/allow-list.mjs` and `tools/paddock-dev/src/check/allow_list.rs`):
- a broken allow file gives one unwaivable check-broken finding and nothing else;
- a file the check cannot read gives a not-measured error at that file.
Each check declares the reader's `Spec` as its allow list (`Check::allow_list`, `allowList`).
`tools/paddock-dev/tests/it/check_allow_list.rs` runs the error-path parity tests for every check that declares one. It
uses each check's own control tree and compares both hosts.
**Rule:** a helper that several checks share owns its error paths. Its parity test runs over every user the helper declares, not
over a hand-picked check, and it covers the error paths as well as the clean run.
Two limits remain, both opt-in:
- A check that calls the reader without declaring its `Spec` skips the parity tests, and nothing notices.
- The JavaScript error-path test uses a hand-made table of samples (`SAMPLE` in `conformance/test/allow-list.test.mjs`). The
  test fails when a declared check has no sample, but the table is still a hand list.
**Class: the two hosts diverge on an error path; earlier: C125 (865498235), then C121 and C124 (train 12).**

## A recorded pid is read once, as an identity or as "ended" (2026-11-15, the review of f224dd0b4)
The review of Spotter's helper fix found the same shape in more tests: a test parses a pid from a file or a child's output and
calls `ProcessId::of` on it later, after the code under test may have ended that process. `of` answers `None` for an ended
process, which a poll reads as "not yet" (Spotter's never-ready test with a 3 s guard, paddock-proc's 3 s timeout test: a test
thread kept off the CPU for the guard waits out its own bound) and an `unwrap` turns into a panic (paddock-chromium's
launcher-gone test, whose fake ends on purpose); and once the pid is handed on, `of` gives the new holder, which a failure
path then ends (tools/heavy's background-sleep tests, ER-14). **Fix:** `paddock_testkit_start::recorded` reads the record
once it is complete (a pid and a newline) and takes the identity through `ProcessId::of_recorded` with the file's modification
time, or, for a printed pid, a `Stamp` taken before the spawn; it answers `Recorded::Ended`, which is final. Each site got a
test that forces the late look (the test looks only after the run returned, or the stand-in has ended before its pid is
printed), red before. C128 (report-only) flags `ProcessId::of` on a pid parsed in the same function. **Class: an observation
raced the action under test (rule 53, seen from the test side; run 8118 above).**

## Two branches that each added a lesson conflicted at the end of the file (2026-11-15)
Every train that merged two branches with a new lesson (or a new benchmark block) stopped on a conflict in `docs/lessons.md`:
both sides added lines after the same last line, so git saw one hunk changed twice, and the integrator resolved it by hand each
time. The lessons log now merges with git's union driver (`.gitattributes`: `docs/lessons.md merge=union`), which keeps both
sides' added lines; `conformance/test/union-merge.test.mjs` merges two such branches in a scratch repository.
`docs/benchmarks.md` and the apps' `docs/performance.md` stay on the normal merge: their results blocks are corrected in place
(review of 2026-11-15), and the test checks that they are not union. **When union is not safe:** it never reports a conflict, so a change that
edits or deletes lines in place (a reworded lesson, a corrected benchmark row) merged with another branch's edit of the same
lines keeps both versions, silently. Rewording an earlier entry goes in its own change, merged alone, and the integrator reads
the merged hunk of these files like any other. Registers, tables whose rows must be unique and generated files (`gates.toml`,
`known-copies.toml`, lockfiles) are never `merge=union`: a duplicated row there is a bug, not a merge.

## The nightly disk summary measured a folder CI runners do not have (2026-11-15)
The nightly's `disk-summary` job ran `./dev disk scan` and `./dev disk report --summary` on the Mac runner. Those read the
dev-targets folder (worktrees, build folders, agent scratch), which lives on the development machine, not in a runner's
environment, so it summarised folders a runner does not have (or wrote "not measured") while it held the single Mac runner.
The user asked whether it was needed; it was removed (with its README line). `./dev disk report` gives the same picture on the machine, and the
`--summary` option stays for use there. `conformance/test/ci-actions.test.mjs` fails on any workflow step that runs
`./dev disk scan` or `./dev disk report`. **Rule:** a CI job reads only what a runner has; a check of the development machine
runs on the machine.

## Waiters stacked and polled without a bound although the pgrep guard existed (2026-11-15)
The `no-pgrep-wait` hook only refused a `pgrep -f` loop, by a regex over the whole command text (it also refused such a loop
written into a heredoc or a commit message). Agents still started a second `./dev wait` for a run another one already waited
on, and polled logs with `while ! grep ...; do sleep ...; done`, which has no maximum duration. The hook now runs on
`lib/shellscan.py` (the loop's condition, not any text), keeps the `pgrep -f` refusal, and warns (never blocks: ER-36, a hook
that judges text only warns) on a grep polling loop, on two waits for one target in one command, and on a wait for a target a
running `dev wait` already has (read from `ps`; it cannot tell which agent started it, so the warning says so). Rows are in
`lib/shell-forms.tsv`, whose runner now knows a `warn` verdict. **Class: unbounded or stacked waiters (ER-32; earlier: the 36
stuck waiters of 2026-11-03/04).**

## The shell scripts deleted computed paths with a bare rm -rf while Rust had a guard (2026-11-15)
paddock-dev's deletes go through `safe_remove::remove_under` (strictly under a vetted root, no `..`, no link on the way), but
the shell scripts, which still run as the CI kit's fallback, on tag runs and on the development machine, had no such helper:
each computed `rm -rf "$x"` trusted its variable. The class has bitten or nearly bitten four times: the 2026-10-31 scratchpad
wipe, the 2026-11-10 live-worktree removal, the prune script's IFS near-miss and its stat fallback. `conformance/ci/safe-rm.sh`
(`safe_rm <root> <path>...`, POSIX sh) is the shell copy of the Rust guard (docs/known-copies.toml, `safe-remove-under`): it
refuses an empty path, `/`, a top-level or home root, `..`, a relative path, a path outside the root and a link on the way,
and removes nothing when one path is refused. The prune, host-cleanup, node-caches, stable-workspace, kept-clone and vm-win
prepare sites use it with the same roots as their Rust twins. C127 (report-only) lists every other recursive `rm` of a computed
path in a shell script. **Rule:** a shell script deletes a computed path only through `safe_rm`, with the root it owns; a
mktemp folder of its own, or a site that cannot name a root two folders deep (a guest VM's home, Linux's `/tmp`), carries
`# conformance: computed-rm — <why>`. Review then found that both copies checked one spelling and removed another: `root/link/`
(a final link with a trailing slash) passed as a path strictly under the root, and the OS read it as the folder the link names, so
the delete emptied a folder outside the root; the Rust guard had the same hole. Both now remove the path rebuilt from its checked
names, and one table (`tools/paddock-dev/tests/fixtures/safe-remove-parity.tsv`) is answered by both copies' tests. **Class:
computed deletes beyond their folder (C115's third sighting, ER-21); check and act on the same normalised value.**

## A train waiting to dispatch was starved by scheduled runs (2026-11-15)
`./dev ci dispatch` waited while another run held the single Mac or Windows runner, and `ci schedule-skip` ends a scheduled run
early only while a train's run is queued or running. A train whose dispatcher was still waiting had nothing queued, so each new
scheduled run took the runner first: on 2026-11-14 around 11:00 and on 2026-11-15 from 05:03 to 07:07 (runs 8112 to 8114). A
first fix recorded a "waiting" marker in a repository Actions variable; review found that it needs a repo-admin-scoped token,
and the common-practice answer is a queued run, as CI systems do (a job waits on a free runner, not the client). It was
reverted. Now `ci dispatch` sends a `train/*` run of a workflow whose first job runs the `runner-wait` action at once, and that
Linux job waits (`./dev ci runner-wait`, at most 2h30m, logged) until no OLDER run has an unfinished job on its Mac or Windows class (an older run's later Linux jobs do not hold it:
review round 2 found that waiting for the whole run could fill the Linux slots with waiters).
Older only: two runs of one train never wait for each other, so the oldest always goes. The queued run is what schedule-skip
already yields to, with its bounds (never twice in a row, never past the gap). Conformance checks that every macOS or Windows
job of such a workflow needs the runner-wait job. **Rule:** a wait for a shared resource lives in the queued job, not in the
client that has not queued yet. **Class: a scheduler that cannot see work that has not been queued.**

## safe_rm's per-call programs pushed kept-clone's checkout phase past its 1 s test limit (2026-11-15)
`host_steps::kept_clone_the_checkout_phase_is_bounded_by_its_own_limit` failed under load after `kept-clone.sh` moved its deletes
onto `safe_rm` (997ab3a4e): the shell and Rust kept clones differed in their config keys (the shell had no `core.sparsecheckout`),
so the shell's 1 s checkout limit had ended the phase in `sanitize`, before `apply_profile` and before the git the test hangs. First
hypotheses and what refuted them: bounded.sh's polling missing the last output, buffering of the last line, and a comparison of
differently buffered outputs: the two stdouts were equal in every failing run; only where the shell's phase was killed differed. The
cause: each `safe_rm` call started 16 programs (three same-case calls on the parent: 12 `tr` and 36 `uname`, plus subshells):
`sanitize` (two calls) took 236 to 268 ms on average, at most 675 ms, at 1-minute load 25 to 40, and about 35 ms with the fix (30
calls each, timer included). With 6 burners: 4 of 40 runs failed with safe_rm at load 40 to 60, 0 of 40 with the plain `rm -rf`
before it (load 30 to 46), 0 of 60 with the fix (load 17 to 30), and an interleaved run of both at load 18 to 39 passed 32 of 32
each (too little load to tell them apart). With 6 burners and ten loops of the test at once (load up to 38): 79 of 80 passed; the
one failure was another cause, on the Rust side: a checkout phase abandoned at its bound (limit + 1 s) finished its git after the
next phase had started and set that phase's shared `timed_out` flag, so `create the clone` reported "did not finish within 900 s" at
once (the phases share one `Kc` state). The fix: the OS is asked once when the helper is sourced, and plain ASCII case is folded by
the shell, so a call starts no program but `rm` (`tr` only for names beyond ASCII); the limit is unchanged. **Rule:** a helper that
runs inside a bounded phase costs no program per call that it can compute once or in the shell itself. **Class: work before the hang
point of a 1 s hung-phase test meeting its limit under load (earlier: fe1bd861d, a `git rev-parse` over 1 s in 4 of 204 runs;
e0fdd0286, run 8099).**

## An abandoned kept-clone phase marked the next one hung, and hung-phase tests timed the work before the hang (2026-11-15)
Under load (6 burners and ten loops of the checkout parity test, load up to 38), 1 of 80 runs failed with the Rust side printing
`'create the clone' did not finish within 900 s` at once. The Rust phases shared one error buffer, log and timed-out flag; a
phase abandoned at its bound (limit + 1 s) keeps its thread, and its git, ended at its own 1 s limit, returned after the next phase
had started and set that phase's flag. Each phase now writes to its own state, and what an abandoned phase writes later goes
nowhere (failing first: `a_phase_abandoned_at_its_bound_writes_nothing_into_the_next_phase`). The same tests had met their 1 s
limit three times through work before the hang (a `git rev-parse` outside the phases, five phases in one test, `sanitize` once
`safe_rm` started 16 programs per call), so the limit they assert now counts from a mark the stand-in git writes as it enters its
hang, in the shell and in Rust (ADR 0103, "Amendment"). **Rule:** a test of a time limit times the thing that hangs, from a
signal it gives, not the setup before it; state that an abandoned worker can still write is that worker's own. **Class: work before
the hang point of a hung-phase test meeting its limit under load (third sighting; ADR 0103 amendment).**

## A git-fixture property test timed out on Windows: count a fixture's processes (2026-11-15)
The pre-push property test built 24 random git stacks in one test: 1,651 git processes, 17 s on the Mac, and past nextest's
60 s limit on the Windows runner (run 8138, job 39335), where a process spawn costs about 100 ms. Enumerating the shapes (each
train state once, each flag on and off in at least one) cut it to 267 processes and 2.9 s; each shape is now its own test, so
nextest runs them in parallel and a failure names its shape. The test files are planned through the shared `-z --no-renames`
reader, which the review found the production code had not used (a `git mv` out of a workspace and a non-ASCII path were missed;
fixed with failing shapes first).
**Rule:** before adding cases to a test that builds git repositories or many files, count the processes (or files) one case
costs and multiply by Windows' spawn and file cost; split cases into separate tests so they run in parallel.
**Class: tests that pass on the Mac and time out on Windows because of per-process or per-file cost; earlier: 50,000 files
timed out on NTFS + Defender (Platforms, "Tests that pass on the Mac fail on Windows").**

## Dyno's row-menu e2e failed once in about 100 runs: a live update redrew the focused row (tests, 2026-11-16)
Symptom: in WebKit `tables.spec.ts` "after switching Apps to All, Shift+F10 opens the focused row's menu" failed once with
`getByRole('menu')` not found and passed on its retry (run 8161, job 39628; three flaky marks in 368 runs of history).
Causes listed with what would rule each out: the key reached the wrong element (a `keydown` listener showed the key on the row
every time: ruled out); the menu opened before the list settled (no: it was added, then removed); the clock stood still (it
did not: `page.clock.install()` lets time flow, a probe read 1,523 ms in 1.5 s); a re-render replaced the row. Root cause,
measured: a live update redrew the row's element (an `Element.remove` hook showed `MatTable.renderRows` > `forEachIdentityChange` >
`viewContainer.remove`). pd-table's virtual-scroll viewport puts the CDK table on its recycle strategy; a view reused from the
row cache comes back with a new ViewRef (`ViewContainerRef.detach`, @angular/core `_debug_node-chunk.mjs` 9697-9701); `renderRows`
records the row definition only for INSERTED views, not for REPLACED ones (cdk `table.mjs` 1602-1606); so the next identity-change
render (1608-1617) recreates each reused view. It happens on any update where rows come and go, not only after a swap (20 views
reused on the swap, the cache size; the row indexes matched, 0 mismatches). The row's trigger went with the element, so an open menu closed and
the focus fell to the page. Probe (ticks forced during the key, WebKit and Chromium, 15 runs each): red 15 of 15 (WebKit 14) without a prior
update, green 15 of 15 with one `clock.runFor(1000)` after the swap. Fix in the spec: take that update before the row gets the focus,
and its comment no longer says the clock stands still. **Open (product):** the redraw is real for a user too (a row menu opened in
the first second after a list swap closes on the next update); a fix needs a workaround in `pd-table` around the CDK table. **Resolved (2026-11-16, user: local workaround, no upstream issue):** the cause is an upstream regression since @angular/cdk 22.1.8 (angular/components#33670; 22.2.4 installed, unfixed upstream as of 22.2.7 per the research, 2026-11-16); `pd-table` records the views of its body table after each render (`recordRecycledRows`), the spec "keeps every row element through live updates after rows were removed and added again" was red on stock CDK (9 of 12 rows redrawn) and the Dyno e2e fixme is a test again; the extra `clock.runFor(1000)` in the Shift+F10 spec is gone; a canary spec (workaround switched off, stock CDK must still redraw) fails when a CDK upgrade fixes the bug and says to delete the workaround. Dyno row keys carry a start time the OS gave earlier (`carryStarts`), so a start time that comes and goes does not flip a key. Remove the workaround when the CDK fixes it (the spec stays). **Class:
a test assumed a quiet page while live updates ran (earlier: Debrief's Stop-button probe, 2026-11-15; this file's Escape fix, 0315ca827).**

## The AI browsing chip's Stop moved when the jobs pill appeared, and the click was lost (Debrief, 2026-11-15, CI run 8136)
WebKit `browser.e2e.ts:71` flaked on main (2 of 147 runs): after "Stop the AI's browser" the chip was still there. The trace
had no "Stop pressed on the AI browsing chip" log, so `stop()` never ran: the click did not reach the button. Its DOM
snapshots show the jobs pill (`status-jobs`, "1 job running or waiting") inserted between the click's resolve and its end;
the pill sits to the right of the chip in the right-anchored status bar and appears 2 s after the question is queued (the
engine's and the mock's `visibleMs`, emitted on a 400 ms tick), as does the problems badge after its scan. Hypotheses: the
chip re-created by the status bar (refuted: items are tracked by id), Stop disabled while `stopping` (refuted: no log at
all), the mock dropping Stop (refuted: nothing called it). Measured in the CI image (WebKit): pressing Stop, letting the
pill appear and releasing lost the click 10 of 10 times, Stop moved from x 1140.5 to 1092.9 (the failing trace's box is at
1140.5). **Fix (spec):** `clickWithTimePaused` (`e2e/app.ts`) clicks with the page clock paused (`pauseAhead`, which
`live-tail`, `resilience-context-live` and `timeline-header-geometry` now use too), so no timer can move the bar during the
click. Proof that matches the rate: a probe that forces the pill to fall due during the click (clock running: `runFor(3000)`
between press and release; paused: `pauseAhead`'s 5 s jump inside the helper) lost the click 6 of 6 times with the clock running
(Stop from x 1140.5 or 1180.2 to 1092.9) and landed it 6 of 6 times through `clickWithTimePaused`; the two Stop tests were then
60 of 60 green (`--repeat-each=30`), all in the CI image on WebKit. At CI's rate (2 in 147) 60 runs alone would not prove it.
The probe, to rerun it: a spec that installs the clock, opens with `openAiApp`, switches the chat's browser to Agent, asks,
waits for the chip and for no `status-jobs`, then either presses the Stop button with `page.mouse.down()`, runs
`page.clock.runFor(3000)`, waits for `status-jobs` and releases (expect the chip to stay: the lost click), or calls
`clickWithTimePaused(page, stop)` (expect the chip gone); run it with
`npx playwright test <probe> --project=webkit --repeat-each=6` in `apps/debrief/app` (CI image, `DEBRIEF_E2E_PREBUILT=1`).
The product still moves Stop when a status item to its right appears: the user approved ADR 0061 for the status bar and the
toast stack (2026-11-15), which will replace the helper. Why the logs did not show it: the app logs Stop, so its absence named
the lost click; the click's target is not logged. **Class: a control that moves under the pointer during a click (third instance after the
timeline header, run 7697, and the toast stack, run 8004).**

## axe read a table row half-way into the dark theme although the transitions had been settled (Pitwall, 2026-11-15, CI run 8134)
WebKit `a11y.e2e.ts` "benchmarks" failed on main with `dark: color-contrast` on every row's muted cells: #a0a7b2 on #5c5d60,
a background 70 % of the way from white to the dark surface; the cells' `transition: background 100ms` was running while axe
read them. Train 11 changed nothing in Pitwall's styles or the tokens (refuted by the diff). The trace: the DOM did not change
from the theme switch until after the dark scan, the screencast still showed the light theme 80 ms after `emulateMedia` and
the grey rows 375 ms after it, during the scan, so the transition began after `settleTransitions` had looked. Not reproduced:
0 of 20 runs in the CI image, and probes of emulate plus settle (40 switches, with the page kept busy 0 to 450 ms) always
found the transition and finished it; with six CPU burners the runs timed out instead. So why the transition started late
on the runner is open; the likeliest cause is that WebKit applies an emulated scheme only at its next rendering update, which a
loaded runner delays past settling. **Fix (helper), after three rounds:** first a detect-and-rescan (record colour transitions
and animations that start during a scan, scan again); its review found partial name matches (`stroke-dashoffset` read as
`stroke`) and unreadable keyframes counted as colour, and the next check found short animations (30 to 90 ms) and `::before`
ones that its lookup after `animationstart` never saw, so false contrast failures came back in both engines. The user then
chose common practice: `axeViolations` holds the page still for the scan (a constructed stylesheet with `transition: none`
and finite animations jumped to their end, `animation-duration: 0s; animation-delay: -1ms`, on `*, *::before, *::after`, so a
tooltip that fades in with `forwards` is read open where `animation: none` left it invisible; plus `prefers-reduced-motion:
reduce`), waits two frames, scans once and undoes both; `axeInThemes` and `axeTargets` also wait until the switched scheme is live (`matchMedia`, two
frames; ER-33). Selftest `selftest/axe-themes.spec.ts`, run in CI (ui's e2e job, Chromium; e2e-webkit, WebKit), starts motion
from inside axe's scan: a 90 ms colour animation, the same on `::before`, and a `fill-opacity` transition were red against the
rescan version in both engines and are green now. **Rule:** a check that reads a moving page stops the motion; it does not try
to detect every kind of motion. **Class: axe read colours that were still changing (fourth instance: the theme switch transition that `settleTransitions`
was made for, the hover tooltip fading in, run 7872, this run, and the rescan's own misses).**

## Two shared-crate tests failed once each in run 8174: a harness that let the peer read after the deadline, and `ETXTBSY` (tests, 2026-11-16)
Symptoms (crates job, Linux, each green on its retry): `paddock-ipc` `the_reference_endpoint_passes_every_scenario_it_supports`
failed with `mini-reference owner-close-while-peer-not-reading: drain-not-eof` after 0.010 s, and `paddock-plugin-host`
`a_program_changed_after_install_is_a_quarantine_grade_fault_and_is_not_started` panicked on `Os { code: 26, "Text file busy" }`
after 0.94 s. Neither crate had changed since run 8163.
**ipc.** Causes listed: the endpoint's drain ends early (no: its end line said `reason=reasonUnsent drain=none`, the path of a peer that
still does not read, not a drain); the fake clock lost a wake-up (no: both waits were counted); the harness let the peer read only
after it had advanced the reason deadline (confirmed). The endpoint tries the reason once more when its wait ends, so which peer
it found, still stopped or reading again, depended on which thread ran first. A new `mini::run_with` hook makes the harness wait
for the endpoint's `reason decided` line before it goes on: the old order then fails 1 of 1 with the CI message, the fixed order
(the peer reads before the deadline is advanced) passes 400 of 400 on Linux under 4 CPU spinners.
**plugin-host.** Causes listed: a process still runs the file (no: `/proc` showed no process with the file as exe, a map or a
descriptor when it failed); a leaked write descriptor in a forked child (no: the failing call is an open for writing, and that
descriptor would make an exec fail); the kernel keeps the file text-busy for a moment after the process was reaped (the same
refusal Go's tests retry, golang/go 22315, 56811; reproduced in 7 of 1,000 runs (3 of 100, 1 of 150, 3 of 300, 0 of 450) under 4 to 14 CPU spinners in a Linux container;
0 of 300 with the fix). The product path has the same refusal in the other direction (a program written or installed a moment ago
and started at once), where it was reported as a counted crash.
**Fix, one mechanism.** `paddock_env::text_busy::retry` retries only `ETXTBSY`, at most 8 times with doubling pauses (about
1.3 s in all, logged and counted), and every start in `paddock-proc` goes through it. `paddock_testkit::exe::write_program` writes a
program through a short-lived `install` process (the parent never holds its write handle, and a running program is replaced,
not rewritten) and `exe::spawn`, `output` and `status` retry for programs a test did not write. 52 test sites that wrote a
script and then set its mode now call `write_program`.
**Rule:** a test writes a program with `paddock_testkit::exe::write_program` and starts one it did not write with `exe::spawn`,
`output` or `status`; product code starts programs through `paddock-proc`.
**Class: a test or harness whose outcome depended on which thread ran first (earlier: the Debrief Stop-button probe and the row-menu e2e above), and Linux's text-busy refusal of a file written or run a moment ago (no earlier lesson).**

## Rules ER-43 to ER-47 and the ER-9, ER-14, ER-24 amendments (user, 2026-11-15 and 2026-11-16)
Waiter holding a slot the waited-for build needed (2026-11-14/15, ER-43); a slowdown fix split into a small part and a deferred root fix (2026-11-16, ER-44); a probe that would have started installs and a reviewer's probe that installed into `~/.rustup` (ER-45); growable exception lists and Mac-only goldens, Spotter e2e after midnight UTC (run 8154, ER-46); cleared child environments (run 8138, ER-47); train 12's red rounds (runs 8138, 8147, 8152, 8154, ER-9). The rules and reasons are in `docs/rules.md` 80 to 84 and the engineering rules. **Class: a mechanism changed the thing it checked, waited on or started.**

## A gate on the wrong machine and an assertion over nothing (2026-11-16, ER-9 and ER-12)
The Windows-on-Arm VM and an amd64-emulated container failed 22 paddock-dev tests on a base the real runner passed, so a member check on another kind of machine measured the machine, not the branch. Dyno's layout check passed on zero rows (an `every()` over an empty set) and failed 31 of 240 runs under the pinned clock. **Rules:** a branch-deciding gate runs on CI's kind of machine, else it is not measured (rule 50 (k), the member gate); a set assertion requires a non-empty set and a layout check needs two agreeing reads (rule 49 (d)). **Class: a check that could not see what it checked still reported.**

## Unaffected release gates held the Mac runner (2026-11-16, train 12; rule 54 (a2))
Train 12 dispatched every app's release gate whether or not its diff reached that app: runs 8164, 8165, 8167 and 8169 cost about 77 minutes of the single Mac runner, up to 34 minutes each, and delayed the gates that mattered. **Rule:** the plan over the train's diff against main decides which release gates run; a skipped gate records the plan output in the landing report, and the counting full `ci.yml` run always runs. **Class: a fixed sequence ran work the change did not need (rule 50).**

## Gates repeated, reviews before the merge, assembly after the green run (2026-11-16, train 12; rules 50 (k) and 54 (a3))
Train 12 ran each affected release gate with the tests that `ci.yml` had just run on the same sha (about 77 minutes of the Mac runner in total, runs 8164, 8165, 8167, 8169), reviewed each member before its merge, and assembled the next train only after the current one was green, so the runner or the people waited with nothing running. **Rules:** release gates run with `gates=false` once `ci.yml` is green on that sha (the installers job needs no `gates` job, so its bundle checks still run; the demo release workflows cannot); the member review runs beside the train's CI; the next train is assembled on the running train's head during its CI. **Class: a fixed order serialised work that could overlap (rule 50, ER-36).**

## Old races in unchanged code held a train (2026-11-16, run 8174; rule 50 (k) item 4)
Two old races in shared crates that train 12 did not touch (`paddock-ipc` endings and the plugin-host ETXTBSY) passed on their one retry and held the train for hours. **Rule:** a FLAKY test blocks only when the change reaches its code; otherwise it becomes a fix item with its log, fixed next train with a failing reproduction first; a test failing both tries always blocks; the run stays marked FLAKY. Large projects (Chromium, Google) quarantine such flakes instead of blocking unrelated changes. **Class: an unrelated old defect held a landing (ER-12, rule 5).**

## "3 of 3 green" was 3 of 7 red (2026-11-16, Debrief live tail; rule 49 (e))
A live-tail fix was reported "3 of 3" and was 3 of 7 red; a later "12 of 12" was 4 of 150 red (`fix/debrief-events-grid-live-tail`, `fix/debrief-live-tail-adr`). A small green count says little when the failure rate is a few percent and depends on workers and engine. **Rule:** a stability claim states runs x workers x engines (or OS); e2e timing fixes run at least 20 per engine at 4 workers, more when the measured rate needs it; a bare "N of N green" is rejected in review. **Changed by 1994:** no series of runs; the cause is planted, red before the repair and green after (rule 49 (e)). **Class: a claim without its sample size (ER-28, ER-12).**

## Linux-only Rust was never linted before a push (pre-push, 2026-11-16)
Symptom: CI's Linux legs went red on lints in code only Linux compiles: `zombie_processes` in paddock-env `tests/it/text_busy.rs` and an unused import in dyno-agent `tests/bench_units.rs` (fix/shared-crate-flakes-8174, 2026-11-16). Cause: the Mac Clippy and the xwin Clippy do not compile `cfg(target_os = "linux")` code, and the pre-push Linux row was opt-in (`--linux`) and for `crates/` only. Fix: the row runs by default for every touched Cargo workspace (not only those a text scan finds Linux-only code in: the scan missed `cfg(unix)`, `not(macos)`, target dependencies and build scripts), as one container run on the native architecture with a kept target folder per workspace and CI image version; the Tauri app crates are left out, found from `cargo metadata` and named in the row text, so a pass never claims them; no container runtime or a cold volume is "not measured", exit 6, with `./dev check --warm-linux` as the next step. Tests: the row is chosen for apps and crates and names what it leaves out, the real script runs against a stub cargo (per-workspace folder, exclusion, a failing workspace does not hide the next), a planted Linux-only lint was red in the real container. **Class:** a platform-only code path that no local check compiles (earlier instances not re-verified here: Windows-only assumptions in tests, ADR 0021).

## Design note: a read-only container plus build scripts that write into the source tree (2026-11-16)
Two instances in one day. (1) The pre-push Linux Clippy of `apps/dyno` failed in the Tauri app crate: `paddock-build`'s build script writes the sidecar placeholders into `apps/dyno/app/src-tauri/binaries/` and tauri-build writes `gen/`, and `tools/linux-container.sh` mounts the repository read-only (ER-14), so `dyno-app` fails with "Read-only file system" before Clippy runs. (2) Another agent hit the same in the Linux container for `debrief-app` and the other app crates and had to use `--workspace --exclude <app>-app`. Options: **(A) a writable overlay** of the repository in the container (copy-on-write or a tmpfs over `src-tauri/binaries` and `gen`), so the app crates are linted too; **(B) declared container-lintable crates**: the row leaves out the packages whose build dependencies include `tauri-build` or `paddock-build` (read on the host through the repository's cargo-metadata accessor, not a path match), names them in the row text and in the NOT_RUN table, and CI lints them. **Chosen: B.** An overlay needs the helper to mount more than the repository read-only (a writable layer per app, a copy of the placeholders, and a check that nothing else leaks into the host tree), which is more than one crate per app is worth, and CI's Linux legs already lint those crates; B costs one metadata read and a row suffix. Revisit A when more than the app crates need to write into the tree, or when a Linux-only lint is found in an app crate in CI that this gate left out (then lint `src-tauri` through an overlay, not a bypass). Mechanism: `linux_inputs::tauri_crates`, `gates::linux_gate`; tests `the_tauri_crates_are_the_packages_with_a_writing_build_dependency` and `a_passing_linux_clippy_names_the_crates_it_never_linted`.

## A test blamed for what an earlier test left behind: a shared leak detector (tests, 2026-11-16)

The apps' and ui's Vitest suites run with `isolate: false` (one page per worker), so state one test leaves reaches a later
test and the wrong test fails: debrief.yml run 8170 (a chunk loaded after teardown), a leaked mock-jobs singleton (its running
job held the import slot of the next spec), nodes left in the body, a fake timer that hung unrelated specs (ER-29) and a
module-level record a hook kept waiting on. Each was fixed where it showed, with a one-off hook in one app's `test-setup.ts`.
**Fix (user decision, 2026-11-16):** one shared detector, `installLeakDetector` in `@decryp7/paddock-ui/testing`
(`ui/projects/paddock-ui/testing/src/leaks.ts`). It records at the end of every test, after Angular's clean-up, what the test
left (live timers and intervals, fake timers, body nodes, registered singletons, tracked in-flight work) and names the leaking
test: a warning in `report` mode, a failure of that test in `fail` mode. Its hook never throws inside the `afterEach` chain (a
throw there skips Angular's clean-up and the next TestBed test fails too: the kit's own lesson). **Rule:** anything
module-level that a hook reads is drained per test (a reader takes what is recorded and clears it), so a stuck item fails only
its own test; a new page-wide singleton is registered with `registerSingleton`; a new gate starts report-only (ER-41).
**Roll-out:** report-only first; the first full runs found timers started by stores that outlive their injector (Toast, Spotter's
dashboard and editor, Pitcrew's and Pitwall's service store, Pitwall's settings and presets), a wait in Pitcrew's
`TauriBackend.init` and its mock, and the Debrief and Dyno findings listed in `docs/benchmarks.md`; the stores now clear their
timers with `DestroyRef`, each with a test that was red first. The ui, Pitcrew, Pitwall and Spotter switched to `fail` with zero
findings; Dyno and then Debrief joined the failing suites after its `MockBackend.dispose()` and two store fixes. **Class: a test fails for what an earlier test left in
a shared page (earlier: runs 7257/7274/7276 fake-timer spy, run 8170 teardown chunk, the mock-jobs singleton, the leftover DOM).**

## Debrief: the live tail "holds the rows while not following" read 120052 for 120028 in about one full run in three (tests, 2026-11-16)

`events-grid.spec.ts:913` failed once in four full runs of the leak-detector branch (120052 against 120028). Not fixed here; a fix item (ER-28). Causes to rule out, with the observation that would rule each out: (1) the detector (it wraps `setTimeout` and `setInterval` and clears timers only in fail mode; Debrief is report-only, so it changes nothing: rule out by running the spec 50 times with the detector off); (2) a live-tail push landing between the two reads (the 24-row difference equals one batch: check the tail's batch size and whether the test advances the mock clock); (3) a leaked mock-clock timer from an earlier test firing into this one (`core/mock/mock-clock.ts:30,32,34` are in the report list: the findings of the preceding tests in that worker show it); (4) a render frame (`requestAnimationFrame`) landing between reads. Measure all four in the failing run before changing anything. Class: **a test that reads a moving value without holding the source still** (earlier: the axe theme read, Dyno's row-menu redraw).

Positive controls (2026-11-17, ER-33)
**What happened.** Three checks passed without ever being able to fail. A Debrief dock spec's "nothing moves after planned"
check never ran (24 of 24 runs green, the signal it waited for was never logged). The shared `expectIdle` helper passed before
the stream had started. Conformance C137 passed on the text of an unrelated ci.yml job.
**Rule:** every new check, gate, test assertion over a signal and shared wait helper lands with a positive control: a test that
removes or hides what it watches (the signal, element, attribute or job step) and shows it goes red. A review rejects one
that has none (rule 71 merged into ER-33).
**Class: a check that cannot see the thing it guards (earlier: the Dyno 1.1.0 menu-bar probe and tray count, ER-33).**

## Goldens captured on one machine failed on another; they are now checked when they are made (2026-11-15, train 14 WP-2; C131 added 2026-11-16)
On WP-2 alone six goldens captured on the Mac failed elsewhere: macOS-only git config keys, the CI image's `/sccache` mount, RAM
from `sysctl` against a file, the host OS paired with its pin, root against a normal uid, and a guardian golden with the Mac's uid
501 baked in that would have turned the Linux leg red. Each was found by CI or by a later review, after the golden had been
committed. Now the check runs when the golden is made: conformance C131 (report-only, ER-41) reads the golden folders for uid and
gid numbers, `/Users`, `/home` and `C:\Users` paths and temp paths; a rewrite with `PADDOCK_UPDATE_GOLDEN` prints the command that
runs the test on Linux as root in the CI image; and `./dev golden confirm <test filter>` runs both and passes only if both pass.
The first version also read the user, host, RAM and CPU count of the machine that ran it; review found that made its result differ
per machine (a waiver for the account name was stale on CI, a RAM figure in KiB collided with other numbers, a non-ASCII host name
panicked the Rust host), so it reads fixed patterns only. The first run on the tree found no real value, only invented users. The same review found the JS and Rust hosts of C131 could differ on text shape; the shared parity corpus (conformance/test/parity-corpus, run over every dual-host check through `tests/it/parity_corpus.rs`) is the mechanism that keeps them equal, and it found three more divergences (C119, C121, C124: a BOM, `\r` in a waiver, prepended lines). A lint that asks for the `u` flag was tried and dropped: `u` alone does not make the hosts agree (`\w`, `\b`, `\d`, `\s`, `trim()` and U+FEFF, `\r` and line handling differ even with it), so its fix text misled; ESLint's `require-unicode-regexp` is the standard rule if conformance ever gets ESLint.
**Rule:** a golden holds nothing of the machine that captured it; normalise the value in the test's `norm()`, and confirm a rewritten
golden on Linux as root before committing it; a check's result never depends on the machine that runs it. **Class: a golden captured
on one machine fails on another (second and later sightings: the six WP-2 cases above; ER-21).**

## Pitcrew's stop took a pid with an optional start time and signalled the bare pid (2026-11-16)
`Request::StopProcess` carried `started_at: Option<Timestamp>`; `check_stop_target` compared start times only when both sides had one, so
`None` (or a process whose start time sysinfo gave as 0) passed for any pid, and `OsTerminator` then signalled the pid with `nix::kill` /
`taskkill /PID`, outside `paddock_proc`, after the tree read of an earlier moment (rule 53, ADR 0033; two `expect(clippy::disallowed_methods)`
marked it as WP-6 work). Failing first: `a_stop_without_a_verified_start_time_is_refused` and `a_stop_request_without_a_start_time_does_not_decode`.
The fix: the start time is required on the wire (protocol 5, named JSON fields, no layout change beyond the field), a member without one is
refused (`Refusal::NoStartTime`) in the engine and the UI, the service reads `ProcessId::of(pid)` when it lists a process and holds that exact
start (the list shows its whole milliseconds, a stop must match within 1 ms: the whole-second slack and its three copies are gone), and
`Terminator::ask/end` take the `ProcessId` and go through `paddock_proc::ask_outcome/end`, which compare the holder immediately before the
signal (`a_reused_process_id_is_neither_asked_nor_ended`). A review found the same gap one level down (a console process on Windows refused the
polite ask and the forced end never ran, and `end`'s outcome was dropped): a signal's answer is recorded, and a refused polite ask is not the
end of a stop. **Rule:** a kill action names a
`ProcessId`, never a pid plus an optional time. **Class: an OS name acted on without identity (earlier: ADR 0033 WP-6 sites; the
family `ProcessRef` follows).**

## The midnight/noon sweep: six of seven e2e failures were not about the time (2026-11-17)
The pinned-clock sweep (`PADDOCK_E2E_NOW` at 2026-11-15T23:59Z, 2026-11-16T00:19Z and 12:00Z, every app, both engines, once each) failed
seven specs: Debrief `ux-welcome` (before and after), `ai-chat` (before), `dock-default-split` (noon); ui `gallery`
(after), `material` twice and `workbench-demo` (noon). Each was run 40 to 240 times at its failing instant and at the others. **None depends on
the instant** (rates within noise: 8, 8 and 9 of 100; 7, 3 and 0 of 120; 3, 0 and 1 of 40); the instant only decided which run of a
roughly 5 to 10 % failure was the one the sweep saw (the two WebKit-only ones passed 120 of 120 in Chromium). Hypotheses for "time-dependent" (a date or hour in the code under test, a day boundary
in a format, a timezone) were refuted by those equal rates and by failures that show no date. The causes, each confirmed by a run without it:
- **`ux-welcome` palette order (WebKit, 3 of 40 at before, 1 of 40 noon, 0 of 40 after).** The spec read the options as soon as "an option is
  visible"; the palette still showed the unfiltered list (recent and common commands, where "Connect to Pitwall" is the 9th), so the index
  was 8 on every failure, and the final DOM of every failing run was correct. Fix: read after the first option has a `mark` (the filter's highlight, which the
  unfiltered list has none of). After: 0 of 100 failed (100 runs, 4 workers, WebKit).
- **`ai-chat` pipeline proposal (WebKit, 8, 9 and 8 of 100).** The spec pressed "Add to profile" while the answer's text still streamed in above
  the card; the card moved between press and release, so no click arrived (the probe saw the same element, no running turn, no Undo
  entry: `apply` never ran). With the answer done first: 0 of 100 (100 runs, 5 workers, WebKit); with the fix in the spec: 0 of 100 (same). A press on a moving target is not a click.
- **`dock-default-split` (both engines, 7 and 3 of 120 at before and noon, 0 at after).** A product fault the spec found: the dock sat 36 px from the top
  until the lazy filter bar arrived, its placeholder was 30 px where the bar is 51 px, and the bar was 59 px for a frame (its status line host
  had no `empty` class before the first update, so its 8 px gap counted). The dock top moved 66, 87, 95, 87 px after "ready" and the groups re-scaled
  (279/502/781 then 282/507/789). The review of the first fix found that a fixed placeholder is right in wide windows only (the bar wraps to 87 px
  at 800 to 1100 px and WebKit showed 123 then 87 at 900 px), and that `settledLayout` is a proxy for the dock's own re-plan. Fixed in the product:
  the filter bar is no longer deferred (it is above the fold and its height depends on the window width; no placeholder), `debrief-query-status` is
  hidden until it has something to show, the bar measures its width before its first render, and the dock has a real ready signal,
  `data-dock-planned` on `debrief-dock-host` (`DockService.planned`: the first fit has run, no resize waits for its debounced re-plan, and two
  frames have passed since the last plan started, because what a plan's listeners do resizes the dock once more). The spec records the dock's top and
  the groups' heights from the first moment with resize observers, waits on the signal, and asserts that nothing changes after it, at 1440 and
  900 px: red in 20 of 20 runs on the old code (10 runs per engine, 5 workers), 80 of 80 green after (20 runs, 4 workers, both engines, both widths).
  **Narrow windows:** below 1000 px the Explorer was open for the first frames and `NarrowWindow` closed it by the dock's first plan, so the bar widened
  (123 to 87 px) and the dock top moved; a first fix started windows under 920 px closed by a constant (`EXPLORER_MIN_WINDOW_PX`), which the review found
  wrong at 920 to 934 px (the plan closes the Explorer after the first draw, the dock's left edge 320 to 48). Three attempts to ask the plan before
  the dock exists failed, and the cause turned out to be two: (1) the plan's input includes the dock's height, which the filter bar of the first data takes
  part of, so only a decision after the render that draws the bar is right; (2) after any change of the container dockview's own inline size followed three
  frames later in drawn frames (`requestAnimationFrame` samples: stage 48+880 with the dock 48+580, 49 ms later 48+852). **Fix (fix/debrief-dock-same-frame):**
  `DockLayout.followContainer` lays dockview out at its container's size from our own resize observer, in the same frame; `NarrowWindow` decides the
  Explorer once, from the plan's own `explorerVerdict` (the same call as every re-plan, so no constant), after the render that first draws the Explorer with
  the filter bar and before the browser draws, and the render that removes it needs no dock frame at the old size. The spec asserts a constant dock top and left
  edge at 1440, 1100, 1000, 936, 928, 920, 900 and 700 px (red on 7 of 20 runs at 920 and 928 px before; 320 of 320 green after: 20 runs, 4 workers, 2 engines,
  8 sizes). Cost: docs/performance.md (+2 ms script time per resize, within the noise; lagged frames per resize about halved). The Explorer's open flag was never
  saved, so there is no saved choice to honour.
- **A reader that compares a read with the one two polls before (found in review).** `settledLayout` kept `previous` and `last` and compared the new
  read with `previous`, so A, B, A passed as "two reads in a row". It now compares with the read just before; the test is red on the old code (settled on
  the third read) and green after (the fourth).
- **`material` select and Tab walk (Chromium, 4 and 6 of 40 per theme at after; the sweep's noon pair).** The spec drove the section as soon as its first
  button was in the DOM. That is the creation pass; the update pass (the select's `aria-expanded`, the form field's control, the picker
  inputs' bindings) comes later, up to 60 ms in the probe. Meanwhile a click hit "onContainerClick of undefined", a keydown hit NG0950
  "timepicker is required", and the Tab walk left the section before the select. Fix: wait for the Level select's `aria-expanded`. After: 0 of 160 (160 runs, 1 worker, Chromium; 10 of 160 before).
- **`gallery` open select list (Chromium, 5 of 40, 12 of 60, always 536.09 px off).** `toBeVisible` of the list is true a frame or two before the
  overlay positions it (at x 0, 131 px wide; 40 ms later at the field's x and 212 px). Fix: wait for the alignment (`expect.poll`, a failing
  list stays red with the last offset). After: 0 of 100 (100 runs, 1 worker, Chromium).
- **`workbench-demo` Jobs view: not reproduced.** 0 of 100 at noon (40 idle, 60 with 8 CPU burners), once in the sweep; the failure page shows the palette open
  with "View: Show jobs" selected after the second `run`. Cause not found, so no fix (ER-33: not measured); the palette helper's failure message
  now names the label it was running. Next step: run the spec under the full suite's load with `--trace on` until it fails once.
**Why the logs did not show it:** the specs read the page once and compared; none printed what the page showed at that moment. The material
errors were in the dev server's console only.
A second find of the review: the dock spec imported the kit by package name, which Debrief's e2e jobs never build, so every shard ran no test; C137 (report-only) flags it.
**Class: a spec that acts or reads on "it is in the DOM" while the page is not ready or still moving** (earlier: the toast whose Show missed
its click, the Dyno Firewall layout read before it settled (`settledLayout`), the Debrief menu that ran its neighbour's command; ER-21 candidate:
a shared "ready" per kind of check, with a lint over `waitForTimeout` and first-visible reads).

## A broad `pkill -f` by an agent, with the kill guard not wired (2026-11-17)
While cleaning up its own e2e servers an implementer ran `pkill -f "ng serve"` (and later `pkill -f "ng serve gallery --port 4701"`, own ports). The first
pattern matches every agent's dev server on the machine, so it may have ended other agents' runs; nobody reported one, and none can be ruled out.
Hypotheses: the guard did not fire because it only covers `kill PID` (refuted: `.claude/hooks/kill-guard.py` refuses `pkill`, `killall` and `killall5`
for agents, with a test) or because the pattern was inside a `&&` chain (refuted: lib/shellscan.py scans every command of a chain). **Cause:** the
main checkout's local `.claude/settings.json` wires six hooks (docker-guard, no-force-push, no-pgrep-wait, recurring-guard, scratch-root-guard,
worktree-guard) and not `kill-guard.sh`, whose header says the coordinator wires it after the train lands. **Rule for agents:** end only what you
started, through the tool that started it (`run_in_background` with TaskStop, or `kill %job`), or by the port you picked after `lsof` shows your own
process in your own folder; never by a pattern on a program name. **Class: a guard that exists, is tested and is not wired** (earlier: the coordinator-hook
rollout of 2026-11-12).

## Shared "ready" waits and a lint for reads after a bare visibility wait (2026-11-17)
The class of the sweep entry (a spec reads or presses on "it is in the DOM") now has one wait per kind in `ui/projects/paddock-e2e/src/ready.ts`
(`expectListFiltered`, `expectOverlayAlignedWith`, `expectWired`, `expectStreamDone` (the chat log is `aria-busy` while a turn runs; an `expectIdle` over "no Stop button" passed before the stream started and was dropped), `expectDockPlanned`, `expectNotMoving`), and an ESLint rule,
`paddock/e2e-ready-reads` (in the `e2ePinnedClock` block, AST, not a regex check; first off by default, since 2026-11-18 an error: see the entry below), that reports a read (`boundingBox`, `allInnerTexts`,
`allTextContents`, `innerText`, `textContent`, `evaluate`, `evaluateAll`) in the statement right after a bare `toBeVisible()` or `waitFor()`. The
sweep's five specs moved onto the helpers. First count (`node scripts/e2e-ready-report.mjs`, after the evaluate rule): 74 sites in the other specs (Debrief 26, Dyno 17, ui 23, Pitwall 5, Spotter 3, Pitcrew 0; an earlier version of the report script used a `--rule` override, which fails with "could not find plugin paddock" where the plugin is registered only inside the e2e block, and measured 2 of 6 projects; it now sets `PADDOCK_E2E_READY_LINT=warn`, and a fixture project of that shape is in its test);
no waiver was added (ER-46), so the count only goes down as specs move or the rule flips to error after its first green run on the real tree. Many of
the 74 are reads of a static element; a waiver `// conformance: e2e-ready — <why>` was meant for those (replaced by suppressions, see the entry below).
Debrief's `openApp` and `openAppWith` now wait on the dock signal (`expectDockPlanned`). Suite time on 9 related files (68 tests, Chromium, 4 workers, one run each, machine idle): 1.1 min with the wait, 1.0 min without; the difference is inside the run-to-run noise of one run each.

## The ready-reads sites are gone and the rule is an ordinary lint error (2026-11-18)
All 74 sites were moved onto the helpers (`expectNotMoving` for a box, a retrying assertion or `expect.poll` for text, colours and attributes) or are one of six reads that are immediate by design (the page's own ready signal, a faked-clock read, a focus loop, a "nothing happened" check, the CSP violation list, a "did not move" check). `data.spec.ts` "loading and empty" (FLAKY in run 8215) took the settled position of one box and then polled the other three for it; a box that agrees with itself while the others still settle gave a wrong `loaded`. It now reads all four boxes in one reading and settles when two readings agree and all four are at the same position. A `for` loop after a bare wait counts as the next statement: put the helper before the loop.
**The first gate was the wrong shape, and so was the second.** A JavaScript script with baseline, waiver and switch files (d5ad6babd to 1e7c273a5) never ran on app-only changes, passed silently in a shallow clone and could be turned off by deleting its switch. The redo (6fa33ef59 to 15c1702bf) made the rule an error and the six exceptions `eslint-disable-next-line` directives counted by a C139 that parsed ESLint's comment grammar with its own regex. Review measured that rule switch off, unseen by both ESLint and C139, three ways with the real configs: an inline `/* eslint paddock/e2e-ready-reads: "off" */` (or `: 0`), a block comment with the directive on its second line, and the description separators ESLint accepts (`/\s-{2,}\s/`: a tab before `--`, `---`, `--\t`); the string literal that held the directive text was a false positive. **The cause is parsing a grammar that the tool already owns.** The fix leaves the grammar to ESLint: the e2e lint block sets `linterOptions.noInlineConfig`, so every inline config comment is ignored (and reported), and an exception is an entry of the project's `eslint-suppressions.json` (ESLint bulk suppressions, applied by the Angular lint target through `applySuppressions` and by the ui's CLI by itself). The CLI fails on an unused entry (the API the Angular builder uses does not, so `eslint/test/wiring.test.cjs` runs the CLI over each project with a suppressions file and forbids the flag that ignores unused ones). C139 shrank to the part ESLint cannot do: each suppressions file against the merge base through the shared baseline reader (not measured is an error in CI), and a run that reads no e2e spec is not measured. The six entries (Debrief 3, Dyno 3) were approved by the user on 2026-11-18. A run of the checks on a change that only touched an app's `eslint.config.js` marked no eslint project, so nothing would have caught `e2ePinnedClock({ ready: 'off' })`: `scripts/affected.mjs` and `./dev plan` now mark the eslint project for the lint wiring files (an app's or the ui's `eslint.config.*`, `eslint-suppressions.json`, `angular.json`, and the ui's `package.json`), and the ui's lint script has `--max-warnings 0`. The wiring test resolves the rule's severity (and survives an inline `off`) in the six real configs (ER-33). **Class: a new gate built as a separate script, or as our own parser of another tool's grammar, instead of on the tool's own mechanism and the existing baseline reader** (earlier: the hand-written baselines that C53, C115 and the allow lists replaced).
**Second review of the redesign (3dd841ed8): a new exception list was silent.** A new `apps/pitwall/app/eslint-suppressions.json` with count 5 gave C139 no finding, because the shared baseline reader treated a list absent at the merge base as "the first introduction" and returned nothing added. This is the second time the class appeared (the first: the six entries of `c139-allow.json` in round 1), so the fix is in the shared reader, on both hosts (`baselineGrowth` in `conformance/src/util/baseline.mjs`, `baseline::growth` in paddock-dev): **a list absent at the merge base is an empty base, so every entry is growth (ER-46).** It reaches every user (C121, C124, C125, C130, C53, C71, C104, C115, C129, C139); their tests that encoded "introduction adds nothing" now say the opposite (C71, C104, the reader's, the allow list's), and a reader test on each host pins it (red against the old reader: a Rust test failed, the JS reader tests failed). A branch that introduces a list now gets one unwaivable growth finding until the list is on the target branch, which is the intended meaning of "needs the user's approval". Second, a non-default file was invisible: `suppressionsLocation: "lint-exceptions.json"` in an angular.json, or `--suppressions-location` in a lint script. The wiring test now reads every lint command through the accessors of the files that declare them (package.json scripts, the lint target of angular.json, the contract paddock.ci.json, the workflows through a YAML parser) and fails on a non-default location or the flag that ignores unused suppressions, replacing the text grep; `apps/*/app/package.json` and the contracts mark the eslint project in `scripts/affected.mjs` and `./dev plan`. Third, `ng lint` (the ESLint API) is silent about an unused suppression, so each app's lint script now ends in the ESLint CLI over e2e (`ng lint && eslint e2e --max-warnings 0`), CI runs `npm run lint` (Dyno's contract called `npx ng lint`), and the wiring test requires both. Red then green: wiring 1 fail then 23 pass, affected 3 fail then 130 pass, the Rust reader test failed against the old reader.
**Third review (ccc9ad06f): a different ESLint config.** In Pitwall an `eslint.lax.cjs` with the rule off, `"eslintConfig": "eslint.lax.cjs"` in the lint target and `-c eslint.lax.cjs` in the script left the wiring test green (23 of 23) and `affected` silent. This is the third instance of one class (round 1: an app's own config override; round 2: a non-default suppressions file; round 3: another config), so the fix is not a fourth forbidden spelling. **The control now runs the real command:** for each of the six projects, `eslint/test/wiring.test.cjs` takes the lint command CI runs (the contract's `npm run lint`, which is the package.json script) and runs exactly that in the project folder, once against a planted spec with an unready read (it must fail with the rule's message) and once against a planted suppression that no longer occurs (it must fail with ESLint's unused-suppression error); the planted files are removed or restored in `finally`. Whatever config, flag, builder option, `configurations` entry or composite action the command picks up is covered, because the command itself is shown to go red. The reviewer's three Pitwall edits turn it red (1 failure, 28 others still green, then 29 green after the revert). Any `eslint*.js|cjs|mjs` file in an app or the ui folder now marks the eslint project in `scripts/affected.mjs` and `./dev plan` (red then green: 3 failures, then 133 pass), and the wiring test refuses `configurations` and `eslintConfig` in a lint target. Time added (this Mac, 6 projects concurrently, load about 10): 35 s for the whole wiring test file; per project unready read / unused suppression: Spotter 3.8 / 3.8 s, Pitcrew 4.2 / 4.3, Pitwall 5.3 / 4.8, Dyno 7.3 / 5.4, ui 10.2 / 6.5, Debrief 16.8 / 12.6; run one after another that is about 85 s, under the 2 minute line. **A check's list has to land on main while the check is still report-only** (a list created on a branch is all growth): written in the baseline reader's header on both hosts and in the gate register's header.
**Round-4 review: the control wrote into the real worktree (ER-45).** The real-command control planted `e2e/zz-planted-*.spec.ts` and edited `eslint-suppressions.json` in place with cleanup only in `finally`; a SIGINT mid-run left 9 stray files in `git status` (measured: 4 `zz-planted` specs and 3 new `eslint-suppressions.json` among them), and two concurrent runs (pre-push plus an agent's `npm test`) would corrupt each other's "original". The class (a check that writes into the real repository) now has one mechanism: `scripts/test-helpers/scratch-project.cjs` (`scratchProject(repo, 'apps/dyno/app')`), importable from the eslint and conformance tests. It copies the project outside the repository (without node_modules, dist, .angular, test-results, target, snapshots), symlinks node_modules, eslint/, tsconfig/ and the root package.json (an app also gets `ui`; the ui copy links `projects`; `src-tauri` is linked), runs the command in the copy, and removes it in `finally`, by a process exit, SIGINT, SIGTERM and SIGHUP handler that also kills what it started, and, for the one signal that cannot be handled (`node --test` ends an interrupted file that way), by a sweep of `paddock-scratch-<pid>-*` folders whose process is gone at the next call. The wiring file also asserts `git status --porcelain` is the same before and after. Red then green: the old control left 9 files after SIGINT; the new one, interrupted mid-run, leaves `git status` unchanged (the 4 copies it could not remove stay in the OS temp folder and the next run removed them: 5 before, 0 after). The control still passes 6 of 6; wall time for the wiring file is 34 s idle and 58 s under load (Debrief 25 to 48 s of it), the copy itself adds about 1 s per project. No other test in eslint/ or conformance/ writes into the real repository (every write goes to a mkdtemp folder or a copy of one).
**Open fix item: two Debrief WebKit timeouts.** In the 20-repeat run of the 25 changed Debrief specs on WebKit (20 repeats x 4 workers x WebKit, 3540 tests, load about 30), two tests failed in the same repeat, `view-areas.e2e.ts:76` ("a view open behind another shows a dot on its activity button") with "Test timeout of 30000ms exceeded", and `view-controls-stay.e2e.ts:10` with "Test timeout of 30000ms exceeded while setting up \"page\"". Logs: `test-results/view-areas.e2e.ts-view-hom-013cc--bar-is-for-a-view-in-front-webkit-repeat8/` and `test-results/view-controls-stay.e2e.ts--76b22-s-the-load-opens-the-dialog-webkit-repeat8/` (error-context.md and trace.zip, in the worktree that ran it; not kept). The cause is not confirmed (ER-28): the two specs alone passed 120 of 120 (6 tests x 20 repeats, 4 workers, WebKit) and a full rerun passed 3360 of 3360 with 180 skipped. Chromium: 3420 passed, 160 skipped, 0 failed. Next step: if it shows on a real runner, reproduce with a stress of those two specs under load and read the trace for the step that hangs.

**Open fix item: three live-tree comparison tests hang under load.** In `cargo test --test it check_` in tools/paddock-dev (2 build jobs, 2026-11-18, machine load about 30 and above from other agents and a train's CI), `check_c125::live_c125_tree_findings_equal_the_js_host`, `check_c129::live_c129_tree_findings_equal_the_js_host` and `check_c131::live_c131_tree_findings_equal_the_js_host` failed with "the Rust C125 over the live tree is hung: no progress for 120s after 11471 units" (C131: after 312 units); the whole filter took 1239 s and 1187 s in two runs. Alone at load 3 to 5 the same three passed together with the other two live-tree tests in 16.45 s. No limit was changed (ER-12). Probable cause, not confirmed (ER-28): the same quadratic walk over a large text that `fix/paddock-dev-load-flakes` fixed for C122 and C53 with `jsre::Positions`; the first measurement to take is the time per unit of each check over this tree at load 3 to 5, to see which grows with the file size.

## The start-up benchmark was red for starts a busy host had not slowed (Debrief, 2026-11-16, CI run 8175)

Run 8175 said "NOT MEASURED: 1 of 5 starts ran with host load <= 12 (14 discarded in 15 attempts, peak 1-minute load 49.4)". The
load average on the shared Mac counts OrbStack and build threads, and the gate threw away starts that were fine: under 14, 28
and 84 CPU-bound `yes` loops (with `dd`) Debrief's start moved by under 5% and its tree CPU time not at all. **Two plans did not
hold.** (1) Scaling wall time by a fixed Node reference workload: the reference ran 2.2 to 5.2 times slower under the same loops, so a
regression of two times would have passed. (2) "CPU time barely moves with load", from those `yes` loops: under real build load (load
97 to 177, 0% idle) the CPU time rose by up to 40% (530 to 720 ms against 515) and the wall time of a single start by up to 2.5 times,
so a tight CPU threshold (561 ms) failed a busy host. The coarse limit that a busy host needs (875 ms) would let a 70% regression through on a quiet host, so the user chose "tighter when quiet": a 600 ms limit when the median host CPU idle is 30% or more. The first proposed cutoff, 50%, would never have applied (no invocation of 38 reached a median idle of 50%: other agents are always working on the host), so a cutoff is chosen from the readings the benchmark really sees. **Rule:** measure a gate in the condition it must survive, with the real
neighbours (other agents' builds), not only a synthetic stress; thresholds come from that, and a quantity that is noisy under load is
a note, with a ceiling only a broken run reaches. The user's rule (2026-11-17): always measure, record host load and CPU idle, never
refuse for a busy host, fail only on a real regression. Results: apps/debrief/docs/performance.md, "Start-up benchmark on a busy
host". **Class: a proxy gate (load average) stood in for a measured effect (second instance: ER-12's raised timeouts without a
measured cause), and a synthetic stress stood in for the real neighbour (instance: this lesson's second plan).**
`events-grid.spec.ts` "holds the rows while not following, counts the new events, and reveals the newest on request" failed
twice in about six full runs (120052 against 120028), never in eight runs of the test alone. **Causes listed (ER-28), with what
each measurement showed:** (1) the leak detector: refuted, Debrief was report-only then and the failing run had no finding for it, and the
failure is the same with the detector's timer wrapper out of the picture (the 1 ms runs below); (2) a push moving the end between the
reveal and the read: partly confirmed. At `liveMs: 1` the test failed 3 of 3 (126124/126148, 124468/124492, 123508/123532: one row of 24 px
short, the same shape), at 25 ms 0 of 8 alone, so the rate follows the push rate; (3) a leaked mock-clock timer from an earlier test:
refuted for the 1 ms runs (a single test); not excluded for the full-run rate; (4) a render frame between reads: refuted, the
numbers stay put after another `flush` and `settle` (`top=126148 max=126172` at the assertion, after the flush and after the settle).
**Sequence measured (temporary logging, `liveMs: 1`):** one `liveRefresh('end')` for the reveal, `applyLive mode=end newTotal=5270`,
then the assertion reads `top` = the end of 5269 rows while `total` is 5270; events pushed after the reveal are held (`newEvents`
counts them), so nothing moves the top afterwards. **Fix (spec):** the test's backend runs its pushes on a `ManualClock` (`clock.advance`
makes the ticks), so no push can land in the reveal; 13 runs alone and 4 full Debrief runs were green. **Product cause, found and fixed in the same round (ER-44):** the reveal's refresh asks for several pages in one round (page 0, the
pages in view, the page of the old last row). The first answer triggers `applyLive` and the scroll to the end of its total; an event pushed
between two answers made a later page report a larger total, which `PagedRows` stored without scrolling, so the view stayed one row
(24 px) short of the newest event (a user-visible bug: "reveal newest" stopping one row above it). The manual-clock pumping did not
reproduce it because it never interleaved a push between two page answers; the deterministic test does that on purpose (the second page
read of the reveal is answered after a push) and failed with 119836 against 119860 before the fix. **Fix:** `PagedRows.arriveLive`
remembers the round and total of an arrival that scrolled to the end and, for a later answer of the same round with a larger total, calls
`onLive` again in end mode (bounded by the pages of the round, no loop). Class: **a test reads a moving value without holding the source still** (earlier: the axe theme read, Dyno's row-menu redraw).

**Rule (review of the first fix, same day):** a follow-up end arrival belongs to the reveal's own pages, not to the round. The first
version of the fix kept `endArrival` for the whole round; after a reveal with following off the grid holds new events, so no new round
starts, and pages fetched because the user scrolled later answered in the reveal's round: each larger total jumped the view back to the end
(scroll to 60000 ended at top=120028). `PagedRows` now records the pages `liveRefresh` asked for, follows only answers to those, clears the
follow-up when the last of them has arrived, and `endReveal()` (called by the grid for a scroll it did not write itself) ends it at the
user's first scroll. Specs: the forced-order reveal and "does not pull the view back to the end after the user scrolls away" (red on the
first fix at 120028 against under 70000). `flush` in `events-grid.spec.ts` no longer sleeps a fixed `SCROLL_IDLE_MS + 30`: it waits on the
store's `scrollIdlePending`. C71 had caught that helper (its sites were in the baseline); the baseline was shrunk by the three sites.

**Real browser (e2e, same day):** jsdom hid a second cause. `applyLive` wrote `scrollTop` before the spacer had grown to the new total; Chromium and
WebKit clamp such a write, and the scroll event that follows reports the clamped position, which the grid took for the user's scroll
(the reveal ended 21 rows short in Chromium, with or without a push between the pages). Fix: a live arrival writes the scroll after the render
(`setTop(..., afterRender)`, `afterNextRender`), the position signal is still set at once. Playwright e2e `live tail: reveal newest ends on the
newest row when events are pushed between the reveal pages` (new mock switch `mockPageStaggerMs` answers pages at different times, pinned
clock moves them and the 50 ms ticks): red in both engines without the deferred write, green 3 of 3 in Chromium and in WebKit with it.

2026-11-17, Debrief `helpers.spec.ts` leak (fixed, ER-28). Debrief runs the leak detector in fail mode, and the timeout spec of `settleUntil`
failed 7 of 300 runs (one process, the spec repeated) with "left a live setTimeout(0) started at helpers.ts:191" (`settle()`). Causes listed
before measuring: (1) `vi.waitFor` rejects at its timeout while an attempt is inside `settle()` waiting on its `setTimeout(0)`; (2) the test
ends between the first `await` and the timer; (3) fake timers left by another spec of the file; (4) the detector counting the previous test's
timer. (3) and (4) are out: the file installs no fake timers and the leak named this test's own call. (1) and (2) are the same race. Confirmed:
a spec that stretches every zero-delay timer to 20 ms and times out at 5 ms fails every time without the fix (the timer is pending when the
wait rejects) and passes with it; the repeated run went from 7 of 300 red to 0 of 300. Fix: `settleUntil` awaits its last attempt before it
returns or throws, so no timer of its own outlives it. No sleep and no longer timeout (ER-12).

2026-11-17, unit tests of live mock feeds. Only the Debrief events-grid live tail (run 8191) was a unit test asserting a value while a
feed kept changing it; the Dyno row menu under live updates was an e2e case (the e2e kit has `pauseLive` and `withLivePaused`). Common
practice for a feed on timers is a clock the test moves (`ManualClock` for the Debrief mock backends, `clock` option) or Vitest's fake
timers, never the page's real timers; a hold on top of a manual clock added nothing, so no helper was built. C136 (report-only) flags a
unit spec block that starts a ticking `MockBackend` or `synthetic` feed without one.
**WebKit and the ADR (same day):** at `7fa15ba95` the WebKit e2e failed 3 of 7 runs. Logs added in `setTop` (scheduled, written, dropped), `onScroll` (read,
written, pending, origin) and `applyLive` (ER-27) showed the sequence in a failing run: two `end` arrivals reached the end (read = max), then the
total grew once more (spacer 24 px taller) with no arrival: a page fetched outside the round answered with a larger total, `PagedRows` stored it and
nothing scrolled. That is a third shape of the same class (a total that grows without the view following), not the deferred write failing. Fix through
ADR 0072 (`onGrow`, one pending-write slot, `classifyScroll`, user take-over from input events, stored `pinned`); the e2e looked green 12 of 12 per engine at 69e230d15, but a 20-repeat run of the whole matrix with 4 workers (460 runs per engine) failed 4 to 5 times in WebKit and 3 in Chromium; see the next entry for what that found and the final counts.

**Review of 69e230d15, and the final measurements (2026-11-17).** The reviewer's probes found three real faults, each fixed with a failing test first:
(1) the deferred re-pin after the next render fought a user whose wheel scroll was applied after the render: removed; a wheel or key takes the view over only
when it moves **away** from the newest end (xterm's rule), re-pinning comes only from a position event (a scroll that is not ours, a key that lands there, the
release of the scrollbar, never while it is held); (2) `arriveLive` consumed the first answer of any page, so an unowned fill page could start the round and a
take-over did not stop a round that had not answered: the arrival now starts from an owned page, a take-over downgrades a pending `end` to `keep`, a failed first
owned page ends the hold; (3) the follow and hold rules were not in the reducer alone (`setTop` re-derived `pinned`, the holding effect and `applyGrowth` decided
themselves): the reducer now has `positioned{atNewest, byUser}`, `grew`, `released` and `followOn`, `setTop` is a pure writer, `liveMode` is gone. Re-measuring
the matrix at 20 repeats with 4 workers found three more browser behaviours, each seen in the grid log first: Chromium and WebKit reset or shift `scrollTop` with
no input while the viewport or the spacer changes size (a scroll event the grid took for the user: `classifyScroll` now returns `spurious` when the layout changed
since its last write, or it wrote within 300 ms, and no input came since; the grid writes its own position back); a key move to the end written before the render caught up with
the total was clamped (such a write now waits for the render too); a headless-WebKit wheel gesture is sometimes dropped (the e2e sends it again while the view has not
moved; that is a test-infrastructure miss, not a product behaviour). **Final counts, quoted from the runs:** the whole matrix plus the reveal case, 23 tests
x 20 repeats = 460 runs per engine, `--workers 4`: Chromium 460 of 460, WebKit 460 of 460; before the last two fixes the same run failed 3 (Chromium) and 4 to 5 (WebKit) times.
A WebKit scrollbar press sometimes misses the thumb (the overlay scrollbar is drawn under the pointer: the test hovers first); it is a test precondition, not measured by the grid.

**Second review of the same feature (2026-11-17).** Two more faults, both from the `spurious` classification added to cope with the browsers' own scroll adjustments:
(1) `spurious` reverted a real scrollbar drag: the input flag was set by the press but cleared by every grid write, and a drag sends only pointer moves, so
with newest first, following and not pinned each 250 ms shift write ended the gesture and the next scroll of the drag was written back (the reviewer measured drags
ending anywhere between 1,739 and 18,436 px; the new e2e fails on that code in both engines: red 1 of 2, green 12 of 12 on the fix). The input flag now holds for the
whole gesture (a write while the pointer is held does not clear it, and the held pointer counts as input), and `spurious` is narrowed to the two shapes seen (a far position
reset to 0; a shift by the size of the layout change, `layoutDelta`): any other position with no input stays the user's (find in page and assistive technology, also when the
total changes without a write in oldest-first keep mode: table row and e2e). (2) The 300 ms `SETTLE_MS` window had no recorded measurement (ER-12): it is removed; the layout key, the
layout delta and the gesture-scoped input flag decide, and no time constant remains. The e2e's `expectLeftNewest` now resends a wheel only when the grid's log shows no take-over
since the last send (at most twice), and fails at once when the grid took over and the view is nevertheless back on the newest end; the resends are attached to the test.

**Final counts after the second review (2026-11-17).** Matrix of 26 tests (both sort orders, the reveal case, the no-input scroll) x 20 repeats = 520 runs per engine, `--workers 4`:
on the idle machine (>= 60% idle at the start) Chromium 520 of 520 and WebKit 517 of 520 (before the resend tweak; the three: two dropped wheel gestures, one key move that did not
reach the grid); the last full run was made while other agents loaded the machine (load average 170, runs 60% slower): Chromium 519 of 520 and WebKit 511 of 520. Every WebKit
failure in these runs is of one kind: an input (a key, a wheel, a scrollbar press) that the page did not turn into a scroll within the poll's 5 s of real time ("the view left the
newest end"), or a top-row read taken while pages were still loading, not a view pulled back after a delivered gesture; the grid log of those runs shows no take-over, or a take-over
with no scroll. The drag-across-rounds row fails on the code of 576b47507 in both engines (red 1 of 2) and is green 12 of 12 on this code. Input delivery in headless WebKit under load
is the open measurement: it is not a claim of "460 of 460". The 300 ms window and its constant are gone.

**Deterministic ownership rows (2026-11-17, third round).** A real wheel, key or scrollbar press in headless WebKit is sometimes dropped by the browser (measured: 517 of 520 on the
idle machine, the reviewer's 259 of 260; the grid log shows the wheel received and the take-over logged, then no scroll event and no grid write), so the ownership claims cannot be
proved by real input alone. The common practice (TanStack Virtual's and the CDK's tests) is an untrusted event dispatched on the element plus a scroll position set by the test; the
ownership rows now do that and are 640 of 640 in Chromium and WebKit, and a small real-input smoke set keeps the real pipeline covered (WebKit 639 of 640, the failure a dropped wheel).
Making the rows deterministic found two things the real input had hidden: (1) the reveal request is handled when change detection runs, which can be after the user's wheel; the
late request pinned the view again (G10, unit spec first; closed, with the same race for Follow on and Resume (found in review), by one rule: requests and take-overs carry a sequence stamp taken when the user acts, a required argument so no effect takes one, and the reducer drops a request stamped before the last take-over, ADR 0072 amendment); (2) a dispatched key does not scroll natively and the grid handles keys itself, so the test presses
enough keys to take the focus out of the window and moves nothing. The classifier's second `spurious` rule also required no `layoutChanged`: in oldest-first keep mode the delta
grows without any write, so a no-input scroll (find in page, assistive technology) within the band was written back; it now needs the layout to be changing (the total or the viewport
changed and the frame that renders it has not passed, or the element's height differs from the last write's), table row first.

## Debrief: "resize while not pinned keeps the top row" was two rows off in about 1 in 75 WebKit runs: the browser's scroll anchoring (2026-11-17)

**Symptom.** The e2e row (oldest first) of `live-tail-follow.e2e.ts` failed 4, 6 and 3 of 300 WebKit runs, 0 of 340 in Chromium. The grid log showed its
own write of the top row, then a scroll event with no input, 59 px away (in this round's repeats: -132 and +164 px), classified `user` and kept.
**Causes listed (ER-28), with what each measurement showed:** (1) WebKit clamping a write against a stale `scrollHeight`: refuted, the reads
were far from the maximum (118632 against a maximum of about 121900) and in both directions; (2) a second ResizeObserver pass: refuted, no
second `Resize re-applied` line before the move; (3) the spacer height changing between write and paint: refuted, the shift equalled the change
of the row layer's height (`.layer`, bound to `viewportH`), not of the spacer (a probe that logged each scroll event's layer and spacer heights:
shift 132 = layer 278 - 146, spacer change unrelated); (4) `setViewportSize` itself: refuted by (5); (5) CSS scroll anchoring: confirmed. The
spacer is the scroller's only in-flow element, below the sticky row layer; when the layer's height changes on a resize, the browser moves
`scrollTop` by that change to keep the spacer still. A probe of 20 resizes per run, view not pinned, was red 11 of 40 runs with
`overflow-anchor: auto` and 0 of 80 with `none` (computed style checked in each run), the same build. A WKWebView probe (macOS 27.2.1, the
runtime Tauri uses) moved a scroller 1000 -> 1200 when an element above the anchor grew 200 px, and not with `overflow-anchor: none`: users
were exposed, not only the tests. Safari Technology Preview 241 lists "Added stable support for CSS scroll anchoring" (310113@main).
**Fix.** `.viewport { overflow-anchor: none }`, as the Angular CDK virtual scroll viewport does (`.cdk-virtual-scrollable`): the grid places
its rows and writes `scrollTop` itself. ADR 0072 decision 2 is unchanged. Regression test first: "the browser does not move the view when the
row layer changes height" grows the layer by 100 px and reads `scrollTop`; red in both engines (100 px), green after.
**Why the logs showed it only partly.** The `Scroll origin` line showed a no-input move, not its size against the layer change; WebKit's
console preview cut the line after five fields. **Class:** a browser default that moves the scroll position (clamping, bug 3 of ADR 0072;
anchoring here).

## A test kit that read the live environment saw other tests' changes (tests, 2026-11-16, ADR 0100)
Symptom: under the plain harness `env::hermetic_points_the_user_folders_and_tmp_into_the_scratch` failed 5 of 40 runs, as
"scratch folder: No such file or directory" or `Leftovers([".tmp…/"])`, and a test program started directly linked rustup's
cargo proxy (40 of 40 runs of the cargo-home test). First hypothesis: a slow file system; refuted by the paths in the failures,
which were inside another test's scratch `tmp`. Root cause: the plain harness runs a binary's tests on threads of one process,
and the kit read `TMPDIR`, `PATH` and `CARGO` live, while another thread's test had changed them through `EnvLock` (`hermetic`
points `TMPDIR` into its scratch and removes it at the end; process tests set `PATH` to stand-in toolchains), and a program
started directly has no `CARGO` at all. Contributing: two tests read `HOME` before taking the lock. Why the logs did not show
it: nothing said which temp folder a kit folder was made in. Fix: the kit captures its machine values once, under the lock,
before any test changes them (`paddock_testkit::ambient`); tests that need other values pass an `Ambient` to
`TestCommand::on`; the cargo comes from `rustc --print sysroot` when `CARGO` is unset; the tests read the environment only under
the lock. Measured after: 0 of 100 plain-harness runs failed. **Class: a process-wide value read live in a multi-threaded test
harness (the same shape as ADR 0103's leaked fake timer: shared mutable state across tests of one process).**

## Debrief's Explorer width jumped 920 to 934 px: a constant copied a number another module decides (layout, 2026-11-17)

Symptom: the Explorer pane changed width by 14 px (920 to 934) when the layout settled. An earlier 51 px placeholder had the
same cause.
**Cause.** The Explorer's width constant re-typed the layout plan's rule, and the placeholder re-typed the filter bar's height.
When the owner changed, or two reads disagreed, the copy did not follow.
**Fix, one mechanism.** A value that another module decides is read from that module, by a call or an exported constant. Rule 42
says so, and the pre-review checklist and the independent-review checks ask "does any number re-type a decision another module
owns?" (ER-22).
**Class: a copied value that drifts from its owner (earlier: the filter bar height placeholder; mechanism copies of rule 55 are the same shape).**

## paddock-ipc: a call whose connection closed before its caller looked it up waited for its whole timeout (CI run 8214, 2026-11-17)

**Symptom.** In ci.yml run 8214 (train 13, the crates job on Linux) paddock-plugin-host's
`faults::a_crashing_plugin_is_restarted_after_the_back_off_and_then_quarantined` ran until nextest stopped it at 60 s, with no
output, and passed in 0.7 s on its retry. It was the only such failure in the 78 crates jobs of the last 135 ci.yml runs (1.3 %).
**First hypothesis and what refuted it.** The brief named ETXTBSY (the "plugin-host ETXTBSY" of run 8174). Run 8174's failure was
another test (`a_program_changed_after_install...`, an ETXTBSY panic in under a second); a busy program file fails a start within
the 1.3 s bound of `paddock_env::text_busy::retry`, so it cannot hang a test for 60 s. Also listed and refuted: the plugin stuck in
`exit` or its socket held open by another process (the fixture's `crash` is `process::exit`, the host spawns with close-on-exec and
this binary starts no guardian); a lost wake-up in `FakeClock::wait` (its generation check orders the token's waker against the wait);
the memory watcher or the tree kill blocking (they wait on the real clock or a reaped child).
**Root cause.** `Peer::wait_event` installs a fresh wake-up token in the call's `Pending` entry, then waits on the peer's clock.
Since 381ca0d70 (2026-11-10, "a close is reported only once it has ended the calls"; in no tag) `mark_closed` takes the pending calls
out of the map under the lock and posts their end later, after the close is reported. A caller that looked its call up in that
window found nothing, so its new token was never cancelled; the close cancelled the old one. The caller then waited for the call's
timeout on the clock: for ever on the test's `FakeClock` (the plugin host runs its peers on the app's clock), and for the whole call
timeout in a real app, so a crashed plugin was noticed only when its call timed out. The crash test hits it because the plugin exits
as soon as it reads the call: the close races the caller's step from sending to waiting.
**Confirmation (ER-28).** With the window widened (a 20 ms pause after the send and a 50 ms pause between the drain and the post,
env-gated, not committed) the e2e test hung 6 of 6 runs on macOS; with the fix and the same widening it passed 20 of 20 on macOS and
60 of 60 in the Linux CI-image container. These are the numbers in 4cb546db5's message. One more run, made after that commit was
written and so not in its message: without the fix, the widened e2e test hung 10 of 10 in the Linux container (the plugin a zombie,
the guard's worker and timer threads parked on the fake clock). Natural rate before the fix: 0 of 1,900 runs in the Linux container (arm64, 4 CPUs, CPU-bound
neighbours) and 0 of 200 on macOS, 1 of 78 in CI.
**Fix.** A call no longer listed is not waited for on the clock: its end is already in the channel or is posted (or its sender
dropped) by the close right after, so the caller blocks on the channel. Regression test first, through three test seams (the caller
before and after its look-up, the closer between the drain and the post): red at its 30 s hang guard with one waiter left on the
fake clock, green after. Debrief's copy (`debrief-ipc`, rule 55) waits on the channel itself, so it does not have the window.
**Why the logs did not show it.** A hung test prints nothing; the end line of the connection (`pending=1`) was written, but nothing
said that a caller then waited on the clock. **Class:** a waiter registers its wake-up after the waker fired (a lost wake-up), here
created by moving a post out of the lock that orders it against the waiter's registration.
**Redesign (ADR 0106, same day).** The fourth connection-end race in `paddock-ipc` in nine days (runs 7761 and 8214, a
container run, a review finding): each call now ends through one completion slot that the caller and the closer share (one
completion, no lost wake-up, an end when the sender is dropped). It also closed a hole the patch above left: a close that
panicked after taking the calls out left a caller already waiting on the clock waiting for its whole timeout (red at
4cb546db5).

## Fix item: gallery data.spec:193 read the table's left edge while the columns still moved (2026-11-18, CI run 8215)
`table: loading and empty say no count, and the columns do not move when rows arrive` (ui/e2e/data.spec.ts:193) failed once on
Linux in ci.yml run 8215 (job 40623, reference apps shard 1/2): `box-loading` was at x 363 against 353 for the loaded table. It
passed in runs 8218 and 8225 on the same tree and 20 of 20 locally (Chromium, 4 workers). FLAKY in code train 13 reaches (pd-table);
recorded here and not blocking, by the coordinator's decision. Next: reproduce in the Linux CI container with a failing run first,
then wait for the layout to settle (two reads agree, ER-12) before the comparison. **Class: an e2e read before the layout settled
(the ready-read class; train 13's workbench palette, Dyno alarms, gallery menu, grid header, Pitwall tray and Manage-layouts rename).**

## The notices generator took a missing npm install for an empty one (2026-11-18, ER-33)

`bash scripts/notices.sh dyno --check` in a worktree set up with `npm ci --ignore-scripts -w conformance` said "out of date", and
a write run would have written a wrong file. `scripts/notices.sh` ran `npm ci` only when the root `node_modules` folder was missing,
and that recipe leaves one (only `yaml` and the conformance link). `npmPackages` then found no folder for any of Dyno's 76
production packages, warned `no licence file found` 76 times, rendered each as `[no text]` and dropped the 46 texts only npm
packages use: 288 distinct texts became 242 and every `[MIT-n]` label moved. Measured (Mac, cargo-about 0.9.2, train 15): with a
full root `npm ci` the output is byte-identical to the committed file and `--check` exits 0 for Dyno and Pitwall, so the OS was never
the cause; 1222 licence files of the user's cargo registry against a fresh one (0 differ), CRLF, the cargo-about version and the
targets were ruled out. It had cost false "stale" findings; no committed file ever carried the shape.
**Fix, one mechanism.** `npmPackages` throws when a production package the lock lists has no installed folder, an unparseable
package.json or another installed version (only a package npm marks optional may be absent: a warning, and it is left out of the
render; an installed package with no licence file stays a warning). `paddock-notices` exits 6 (not measured, which `./dev gen check`
reads as "could not look") and writes nothing. `--provision` (what `scripts/notices.sh` passes, now a 12-line wrapper) looks after
the tools in the CLI: with `--check` it installs nothing (no `npm ci`, no cargo-about install; the version probe runs with
`RUSTUP_AUTO_INSTALL=0`, ER-45) and exits 6 with the cause and the next step; a write run installs cargo-about and runs
`npm ci --ignore-scripts`. A caller of `--check` must therefore install the npm packages first (debrief.yml's licences job did not
and got the step added; the generator registry declares the install in `requires`).
Class: a generator or check that treats a missing input as an empty input; compare the input with what declares it (here the
lock) and stop when they differ.
**Recurring: input-precondition-not-verified** (ER-33 cases on Dyno 1.1.0, the 2026-11-17 Debrief dock spec, `every()` over nothing in ER-12).

## An abandoned kept-clone phase let its git outlive the step (2026-11-18)
`host_steps::kept_clone_the_create_phase_is_bounded_by_its_own_limit` failed once in 5.9 s and passed on its retry (5.5 s) in a full
nextest run at load 10 to 25: the reaper found a process "below a child" still running after the Rust step ended. Causes listed, with
what ruled each out: (1) the product ends only the git's group and not the tree: refuted by `paddock_proc::kill_tree` (SIGKILL of
the group, then each process by identity) and its test of a grandchild; (2) the reaper reads the table before the kill is reaped:
refuted for the git, whose own wait is reaped by the run before it returns, and the reaper skips zombies; (3) the phase is abandoned
at its bound while the git's kill is still in flight, and the step ends with the git running: confirmed (below).
The git ends itself at the phase's limit (1 s from its start); the phase is abandoned at limit + 1 s from the clock mark (the hanging
git's first line), so ending the git's tree must take less than a second. **Where the time goes** (temporary probes, not committed;
`host_steps::` at 16 threads, 6 iterations, load 17 to 26, 59 hung gits): the timer fired on time (at most 11 ms late); `kill_tree`
took up to 1.79 s (it reads the whole process table, with a start-time look per process, before it signals anything); the run
returned after at most 1.72 s of a 1 s limit. At that load the phase was abandoned while its git still ran in 40 of 59 hung gits (the
step said so: "ended 1 program(s) of the abandoned phase"), and the parity tests failed on the extra line, so the failure is common at
load 26 and rare at load 10. The earlier single-test loops at load 28 never reached it (one test at a time reads a table that is not
under 16 threads of its own).
Regression tests: `a_phase_abandoned_at_its_bound_leaves_no_program_of_its_own_running` (kept clone) and
`a_hung_git_of_an_abandoned_phase_is_ended_with_the_programs_below_it` (stable workspace), both red without the fix (the program below
the git was still running when the phase returned). **Fix:** `Held` (in `ci_host/phase.rs`) is owned by `bounded`, `bounded_hung` and
`bounded_marked`, handed to the phase's closure, and ended on `Phase::Timeout`: a captured `ToolCall` is `held_by` it (fed by
`paddock_proc::run_bounded_noting`, which tells the caller the program's identity at its start, `None` when its start time is
unreadable: counted and reported, never ended by guess), and `Held::end_all` ends every program still running by identity, once per
running program (the first version read the table twice per program: 6.7 s for three programs at that load), and waits until they
are gone. A program that starts after that is ended at its start. The step logs how many it ended and how long it took. The phase's
limits are unchanged. **`ENDED_WITHIN` (10 s, ER-12):** the deadline of the wait after the signals, not an expected time: measured
`end_all` at most 1.9 s (59 calls, one program each, load 17 to 26), all of it the table read; a process that outlasts 10 s is stuck
in the kernel and is reported by name, not waited for. The stand-in's `pid_file` now ends in a newline (`read_pid_file` waits for a
complete line and never completed on it: both new tests hung 40 s before that fix; test in `paddock-testkit`'s stand_in).
**Class: work a step abandons keeps running past the step** (earlier: the abandoned checkout phase that set the next phase's flag,
2026-11-15, above; found both times by ADR 0103's reaper and the parity tests under load). Open, not done here: `kill_tree` reads the
whole process table before it signals; signalling the group first and reading the table for escapees would cut the 1.8 s but changes
what a tree kill can find (a child whose parent was killed is no longer below it), so it needs its own design.

## Fix items from the bulk-API inventory: four possible bugs read from code (2026-11-18, ADR 0108)
The inventory for ADR 0108 read four defects from code. None is reproduced yet; each fix starts with a failing test (ER-11).
- **Pitcrew `job-outcomes.json` loses outcomes when runners refresh together.** `runner_activity`
  (`apps/pitcrew/app/src-tauri/src/commands.rs`, an async command on the blocking pool) calls `gitea::outcomes`
  (`apps/pitcrew/app/src-tauri/src/gitea.rs`), which loads the shared cache file, adds its runner's lookups and saves the whole
  file. The dashboard asks for every runner at once (`dashboard.store.ts`, `Promise.all`), so the last save wins and the other
  runners' new outcomes are looked up again on the next refresh. Fix with ADR 0108 WP-9 (one outcomes pass for all runners in
  one command), or a lock around load-modify-save. Test: two concurrent `outcomes` calls with disjoint new jobs keep both.
- **Spotter avatar writes share one temporary name.** `write_atomic` (`apps/spotter/crates/spotter-engine/src/avatar.rs`)
  writes `path.with_extension("tmp")`, so `<key>.img` and `<key>.json` both use `<key>.tmp`. Two `watch_avatar` calls (async
  commands) storing the same key at once can rename one's bytes into the other's file. Fix: a unique temporary name per write
  (the full file name plus `.tmp` and a random or process-unique suffix). Test: two concurrent stores of one key leave a
  readable image and meta.
- **Dyno's two smartctl readers are not registered.** The local `SmartctlWear::read`
  (`apps/dyno/crates/dyno-platform/src/hardware.rs`) and the helper's `smart_reader.rs` each run `smartctl` scan plus one run
  per drive; `docs/known-copies.toml` lists neither (rule 55). Fix with ADR 0108 WP-2 (DY-4: one shared reader, bounded
  parallel), or register the pair first with a delete-by tag.
- **`RepoGit::run` in paddock-dev starts git with no timeout.** `tools/paddock-dev/src/pr/mod.rs` runs
  `git_env::git()...output()`, so a hung git hangs `./dev pr` for ever. Fix: run it through the bounded runner
  (`paddock_proc::run_bounded`) with a limit, as the other git readers do; with ADR 0108 WP-11 (TD-10). Test: a stand-in git
  that never exits ends at the limit with an error naming the command.
Class (the first two): per-item calls (ADR 0108) bring their own races when they run in parallel against one shared file; the bulk form (one
pass, one write) removes the race with the calls.

## Fix item: job-isolation's orphan-days test failed once in the push gate (2026-11-18)
`disk: kept folders no job used for PADDOCK_CI_ORPHAN_DAYS ... go when their slot is idle; used ones stay`
(conformance/test/job-isolation.test.mjs:357, "an old-layout folder nobody took over: gone") failed once in the pre-push row
`conformance-tests` of `docs/adr-bulk-apis` (machine load 22 to 27, the row at concurrency 4 beside the other rows), and passed in
two runs right after on the same tree (`npm test` in conformance, then `./dev ci run conformance tests` at concurrency 4). The
change being pushed was docs only and does not reach `job-isolation.sh` or its test, so the push went ahead (ER-12: a FLAKY test
outside the change's plan is recorded, not blocking). Causes to rule out, with the observation that rules each out: (1) `release`
returns before the orphan sweep of unslotted folders has finished (rule out: the sweep runs inside `release`'s own process and
`release` waits on it); (2) the unslotted folder is swept only under a lock another concurrent test file can hold (rule out: the
lock path is under the test's own `host()` root); (3) the 20-day time stamp is renewed by something before the sweep (rule out: the
folder's mtime just before `release`). Next: reproduce under load with a failing run first (ER-28), then fix the cause.

## paddock-assistant: "Stop ends a slow Pitwall within 2 s" timed the turn's save, not Stop (CI run 8241, Windows, 2026-11-18)
**Symptom.** `pitwall::stop_ends_a_slow_pitwall_within_a_read_slice_in_every_phase` failed once on main's Windows crate job
(run 8241, job 41141; 2.8 s against its 2 s limit) and passed on its retry (FLAKY). It measured from Stop to the turn's end event.
**Causes listed (ER-28), with what each measurement showed** (probe on the real Windows runner, branch
`wip/assistant-stop-windows-probe`, run 8264: 40 turns x 3 conditions x 2 tries = 240, split at the moment the provider's chat
returned): (1) the cancel acting late (read slice, socket timeout, close): refuted, Stop to the generation's end was at most 65 ms
in every condition (idle, every core busy, four fsync writers); (2) the save before the end event (`ConversationStore::append`,
an atomic write with fsync): load-sensitive, median 16 ms idle and 75 ms with the fsync writers, at most 349 ms; in the failing run
a test that runs a real cargo build, pack and sign (`cargo-paddock-plugin::it flow`) ended next to it; (3) a connect retry (Windows
reports a refused loopback connect after about 2 s): refuted, nothing connects after Stop on this path (code read:
`PitwallProvider::chat`, `loopback::send_via`). The 2.8 s was not reproduced in isolation (0 of 240); a held save reproduces the
failure deterministically (the old assertion with the save taking 2.1 s: red, Stop itself 41 ms).
**Root cause.** The test asserted a wall-clock limit (rule 40, C30 flagged it) over an interval that included the disk.
**Fix (test).** The world's store and provider are wrapped (`HeldSaves`, `Watched`): the test holds the save, stops, waits for
the generation to end (the testkit's hang guard only), checks that no end event came before the save, then lets the save go. No wall-clock
assertion; the read slice's promptness stays with `paddock_pitwall`'s own `cancel_acts_while_the_server_is_silent`. The sibling
`stop_takes_effect_within_100_ms_and_keeps_what_was_said` (turns.rs, the same class, the other C30 finding in the crate) now asserts
that the blocked generation saw the stop, without its 100 ms limit. Positive control: with the provider's cancel not passed on,
the new test fails at its hang guard ("the generation never ended after Stop"). Stress: 300 of 300 (macOS, load 30).
**Why the logs did not show it.** The test printed only the total; the split needed the probe. **Class: a test asserts a wall-clock
limit** (rule 40; earlier: Debrief 1.1.1's three cancel tests, 2026-10-25, above).

## Debrief: two live-tail e2e timed out in WebKit because every live tick costs the page about a second (CI run 8243, 2026-11-18)
**Symptom.** `live-tail.e2e.ts:207` (the tail status panel and Settings ▸ Live tail) and `:247` (rolling files) failed both tries in
WebKit on main (debrief.yml run 8243, shard 3/4): the Settings form not visible after 5 s ("Loading settings…" in the snapshot), an
axe scan cut by the 60 s test timeout, a 60 s timeout, and `data-dock-planned` missing after 5 s. In the same job
`main-layout.e2e.ts:113` and in shard 4 `windowing.e2e.ts:93` were FLAKY, the first on the same `data-dock-planned` wait.
**Evidence.** The traces: every step slow while live tail ran (a click 1 to 3 s, `page.clock.runFor(2500)` 34 s); the green
main run 8229 already took 30.3 s and 24.5 s for these two tests (of 60 s), and its shard ran in 15.2 min against 26.9 min in 8243
(the runner 1.8 times slower). In the CI image (4 CPUs, WebKit, 2 workers) the two took 32 to 37 s; Chromium 5 to 6 s; macOS WebKit 7 s.
**Causes listed (ER-28), with what each measurement showed** (CI image, WebKit): (1) the mock live tail's ticks (every 250 ms)
saturate the page: confirmed, 3 to 18 frames in 3 s with ticks against 184 with live tail on and no ticks; JS in timer callbacks
was 12 % of the time, so most of it is the page's own update and rendering after each tick; (2) the pinned page clock (new between
the green and the red run): refuted, the page is saturated with and without it, and the tests were already at 30 s before it;
(3) CSS animations (two infinite pulses while live): refuted, pausing them changed nothing, and with no ticks the page ran 184 frames
with them; (4) forced synchronous layout: refuted, 11 k `scrollTop`/`scrollLeft` reads cost 9 ms in 5 s; (5) Intl formatting:
refuted, 2 ms; (6) the mock's settings load stuck: refuted, it loads within 1 to 2.3 s on an idle page; (7) the app load's dock
planning (`data-dock-planned`, a 5 s wait after the status bar): load-dependent, not stuck (no settle retries ran out): 0.05 to
1.9 s at 1 worker, 3.9 to 6.5 s at 4 workers (8 loads each), 3.8 to 5.2 s in run 8243, where it failed twice at 5 s.
**Fix (specs).** The status test opens a live tail whose first tick is two minutes away (`QUIET_LIVE`): it checks files, status and
set_live, not new lines (the options go to set_live only while live tail is on, so turning it off was no answer). The rolling-files
test ticks every 500 ms (5 ticks in its 2.5 s, not 10) and turns live tail off (`liveOff`) once the two rotations are in. Holding the
page clock does not work: axe and the live toggle wait on page timers (tried: both tests hung). The app load (`openApp`,
`openAppWith`) now gives its waits one budget, `APP_LOAD_TIMEOUT` (15 s, the status bar's already), each wait never less than the
5 s it had; the measurement is recorded next to the constant (ER-12). `expectDockPlanned` takes an optional `timeout`.
**Counts** (CI image, 4 CPUs, WebKit, `--workers=4 --repeat-each=20`, the two tests, 40 runs each way): before 29 of 40 failed
(9 at `data-dock-planned`, the others at the Settings form, the members count, an axe scan or a 60 s timeout); after 40 of 40 passed (median 30.7 s, at most 48.5 s with
four workers on four CPUs). macOS, both engines: green before and after (not the failing environment).
**Open (not done here).** Whether a live tick is this costly in the desktop app's WebKitGTK on Linux (GPU compositing, not the
headless software renderer) is not measured; the per-tick work (what re-renders) is a product question for Debrief's live tail.
**Class: a test runs a moving source it does not need while it reads** (earlier: the events-grid fix item, 2026-11-17, and the
live-tail toast clicks, 2026-11-12, above).

## Retiring the JavaScript twins of 12 checks: an oracle test cannot outlive the oracle (pair P3, 2026-11-19)

Every Rust check test that compared with `conformance/src/checks/C*.mjs` ran the live JS host, so deleting the modules would have
deleted the proof with them. Order that worked: (1) give each comparison a case name and record the JS answer through the one bless of
`golden.rs` (`tests/it/recorded.rs`, files in `tests/fixtures/check/recorded`), (2) harvest every input the 12 JS test files gave their
functions and `runChecks` (a loader hook wrapped them; 310 cases in `tests/fixtures/check/units`) and record the JS answer for each as
a one-file tree, (3) only then delete. Harvesting found nothing the Rust host answered differently except wording (a JSON parser's
error text, the regenerate command, "check broken" against "not measured" for a run that looks at nothing). Three things a recorded
answer must not hold: a run's timestamp (`at`), a commit in a message (`merge base 8a41...`) and a stale disk name that C125 would then
find in the recording itself. A whole-tree answer is not recorded at all (the first version was a ceiling per check and file, and it failed for an unrelated new shell script, review P1-1): the live tree is held only to what holds whatever it contains (it ran, its control passed, it looked at something, no error), and the comparison with the JS answers is made on a frozen copy of files (`tests/fixtures/check/real-tree.json`).
Also: `maskRust` and 14 other imports lived in the deleted C39 module; check what else imports a module before deleting it. The trigger
needed no new rule (the conformance job is in every plan), but a test now says so for every input these checks read.
**Class: a retired side takes its trigger, its helper exports or its oracle with it** (earlier: the P1 planner retirement, 2026-11-18, where
`CONTRACT_INPUT` had to be added for the tests the script's own tests had covered).

## Fix item: drop the `golden::` nextest waiver once the real legs are measured (2026-11-19)

The `golden::` waiver in `tools/paddock-dev/.config/nextest.toml` (4 x 60 s) was made for the node runs of `scripts/affected.mjs`, which are
gone since the planner retirement (2026-11-18). On the Mac the 20 golden tests now take 11 s in all, but ER-9 and ER-12 do not let one Mac
decide it. **To do:** read the `golden::` test durations from the next train CI run (the Windows and Mac legs), and if every one is inside the
60 s default, delete the override and the `golden::` entry of the default profile's override. Until then the old budget stays, with its old
cause noted in the file.

Measured 2026-11-19 (the conformance step's cost of compiling paddock-dev's tests): the step `cargo nextest run --manifest-path
tools/paddock-dev/Cargo.toml --profile ci --no-tests=fail -E 'test(/^contracts::/)'` in the local CI image (arm64 build of
paddock-ci, `tools/linux-container.sh --ci-image`, 4 CPUs, 2 jobs, a new empty build volume, host load 27): cold 71 s, warm 1 s (the 12
tests run in 1.2 s). Under the limits set for the choice (30 s warm, 3 min cold), so the step stays a nextest step. Not measured: a
real amd64 CI runner; read the step's timing from the next train run and revisit if the cold time passes 3 min.

## Fix item: sccache with `SCCACHE_BASEDIRS` once a release ships it (2026-11-19)

sccache 0.19.0 (2026-10-24, the pin in `tools/paddock-dev/src/ci_setup_rust.rs`) keys every Rust compile on the checkout path
(`CARGO_MANIFEST_DIR`, the working folder), so the workspace's own crates never hit across worktrees and 18% of third-party crates
(those with `OUT_DIR`) miss too (docs/research/2026-11-19-sccache.md). The fix, PRs #2918 and #3022 (`SCCACHE_BASEDIRS` for rustc and
`SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS`), was merged on 2026-11-02 and is in no release yet. **To do (user decision 2026-11-19, WP-6):**
when a release contains both, bump `SCCACHE_VERSION` and the four checksums, start the agents' server with
`SCCACHE_BASEDIRS=<worktree root>` and `SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS=CARGO_MANIFEST_DIR,CARGO_MANIFEST_PATH`
(`local_sccache.rs`), and measure workspace-crate hits across worktrees with incremental off in the push gates. Check
<https://github.com/mozilla/sccache/releases> at each train.

## A slow-to-start stand-in git met the phase limit: the mark now bounds every call of a hung-phase test (2026-11-19)
`ci_host::kept_clone::tests::a_phase_abandoned_at_its_bound_writes_nothing_into_the_next_phase` failed once at a 1-minute load of
about 31 (integrator-train16, m2-nextest.log): the stand-in git recorded no call, because the git's own 1 s limit, counted from its
spawn, ended it before it ran. Fourth sighting of "work before the hang point of a hung-phase test meets its limit under load"
(fe1bd861d, e0fdd0286, 2026-11-15 above). The failing line (integrator-train16 `m2-nextest.log`, line 463, after `FAIL [2.040s]`): `assertion left == right failed: the abandoned phase started no git after it was abandoned; left: []; right: ["-c core.hooksPath=.../bin/no-hooks fetch first"]`, at 2.040 s: the 1 s limit plus the 1 s bound, with the stand-in's one call never recorded. Causes listed: (1) the test's own setup calls: none, the first call is the hang; (2) the
phase bound (limit + 1 s from phase start, as no mark was set in that unit test): ruled out as the first cause, the git is ended
by its own limit first; (3) the git's limit counts from spawn and the stand-in's start-up under load exceeds it: confirmed by a
deterministic stand-in that sleeps 1.5 s (past the 1 s limit) before it writes its mark: red on the old code ("did not finish within
20 s", the git "timed out after 1 s", no mark), green on the new. The 2026-11-15 fix had moved the phase's limit to the mark but
left a git command's own limit on its spawn and said so (ADR 0103); with `Held::end_all` it could be closed. The review of the fix found a fifth test of the class, `a_phase_abandoned_at_its_bound_leaves_no_program_of_its_own_running` (no mark; a 2.5 s start delay turned it red); it is now on the mark (`hang_flow`) with a 2.5 s slow-start control (red with the mark taken out, 42 s). **Fix (the class):**
with a clock mark a git in a phase has the general limit and the phase's bound, counted from the mark, ends it; the unit test, the new
test and `stable_workspace`'s hung-git test (which had the same shape, its `run_with` now takes an optional `ClockMark`; red before:
no pid file after 40 s) use the one mechanism, `phase::bounded_marked`; the parity normaliser treats `signal 9` like `timed out`.
**Measured:** natural rate on the old code 0 of 200 runs (28 processes x 1 thread, 40 CPU burners, load 33), so the injected delay is
the proof, as the failure is rare; the heavy run was stopped at the coordinator's request (ER-24). Capped runs after the fix (coordinator's cap: 4 processes x 1 thread, no burners,
ambient load 35 to 40 from other agents): 200 runs of the 4 kept_clone unit tests plus stable_workspace's hung-git test, 1,000 test
executions, 0 failed. **The class is now checked, not reviewed for (ER-21):** `phase::tests::no_source_file_times_a_phase_test_from_its_start_without_a_clock_mark_or_a_reason` fails on any test in a file that uses `ci_host::phase` that calls `.phase(`, `bounded*` or `run_with(` without a `ClockMark` (or `hang_flow`/`hang_env`) or a `// conformance: no-clock-mark - <reason>` line (two exemptions, both fakes with no program); its positive control is `the_audit_of_unmarked_phase_tests_sees_one_and_accepts_a_mark_or_a_reason`. The 20 s general limit is one constant, `phase::HUNG_TEST_GENERAL_LIMIT`. **Rule:** a timed hung-phase test counts every limit it asserts from the stand-in's mark, setup calls included, and proves it
with a stand-in that is slow before its hang. **Class: work before the hang point of a hung-phase test meeting its limit under load
(fourth sighting; ADR 0103, second amendment).**

## Fix item: `./dev ci dispatch --trial --onto` and `--json` (2026-11-18, Windows slowdown trials 8251 to 8257)
- **`--onto` with a branch pushed after the trial clone was made** ("trial: git rev-parse failed: fatal: Needed a single revision").
  Already fixed on train 14 in ae662f1e9 (`trial::prepare` fetches an `origin/<branch>` target; test
  `onto_a_branch_that_is_neither_main_nor_a_train_fetches_it`); the failure came from a `./dev` built from main's tree, which lacks
  it. Still open: `--onto <sha>` of a commit no fetched ref holds fails with the same bare git message. Next: name the ref to fetch, or
  say "fetch a branch that holds it" in the error.
- **`dispatch --json` returns no run id** (`{"ok":true,"dispatched":true,"waitedMs":535}`): Gitea's dispatch endpoint answers with no
  body, so a script cannot tell its run from another agent's. A script that took the newest run took another agent's ci.yml trial
  (8256) as its own. Next: read the run list just before and after the dispatch (`client.rs` `runs_page`), return the new run whose
  `path` is `<workflow>@refs/heads/<ref>` and whose head is the dispatched commit, as `runId`; the dispatch tests' `Script` fake
  answers both lists. More than an hour with the fake's ordering, so not done in that series.
**Class: a tool's answer that a caller has to guess around (ER-27).**

## Fix item: the notices generator says STALE, not NOT MEASURED, in a worktree without the root `npm ci` (2026-11-18)
`./dev merge check HEAD` on perf/git-heavy-tests-2 (the merge of fix/lettre-0.11.24) reported `notices-debrief`, `notices-dyno` and
`notices-pitwall` STALE. The worktree had only conformance's npm packages (`./dev worktree add` installs those), so
`scripts/notices.sh` found no licence texts for the npm production packages: a regenerated Dyno file had 242 distinct licence texts
against the committed 288. After a root `npm ci --ignore-scripts` all three checks were current. Next: the generator's check (and
`scripts/notices.sh --check`) reports NOT MEASURED, naming `npm ci` as the next step, when `node_modules` lacks a package the
lockfile lists, instead of comparing an incomplete file. **Class: a check that compares output its missing input made (not
measured read as a finding; ADR 0089).**

## One test per fixture case, not a loop of cases inside one test (2026-11-19, train 14 run 8271)
`merge_check::the_remerge_subject_is_read_in_any_case_and_in_the_train_slash_spelling` built four fixture repositories and ran four
merge checks in one test, and `generated_files_are_skipped_by_every_detector` five. On the Windows runner under the suite's 8 test
threads they took 44 to 64 s against nextest's 60 s slow-timeout (ci.yml 8271 timed out on the first try; windows-host-probe 8277 on
train 14 and 8280 with the batched git reader: still 44.4 s FLAKY and 49.3 s). The batched reader did not move them: 116 of the remerge
test's 188 git starts were its own fixture. Split into one test per case with the same assertions (perf/merge-check-batched-reads
381137e33), the cases took 12.0 to 19.2 s each and nothing in merge_check went over 27.3 s (8281). **Rule:** a test that repeats an
expensive fixture for several inputs is one test per input (a shared helper, one `#[test]` each), so a test's time is one case's and
nextest spreads the cases; never raise the timeout for it (ER-12). **Class: one per-item cost summed into one bound** (the same class
as ADR 0108's one git start per item, here inside a test).

## A fixed total run budget cuts started rows that are healthy (2026-11-19, feat/gate-budget-per-workspace)

The push gate's 15-minute total ended rows that had started: 87 steps in five days, median 33 s of run, because earlier rows had used
the total (docs/research/2026-11-19-gate-hang-detection.md). A cold build costs minutes, a warm one seconds, and a total over all rows
scales with the workspace count. Do not replace one fixed number by another: the total now only stops new rows from starting, a
started row has its own generous cap (60 min) with the process list and stacks written before the kill, and a stall judgement on the
row's own progress follows. Recurring: a wall-clock bound judges liveness (ADR 0031's class; CI run 7096, the 2026-11-12 slot-acquire
wait, ER-12).

## A total over the rows of one push is the same defect as the 15-minute budget, with a new number (2026-11-21, fix/push-gate-queue-stall)

The 2026-11-19 fix kept a total run budget "only to stop new rows" and made the queue allowance a total over the push; on 2026-11-21
three pushes were refused with 5 to 15 rows "not measured" and no row over its cap. Time a step queued while a sibling row of its own push
held the heavy slot counted as run time, so one `clippy-windows` run (859 s run, 1,534 s queued) spent the 15 minutes; the allowance then
ran out over 15 rows. **Rule:** a row's bound is its own, on its own run time, from when it starts; a wait is bounded by the progress
of what it waits for, not by its length, and never by a total shared with other rows (ADR 0102, amendment 2026-11-21; ER-12: the number
is the longest measured gap, recorded in docs/benchmarks.md). Recurring: a wall-clock total judges liveness (2026-11-19 lesson above;
ADR 0031's class; CI run 7096; the 2026-11-12 slot-acquire wait).

## A FLAKY test blocks only when the change touches its feature (train 14, runs 8297 and 8300, 2026-11-19)

Debrief train 14 was held by rare WebKit flakes (1 in 145 runs) in the accessibility check and the home dashboard. The train changed
other Debrief source, so the plan reached both tests through the app package, but it touched neither feature. **Rule:** a FLAKY test
blocks a landing only when the change touches the test itself or the source it exercises (its feature or module: the files it drives,
not just any file in the same app package or crate); every other FLAKY is recorded with its log as a fix item for the next train or batch
(ER-12, user, 2026-11-19; rule 50 (k) and the train sequence (4) in `docs/rules.md`). **Open:** `./dev ci triage --members` still blames a
flaky failure on every member whose plan reaches its project (`tools/paddock-dev/src/queue/blame.rs:34-50`); that is a separate code change.

## Three gate-tool defects: an empty selection that passed, a wrapper that broke every Windows C compile, a build step that invalidated its own check (2026-11-19)

- `./dev check --pre-push --only "doctest crates"` matched no row (the selector is a row's first word) and printed "0 passed, safe to push". A selection that keeps no row is now a usage error naming the selector and listing the row names (ER-33). `gen check --only` and `check run --only` already refused unknown ids; conformance's `--only` too.
- `RUSTC_WRAPPER=<sccache>` (from `./dev sccache env`) made cc-rs wrap `clang-cl`, and sccache 0.19 cannot probe it, so every `cargo xwin` lint of ring failed (seen with `./dev heavy -- cargo xwin clippy -p paddock-net`). cc-rs 1.8 to 1.11 has no per-target switch and cargo gives build scripts `RUSTC_WRAPPER` whatever sets it. The fix is one place, common practice: the variable names a shim called `sccache` (so native C stays cached) that runs `clang-cl`, `cl` and `--target=...-windows-msvc` compilers directly and everything else through the real sccache. A first version used a differently named wrapper and lost all C caching; review found it. Verified for real with the same command, which passed; the lockfile range of cc is tested.
- `ts-dyno-shell` warned that its build step "does not build what it runs". Cause (measured, not guessed): `paddock-build` creates the sidecar placeholders during the build script's run and lists them in `rerun-if-changed`, so cargo saw them as newer than the run and rebuilt `dyno-app` once on the next call. Placeholders now get the oldest mtime (best effort, with a `cargo:warning` when it fails); the registry entry was right. A tool that copies a real sidecar over a placeholder with its old time (`cp -p`, `tar` x) will not make cargo rerun the build script: touch the file. The warning also names the first crates that compiled.

Recurring: a check or run that cannot see its subject reads as a pass (ER-33; also lessons of 2026-11-17 on C137 and `expectIdle`).

## Debrief: four WebKit e2e tests failed once each in debrief.yml run 8297 (train 14, 2026-11-19)
Each failed on its first try and passed on its retry; none had failed in the 281 earlier Debrief runs of 30 days (`./dev ci flakes`).
Flows read from the failing attempts' traces and screencasts (playwright-report-3 and -4 of run 8297).
- **narrow-window.e2e.ts:94, Ctrl+B at 900 px: the Explorer opened and closed again (a product race).** The trace shows one
  `User view.toggleSidebar via shortcut`, the grid resized twice within 600 ms (opened, then closed) and no second toggle. Causes listed:
  (1) the key was lost: refuted, the activity line and the first resize; (2) the start-up decision of train 14 (`decideAtStart`) closed it:
  refuted, it runs once after the first data and its effect is destroyed; (3) a key repeat toggled twice: refuted, one activity line;
  (4) a re-plan that was due from the service's own close ran after Ctrl+B set the open flag and before the render drew the Explorer, and
  the verdict added the Explorer's preferred width (300 px) to a dock that had not given it up: confirmed by a test that is red on the old
  code. The plan saw 1100 px for 800, said "keep", `evaluate` took that as "opened by hand while it fits" (`keptByUser` false), and the
  next re-plan closed it. The same error happened when dockview had not yet followed its container (its last size plus the drawn width).
  **Fix:** the verdict is asked with the room the Explorer takes now (`drawnWidth`, 0 before it is drawn) and the dock's container as laid
  out now, a sum that is the same before and after the render; `NarrowWindow` logs each decision (`ui.layout`). Not caused by train 14:
  the inference in `evaluate` and the 300 px fallback are on main (84b22df4e); the window is the 150 ms re-plan debounce after the close.
- **jobs.e2e.ts:62, the toast's View: the toast had timed out.** "Explanation ready" was posted when the explain job ended (2.4 s, before
  the export dialog had closed); the test then spent about 6.5 s on the export, the Jobs pane and its axe check, saw the toast, ran a
  second axe check, and the toast left 8 s after it came (TOAST_MS, as designed; VS Code also times out info toasts and holds them under
  the pointer). Refuted: the export result replaced it (the export still ran), the stack dropped it (two toasts). **Fix (spec):**
  `mockJobsHold=ai` holds the answer until both jobs were seen; the test hovers the toast (which holds its time) and clicks with the
  clock paused. Positive control: the old spec with 8.5 s of page time before the toast fails as in CI; the new one passes.
- **profiling-native.e2e.ts:6 and :29, File > Open performance capture ran nothing.** In both workers the File menu was drawn at the
  window's top-left for about 500 ms during the first load (CDK positions an overlay after Angular's next render), the click aimed at its
  item there, the menu moved under File and no command ran (no activity line). **Fix:** `openMenu`/`openMenuPath` wait for the menu to sit
  against its trigger (`expectMenuAnchoredTo`, a new kind in `ui/projects/paddock-e2e/src/ready.ts`, with `menuGap` tested on the run's boxes);
  positive control: a menu held at the top-left fails the wait.
**Why the logs did not show it:** the Explorer's service logged nothing (now it does); the toast and the menu were visible only in the
screencast. **Class:** the narrow-window race is the third "layout decision from a stale measurement" (dockview's last size: the
`watchResize` settle loop, train 14's same-frame fix, this one); the other two are the ready-read class (a spec acting on a control that
is in the DOM but not positioned or not lasting).

## The dock's room has one reader; menus are found through one helper; why the File menu sat at the top-left (Debrief, 2026-11-19)
Follow-ups of run 8297 that the user approved.
- **One reader of the dock's room.** `DockLayout.room(api)` is the dock's container as laid out now (null without a box); `plan`, grow-back
  (`growBackIds`, `restorable`) and the Explorer verdict read it, and a test makes dockview's `width`/`height` throw a record on every read
  (red before: ten reads in one plan, verdict and grow-back). `needsFit` compares the plan with the groups' own sizes and reads no room.
  With the plan reading the container, `watchResize` no longer waits up to 20 x 50 ms for dockview to agree (the settle loop of
  `RESIZE_SETTLE_TRIES`): it lays dockview out at the container (`followContainer`) and re-plans after the 150 ms debounce, and
  `fitToWindow` does the same first. Third instance of the class "a layout decision from dockview's last size" (the settle loop,
  f253014fa's same-frame fix, run 8297's Explorer race), so the class is closed by construction rather than by another wait.
- **Menus and toasts through one helper each.** All 59 `getByRole('menu')` sites of Debrief's specs moved onto `menu-support.ts`
  (`anchoredMenu`, `contextMenu`, `panelMenuButton`, `menuNamed` for closed or text checks), and all 29 toast sites onto `toast-support.ts`
  (`heldToast`, `pressInToast`, `runningToast`, `toastNamed`). The ESLint rule `paddock/e2e-transient-wait` reports a spec that finds a menu
  or a toast itself (by role, test id or a `locator()` selector); report-only (ER-41, `PADDOCK_E2E_TRANSIENT_LINT=warn`, reported in
  Debrief's lint job): 88 findings on the old specs (59 menus + 29 toasts), 0 after.
- **Why the menu waited (measured, not guessed).** Every Debrief spec runs on Playwright's installed clock (`pinnedClockTest`), which fakes
  `setTimeout` and `requestAnimationFrame`. Angular's zoneless scheduler renders in whichever of the two fires first
  (`scheduleCallbackWithRafRace`, @angular/core 22.2.3), and CDK positions an overlay in `afterNextRender` (`OverlayRef.attach`). With the real
  clock the rAF branch runs in the browser's rendering step, before paint, so the menu is placed before its first frame: sampled at the
  start of every frame, 0 of 6 WebKit opens and 6 of 6 Chromium opens showed one frame (the sampler's rAF runs before Angular's in the same
  frame, so that frame is read before CDK positions the menu, not necessarily painted). With the clock installed the fake rAF fires from
  the clock's own timer, outside the rendering step: up to 5 frames (41 ms) on Chromium locally, and in run 8297, under CI load, about
  500 ms. A CPU profile of the window (Chromium, the browser build) showed the mock backend's queries (`mock-backend.ts`, `mock-engine.ts`)
  and the clock's `_runTo` on the main thread, not a stall in Angular. **Users:** no jump to fix in the app; the menu is in place before
  it is painted. Hiding an overlay until it is positioned (opacity 0) would not help the specs either (Playwright counts opacity 0 as
  visible), so no product change; the specs wait for the place instead.
**Class:** the ready-read class (a spec acts on an element that is in the DOM but not yet placed); amplifier: the installed clock moves
the app's render out of the browser's frame.

## Fix item: live-tail-follow.e2e.ts:298 "a wheel at once after Follow on is not pulled back" (Debrief, 2026-11-19)
Failed once in a full local WebKit run of fix/debrief-webkit-flakes (689 passed; `onNewest` was true after `runFor(1_500)`); passed 40 of 40
right after (20 runs x 4 workers, WebKit, load 43); `ci flakes` lists it flaky on Chromium on 2026-11-19. The spec touches no menu,
toast or Explorer code of that branch. A local failure, not a CI result, so ER-12 does not apply yet (it judges CI runs); the Chromium flake
in CI is the CI evidence. Next: reproduce with the trace on
(`--trace on`, WebKit, under load) and read the grid's `Scroll written` lines around the wheel and the Follow request before fixing.

## Debrief: ai-chat.e2e.ts:130 red on both tries in debrief.yml run 8300; two more WebKit FLAKYs (train 14, 2026-11-19)
- **ai-chat.e2e.ts:130 "a long conversation scrolls in its list only".** `waitAnswered` (ready.ts `expectStreamDone`, 5 s) saw the third
  answer still streaming. Trace: answers took 3.2 s and 2.4 s from the turn to `aria-busy="false"`, the third more than 5.5 s. Causes listed:
  (1) the `mockJobsHold=ai` hold of jobs.e2e.ts (624910cb0) outlived its test: refuted, jobs.e2e.ts ran after ai-chat in that shard (tests 286
  and 27), every test has a fresh page and the hold lives in the page, and ai-chat after jobs in one WebKit worker passed with and without
  624910cb0 (12 of 12 each); (2) a dock or Explorer re-plan loop from the same member: refuted, no `ui.layout` and no grid resize lines after
  the first question; (3) the stream's cost on a loaded runner: the shard ran 1.7 to 1.9 times slower than in 8297 (ai-chat:101 21.9 s
  against 11.0 s, :116 19.9 s against 11.8 s) and this test already took 22.0 s in 8297, about 3.3 s per answer against a 5 s wait.
  **Fix:** the test needs six answers, not their streaming: `?mockAiChunkChars=100000` (new mock switch, unit-tested: one delta instead of
  one per 12 characters) sends each answer in one piece. Locally (WebKit, 4 workers) the test went from 4.7-5.4 s to 3.9-5.0 s; 20 of 20
  green at 4 workers, load 26-30. Streaming keeps its own tests (:12, :116).
- **Fix item, fixed: ux-home.e2e.ts:73 "can be turned off for later imports" (shard 4/4, 1 of 145).** `uncheck` failed with "Clicking
  the checkbox did not change its state": the screencast shows the health check's findings arriving while the click was made, which pushed
  the checkbox about 90 px down, so the click landed on a health card. The spec now waits for the summary (Refresh enabled), the first
  finding and a still checkbox (`expectNotMoving`) before pressing. The product moves a control as content arrives above it (the ADR 0061
  class: controls that do not move); left as is.
- **Fix item, open: a11y.e2e.ts:6 "main screen has no serious accessibility violations (dark)" (shard 3/4, 1 of 145).** axe saw
  `--faint` text in the Inspector at 4.36-4.38:1 (#797d86 on #15161a, #787d85 on #151619) where the calm dark tokens give #8d929c on
  #141518/#17181b: values that fit the Inspector drawn at about 85% opacity over `--bg-0`, i.e. mid-fade. The selection was logged at the
  moment the animation wait returned (7605 ms), so the Inspector's content may have started a fade after the wait; the screencast shows
  no Inspector on screen at all. Not reproduced yet. Next: run the spec with the trace on under load and read the Inspector's animations
  (`document.getAnimations()`) when axe starts; wait for the Inspector to show the clicked record before settling.

## Fix item: Debrief WebKit ai-chat "regex proposal as a highlight rule" saw the marker dialog still open (2026-11-19, local)
`AI chat › a regex proposal is applied as a highlight rule through the marker dialog` (apps/debrief/app/e2e/ai-chat.e2e.ts:77)
failed once in 170 local WebKit runs (ai-chat, ux-home and jobs at 10 repeats, 4 workers, retries off, on train 14 bfa9f914d): after
the rule was filled in and applied, `getByRole('dialog', { name: 'Highlight lines' })` still counted 1 for the whole 5 s. The
machine was at 17% CPU idle and the base was not measured on it, so this is a finding only (ER-9), not a CI result; train 14 does
not touch this test or the marker-dialog path (fix/debrief-webkit-flakes changes only `:130` and a mock switch whose default stays
12 characters). Not blocking, by the coordinator's reading of ER-12's feature-level scope (2026-11-19). Next: reproduce under load
with a failing run first, then wait for the dialog's close to finish before the count. **Class: an e2e read before the page settled
(the ready-read class); covered by the ready audit the user approved.**
- **windowing.e2e.ts:93 "background work lists running tasks and stops one", red on both tries in run 8301 (shard 4/4, 2 of 144 before).**
  The click on the status bar's Background work chip came 40 ms after the status bar showed "events"; the screencast shows the problems badge
  arriving to the chip's right right after, which moved the chip about 55 px left, and the popover never opened (no listitems). Not train 14:
  TestCommand, the jobs hold and the AI chunk switch do not reach the status bar or `?mock-tasks`. The audit branch had not touched this spec.
  **Fix:** the click is made with the clock paused (`clickWithTimePaused`, the status-bar case its doc names); the product fix is ADR 0061
  extended to the status bar (approved 2026-11-15).

## The ready-signal audit's sweep: 10 WebKit passes of the whole Debrief suite, 6,899 of 6,900 (2026-11-19)
Ten passes of the full Debrief e2e suite in WebKit at 4 workers (pass 1 on fc18530b9, passes 2-10 with ab099989b's windowing fix; load from
11 to 34 at the starts), cut from 20 to 10 so landings go first (ER-24): 6,899 of 6,900 green. Pass 1 of an earlier start had found one
defect of the audit's own helper (holding a "running in Jobs" toast its result replaces), fixed before these ten.
**Fix item, open: live-tail-follow.e2e.ts:240 "scrollbar drag during a reveal (real input) leaves the view where the user put it" (pass 10,
load 31).** The grid logged `User took over {Input: scrollbar, Pinned: true}` at the press and no scroll at all during the drag (no `Scroll
origin` from the user; the drag's moves took 13 ms), so `expectLeftNewest` ended with "taken over, the view never left" and, by design, sent
nothing again. This is the open measurement recorded above (headless WebKit under load: a take-over with no scroll; a scrollbar press can
miss the thumb), not a view pulled back after a delivered gesture; the deterministic ownership rows of the same spec (dispatched input)
passed in all ten passes. Next: when a take-over came with no scroll event, read the thumb's position at the press (it can move while the
reveal grows the total, `Total grew outside a round` 7 ms after the press here) before deciding whether a resend is safe.

## Main run 8315: a required choice dismissed before its frame existed; a tray height read during the entry slide (2026-11-19)
- **shell-demo.spec.ts:696 (reference apps shard 2/2): "How should the demo greet you?" not found after Escape.** The test opens
  `sd.choose-style` (a required choice) and presses Escape at once. `InPageDialogBackend` pushes the dialog on its stack synchronously,
  but the frame that applies the required-choice rule only exists after the host renders it (`ngAfterViewInit` sets `requestDismiss`).
  Until then `ref.dismiss()` was a plain dismissal, so an Escape in that window closed a dialog that must be answered. Chromium runs
  input before timers, so a loaded runner widens the window. Causes listed: (1) the pre-view dismissal: confirmed, the shell-demo page
  with the main thread slowed 20x (CDP CPU throttling) and Escape right after the open fails 17 of 20 with the CI message, 20 of 20
  green with the fix; (2) the lazy content chunk stalled over 5 s on the dev server (the run 7854 class): refuted by (1), the same
  slowed page shows the dialog in time once the dismissal is refused; (3) the click did not open it: refuted by the same runs. Not
  caused by a train-14 member: the code dates from 2026-10-31; local unthrottled runs are 40 of 40 green before the fix. **Fix:** before
  its view exists a dialog follows the frame's loading rule (a required choice ignores a dismissal); unit test in `ui.spec.ts`.
- **tray.e2e.ts:112 (Pitwall e2e-webkit, Linux): Activity 80 while loading against 81 ready.** Activity is 80.5 px tall (its `.big`
  line box is 22.5 px). The popover slides in (`pd-tray-in`, translateY 4 px); a read during the slide sits at a fractional offset and
  carries the transform's float error (80.49999237 or 80.50000763), and `Math.round` turned that into 1 px. Run 8212's fix (two reads
  agree) did not hold: both reads agreed on rounded values while the popover still moved (y from 49.0 to 53.0 over the reads). Measured
  in the arm64 CI image (Linux WebKit, 4 workers): raw heights read before the fix 3 of 20 red; with the wait for the entry animation's
  end, 60 of 60 green at load 17-35; the whole file 19 of 19 there and 38 of 38 on macOS (both engines). Not caused by a train-14
  member (same symptom in run 8212, before the train). **Fix:** `openTray` waits until the popover's finite animations have finished,
  and the test compares unrounded heights. Class: a layout read during an entry animation (the "two reads agree" rule does not catch a
  box that moves while its rounded size stays).

## A click that closes its own window: Debrief's popout.e2e.ts:62 Dock back (2026-11-20, train 16)
- **Failure:** `locator.click: Target page, context or browser has been closed` at popout.e2e.ts:65, the click on the pop-out's own
  "Dock back into the main window" button (debrief.yml run 8338 job 42172, Chromium, FLAKY: passed on its retry; 1 of 151 runs). The
  call log stops at "performing click action": the click had been delivered. Dock back asks the host (BroadcastChannel) and the host
  closes the pop-out (`win.close()` in popout-backend.ts), so the window can go away while Playwright is still finishing the click.
- **Causes weighed:** (1) the window closed for another reason before the click: refuted by the call log (actionability passed, the
  action was being performed) and by the retry docking normally; (2) a slow host: no, the close is the expected effect of the click;
  (3) Playwright treating every such close as an error: refuted, a click after which the host closes the window passes 80 of 80
  (synchronous, deferred, mousedown, pointerdown, BroadcastChannel; local probes in Playwright's pinned Chromium 1248). The race is
  only the close landing inside Playwright's own completion of the click, which cannot be scheduled from outside.
- **Reproduction (deterministic):** the kit's selftest `close-click.spec.ts` holds the click open on a disabled button and closes the
  window from its host meanwhile: a plain click rejects with the same error every time (red with the old click-then-wait-for-close),
  green with the fix; 20 repeats at 4 workers in Chromium and in WebKit.
- **Fix:** `@decryp7/paddock-e2e` `untilItsPageCloses(page, step)` and `clickThatClosesItsPage(locator)`: a step that closes its own page
  counts as done when the page closed; a step that fails while the page stays open, or that leaves it open, still fails. The spec's own
  next assertion (the panel is back in the host) checks that the step did its job. Both such steps in popout.e2e.ts use it (Dock back,
  and the dispatched pointer-up that docks a dragged pop-out). **Rule:** a test step whose action ends the page it acts on goes through
  `untilItsPageCloses`, never a plain `await` on that page.

## Fix items from train 16's full run (ci.yml 8346, debrief.yml 8347), not this train's features (2026-11-20)
- **debrief-plugin-host `elevated_output::standard_error_is_forwarded_cut_and_capped`** (debrief.yml run 8347, job 42279, "rust tests";
  FLAKY: try 1 failed after 40.064 s at `tests/it/elevated_output.rs:189` with the collected messages empty, try 2 passed in 0.107 s;
  history 2 of 151 runs). The test waits with `eventually(...)` for the plugin's forwarded standard error ("m1 line 2", "m1 long ...")
  to reach the log; the first try saw nothing for its whole wait. Train 16 changes nothing in debrief-plugin-host (ER-12: not this
  train's feature). Next: a failing reproduction first (the forwarding path under a held log writer or a slow plugin start), then the
  cause, never a longer wait.
- **spotter-render `real_browser closing_quits_the_browser_by_itself_before_any_kill`** (ci.yml run 8346, job 42302, macOS; failed,
  flake history 8 of 138 runs). Spotter untouched by train 16. Next: a reproduction first, as above.
- **ui gallery `open()` waits a fixed 600 ms** (`ui/e2e/gallery.spec.ts`: "Let the chart draw ... and fonts settle"). Train 16 fixed the
  one test that failed on it (the path box, which now waits for its fitted text; ci.yml 8346 job 42258); every other test that reads a
  measured or animated value after `open()` still leans on that wait. Next: wait on each test's own condition and drop the fixed wait.
- **paddock-dev `queue::tests::a_batch_is_at_most_six`** (ci.yml run 8359, job 42403, windows-latest; FLAKY: try 1 timed out at
  60 s, try 2 passed in 50.1 s; 19.2 s in run 8335, job 42150). The same run's git-heavy `ci_runs::trial` tests went from 6 to 9 s to
  43 to 60 s while the whole job went from 603 s to 753 s: three jobs shared the Windows runner with 8 test threads each on 16 cores
  (the ER-48 job share, fixed on its own branch in Train A). Next: confirm the test is back near 19 s once the Windows share lands; if
  not, a failing reproduction first (its git starts on Windows), never a longer limit.
- **./dev's kept paddock-dev build folder under /sccache is read while another lane prunes or writes it** (debrief.yml run 8373,
  job 42677, "licences, notices + commits", d-gtr9; `error[E0463]: can't find crate for 'foldhash'` while ./dev built paddock-dev
  in `/sccache/paddock-dev/rustc-0ef1bc386059`; the same commit built it everywhere else, and the retry 8377 did not hit it). Same
  class as the faithful stand-ins taking the real build-folder lock. Next: one owner per kept build folder (a lock held for the
  build and the prune), a failing reproduction first.
- **debrief webkit `e2e/a11y.e2e.ts:6` main screen has no serious accessibility violations (dark)** (debrief.yml run 8373, job
  shard 3/4; FLAKY, history 2 of 150). Train A does not touch the feature. Next: a failing reproduction first.
- **debrief webkit `e2e/ux-shortcuts-editor.e2e.ts:21` shortcut editor rebinds a command ...** (debrief.yml run 8373, shard 4/4;
  FLAKY, history 1 of 150). Train A does not touch the feature. Next: a failing reproduction first.

## Chrome took over 5 s to quit: it reads the user's temp folder, which leaked test folders had filled (Spotter, 2026-11-20, train 16)
- **Failure:** spotter-render `real_browser::closing_quits_the_browser_by_itself_before_any_kill` red on both tries in ci.yml runs
  8334, 8341 and 8346 (app spotter, macos-latest): "needed a kill: 5.55 s", the whole `CLOSE_GRACE` after `Browser.close`. It had
  passed in 0.4 to 1.5 s in every run back to 7957 and got slower as the days went on.
- **First hypotheses and what refuted them:** paddock-proc's Session change ee3aeb503 (spotter-render does not use `Session`; the same
  commit e0fd0f511 passed in 8335 and failed in 8341); a new Chrome for Testing (unchanged 156.0.8078.47 since 2026-11-09); a slow
  `Browser.close` reply (5.55 s = under 0.6 s of reply plus the 5 s wait); CPU starvation (the stuck browser was waiting on disk
  reads, not runnable).
- **Root cause:** when Chrome quits on macOS, a thread-pool task reads through its temp folder. Chromium takes that folder from
  `MAC_CHROMIUM_TMPDIR`, or else from `NSTemporaryDirectory`, which ignores `TMPDIR` (base/files/file_util_apple.mm). That is the
  user's `/private/var/folders/.../T`, shared by local gates and the three CI runners (one user). It held 903,000 entries, 730,000 of
  them `x9-fixture-*` folders that conformance's `makeApp` made with mkdtemp and never removed. Under I/O load the read outlasted the
  grace. Evidence: `sample` of a stuck browser showed one ThreadPoolForegroundWorker in readdir/`__getdirentries64` plus fnmatch for 802
  of 806 samples, and lsof showed the T folder open. With 4 workers: unset, 55 of 80 closes took over 5 s; `TMPDIR` set to a small
  folder, 16 of 16 (not honoured); `MAC_CHROMIUM_TMPDIR` set to a small folder, 0 of 32.
- **Fix:** every browser launch (spotter-render, and under rule 55 the canonical paddock-chromium and Debrief's chromium-driver)
  makes an empty `browser-temp` inside its profile and passes it as `MAC_CHROMIUM_TMPDIR`. `makeApp` uses one folder per process and
  removes it at exit. A close that needs the kill now logs a warning (canonical, Debrief).
- **Why the logs did not show it:** the close path logged nothing, and the test said only "needed a kill". The cause took a stack sample.
- **Class: tests leave folders in the system temp folder (recorded for the foundation queue, not fixed here).** The repo has 147
  `tmpdir()` sites in 97 JS/TS files, 60 `std::env::temp_dir()` sites and 24 `paddock_testkit::tempdir` sites in Rust (the 2,005
  `tempfile::tempdir` sites remove their folder on drop and leak only when a test is killed). One conformance run still leaves about
  120 other folders there (`paddock-isolation-*`, `paddock-tauri-tools-*`, `paddock-sccache-*`, `paddock-rustup-*`,
  `paddock-job-tmpdir-*` and more). The planned redesign is a shared per-run scratch root for tests, plus a report-only conformance
  check with a positive control (ER-21, ER-41).

## cargo-llvm-cov asks to install into ~/.rustup and waits on stdin (sccache work, 2026-11-20)

- **What happened:** a local `cargo llvm-cov nextest -p paddock-net` stopped at "I will run `rustup component add llvm-tools-preview` ... Proceed? [Y/n]" and sat there for 4 hours, because a background run has no stdin to answer it. Answering yes would have installed a component into the user's `~/.rustup` (ER-14, ER-45).
- **Rule of thumb:** never run `cargo llvm-cov` locally. Coverage is measured by CI's llvm-cov gate (`./dev ci run crates coverage`, `scripts/coverage-gate.mjs`), whose image has the component. A shared crate's coverage is "not measured" in a branch report and read from the first CI run.
- **Recurring class:** a tool that starts an installer or a prompt when a probe runs (ER-45; earlier instance: rustup 1.28.1 installing a missing pinned toolchain, run 8060). Any local tool step that can prompt gets stdin from /dev/null so it ends with an error instead of waiting.

## A streamed answer that was still arriving failed its wait: the wait bounded the whole stream, not a stall (Debrief, 2026-11-20, train A)
- **Failure:** Debrief WebKit `ai-chat.e2e.ts:116` "the conversation is busy from the moment its turn is drawn until the answer is
  done" red on both tries in debrief.yml run 8377 job 42784 (shard 3/4, Linux), at `expectStreamDone` (paddock-e2e `ready.ts:85`):
  `aria-busy` stayed "true" for the 5 s expect timeout. It had 0 failures in 535 runs and passed on the same commit in 8373.
- **First hypotheses and what refuted them:** a stuck turn (a lost `done` event): the trace's snapshot right after the failed wait
  shows `aria-busy="false"` and the whole answer, and its screencast shows the answer still arriving near the end of the wait (at
  "System.Ou" with Stop shown, then complete); the paddock-proc change d68f912aa and the ER-48 job share cd867ef09: `apps/debrief`,
  `ui` and `package-lock.json` are byte-identical at 9ec43be3c and 5cd9602da, and the e2e page runs the TypeScript mock with no
  process; order dependence in the shard: the retry ran in a new worker and failed the same way, finishing just after its wait.
- **Root cause:** `expectStreamDone` was one `toHaveAttribute('aria-busy', 'false')`, so the whole stream had to finish inside one
  expect timeout. The spec streams 20 pieces 150 ms apart: 3.4 s from busy to done on an idle Mac (8 of 8 probes, 4 WebKit workers),
  about 4.8 to 5.4 s on the loaded runner, past the 5 s wait while still arriving. This breaks ADR 0103's rule that a step is bounded
  on progress, not total time.
- **Fix:** `expectStreamDone` waits one expect timeout at a time and goes on while something new arrived (text or elements). It fails
  only after a wait in which nothing arrived, saying so, and records each extra wait as a `stream-wait` annotation. A paddock-e2e
  self-test streams for 6.5 s (it fails the old helper with the reported error) and has two stalled streams as positive controls.
- **Why the logs did not show it:** the call log printed `…` for the log's content, so "slow" and "stuck" looked the same. Telling
  them apart took the trace. The new failure message names the stall and what the stream showed; a slow stream leaves annotations.
- **Class: an end-to-end wait bounds a streamed result by one expect timeout.** Earlier: debrief.yml run 8300, where six streamed
  answers ran past the wait (64f8165ae, fixed for that spec only by sending answers in one piece). It is fixed for every caller of
  `waitAnswered` here.

## A folder shared between concurrent CI lanes (2026-11-21, ADR 0111)

- **Run 8373 (debrief.yml, job 42677): E0463 "can't find crate for `foldhash`".** Linux CI had set `SCCACHE_DIR` to the whole `/sccache`
  mount, where `./dev` kept its build folder. sccache's local cache is one LRU over every file below its folder, so an insert that took
  it over `SCCACHE_CACHE_SIZE` deleted cargo's rlibs. Six lanes also meant six sccache servers on one folder, which sccache documents
  as unsupported. Reproduction: `tools/paddock-dev/tests/it/sccache_eviction.rs` (the file survives beside the cache folder, not in it).
- **Fix:** a lane folder per job (`<mount>/sccache-<lane>`, the slot holder the hosts use), `./dev` in the job's own home with its binary
  kept through `actions/cache` and verified for its hash, npm and Angular through `actions/cache`, every `actions/cache` use pinned to a digest.
- **Class: concurrent jobs write one folder.** Earlier: run 8027 (E0514, one build folder for two compilers), the heavy binary vanishing
  (2026-11-14), the Windows running-tool replace (`dev`, the `mv -f` fallback). The rule is drafted in ADR 0111: no writable folder is
  shared between concurrent CI lanes; shared state goes through a keyed cache or an artifact.

## A NAS restart and a tool prompt each held work for hours: the tools now hold on a down service and never wait on stdin (2026-11-20)
- **Failure:** a NAS restart took Gitea (HTTP 502) and RustFS down in the middle of a release: a hand-typed push through the keychain
  helper got a 401 that erased the user's git login (now prevented by the repository's helper, which reads `GITEA_TOKEN` and ignores
  erase), and a cache trial failed with nothing to say why. Separately `cargo llvm-cov` waited 4 h on "install llvm-tools? [Y/n]", and
  rustup auto-installed a pinned toolchain in run 8060.
- **Cause:** nothing asked whether the servers answered before a dispatch, a wait or a push, and a child started by a check inherited the
  caller's standard input and rustup's default.
- **Fix:** `paddock-dev`'s health gate (`health.rs`) holds `ci dispatch` and `wait --ci-run` (and `ci dispatch --trial`'s push) while
  Gitea is down, bounded by the command's own `--max`; a command holds only on the services it needs (a wait on a run never on
  RustFS, review of aa64cb4c3), and a wrong `--server` fails at once; `paddock_env::command::no_prompts` closes standard input and pins
  `RUSTUP_AUTO_INSTALL=0` for `heavy`, `ci run` lines and the generators; `.claude/hooks/no-local-installs.sh` refuses an agent's
  `cargo llvm-cov`, rustup installs and updates, and `cargo install cargo-llvm-cov`. Each has a test that fails without it.
- **Class: a tool that waits on something it cannot see.** Earlier: run 8060 (rustup auto-install), `pgrep -f` loops (ER-32).

## Fix items from Train A's full rounds (ci.yml 8389, 8425; debrief.yml 8426; dyno-release.yml 8446), not its features (2026-11-21)
- **paddock-ipc `endings::ipc_link_server_ends_every_connection_right_or_is_in_the_ratchet` on Windows** (ci.yml run 8425, job 43164,
  crate (windows-latest); FLAKY: try 1 "ipc-link-server busy: RIG FAILURE (write)", try 2 passed). Second Windows instance after run
  8174. Next: a failing reproduction first, then the cause.
- **debrief webkit `e2e/a11y.e2e.ts:6` main screen has no serious accessibility violations (dark)** (debrief.yml run 8426, job 43195,
  shard 3/4; FLAKY, third sighting after 8373). Next: a failing reproduction first.
- **dyno webkit `e2e/layout.spec.ts:224` settings pages at 900x600 with the advanced fields** (dyno-release.yml run 8446, job 43252;
  FLAKY: `span.dy-pw-muted "Memory 24.8 of 48 GB": text needs 135px, has 132px, no accepted ellipsis`). A product bug, not only a test:
  a live value can overflow the popup-widget preview at 900x600. Next: a failing reproduction that pins the longest value, then an
  accepted ellipsis or a width that fits it.
- **paddock-watch `native::a_real_folder_change_reaches_the_action_and_a_recursive_watch_sees_sub_folders` on macOS** (ci.yml run 8389,
  job 42837, d7-mac-mini; FLAKY: try 1 timed out at 30 s "the watcher did not report the change", try 2 passed in 4.5 s). First run
  with three concurrent macOS jobs on one runner. Next: a failing reproduction first; check job interference on the shared runner.
- **The pre-push `conformance-tests` row failed once under load without naming the failing test** (2026-11-21, reported by the
  coordinator). Two items: the hook output does not say which conformance test failed (ER-27: a failing step names its cause), and
  an unknown conformance test is flaky under load. Next: make the row print the failing test's name and its last lines, then a
  failing reproduction under load.

## Two real-folder watcher tests timed out on the Mac: fseventsd was saturated, and the tests assumed a prompt, lossless watch (2026-11-21)
- **Failure:** ci.yml run 8466 job 43338 (`crate (macos-latest)`, d7-mac-mini): `paddock-packs::it native::the_real_watcher_applies_an_added_a_broken_and_a_deleted_pack`
  and `paddock-watch::it native::a_real_folder_change_reaches_the_action_and_a_recursive_watch_sees_sub_folders` timed out at 30 s
  on try 1 and passed on try 2 (3.6 s, 2.3 s); run 8389 job 42837 had the same paddock-watch failure. Both waited on one FSEvents
  event after `notify` started a stream.
- **Hypotheses and what refuted them:** the watched folder on the external volume, or TCC Removable Volumes: both jobs logged
  `job-tmpdir: temp folder /Users/***/gitea-runner/tmp/<job> on the internal disk`, and the TCC log had no request from cargo,
  nextest or a test binary in the failure window (the two Removable Volumes requests that day, at 00:03Z and 00:27Z, came
  through sandboxd and were answered in about 2 ms; the user saw the prompt from `chrome-headless-shell`, whose copy lives in
  `/Volumes/vault-dev/caches/ms-playwright`). The macOS job share (8 test threads per job at capacity 3) and load: not ruled out
  at load 60 or more, but with fseventsd healthy at load 15 to 20 every event took about 10 ms.
- **Root cause (host):** fseventsd had run 6.5 days and sat at 100% to 130% CPU with 12.7 GB resident. A probe on the same Mac
  (a new watch, a write at once, a second write after the first event or 30 s) measured, with fseventsd saturated: the first event
  in a median 912 ms (up to 4.1 s), the second in a median 119 ms, and 5 of 50 waits saw nothing for 30 s. fseventsd restarted at
  02:37:54Z (not by the agent); after that, 0 of 100 waits were lost and each took about 10 ms, whether the test wrote at once or
  after a readiness probe. Not reproduced: putting the saturation back (it cannot be made on purpose without loading the user's Mac).
- **Contributing (tests):** the tests wrote the change right after the watch started and waited for exactly one event, so a late
  start or one dropped event failed them, and a late event from an earlier write (seen: one arrived 0 ms after the drain) could
  have passed a wait for a later change. Apple documents dropped events (`kFSEventStreamEventFlagKernelDropped`/`UserDropped`,
  with `MustScanSubDirs`: "you must do a full scan"), so a test of a real watch cannot assume none.
- **Fix:** both tests prove the watch live first: a probe file (one the pack loader ignores) is rewritten every 250 ms until the
  action has run once (`paddock_testkit::wait::retry_within`, 30 s guard as before). The paddock-watch action reports which of the
  test's paths existed when it ran, so a late event cannot stand in for the change; the packs waits already checked the store's
  content. A timeout names the likely host state (a saturated fseventsd) and the command to see it. A change the watch still drops
  fails, as it should on a sick host. Host: restart fseventsd or reboot when it sits at 100% CPU.
- **Why the logs did not show it:** the failure said only "Timeout", nothing about the host. fseventsd's CPU and memory were found
  with `ps`; the probe needed the event times.
- **Open (not verified):** whether `notify` 8.2's FSEvents callback drops a dropped-events notice whose path is outside the watched
  folder (it filters by path before it turns flags into a `Rescan` event, `fsevent.rs` callback); if so, a product watch never
  learns it lost events. What grew fseventsd to 12.7 GB (a client that stopped reading, or the 690k leaked test folders and their
  paused delete) is not known.
- **Class:** a test of an OS notification assumes it is prompt and lossless. Earlier instances: none recorded.

## Train 18's two FLAKYs: a stand-in timed against a 1 s limit, and a wrapper that started a program per folder level (2026-11-22, run 8546)
**macOS, `generators::tests::real::a_wait_for_the_slot_past_the_hang_guard_is_not_measured_and_names_the_holder` (job 44050).**
Try 1 panicked with `TimedOut` after 1.042 s; try 2 passed. Causes listed: (1) `run_bounded` dropped output written just before
the kill: ruled out by reading it, the loop waits for both pipes to drain after the kill (`PIPE_GRACE`); (2) train 18's change to
`base_command` (`no_prompts`: stdin null, `RUSTUP_AUTO_INSTALL=0`): ruled out, `run_bounded` already closed stdin,
and the variable does not reach the stand-in's first write; (3) the 1 s limit counts from the spawn, and the stand-in's start-up plus its first write took longer on a loaded
runner: confirmed, a stand-in that waits 1.5 s before its line fails the same way at the same line every time; the natural rate on a
quiet Mac was 0 of 25 runs at 4 threads. **Fix:** what `Real::run` makes of a finished run is `run::ran_from`, a function of the
output alone; the test gives it a timed-out output and no clock is involved (30 stress runs of the group at 4 threads, green).
Fifth sighting of "work before the hang point of a timed test meets its limit under load" (2026-11-15, 2026-11-19 `kept_clone`
above): the phase audit sees only files that use `ci_host::phase`, so this one was not checked.
**Windows, `paddock-dev::it wrapper::a_config_that_only_names_the_build_folder_does_not_change_the_hash` (job 44099).** Try 1 hit
nextest's 60 s; try 2 took 33.9 s; on earlier runs it took 27 to 44 s (runs 8335, 8346, 8359, 8495, 8509), so it sat near the limit
before train 18, whose `dev` changes are not on the `--wrapper-hash` path. The test runs `./dev --wrapper-hash` eight times, and each
run started 42 programs in the macOS test fixture (a `dirname` per folder level, and grep, sed, cut and tr for each parsed line), at
about 45 ms a start on that runner plus a fork per command substitution. **Fix:** the walks go up with parameter expansion and the
`-vV` lines, the flag filter and the explain line are read by the shell or one awk: 13 starts, guarded by
`a_wrapper_hash_costs_a_bounded_number_of_starts_whatever_the_folder_depth` (red at 42 before). On a bare drive the walk now ends at
`C:` as Rust's `Path::ancestors` does, where dirname went on to `.`. Same class as the 2026-11-18 Windows git starts (ER-20).

## The lessons file lost its blank lines to git's union merge four times (2026-11-21)
- **Lessons file format (C145).** The file is merged with git's union driver, which works on lines: twice (9ec43be3c, b9bf5fc4b) a merge
  dropped the blank line between two sections and left a `## ` heading directly under the last line of the section above, so the heading
  rendered as text; 35 such headings were already in the file. New check C145 (report-only, ER-41) reads docs/lessons.md for the
  format it relies on: a blank line before every `## ` heading, one `# ` title on the first line, no repeated heading, a single final
  newline (headings in fenced code are not headings). It runs in the conformance job, so every member's gate runs it on the combined tree
  at merge time; `./dev merge check` has no separate detector, because its detectors judge a merge three-way against its parents and
  this defect is visible in the merged text alone.
- **Cause of the drop, and the fix (the 4th time: 9ec43be3c, b9bf5fc4b, 75ce0d2c8, 5c241d93f).** `git merge-file --union` on two branches that each append
  `\n## X\n- x\n` gives `... - a\n## B\n- b`: the blank line is a line both sides added identically, so the diff takes it as one shared
  line and the second branch's heading is glued to the first branch's last line. A trailing blank line at the end of each entry drops the same
  way (measured), so no file layout avoids it. Fix: `.gitattributes` says `merge=lessons`; `./dev merge lessons-driver` runs the union merge and
  puts the blank line back before every `## ` heading outside a fence. `./dev hooks install` sets `merge.lessons.driver` (a git setting, per
  clone, shared by its worktrees: run it once in the main checkout and the integrator's worktrees; a clone without it falls back to git's plain
  merge, which conflicts and is loud, never a silent drop). Tested with a real three-way merge (`conformance/test/lessons-merge.test.mjs`,
  with the plain union as the control that reproduces the drop); C145 stays as the net.
- **Class: a merge driver that works on lines damages a file whose meaning is in its blank lines** (9ec43be3c, b9bf5fc4b, 75ce0d2c8, 5c241d93f).

## Fix items from train 18's rounds (ci.yml 8495, 8509, 8546, 8554; debrief.yml 8511, 8547; dyno-release.yml 8549), not its features (2026-11-22)
- **paddock-dev `golden::workflow_action_and_script_edits_narrow_the_plan` on Windows** (ci.yml run 8509, job 43734; FLAKY: try 1
  killed at 240 s, try 2 passed in 110 s; again in run 8546, job 44099: try 1 killed at 240 s, try 2 passed in 231 s, on
  fa3397043; it passed in 179 s in the green run 8554, still close to its 240 s limit). The train does not touch the planner. The time is git starts on the Windows runner (about
  45 ms each, ER-20). Next: count the test's git starts and batch them (the shared batched reader), with a spawn budget that a test
  guards; a failing reproduction first.
- **dyno-agent `disk::centre::tests::the_cached_volumes_never_list_on_the_request` on macOS** (ci.yml run 8495, job 43528; FLAKY: "a
  cached read within the freshness window never asks the system again" failed once, passed on retry). A time-window assertion under
  load, likely reading the wall clock. Next: inject the clock (ER-12), a failing reproduction first.
- **debrief webkit `e2e/ai-chat.e2e.ts:12` streams an answer with a tool chip, and a cited event jumps to the grid** (debrief.yml run
  8511, job 43736, shard 3/4; FLAKY: 16.5 s, then passed in 22.2 s). Train 18 does not touch Debrief's app. Next: a failing
  reproduction first; check whether the progress-based stream wait (95c7e4722) also covers this test's citation step.
- **debrief webkit `e2e/home-narrow.e2e.ts:70` nothing overflows at 720 px** (debrief.yml run 8511, job 43736; FLAKY). A layout check:
  check it reads no live value (the class of the Dyno 900x600 item). Next: a failing reproduction first.
- **Debrief WebKit e2e FLAKYs on train 18** (debrief.yml run 8547 on fa3397043; each failed try 1 and passed its retry, WebKit only):
  `e2e/a11y.e2e.ts:6` "main screen has no serious accessibility violations (dark)" (shard 3/4, job 44075; the fourth sighting, after 8373, 8426);
  `e2e/resilience-context-live.e2e.ts:88` "the status bar Live toggle keeps the selection, passes axe while on ..." and
  `e2e/ux-shortcuts-editor.e2e.ts:21` "rebinds a command, warns about a conflict ..." (shard 4/4, job 44076). Train 18 changes no
  file under apps/debrief or ui, so none blocks (ER-12). Next: a failing reproduction per spec under the pinned clock, then the fix.
- **Dyno WebKit e2e FLAKY** `e2e/flows.spec.ts:743` "startup filter › hides the system and signed entries, shows the counts and
  remembers the choice" (dyno-release.yml run 8549 on fa3397043, job 44142, app dyno ubuntu e2e-webkit; try 1 failed, retry passed).
  Train 18 changes no file under apps/dyno or ui. Next: a failing reproduction first.
- **Debrief WebKit e2e FLAKYs in the scheduled nightly on main 67ac6d6ec** (debrief.yml run 8559; each failed try 1 and passed its
  retry): `e2e/ai-pitwall.e2e.ts:68` "with no Pitwall at all, every AI entry point lands on Settings ▸ AI and none is a dead button"
  (shard 3/4, job 44324) and `e2e/live-tail-follow.e2e.ts:255` "a scrollbar drag across refresh rounds ends where the user dropped
  it" (shard 4/4, job 44325). Train 18 changed no file under apps/debrief or ui. Next: a failing reproduction first.
- **From train 19's trial ci.yml run 8576 (ebe7ddd17), in code train 19 does not touch:** paddock-dev
  `sccache_eviction::control_the_same_file_beside_the_sccache_folder_survives` on Windows (job 44486; FLAKY: try 1 failed at 2.8 s,
  try 2 passed at 3.8 s; train 18's test, started through paddock-testkit); dyno-agent `disk::centre::tests::the_cached_volumes_never_list_on_the_request`
  on macOS again (job 44462; FLAKY, after 8495); Dyno vitest `settings-page.spec.ts:41` "renders the sections once loaded and shows
  no save bar while clean" timed out at 5000 ms (job 44477, TZ=Pacific/Auckland; it also failed in main's push run 8555 and passed in
  8554 on the same commit). Vitest has no retry here, so it cannot show as FLAKY: give it flaky-as-failure like nextest and
  Playwright (ER-12). Next: a failing reproduction for each first.
- **From train 19's trial ci.yml run 8601 (7d3f5a6c6), in Dyno code train 19 does not touch (it changes only Dyno's lockfiles and
  notices):** Dyno vitest, single attempts with no retry (job 44651, app dyno ubuntu-latest): `network-page.spec.ts` "Try again on
  the owners source line asks the helper now, once, outside the poll" and `processes-page-actions.spec.ts` "summarises the machine"
  timed out at 5000 ms (network-page also failed in main's push run 8555); `tray.spec.ts` "draws the engine layout in order: alarms,
  disk space, CPU and memory, with their values" (`expected 'Active alarms2 active' to contain 'node started listening on TCP port
  30...'`) and "lists every alarm and volume the engine sends, scrolling inside the popover ..." (`Cannot read properties of null
  (reading 'getAttribute')`). Dyno e2e `[chromium] e2e/layout.spec.ts:224` "settings pages at 1024x800 with the advanced fields"
  (job 44649; FLAKY: failed once, passed its retry; the class of the 900x600 item). Different Dyno specs time out at 5 s in each run
  (8576, 8601): the class the vitest retry and worker budget of feat/fixed-wait-checks address (6 lanes x 29 vitest workers on 30
  cores before, 6 x 5 after). Next: a failing reproduction for each first.
- **From train 19's full ci.yml run 8610 (b3c254a2d), in code train 19 does not touch (it changes only Spotter's lockfile):**
  `paddock-chromium::it real_browser::a_browser_ended_by_force_leaves_nothing_behind` on Windows (job 44761, crate windows-latest;
  FLAKY: try 1 panicked at real_browser.rs:539 after 7.0 s, try 2 passed in 5.0 s) and `spotter-render::real_browser
  a_download_address_is_reported_as_a_download` on macOS (job 44768, app spotter macos-latest; FLAKY: try 1 panicked at
  real_browser.rs:318 after 120.3 s, try 2 passed in 2.0 s). Next: a failing reproduction for each first.
- **A push gate row not measured, cause likely but not proven (2026-11-22):** the first push of fix/member-gate-self-dispatch
  (0b1482f0b) was refused with `clippy-linux tools/paddock-dev` NOT MEASURED (10 passed, 1 not measured, 2154 s). The row's reason
  line was lost: the integrator filtered the push output to row summaries, and the row left no log under paddock-pre-push/logs.
  On the same commit with main merged in, under the gate that counts heavy queue time apart from run time (fix/push-gate-queue-stall),
  the row passed alone in 15.6 s after 223 s in the queue. Likely cause: the old gate's 15-minute budget spent on the heavy queue
  while other agents held the slot; not proven. Since then the integrator keeps the full output of every gate row.

## Debrief WebKit e2e on loaded runners: a navigation echo, the dock-planned budget and the Inspector slide (train 20, 2026-11-23)
- **Fixed: navigation-history.e2e.ts:83** (debrief.yml run 8636, job 45079, both tries; passed in 8643). After a Back or Forward, the
  range watcher saw the unchanged range again on any query change and recorded it as a new place, which dropped the places ahead; only
  the 600 ms echo window (`NAV_ECHO_MS`) hid it, so on a slow runner Alt+Right went nowhere. The watcher now reads the range alone, by
  value (63e95174b; unit test first). Users who filtered after going back lost Forward the same way. The echo window is still a wall-clock
  rule: recognising an echo by its cause instead is the class fix, not done.
- **Fixed: a11y.e2e.ts:6 (dark)** (runs 8297, 8300, 8373, 8426, 8547, 8556, 8643): axe read the Inspector's 140 ms slide-in half-way.
  Every axe scan now holds the page still (`withPageStill`, c51c1b39a; deterministic test that restarts the slide inside the scan).
- **Fix item, open: the dock-planned wait** (ai-vision.e2e.ts:96 in 8636 job 45078, both tries; ai-pitwall.e2e.ts:68 in 8559 job 44324).
  Both ran out on `[data-dock-planned]` with 6.2 to 7.1 s of the 15 s load budget left, in shards whose tests averaged 15 s. Not
  reproduced on the Mac (0 of 80 WebKit runs, two of them with 12 CPU burners). The wait is now bounded on the dock's progress
  (`data-dock-progress`, first wait = what is left of the load budget), and the dock logs `ui.layout` "Plan ran" / "Planned". Whether the
  dock was slow, stuck or looping in those runs is NOT confirmed (ER-28): the next failure's log, with those lines and the wait's
  "stuck" / "keeps re-planning" message, settles it. Close this item then.

## A dependency of a shared crate moved the workspace hack, serde_json's features and every lockfile, twice (2026-11-23)
- `toml`, then `oxc` and `syn`, added to `crates/paddock-repo-graph`: `cargo hakari generate --diff` went non-empty, `oxc_resolver` forced
  `serde_json/preserve_order`, every app's `Cargo.lock` changed and Clippy broke in paddock-mcp under `--all-features`. CI saw each one
  after the push; the push gate had no hakari row (`NOT_RUN`) and no check of resolved features. Recurring class: a shared crate's
  dependency graph is an input of every app, and nothing read it. `./dev locks guard` reads it (the hack, the pinned features of the
  watched crates, the lockfiles) in the push gate and CI. Next: flip it to blocking after its first green CI run (`locks_guard::MODE`).

## 2026-11-23: the heavy queue admitted one step whatever it cost (feat/heavy-queue-admission)
Pre-push rows that ran in about 1 s on a warm compile cache waited 270 to 948 s behind long steps, and several pushes waited 15 to 85 min. The slot
rule followed the 15-minute load only, and that load has been 16 to 48 on 14 cores for days, so it gave 1. Fix, in `tools/heavy`: memory is a limit
beside the load (`MEMORY_RESERVE_MB`, `MEMORY_PER_SLOT_MB`), a row the history says takes under 10 s (`HEAVY_ROW`, `heavy-history.tsv`, bounded) takes a
place in a quick lane beside the full slots, each step gets `CARGO_BUILD_JOBS` from cores / most steps at once (ER-48), and each admission is
logged with what the rule saw (ER-27). Lesson: an admission rule needs a cost, not only a count; a row's key for history is the row, never the run's name.

## The CI night of 2026-11-22/23: the planner marked everything, and nine more causes (2026-11-23)
- **The planner marked everything for plumbing changes** (runs 8610, 8635, 8647; about 700 to 730 job-minutes a train round).
  Train 20 spent six full rounds, each rerunning every app's suite. Two causes: `.gitea/actions/README.md` was on the planner's
  global list, and a train dispatch has no base, so `plan_ci::choose_base` planned the whole tree (ADR 0113's whole-tree landing).
  The user stopped all CI (runs 8654 to 8661 cancelled), paused the nightly and chose graph first. **Covered by:** ADR 0117 (one
  repo graph with declared inputs per node, an unowned or unresolvable reference selects everything, and a landing run that tests
  the train's diff from main's last complete commit). Class "default owner or reach fails open" (2nd instance).
- **The verdict reader found no complete base, so every push to main planned everything** (push run 8664 cancelled). `last_full`
  needed a successful push run, and there was none since 8045 on f7bbe2b86 (2026-11-12); landings accept a FLAKY-only red (ER-12)
  while the reader needs success, so two definitions of green existed (ER-15). **Covered by:** ADR 0117 WP-4, one typed outcome
  shared by the landing and the reader; tags still need Green.
- **Local sccache was off for every agent from train 19 to 2026-11-23.** `local_sccache.rs` `level()` took the first "L0 (disk)"
  line, which is a counter line ("hits 0"), so the tiered stats never matched. CI was fine (run 8647: sccache-backend s3, 293 of 293
  hits). **Fix:** d04af7b46 (the reader takes a level's description line). **Covered by:** ADR 0090 revived, so a parser of another
  program's output is tested against captured real output (register `docs/captured-output.toml`, check C104).
- **An expired review date blocked every push.** The C50 `review_by` (Dyno shell start, ADR 0029) passed on 2026-11-22, and
  RUSTSEC-2026-0592 had done the same the day before. Each moved by a `Gates-date:` trailer to 2026-12-07 by the user's approval.
  **Covered by:** the approved time-based gates item (ER-12 amendment): a date warns on push, blocks only a push that touches that
  entry, tags and releases, and is reminded a week ahead.
- **The heavy queue held 1 s rows behind 15 to 60 minute waits** (push gates stalled 30 to 85 minutes, three times that night).
  **Covered by:** heavy admission by load and memory, with a quick lane for rows under 10 s (feat/heavy-queue-admission e6e5bfaed;
  it needs a `heavy-v*` tag and `./dev heavy-install` to take effect).
- **Long test hangs came from plain `cargo test`.** `worktree::list_clean` hung 3.5 h at 0% CPU, `ci_isolation` 18 min, and test-spawned
  `ci slot hold` processes were orphaned four times. Agents had run `cargo test --test it`, which has no nextest timeout and no
  progress watchdog (both exist). **Covered by:** rule 89, every test run goes through the bounded runner, with a hook that steers
  agents off plain `cargo test`.
- **Generated files went stale after text merges** (3 instances: train 20 ci-run golden, runs 8633 and 8634 cancelled; train 19
  `tools/paddock-dev/Cargo.lock` conflict 73f151535; train 19 notices after the notify 9 bump, 96ee947c5). **Covered by:** merge-time
  regeneration (feat/merge-regenerates) and, in ADR 0117 WP-7, generators as graph nodes with an input hash.
- **Members based on an old main conflicted** (4 times). **Covered by:** `./dev worktree add -b` bases on the open train head by
  default (feat/worktree-base-open-train 8ce4c9327).
- **d04af7b46 landed on scoped run 8663 by the user's exception.** No complete verdict exists for it and nothing is tagged from it;
  the next complete run covers it. This is a recorded exception, not a precedent.
- **Class: a default that fails open** (the global list, the base-less dispatch, the unowned file; 2nd instance) and **a gate that
  waits on a date nobody moved** (RUSTSEC-2026-0592, C50; 2nd instance).

## A test cleanup ended other jobs' processes on the shared Windows host (run 8674, 2026-11-23)

- **What happened.** Within 8.5 s on the Windows host (parallel slots s1 to s3), a Dyno test process (13:11:40.48), a Pitcrew test
  process (13:11:41.06), the crate job's cargo/nextest (13:11:44.39) and Pitcrew's own nextest (about 13:11:49) ended with exit code 1
  and no output: what `taskkill /F` gives (`TerminateProcess(h, 1)`).
- **Cause (identified, not reproduced on Windows, ER-28).** Pitcrew's supervision harness (`tests/supervision.rs`,
  `kill_leftover_processes`, run on every test's drop since 69a0c7cc7) took one look at the process table, added every process whose
  parent pid was in its set (no start-time check), and then ended each pid through sysinfo's `Process::kill`, which on Windows runs
  `taskkill.exe /PID <pid> /F` once per pid, serially. The set was mostly the fake runner's job processes, which `release_job()` had just
  ended, and Windows hands a pid on at once; the other slots' nextests start a process per test. Each victim fell within about a second
  before a supervision test ended (40.03, 41.08, 45.33, and the four tests still running at 49.0). The file's blanket
  `#![allow(clippy::disallowed_methods)]` hid the ADR 0033 ban on `sysinfo::Process::kill`. Not seen before because the Windows jobs
  only now run in parallel slots: a stale pid used to land on the same job's processes.
- **Same class in shipped code.** Pitcrew's `launch::kill_tree` and its tool-tree fallback ran `taskkill /PID <pid> /T /F` (`/T` takes
  every process whose parent pid matches, strangers that inherited a reused parent pid included), and an adopted runner was ended by a
  bare pid recorded earlier. In paddock-proc, the table joined sysinfo's parent pid with a start time read later, so a pid handed on in
  between paired a stranger's identity with the old parent link, and `kill_tree` would end it (the age check in `descendants` cannot see
  that).
- **Fix (fix/proc-tree-pid-reuse).** paddock-proc: a table entry's parent and identity describe one process (Linux: one `/proc/<pid>/stat`
  read; Windows and macOS: a start time counts only if earlier than the list, read on Windows' coarse clock); every end logs pid, start
  time, program and parent chain (ER-27); `processes_inside` finds a harness's processes by identity. Pitcrew: the harness, the runner and
  tool trees and adopted runners end by identity through paddock-proc; `taskkill` is gone from pitcrew-service.
- **Recurring:** ADR 0033's class (ending a bare pid read earlier, following parent pids without age): Chromium driver stale-snapshot
  kill (ADR 0033 regression test), Windows stale-pid kills (rule 53). Open: blanket `disallowed_methods` allows in test files hide the
  ban; a check that refuses the ADR 0033 entries under a file-wide allow is the follow-up.

## A runner counted another holder's orphans as its job (run 8694, 2026-11-23)

- **What happened.** In `app pitcrew (windows-latest)` (job 45770), `usage_follows_the_runner_and_the_processes_it_started` timed out
  on try 1 waiting for "the exited child is no longer counted" (40 s of real time, 51.1 s in all) and passed on try 2 (11.6 s). The
  status it printed showed the runner `Busy` with `usage.processes: 178` and `mem_bytes: 4211302400`: not the fake runner's one
  exited child, but a large tree that was never the runner's.
- **Hypotheses and what ruled them out (ER-28).** (1) The usage table keeps an exited pid until the next snapshot: the table is read
  again every probe tick, and one stale child gives 3 processes, not 178. (2) Windows keeps an exited process visible while a handle is
  open: the same count rules it out, and `Busy` needs a job-named child. (3) The refresh never re-ran: `until` pumps 20 s steps over
  40 s of real time, several probe ticks; the job stayed `Busy`, which is a fresh `has_job_children` answer each tick. (4) The train's
  paddock-proc snapshot change: Pitcrew's usage tree did not use paddock-proc's table at all. (5) Kept: the probe's `tree_members` and
  `has_job_children` followed sysinfo's parent pid with no start-time check (ADR 0033 WP-6, open since 2026-10-30, waived in C53). On
  Windows a parent pid outlives its process; the orphans of an earlier holder of the runner's pid (a detached server and everything it
  runs, other slots compile on the same host) named the runner as their parent. Try 2's runner got another pid.
- **Fix (fix/usage-exited-child-race).** paddock-proc gains `parent_of` (a link only from an older to a newer process, the rule
  `descendants` and `tree_fold` use, now one function `follows`), and `listing_started` plus `table_of_listing`, so a caller that reads
  its own list pairs each parent with an identity as `snapshot` does. Pitcrew's probe builds that table on every refresh; the usage
  tree, `has_job_children` and the process metas take the parent only through `parent_of`. The two WP-6 waivers and three gone C53
  baseline sites are removed. Regression tests fail on the old link: `a_parent_link_counts_only_when_the_child_started_after_its_parent`
  and `a_runner_whose_pid_was_handed_on_does_not_count_the_old_holders_orphans` ("the exited child is no longer counted", left
  `[10, 20, 21, 22]`). Identified from the job's own status line, not reproduced on Windows: Unix reparents orphans, so the link cannot
  go stale there.
- **Recurring:** ADR 0033's class, third time in two days (run 8674's harness kills, the paddock-proc pairing in 682208725, this). The
  waived WP markers are the known sites; nothing finds a new parent-pid walk. A Clippy `disallowed-methods` entry for
  `sysinfo::Process::parent` outside paddock-proc would make the class checked.

## The ownership test timed out on Windows a second time: the work was parsing in a debug build, not process starts (run 8694, 2026-11-24)

- **What happened.** `repo_model::tests::every_tracked_file_of_the_tree_has_an_owner_...` was FLAKY on the Windows runner (run 8694,
  job 45791): try 1 stopped at 60 s, try 2 passed in 18.2 s. The first fix (e348851aa) had already removed the OS placement from it.
- **First hypothesis, and what refuted it.** Process starts at about 45 ms each on Windows. Counted with `paddock_env::starts`: 29 starts
  (25 `cargo metadata`, one per workspace, and 4 git), about 1.3-2.4 s on Windows, the same for any number of files. Not the bulk.
- **Root cause (measured, docs/benchmarks.md 2026-11-24).** CPU work in the debug test build: oxc parsing about 2,200 JS/TS files without
  optimisation (0.83 s), syn parsing 428 Rust sources with each macro's tokens parsed twice, owner lookups that visited all 4,628 model
  nodes per changed file three times (0.30 s), and 137 dynamic script words matched against all 14,291 paths twice each (0.33 s).
- **Contributing cause.** The test reads the repository graph (25 `cargo metadata` runs) but was not in the ci profile's `repo-graph`
  group, so under load it ran beside the other tests that do the same.
- **Fix (fix/owner-test-windows-cost).** oxc crates optimised in the dev profile as syn already was; a macro's tokens parsed once; syn
  parses in 4 threads; a file index for the model's owners (shared crate, for every plan); glob matching over a sorted set by literal
  prefix and literal run (shared crate). CPU 7.35 s to 5.10 s, wall 22.1 s to 10.9 s median on the loaded Mac. The test now pins the
  start budget (workspaces + 4) and joins the `repo-graph` group. No limit was raised.
- **Why the logs did not show it.** nextest gives one duration per test; the phases are not logged. The measurement needed temporary
  timers. Not changed here: a whole-tree test has no phase log.
- **Class.** A whole-repository test whose cost is per file times per item, or a parser in an unoptimised build: C102's syn parse
  (2026-11-09, the syn `opt-level` in tools/paddock-dev/Cargo.toml), check_c122's quadratic walk (2026-11-18, .config/nextest.toml), this
  test's OS placement (e348851aa, 2026-11-23) and now its parsing and lookups.

## Two Debrief vitest specs timed out: the frontend job ran 29 Vitest workers outside the lane budget (run 8753, 2026-11-24)

- **What happened.** debrief.yml run 8753 (train/2026-11-23-graph, 27a7dd840), job 46355: `OutliersView > says so when nothing stands out,
  and shows engine errors with Retry` (20.8 s) and `TracesView > reports a trace without spans and failures` (21.9 s) passed the 20 s
  test timeout; the leak detector named `settle()`'s `setTimeout(0)` (helpers.ts:191) as live. Run 8695 on 727810fe9 was green, with no
  change under `ui/` or `apps/debrief` between the two commits (`git diff --quiet`).
- **Hypotheses and what ruled them out (ER-28).** (1) A wait that never re-checks (train 20's `until()`): neither spec uses `until` or
  `settleUntil`, and `until.ts` was already in 8695's tree. (2) `settle()` looping: it runs a fixed number of rounds; the live timer is
  that of a test still running, not of a hang. (3) Fake timers leaking from an earlier spec: the tests before and after each failing test
  in the same file and worker passed through the same `settle()` (4 to 11 s); two shuffled full runs (seeds 8753 and 4242, 5 workers) had
  neither test fail and no timeout. (4) A signal the stub never emits: both pass locally every run and took 7.8 s in 8695. (5) Kept:
  CPU starvation from the job's own worker count. The frontend job has no build-jobs step, so `VITEST_MAX_WORKERS` was unset and Vitest
  used `availableParallelism() - 1` = 29 workers on d-gtr9 (30 cores, 6 lanes; the other five ran rust tests and four e2e shards in both
  runs). The whole suite slowed (median 1.15x, p99 4.4x, eight tests over 15 s, a third at 20.75 s); these two mount the analysis
  workspace two and three times, so they sit closest to the bound.
- **Measured (docs/benchmarks.md, 2026-11-24 under "Worker budget").** Full suite with coverage on the dev Mac: at 26 workers the two
  tests took 4 to 6 times as long as at 5 (medians 4.96 and 5.49 s against 0.86 and 1.28 s), while the suite's wall time hardly changed.
  20 runs at 5 workers: no failure, slowest test 3.5 s. Not reproduced at the real 20 s bound on the Mac (it would take about four times
  the oversubscription of a shared machine); confirmed only at CI's headroom, scaled.
- **Fix (fix/debrief-vitest-timeouts-8753).** build-jobs in debrief.yml `frontend` and `e2e` and nightly.yml `dialog-commands`, with the
  tag rule for ./dev in their env. A conformance test (ci-actions.test.mjs, "every job that starts a Vitest or Playwright worker pool
  takes the job's core share first") reads every workflow with the yaml package and fails on a pool step (`ng test`, `vitest`, `playwright
  test`, `npm test`, `./dev ci run`, app-gates) with no unconditional build-jobs or setup-rust before it; it failed on exactly these three
  jobs first. No timeout was raised and no spec changed.
- **Why the logs did not show it.** The job prints neither its worker count nor the host's cores: build-jobs is the step that logs both.
- **Class.** ER-48, a worker pool outside the lane budget: cargo per lane (runs 8335 against 8346, 2026-11-20), Windows 3 x 8 threads
  (8335 against 8359), Vitest and Playwright defaults added to build-jobs (a080f848a, 2026-11-22) without a check that every pool job runs
  it. The new test is that check, beside the cargo one ("every job that runs cargo sets its build jobs").
- **Seen on the way (fix item, not this change).** Shuffled order (`sequence.shuffle`, seeds 8753 and 4242) fails 8 and 11 other Debrief
  tests, all order-dependent (native-feel.spec.ts, app.spec.ts, palette.spec.ts, timeline-panel.spec.ts, testing/startup.spec.ts), none a
  timeout. ER-29's nightly shuffled run would show them.

## The runner does give a Windows job a job object; macOS is the gap (2026-11-21, ADR 0112)
- **What was wrong:** the lesson "Job processes (ER-14)" of 2026-11-21 (`feat/lessons-check-and-job-cleanup`) says the host runner
  gives a job no process group or job object that its end closes, and that a Windows job object per job "needs the runner's
  cooperation, which it does not give". Read at the tags we run (v5.4.1 on the Mac, v6.0.1 on Windows, from job logs 43808 and
  43703), the runner puts every step of a job into one job object per job and terminates it in `Remove` at the job's end
  (`internal/pkg/process/group_windows.go`, gitea/runner #1080). So on Windows a job's processes already end with the job. The
  marker cleanup's "not measured" there stays until a positive control on the real runner measures it (ADR 0112 WP-1).
- **The real gap is macOS:** each step leads its own process group, which the runner signals only on cancel; at the job's end it
  kills by `RUNNER_TRACKING_ID` in the environment, and macOS shows no environment of a program Apple ships (measured on 27.2.1:
  `/bin/sleep` hides it, an ad-hoc signed copy shows it). A bash script left by a step that ended normally lives on.
- **Lesson:** read the other program's source at the version that runs before writing what it does not do; the claim came from a
  note about the step's own job object (`slots.rs`, whose note names only that one; ADR 0112 WP-7 adds the job's), not from the job's.
- **Class: an owner ends but not what it started** (82d5ee496, ADR 0103, c528dbfb1): ADR 0112 makes the job the unit.

## The graph train's landing runs (ci.yml 8830, debrief.yml 8831 on 47a27bf1f): a graph reader outside the repo-graph group again, and fix items (2026-11-24)

- **What happened.** `repo_model::code::tests::on_the_real_tree_every_read_candidate_parses_with_syn` was FLAKY on the Windows runner
  (job 47457): try 1 stopped at 60 s while the ownership test, which reads the same graph, was running beside it; try 2 passed in 23.4 s.
  It blocks: repo_model is new in the train (ER-12).
- **Cause.** It reads the repository graph (`plan::read_graph`: 25 `cargo metadata` runs, one per workspace) but was not in the ci
  profile's `repo-graph` group, so under load it queued on cargo's lock beside the other readers. The ownership test's identical failure
  in run 8694 was fixed by joining the group, one test by name; nothing found the others.
- **Fix (fix/graph-train-r5-repo-graph-group).** Every test that runs `cargo metadata` joins the group, found by measurement, not by
  reading call chains (`read_graph` is reached through `plan_for`, the generators, the gates and the `./dev` binary): a full ci-profile run
  under a logging `cargo` found 15 tests outside the group, 7 of them over the real tree (docs/benchmarks.md, 2026-11-24, "which
  paddock-dev tests run cargo metadata"). After the change, 0 of 1028 calls come from outside the group. No limit was raised.
- **Class (ER-21, second instance).** A test that reads the repository graph but is outside the `repo-graph` group: the ownership test
  (run 8694, fix/owner-test-windows-cost) and this one (job 47457). Proposed check, not built here: nextest exports `NEXTEST_TEST_GROUP`
  and `NEXTEST_PROFILE` to every test (and a `./dev` the test starts inherits them, ER-47), so the one place that reads the graph
  (`plan::read_graph`) can refuse to run under the ci or member-audits profile of paddock-dev unless the group is `repo-graph`. A new
  reader then fails on its first run on every OS, with the next step named, instead of flaking under load. About half a day with its
  tests and positive control. Open design points for the coordinator: it puts a test-profile condition into the tool's code; and it
  must start report-only (ER-41), but nextest does not show a passing test's output, so a report-only warning would go unseen.
- **The macOS timeout, blocking (fix/graph-train-conformance-line-test-cost).** `ci_run::tests::adding_a_check_changes_no_golden_row_
  but_the_rest_of_the_conformance_line_does` was stopped at 60 s on both tries in job 47411 (H') and again in the full run 8843 (job 47644,
  fe331ca55), each time beside two heavy jobs on the same Mac (47415 and 47396; then 8843's WebKit reference apps and 8844's macOS rust
  tests). Alone on the same runner it took 12.6 s (run 8838). C167 ruled out. Two parts: the host layout (8 test threads on a 4-core share,
  heavy jobs beside each other; feat/test-cost-classes, ADR 0121) and the test's own work. Its work, measured by CPU time (docs/benchmarks.md,
  2026-11-24): 91% building the CI model, four whole builds, though it reads ci.yml's rows only; the train made each build 11% dearer
  (the steps it added to the workflows, times the matrix legs: real work, nothing repeated). The cut builds from ci.yml alone, with one full
  build kept as the control that no row is lost (positive control: the control fails when the narrowing keeps no workflow): CPU 8.7 s to
  4.9 s median, below main's 10.5 s. No limit raised.
- **Fix items from the same runs, not blocking:**
  - Debrief `[chromium] e2e/annotations.e2e.ts:92` "plugin marker kinds are listed read-only with their owner, can be switched off and
    restyled", FLAKY (job 47419): `toHaveClass(/off/)` on the `net.decryptology.windows/app-crash` row of the "Plugin marker kinds" table
    found no element (line 102), 27.7 s; the retry passed in 23.0 s. Markers manager and MarkerProfile, which the train does not touch.
  - Debrief WebKit FLAKYs (job 47430, 1 of 133 runs each in the flake history): `e2e/about.e2e.ts:43` "Help menu opens it too" failed in
    `openApp` (e2e/app.ts:45, the timeline lane not visible within the 5000 ms floor of the load budget; 20.8 s, retry 15.0 s), and
    `e2e/home-narrow.e2e.ts:70` "nothing overflows at 320 px" failed in `openHome` (no `.finding` within 5 s; 13.3 s, retry 10.3 s). The
    train changes `openApp` only after line 46 (the dock wait), not the wait that failed.
  - Debrief `bundle (macos-latest)` failed in `hdiutil` (job 47424) after the Mac runner's desktop session crashed at 02:33Z; rerun on the
    final head.
  - The demo release workflows (`shell-demo-release.yml`, `workbench-demo-release.yml`) have no runner-wait first job, so a train's
    dispatch of them waits in `./dev ci dispatch` instead of in the run.
  - The train's worktree lacked `apps/debrief/.cargo/libduckdb.toml`, so the gen check needed `fetch-libduckdb.sh` by hand first.

## Whole-repository tests on a loaded host: a cost class per test instead of names in lists (ADR 0121, 2026-11-24)

- **Class (ER-21, seven instances).** A paddock-dev test that runs `cargo metadata` or reads the whole real tree fails a landing run on a
  loaded shared host with no product bug: runs 7787, 8138, 8694 and 8830 (two jobs), and the live-test waivers of 2026-11-11 and
  2026-11-18. Each was fixed by naming one test (a waiver, one more name in the `repo-graph` filter), and nothing found the next.
- **Two causes.** Cargo's package-cache lock (graph readers queue on it) and CPU: on the shared Mac a job has 8 test threads on a 4-core
  share (the ER-48 exception, measured for tests that mostly wait); whole-tree tests compute, so eight at once over-subscribe it.
- **Mechanism.** The test function's name declares its class (`graph_`, `tree_`); one class table in `.config/nextest.toml` gives each
  class its group, two threads per test and its budget; every `cargo metadata` start charges the graph class at run time (reported under
  every profile; it refuses only from the step that records its first green CI run, ADR 0121 D3); `./dev ci test-cost` reports an unclassed test over a quarter of
  its stop from nextest's own output.
- **Lesson.** A list of test names is a record of the last failure, not a rule: declare the property on the test, put the policy in one
  place, and check the declaration by what makes it true (the lock's group at run time, the cost from the run's own timings).

## Active apps: train and branch CI run the foundation only (feat/app-ci-pause, 2026-11-24)

The user chose to run the foundation first and bring the apps back one at a time (docs/ci-active-apps.toml, docs/ci-schedules.md
"Active apps"). The first design paused apps per tier in each `paddock.ci.json`. On the same day it was replaced by one active set
that the nightly ignores: one file the coordinator edits, and no tier `if:` lines in five workflows (KISS). **Lesson:** a switch that
many readers need lives in one file with one accessor; a per-app field would have been read by every reader through every contract.

**Open fix item: the nightly does not count as an app's full green run for its tag.** `ci verdict` reads only the named workflow's runs
(ci.yml for a leg app), and the nightly's ci.yml call runs inside nightly.yml. Until the reader also reads the nightly's called
ci.yml jobs (or the nightly writes a verdict of its own), a tag of a ci.yml-leg app needs the app active and a green ci.yml run on the
commit (`ci verdict --tag --app`). debrief.yml's own nightly run already counts for Debrief.

**Open fix item: the train dispatch guard does not read the nightly yet.** `active_apps::classify_nightly` sorts a red nightly into
train-stopping failures (foundation, active apps) and inactive apps' fix items; the green-main guard that refuses a dispatch on the
first and records the second (`ci fix-items`) is part of the queued green-main work.

## The long paddock-dev test hangs had one cause: a test moved its process into a temporary folder (2026-11-23, fix/bounded-test-runs)

- **Cause.** `check_c129::a_control_holds_in_a_repository_whose_lists_differ_from_its_own` called `std::env::set_current_dir` into a
  temporary repository (since 91db3611f, 2026-11-16), relying on nextest's process per test. Under a plain `cargo test --test it`
  every test shares one process, so once that folder was removed every later child (git, node, bash, the tool itself) started in a
  deleted folder. git's start-up calls getcwd, and macOS's libc then falls back to reading the parent folder entry by entry and
  `fstatat`-ing each one, looking for an inode that no longer exists. The parent is the user temp folder, which held about 992,000
  entries (about 71% of a 400,000-entry sample are `x9-fixture-*` folders from before the conformance helper fix, dated 2026-11-20).
  Each git start took 20 s to over 2 min of disk work, 14 at once (disk0 at about 32,000 operations a second, 125 MB/s of 4 KB
  reads). That was `worktree::list_clean` at 3.5 h (the test process waits at 0% CPU while its git children are in disk wait),
  `ci_isolation` at 18 min, and the live-tree checks, `build_jobs` and C130's git-repository tests failing together.
- **Reproduced** (plain libtest harness, 14 threads, the it binary run directly): the full suite stalled at 81 and at 142 finished
  tests, with 14 `git rev-parse` children in state U and `sample` showing `init_git -> strbuf_getcwd -> __private_getcwd -> fstatat`.
  A/B with `--test-threads 1`: `worktree::list_clean::clean_dry_run` alone took 1.1 s; after the C129 test it was stopped at 300 s;
  with the fixed test it took 1.0 s. The full plain run with the fix finished in 161 s (723 passed; the 8 `pre_push` failures are the
  missing `CARGO` variable of a binary started without cargo, not a hang).
- **Fix.** The test runs the built binary with `current_dir` set to the repository and reads the control from its JSON report.
  `std::env::set_current_dir` is now a disallowed method in `lint/clippy.toml` and every copy (positive control: a planted call fails
  clippy). Rule 89's hook (`no-plain-cargo-test`) refuses plain `cargo test` (except `--doc` and `--no-run`), so a test's process-wide
  change cannot reach another test.
- **Orphaned slot holders.** `ci slot hold` processes started by a test lived on after nextest stopped the test, because their job
  folder (a temporary folder) was never removed and their cap is 3.5 h. Every TestCommand now sets `PADDOCK_LIFELINE_PID` to its test
  process (`paddock_env::lifeline`), and the holder ends at its next look when that process has ended (`HoldEnd::LifelineGone`). The new
  test was red first (60 s, "slot s1 never became free") and is green in 0.6 s.
- **Two tests that were too expensive under load.** `os_scoped::a_new_skip_or_only_entry...` ran C155 five times over a copy of
  `crates`, `apps` and `tools/paddock-dev`. It now copies only `crates`, as do its three siblings that only touch `crates`: 31.5 s to
  9.4 s at load about 25. `ci_run::tests::adding_a_check_changes_no_golden_row...` built the whole CI model four times (2.2 s each in
  a debug build). It now builds the edits from ci.yml alone, after checking that this gives the full model's rows: 8.7 s to 5.0 s.
- **Not done.** The temp folder still holds about a million stale entries. Removing old `x9-fixture-*` and other `paddock-*` folders
  is the user's housekeeping decision. Other suites still make temp folders that a killed run leaves behind (`paddock-isolation-*`
  about 17,000 in the sample, from the shell tests of job-isolation.sh).
- **Open fix item: `worktree::concurrent::two_adds_of_one_path_make_it_once` lost a round with exit 1 instead of 4.** In 1 of 5 full
  nextest runs at 4 workers under load (15-minute load 21 to 30, 4 CPU burners, sweep run 1 of fix/bounded-test-runs), round 2 ended
  `[0, 1]`: one add won and the other failed instead of being refused. Stressed alone it passed 60 of 60 (4 workers, load about 17) and
  120 of 120 (8 workers, 6 burners, load 31 to 37), 720 rounds in all, so the cause is not confirmed (ER-28). The test discarded both
  programs' output, so the loser's error was lost; it now prints both outputs in the failure. A further stress with that output in place
  (fix/bounded-test-runs-2, 125 iterations x 4 rounds = 500 rounds, 8 workers, 6 CPU burners, load 15 to 31) passed 500 of 500, so 1,220
  rounds alone have not caught it. Next step: read the loser's message from the next failure.
- Sweep after the fixes (fix/bounded-test-runs, Dev Mac, 4 workers, 4 CPU burners, the run starting only at a 15-minute load under 30):
  6 full nextest runs of paddock-dev. 5 passed in full (2580 or 2587 tests, 277 to 544 s); 1 had the failure above. No slot holder
  of ours was left after any run (3 `ci slot hold` processes after run 3, while the train's CI shared the Mac, are not attributed).
- Class "process-wide state changed by one test reaches the others under the plain harness": 2nd instance (1st: `set_var`, ADR 0100
  amendment, 9ac185c24). Covered by the clippy bans on both and by rule 89's process per test.

## The graph train's landing (ci.yml 8869 on cdd4c3d10, push run 8888 reused it): landing notes and fix items (2026-11-24)

- **Landed.** ci.yml run 8869 on cdd4c3d10 was full green, and the push to main (run 8888) reused it (ER-49). Train 2026-11-25-a records
  8869 as ci.yml's first green scope run (`./dev ci scope-record --workflow ci.yml --run 8869`, docs/ci-scope-first-runs.toml) and deletes
  the plan job's old `plan verdict:` block in the same commit, so `./dev ci verdict` now decides ci.yml runs on the declared scope (ADR
  0113, ER-41). The first `scope-record` at 15:15 was run outside the train's tree and was lost; it was run again in the train.
- **A since_run round never reruns a job whose `needs` passed in the original run, nor anything that depends on it (class; fix item).**
  The plan job of debrief.yml 8839 (on fe331ca55) selected `bundle (macos-latest)` ("the whole job reruns"), but `bundle` needs
  `rust-lint`, which a round skips because it passed in 8831, and a job with a skipped need is skipped, so the bundle never ran (all three
  legs skipped). A survey with the YAML parser of every workflow that takes `since_run` (ci.yml, debrief.yml): ci.yml has no job that
  needs more than `plan`; in debrief.yml `bundle` is the one selectable job with that shape (`tauri-smoke` has the same kind of needs, but
  its `if` already tolerates a skipped need, the model for the fix); `release` and `nightly-mark` run only on tags and schedules. The
  full run 8844 gave the bundle verdict instead.
- **A since_run filter that selects nothing must fail closed, not warn (class; fix item).** The round ci.yml 8868 (since_run=8843, on
  cdd4c3d10) reran `paddock-dev (macos-latest)` with `test(=ci_run::tests::adding_a_check_...)`, but ADR 0121 (9a4d16f9b, in the same
  round) had renamed it `tree_adding_a_check_...`. The workflow warns on a filter that matches nothing, so the leg would have passed
  without running the test. 8868 was cancelled and the full run used instead. Fix: map failed tests through renames, or refuse the round
  with an `::error::` naming the missing test; the queued failed-only dispatch guard checks that the round ran each failed test.
- **Fix items, not blocking:**
  - `repo_model::code::tests::on_the_real_tree_every_read_candidate_parses_with_syn` took 29.8 s alone on the Windows runner (ci.yml 8838,
    job 47580) against its 60 s budget: half the budget with no neighbour. For the test-cost work (ADR 0121).
  - `./dev ci dispatch` prints no run id, with `--json` either; a caller finds its run again by head sha and workflow, against ER-51.
  - App failures in the landing runs, non-blocking by the user's decision of 2026-11-24 (app CI off until the foundation is done):
    `app spotter (windows-latest)` FLAKY `spotter-render::real_browser a_missing_element_times_out_as_failed` (8843, job 47674: panic at
    real_browser.rs:179 after 20.3 s, the retry passed in 17.4 s; the train does not touch spotter-render); Debrief WebKit
    `e2e/context-actions.e2e.ts:76` "mask dialog previews the replacement and saves" FLAKY (debrief.yml 8844, job 47663: the first row
    still unmasked within 5 s at line 90, 38.2 s; the retry passed in 26.5 s; the train touches only the dock and navigation services).
    debrief.yml 8844 was cancelled once it was no longer required; no installer runs.
  - The landing was judged on foundation jobs only: `./dev ci dispatch` and the plan had no switch to leave app legs out, so the normal
    ci.yml run was dispatched and its `app *` and WebKit reference-app jobs were not judged. feat/app-ci-pause (train 2026-11-25-a) adds
    that switch (docs/ci-active-apps.toml).
- **Seen while assembling train 2026-11-25-a (fix items):**
  - The lessons merge driver (`./dev merge lessons-driver`) puts back the blank line that union merge drops only before a `## ` heading.
    A section that starts with a plain paragraph heading (docs/rules-timing-and-report-visibility's "Measuring and reporting
    (2026-11-24)") lost its blank line in its merge into train 2026-11-25-a (the member was then taken out for C100: its rule text names
    `./dev bench`, which does not exist yet). Third instance of the class "the lessons file loses blank lines in a union merge" (2026-11-21
    section above; the driver fixed the `## ` shape only). Fix: restore the blank line before any block the union appended, or require
    every appended block to start with `## ` (conformance).
  - `./dev wait --pid <p> --max <d>` counts `--max` from the process's start, not from the wait's start: a wait with `--max 2h` on a gate
    that had run 1 h 51 min ended after about 8 minutes with "gave up after 2h".
  - Member 3's gate took about 4.5 hours, most of it queue time in the heavy queue (doctest rows queued up to 1624 s each, behind another
    agent's pre-push), and its gen row `notices-dyno` was NOT MEASURED because the train worktree had no `node_modules`: `./dev worktree
    add` does not run `npm ci`, so an integrator must run it before the first gate.

## Assembling train 2026-11-25-b: fix items (2026-11-24)

- **A fresh worktree lacks what the gates need (third instance, class).** Train 2026-11-25-a's gen row `notices-dyno` was NOT MEASURED
  for want of `node_modules`; train 2026-11-25-b's `ts-debrief-wire` failed to link (`ld: library 'duckdb' not found`: no
  `apps/debrief/.cargo/libduckdb.toml`, written by `cargo xtask libduckdb`), and `publish-dry-run` was NOT MEASURED for want of
  `ui/dist/paddock-ui` and then `ui/dist/paddock-e2e`; the graph train had the libduckdb miss too (section above). Fix: `./dev worktree
  add --profile gates` prepares them itself (`npm ci`, `cargo xtask libduckdb`, `npm run build -w ui`, `npm run build:e2e -w ui`), or each
  gen row names the exact setup command in its NOT MEASURED line.
- **A gate row that runs nextest keeps only its exit code.** Both `member-audits` failures on this train (`exit 100`) named no test in
  the gate's log or JSON, so the profile had to run again to learn which test failed. Fix: the row keeps nextest's failed test names and
  their panic lines in its output and JSON.
- **A build folder inside the checkout.** A gate built tools/wiki into `tools/wiki/target` inside train 2026-11-25-b's worktree (319 MB);
  it showed as untracked once chore/cut-ci-and-gates deleted tools/wiki with its `.gitignore`. Builds never write inside the checkout
  (ER-51): the row that builds a workspace passes it a build folder outside.
- **Members fixed on the train (by the coordinator's call, small and deterministic):** feat/gates-active-apps failed C122 rule B in its
  new `tests/it/doctests_off.rs` (a `.replace('\\', "/")` path fold, both tries), fixed with `paddock_testkit::path::text`;
  chore/conformance-flip-and-drop's new C123 sample named the binary's env name as text, so the dev_bin audit failed, fixed by joining
  the name as C123's own samples do. Both were the members' own code, which their branch pre-push did not run (member-audits runs on
  the merged tree only).
- **Skipped:** feat/check-result-reuse (f67b7f6a1, based before the push gate's rework) conflicts in `pre_push/exec.rs`: its reuse hook
  calls the BudgetClock model that the train's push gate no longer has. It goes to train c after its branch merges main.
- **Train 2026-11-25-a landed on a narrowed run (ER-15; the coordinator's call, option A).** Its full ci.yml run 8983 on 627b28afc was
  green, but its plan declared `"ran":{...,"whole":true,"os_full":false,"smoke":["icons"],"affected":[]}` against
  `"need":{...,"whole":true,"os_full":true,"smoke":[],"affected":[]}` (inactive: every app): the train changed shared steps of ci.yml's
  `icons` job (`step:ci.yml#icons/1,2,6`), so the graph planner ran icons in smoke mode (phase `installed`). Main was fast-forwarded
  to 627b28afc on 8983 and the push run (8984) plans icons whole; `ci reuse` does not reuse 8983, and `ci fix-items` recorded nothing
  (8983 had no FLAKY test). Two fix items, queued for train c with the dispatch guards:
  1. `./dev ci verdict` prints an empty reason for a smoke-narrowed run: "only partial: 8983 ()".
  2. The landing run's scope and a push to main's need disagree for a job reached only through its steps (smoke in the run, whole in
     the need), so a landing run that ran exactly what its diff planned is never complete and the push to main runs again. That breaks
     ER-49's one definition of "complete" shared by the landing and the reader.
  - Train 2026-11-25-a's landing run ci.yml 8976 (plan job 48889) could not save the escape monitor's selection record:
    `::warning::the selection record of this plan was not saved (git push origin refs/paddock/plan-records/*:refs/paddock/plan-records/*:
    fatal: could not read Username for 'http://172.16.1.220:7400': No such device or address); the next nightly counts this commit as
    not measured`. The plan job pushed the refs with no credentials over the http remote. A token for it was the wrong fix: train y's
    push, with the token, was refused too ("User permission denied for writing"), because ci.yml is read-only by design
    (`permissions: contents: read`; no job writes to the repository). **Resolved (user, 2026-11-27):** the record is an Actions artifact
    `plan-record` of the plan job's own run (14 days), read by the nightly through the Actions API; the refs, the push and the prune are
    deleted (ADR 0117 amendment `0117-plan-records-artifact-2026-11-27.md`). Class: a mechanism that needs a write path in a workflow
    that is read-only on purpose; check that a new store fits the workflow's permissions before wiring it.
  - The same plan printed its `::notice::inactive:` glued to the end of that warning: `eprintln!` writes a line's text and its newline
    as two writes, and the runner merged the notice from standard output between them. Fixed in this train (`log_text::write_line`,
    one write per line, for the plan and the eleven `|l| eprintln!("{l}")` log closures). Still open: the other `eprintln!` calls with
    inline formatting have the same two-write shape; a clippy `disallowed-macros` ban of `eprintln!` in paddock-dev's sources, with
    `log_text::eline` as the replacement, would cover them.
- **Amendment (the user, 2026-11-24: "Test should run no matter the load").** A wall-clock stop is a hang backstop, never a performance
  limit: tiers of 300, 900 and 3600 s set from a test's own time times the worst measured contention (15, jobs 47411 and 47644), asserts
  on elapsed wall time listed as fix items, and a per-test progress guard (no CPU time and no output) as the hang detector.

## WebKit traces on macOS take screenshots that can fill the WindowServer (ADR 0120 H2, WP-0, 2026-11-24)

- **What.** ADR 0120's H2 reads Playwright issue #43066: WebKit trace screenshots taken while the display sleeps fill the
  WindowServer until it aborts, and every process connected to it ends (TN2083). The runner shares the user's WindowServer, so one
  CI trace could end the user's session. H2 does not exclude H1 (the browser count); the cap bounds H1, WP-0 removes H2's trigger.
  Not confirmed as the cause of the incident: the logs of a repeat (WP-3) decide that.
- **Fix.** `paddockTrace(browserName, platform)` in `@decryp7/paddock-e2e` (`ui/projects/paddock-e2e/src/trace.ts`) returns
  `{ mode: 'retain-on-failure', screenshots: false, snapshots: true }` for WebKit on darwin and `'retain-on-failure'` everywhere else.
  The `webkit` project of the preset and of the Debrief, Dyno, Pitwall and Spotter configs use it. CI's `e2e-webkit` job (the
  macOS host) holds `caffeinate -d -i -w $$` for its Playwright step, with the pid kept and killed on exit (ER-51).
- **Rule of thumb.** A new Playwright config gets its WebKit trace from `paddockTrace`, never its own `trace:` line for WebKit.
- **Class (ER-21).** Recorded as an instance of: a CI step on the user's shared macOS session that can take the whole session down
  (ADR 0120). Earlier instances: the 2026-11-23 session crash (hdiutil failure after the Mac runner's desktop session crashed, train
  18's fix item).

## Nightly 1812: two paddock-dev tests failed only on the host runners (run 9021, 2026-11-25, fix/nightly-1812-paddock-dev-windows)
- **What.** The nightly tests every paddock-dev test on every OS (`os_full`), so tests that branch and train runs keep on Linux ran on
  the host legs for the first time since they landed on 2026-11-23. (1) `plan_graph_ci::the_plan_job_log_and_outputs_under_the_graph_planner`
  (Windows, both tries): "the fixture's app job". `* text=auto` checked the golden fixture's `ci.yml` out with CRLF, and the test's
  edit searched for `\n`. (2) `repo_graph_net::graph_train_replay_has_no_unlisted_narrowing` (Windows: "not 0" members; macOS: unknown
  revision): the host legs' kept clone is fetched with `--depth=1` (ADR 0025). On Windows the slot's clone still held the range's
  objects from earlier fetches, so `git rev-list` cut at the shallow boundary listed 0 commits without an error.
- **Fix.** The fixture edit works on either line ending (`app_job_reads_any_app`, regression test with a CRLF copy).
  `replay::members` refuses a shallow clone with its cause (it also serves `./dev plan --replay`), regression test
  `members_of_a_shallow_clone_are_refused_not_listed_short`. The replay test is Linux only (`#[cfg(target_os = "linux")]`, ER-52): it
  is OS-independent and only the Linux legs check out the whole history. A cfg, because the nightly ignores `hostTests`; a
  warn-and-return on a shallow clone would show PASS for a check that did not run (ER-33).
- **Rule of thumb.** A test that edits a checked-out text file normalises line endings first. Code that reads the real history checks
  `is_shallow` before trusting an empty answer; an OS-independent test that needs the history runs on Linux only.
- **Class (ER-21).** CRLF checkouts that break text tests on Windows: the third instance (see the Windows-portability lesson and the
  dyno-helper-service CRLF lesson). Proposed to the user: check out LF on every OS (`* text=auto eol=lf`, `*.cmd` stays CRLF).

## Mechanisms grew back after the cuts of 2026-11-11 (2026-11-24)

- **Class (ER-21).** Over a dozen new mechanisms were proposed or approved in one day: quarantine, C167, C168, dispatch guards, guards A1-A7 and B1-B2, train-first priority, worktree leases, host inventory, nightly issue filing, test cost classes and a CPU watchdog. The cuts of 2026-11-11 (plain ADRs, one review round) had grown back.
- **Cause.** The rules only ever added: ER-21 redesigns, ER-37's complete option for foundation work, and shrink-only lists for exceptions but not for checks.
- **Rule.** The minimum simplest complete fix, and a redesign only if it is necessary for the long term (ER-44). Four brakes enforce it: one in, one out (ER-37), sunset by default with a review date (ER-41, ER-46), simpler first (ER-21) and a monthly independent cut review with a drop list (ER-36).
- **Lesson.** A rule set that can only add will grow. A new mechanism names what it removes, and every report-only one expires unless it caught something real.

## Incidents behind the engineering rules ER-1 to ER-51 (moved from the generic rules repo, 2026-11-24)

The engineering-playbook repository is project-agnostic. These are the original texts of every rule that carried a Paddock incident,
run id, ADR number or date, copied verbatim from engineering-playbook commit 77c4b23 (RULES.md and PRINCIPLES.md) before they were
made generic. The generic rule text stays in that repository; its incident detail lives here, and docs/rules.md cites the ER numbers.

### RULES.md: ER-1

- **ER-1. One release at a time.** Release-critical work comes first. Other apps or tasks may progress in parallel only while load and CI capacity allow, and only if they don't change shared code the release depends on. Once a train carries a release, that train and the trains ahead of it are frozen: they take only fixes for their own CI failures, new tooling waits for the next train, and tooling work in progress is capped (finish open branches before starting new ones) while the next release's prep keeps moving (user, 2026-11-20). Why: the real limits are attention, machine load, CI runners and conflicts in shared code, not the number of apps; on 2026-11-19 Dyno was ready but stood behind two trains that kept taking tooling members, with about 10 tooling branches in flight.

### RULES.md: ER-2

- **ER-2. Every agent works in its own git worktree,** created, locked with an owner note and claimed through the project's one worktree tool, with its own build directory and its own test ports. Only its owner, or the coordinator after the owner has ended, unlocks it; no cleanup removes a locked worktree, and "pushed and clean" is not "unused". Merges into trains and main run in the integrator's locked worktree. The main checkout stays on `main` for the coordinator's fast-forwards. A guard hook is planned (Paddock RT-7) to refuse an unguarded `cd` (one not followed by `&&` or `|| exit`), an agent's git writes and edits outside its own worktree and scratch folder, and the coordinator's other git writes in the main checkout; until it exists the rule rests on the agents and the coordinator; a probe of the main checkout runs at every landing. Why: parallel agents overwrite each other's files and builds otherwise, and on 2026-11-10 a cleanup removed a live agent's worktree and its `cd ...; git merge` then merged into the main checkout's `main` (scripts/worktree.sh (engineering-playbook/scripts/worktree.sh); Paddock ADR 0083).

### RULES.md: ER-36

- **ER-36. Always improve how the work is done, for speed and quality together.** After every batch, incident, review round or slow step, ask what made it slow or let a defect through, and change the process, not only the instance: automate a step done by hand twice, run independent work in parallel within the machine's load, run only what a change needs (and the full suite once), move each check earlier (on the machine before CI, a failing test before the fix, a review before landing), remove waits, hand-offs and round trips, and give agents the permissions and tools a reviewed step needs instead of routing it through a person. Record each change as a rule, lesson, tool, hook or brief template so it holds next time. Never buy speed with quality: gates, independent reviews and failing-first tests stay; make them faster instead. Why: on 2026-11-08 the user asked for this as a standing rule; that day one red main, agent pushes blocked by permissions and serial landings cost hours, while independent reviews found real defects in nearly every branch, so both halves matter. Hooks that judge an agent's text (the planned recurring-line guard `.claude/hooks/recurring-guard.sh` in Paddock) only warn; hooks that guard state (the cd guard, safe-remove) still block (user, 2026-11-12). Details: checklists/speed-and-quality.md (engineering-playbook/checklists/speed-and-quality.md). Monthly cut review (2026-11-24): once a month an independent reviewer measures each check, register, hook, workflow and tool for cost against what it caught, and gives the user a drop list. Why: see ER-21, 2026-11-24.

### RULES.md: ER-44

- **ER-44. A complete fix, not a quick one.** The principle: the minimum simplest complete fix, and a redesign only if it is necessary for the long term. The fix is the smallest, simplest change that removes the cause completely, with its registered copies; "complete" means the cause is gone, never more machinery around it. ER-21, ER-36, ER-37, ER-41 and ER-46 are how this is enforced. When a review or an incident finds the cause, the fix that removes it, and its registered copies, land in the same round. No "minimal now, real fix later". Ask the user only when the complete fix costs more than 1 agent-day beyond common practice (ER-37). Why: the user said so on 2026-11-16, after a slowdown fix was split into a small part and a deferred root fix.

### RULES.md: ER-7

- **ER-7. In a branch run only the affected tests** (touched modules, touched specs, related end-to-end files; one browser engine). CI runs the foundation (shared crates, shared UI packages, tools) plus the active apps, the apps in the current release set; the nightly runs everything (user, 2026-11-24). Doctests are off; a crate turns them on only if it is published for others or its docs become a real user guide (user, 2026-11-24). Why: the machine is shared and full suites are slow.

### RULES.md: ER-8

- **ER-8. Run the full suite once on the combined result** before a local build or release, plus CI. Every merge into a train or integration branch also runs, at merge time, the checks that fail only on combined code (workspace-hack, publish dry run, conformance), not first in the full CI run. The gate runs on each member's merge (the fast gates on the combined tree, diffed from the train before it), so a member that fails them is taken out and sent back to its author before the next member is merged, not fixed on the train; tests stay once per train (Paddock ADR 0098). A member's one short review runs at the same time as the train's CI, not before the merge: a P1 cancels the train's run and pulls the member, so a review never delays a green train. One independent review, then fix and land; a second round only for security code or a P1 finding (user, 2026-11-11). The next train is assembled during the current train's CI, on top of the running train's head, and re-merges that head when it lands, so the next CI starts at once. A train's full run covers the foundation plus the active apps; the nightly runs the rest (user, 2026-11-24). Why: interactions between branches only show on the merged tree; on 2026-11-12 a publish cycle, workspace-hack drift and C53/C71 failures in a train first showed in the full CI run; on 2026-11-13 eight fixes on train 8 were combination failures that each branch's own checks had passed. On 2026-11-16 train 12's release gates repeated the tests of the full CI run and cost about 77 minutes of the one Mac runner, while the review before each merge and the assembly after the green run were waits with nothing running.

### RULES.md: ER-9

- **ER-9. Fix everything locally first; CI confirms,** it is not where failures are found. Lint and type-check the touched files before every push. Before pushing shared or cross-platform code, also run the affected tests on Linux (a local Linux VM or container), not only on the dev OS, and the Windows tests where paths are compared; at the least type-check the Windows target (`cargo xwin check` or the project's equivalent). Before a branch joins an integration branch (a train), its affected Linux tests run in a fresh CI-like clone (no repo-local config, the CI environment variables, the CI user, CI's file system), not only on the dev OS plus a cross-compile; the Windows and macOS tests run on their own runners in the train's CI, with no separate Windows member check (user, 2026-11-24). "Every target OS" means the OS a test's code behaves differently on: a test that does not depend on the OS runs on Linux alone in every kind of run (branch, fix round, member check and train landing), an OS-specific test runs on its own OS, a check flags OS-specific code not marked for its OS, and a full nightly run on every OS is the net (user, 2026-11-22; Paddock ADR 0080 amendment). Trains have 3 to 4 members, and a red member is pulled out so the rest land. When one app's flakes make a second round red, that app's members are pulled at once (a revert of their merges), not after a third round, and return as a revert of the revert once its full local sweep is clean (user, 2026-11-19; Debrief's WebKit flakes held train 14 for two days). Why: every push-to-see round trip costs minutes of shared runner time. Paddock train 12 spent about 17 h in red CI rounds (runs 8138, 8147, 8152, 8154), all Linux- or Windows-only, and one member's bug held nine. A Mac-only run missed the Linux-visible causes of a red run on 2026-11-04 (root user in the CI containers, font metrics, a software rasteriser; Paddock run 7485, fixes b4dda40d5). In a repository with several projects, CI selects by a dependency graph with declared inputs per project (code, data it reads, scripts it runs, config), and a file or reference that is unowned or cannot be resolved selects everything (fail closed), never nothing; a file counts as plumbing only when the graph declares it so (user, 2026-11-23). Why: on 2026-11-23 Paddock's planner marked everything for a README in the actions folder that sat on a global list, and a train dispatch with no base planned the whole tree; train 20 spent six full rounds of about 700 to 730 job-minutes each (runs 8610, 8635, 8647).

### RULES.md: ER-10

- **ER-10. When CI fails,** fix and re-run only the failed tests locally and push once; never push fix by fix to see what CI says. After a CI run fails, each fix round reruns only what failed in the last run: the failed jobs, and inside them only the failed tests (with a nextest or vitest filter) where the job's runner supports it. Jobs and tests that passed aren't rerun during fix rounds. Use "rerun failed jobs" on the same commit only to retry a suspected flake, never to turn red green (ER-12). When every round is green, run the full affected plan against main once on the final tree (ER-8); that run catches anything a fix broke elsewhere. Then land. Nothing lands without that full green run. The planner is getting a mode for this (`./dev plan --since-run <id>` lists the failed jobs and tests of a run, a train-3 item); until it exists, the coordinator builds that list by hand. Why: one push with all fixes is one CI run instead of five; on 2026-11-09 each full re-run of a combined train cost about 35 minutes of every runner, while the fixes touched a few jobs.

### RULES.md: ER-49

- **ER-49. Test a commit once.** A commit that already has a complete green CI run is not run again by itself: the post-landing push to main, a re-dispatch and a tag build reuse that verdict through the one verdict reader (ER-15). A new run happens only for a new commit, or once to retry a suspected flake (ER-10, ER-12). Why: on 2026-11-20 the push of Paddock train 15 to main started runs 8341 and 8342 on e0fd0f511, which 8335 had already tested in full; they held every runner until cancelled. A landing run tests the train's diff from main's last complete commit and the push to main reuses its verdict; nightly and tags test the whole tree. "Complete" has one definition, shared by the landing and the reader (ER-15), so a landing never accepts a red the reader refuses or the reverse (user, 2026-11-23). Why: from 2026-11-12 Paddock's reader found no complete base (it needed a successful push run, and landings accept a FLAKY-only red), so every push to main planned the whole tree (push run 8664 cancelled).

### RULES.md: ER-12

- **ER-12. Never fix a flaky test with sleeps or raised timeouts, and never raise any limit (timeout, retry, wait, budget, tolerance, cap) without a named, measured cause recorded next to it** (the measurement and where it is recorded); otherwise fix the cause. Make it deterministic (wait on the condition, inject a clock, control the fake); never silently skip a test, and never let a retry turn a red run green: at most one retry, and only with flaky-as-failure (nextest `retries = 1` with `flaky-result = "fail"`, nextest ≥ 0.9.131; Playwright `retries: 1` with `failOnFlakyTests: true`), so the run stays red and the report marks the test FLAKY. A test that fails and then passes on its one retry (FLAKY) blocks a landing only when the change touches the test itself or the source the test exercises (its feature or module: the files it drives, not just any file in the same app package or crate); a FLAKY test whose feature the change does not touch does not block, and is recorded with its log as a fix item and fixed in the next train or batch. Otherwise the landing goes ahead: the flake is recorded with its log as a fix item and fixed in the next train or batch, with a failing reproduction first. A test that fails both tries always blocks, even when the same test also fails on main: "already failing on main" is not an exception (user, 2026-11-20). A retry never turns the run itself green: the report still marks it FLAKY. Why: a sleep only moves the race, and a skipped test hides the bug, and a retry that passes hides it. On 2026-11-12 the slot-acquire wait was raised from 50 ms to 5 s instead of removing the probe's competing lock, and nextest waivers cited "over 240 s under I/O load" without a measurement. On 2026-11-16 two old races in unchanged shared crates (Paddock run 8174: paddock-ipc endings, plugin-host ETXTBSY) held train 12 for hours; large projects such as Chromium and Google quarantine such flakes rather than block unrelated changes. A wait or assertion over a set of elements requires the set to be non-empty, or names why empty is expected: an `every()` over nothing passes. A layout check counts only when two reads agree. On 2026-11-16 Dyno's layout check passed on zero rows and failed 13% of runs under the pinned clock (31 of 240). On 2026-11-19 a Dyno power test that had flaked 2 of 170 runs before Paddock train 14 was reached only through a shared crate's dependency graph, and whether that blocked the landing needed the user's decision (run 8283). The user narrowed the clause to the feature on the same day: Debrief train 14 was held by rare WebKit flakes (1 in 145 runs) in features it did not touch (the accessibility check, the home dashboard) because it changed other Debrief source (runs 8297, 8300). On 2026-11-20 the fix-ladder review found that the landing check let trains land past both-tries failures marked "already failing on main" with no recorded decision; the user chose the common practice of GitLab merge trains and bors, which block.

### RULES.md: ER-45

- **ER-45. Checks have no side effects.** A probe, check or self-test never changes what it checks: no auto-installs (rustup 1.28.1 and later installs a missing pinned toolchain when a probe runs; set `RUSTUP_AUTO_INSTALL=0`), no writes to the real repository or HOME, and a check's positive control runs on in-memory data only. Shell probes under `set -e` or `pipefail` never exit silently: they print the cause and the next step. Why: on 2026-11-16 a launcher probe would have started unlocked installs (the class of run 8060), a reviewer's probe installed a toolchain into the user's `~/.rustup`, C129's control read the real repository, and setup-rust and target.sh exited silently.

### RULES.md: ER-46

- **ER-46. Lists only shrink; goldens hold no machine.** Every baseline, allow-list or exception file is compared against the merge base by its own check, and growth needs the user's approval. Machine-specific values (uid, user and host names, home and temp paths, RAM and CPU sizes, wall-clock dates) never go into goldens or fixtures: tests normalise them and pin the clock, and a new golden is confirmed on the CI OS. Why: on 2026-11-16 C129's exceptions and C130's allow list could grow silently, six goldens on one branch held Mac-only values (uid 501), and Spotter's e2e failed after midnight UTC (run 8154). Fixtures and snapshots generated from the source tree redact secret-shaped strings (tokens, keys) at generation, fake ones from tests included, so a secret scanner never needs a new allow entry. On 2026-11-20 Paddock train 16's gitleaks job failed on a fake `glpat-` token that a snapshot fixture (tools/paddock-dev/tests/fixtures/check/real-tree.json) had copied from a masker test. Every register declares its policy (shrink-only, approval-required or free) in one place, and one check applies the growth rule to all of them, so a new register cannot skip it (user, 2026-11-23). Why: Paddock's C129 exceptions, C130 allow list and the OS-removals register each had their own growth rule or none. The policy line also carries a review date for the register itself: a register that caught nothing real by that date is deleted, not extended (ER-41, 2026-11-24). Shrink-only lists alone did not stop the checks themselves from growing.

### RULES.md: ER-47

- **ER-47. Children inherit the environment.** A tool or test that starts a program passes the caller's environment by default. Clearing it needs a named policy, a reason and a kept list, and never strips variables that restrict the child (download bans, failure markers). Why: on 2026-11-15/16 devEnv hid CI's cargo (run 8138), TestCommand lost Git-bash's tools on Windows, a stripped `PADDOCK_DEV_DOWNLOAD=0` re-enabled release downloads, and a ported status call lost `XDG_DATA_HOME`.

### RULES.md: ER-14

- **ER-14. Tests never touch the user's machine:** no real services or login items, no installed apps, never the user's installed browser (a pinned test browser or explicit env var only), no Documents/Desktop/Downloads, no real user data, no windows on the desktop, no processes left behind. Docker: only containers you created, each with `--rm` and CPU and memory limits (for example `--cpus 4 --memory 12g`). Agents run containers only through the project's helper, never with `-v` of a host path and never with anything from HOME. Agents never start the user's installed apps (a diagram editor, keychain tools, gpg) and never touch the user's toolchains (`~/.rustup`, `~/.cargo`); tests use stand-in programs. Agents never restart, stop or reconfigure shared infrastructure (Docker or OrbStack, CI runners, the test VM outside its lock); if it is down or out of resources, the agent stops and reports instead of fixing it. Agents never capture a host's tool output (registry, process, service or config dumps) to learn what a tool prints without the user's OK for that capture (user, 2026-11-10). Never put real user logs or data in fixtures, docs or commits; invent same-shape data. Fixtures recorded from live APIs or CI are scrubbed of names, emails, avatars and hostnames at capture, and a check fails on real-looking values. Paddock's planned check C110 does this. Why: on 2026-11-12 recorded CI fixtures carried the user's name. Why: a test run must not change or leak the machine it runs on, and on 2026-11-11 an uncapped test container ran OrbStack's VM out of memory; the agent then restarted OrbStack, which also restarts every container of the user's, and Docker was down for about 15 minutes (checklists/agent-cleanup.md (engineering-playbook/checklists/agent-cleanup.md)). On 2026-11-15 and 2026-11-16 a test started the user's draw.io (a keychain dialog), a reviewer's `-v $HOME/.cargo/config.toml` created a directory there and broke cargo, and a probe installed a toolchain into `~/.rustup`.

### RULES.md: ER-26

- **ER-26. CI runners and test machines stay on the stable OS update channel,** never preview or insider builds. When a test breaks on one machine with no code change, check that machine's OS updates first, and make the product report raw values before guessing a fix. Every compiler and tool CI uses is pinned to an exact version in the repo (toolchain files, action inputs, image Dockerfile pins with checksums), never a floating channel (`stable`, `latest`, or `@vN` without a digest for downloads). An upgrade is one deliberate change followed by a full CI run. Why: a Windows preview update (KB5127653) on the CI PC changed how TCP listeners are reported and broke CI for a day. On 2026-11-12/13 the Mac and Windows CI runners updated Rust stable 1.99.1 to 1.100.0 in the middle of a run (`rustup install stable`); cargo's new build-folder layout and longer rustc command lines broke the Pitcrew, Spotter and Debrief jobs with no code change (Paddock runs 8027, 8028).

### RULES.md: ER-33

- **ER-33. A release check counts only if its precondition was verified and its probe has shown it can see the thing;** otherwise it reports `not measured` or `check broken`, and the release does not pass. Every new check, gate, test assertion over a signal, and shared wait helper lands with a positive control: a test that removes or hides the thing it watches (the signal, element, attribute or job step) and shows it goes red. A review rejects one that has none. This also holds for a cause called "confirmed" in a release check (it was a separate Paddock rule 71, merged here 2026-11-12). Why: on Dyno 1.1.0 a VM with no menu bar produced a false "confirmed" cause in 12 of 12 runs, a tray count matched the app's own window buttons, and a reading row passed on a dead helper. On 2026-11-17 a Debrief dock spec's "nothing moves after planned" check never ran (24 of 24 runs, the signal was never logged), a shared `expectIdle` helper passed before the stream had started, and conformance C137 passed on the text of an unrelated ci.yml job. A cancelled or skipped job is reported as cancelled or not run, never as a failure and never as a pass; every reader of CI results (triage, verdicts, flake history) keeps the three apart. On 2026-11-20 cancelling Paddock runs 8341 and 8342 made triage list 13 false new failures.

### RULES.md: ER-15

- **ER-15. Release only from a tag in CI,** never from a local machine; a local build for the user to try is fine but is never published. A tag or landing counts only a complete CI run on that exact commit, never a skipped run, a failed-only rerun or an in-place retry; one shared reader defines "complete" (Paddock: `./dev ci verdict`, planned). Why: a laptop build is not reproducible and skips the gates; the verdict-reader review of 2026-11-12 found schedule-skipped and rerun-only runs counted as green. A landing may rest on a narrowed run (a smoke set or the affected tests) that ran exactly the selection its own diff planned; such a run counts for that landing only. It is never complete for a tag or a release, never the base for later planning, and the nightly still runs everything (user, 2026-11-23). Why: in Paddock's ADR 0117 review round 2 (2026-11-23), narrowed runs were never complete, so a train whose change only needed a smoke set or its affected tests could never land; the user chose to keep the narrowing at landing rather than rerun every reached project in full.

### RULES.md: clause

  Why: Dyno 1.1.0 was correctly blocked by Paddock run 7485 (mostly code Dyno ships). Run 7489 failed in the shell-demo's i18n check (outside Dyno) and in aggregate coverage; the coverage gate printed no per-crate output and a crate Dyno depends on was in it, so that blocked under (b) until the gate was fixed and a full run was green. The failures also skipped the dependency audit and several ui steps, which (a) asks to be cleared.

### RULES.md: ER-20

- **ER-20. For any slow operation, check both more parallelism and a cheaper operation, with measurements.** Parallelise where it helps, bounded by the kind of work (CPU: cores minus one; SSD I/O a few; HDD one or two; network a few per host; memory-heavy by RAM), at background priority, with deterministic results. Also ask whether the operation can be made cheaper (less work per item, no repeated work, a cheaper algorithm or format, caching, batching, skipping); thread counts are settings with an "Auto" default, and a design for a long or bulk operation has a "Parallelism and cost" section. Batch work over many items is batched: one bulk call or one long-lived process or connection (a batch query or insert, a bulk file or IPC request, `git cat-file --batch`, an in-process library) instead of one call, process or round trip per item, through one shared mechanism. A command's count of processes or round trips is a measured budget that a test guards. APIs are designed bulk-first for the same reason (PRINCIPLES: Bulk APIs). Why: the wrong bound makes the work slower than serial, and bottlenecks found by accident (a 2-thread writer, a single-threaded catalogue, regex at 38% of parse time) should be found by design. On 2026-11-18 each git start cost about 45 ms on Paddock's Windows runner against about 6 ms on the Mac, and its merge check started 33 to 75 gits per check, which made tests 1.3 to 15 times slower (Paddock train 14, runs 8251 to 8257).

### RULES.md: ER-21

- **ER-21. Recurring bugs mean a missing design rule, and looking for them is standing work, not done on request.** When the same kind of bug shows up again, stop fixing instances: name the pattern, propose a redesign as an ADR that makes the class impossible or checked (a declared contract, one shared mechanism, a lint or test over every instance), and fix the instances through it. At the end of every batch, incident, CI failure round and review round the coordinator asks "is this a class we have seen before?", and every agent report and every review ends with a `Recurring:` line: `none`, or the class name plus its earlier instances with their sources (commits, runs, lessons). A class seen twice gets its redesign ADR proposed in the same session, and its decisions go to the user without waiting to be asked. The coordinator does this in the same reply that relays the report: a question to the user, or a start under an earlier approval; never ending a turn with an unproposed class (an enforcing Stop hook is planned; until it exists the rule rests on the coordinator). Instances keep being fixed meanwhile, through the new mechanism once it is accepted. Why: fixing instances one by one never ends (recurring-bug-adr (engineering-playbook/skills/recurring-bug-adr/SKILL.md)); on 2026-11-10 six redesign ADRs came only after the user asked "any redesign?", although their classes had recurred for days; on 2026-11-12 the user had to ask "any redesign?" three times in one morning although every report carried a `Recurring:` line. Simpler first (2026-11-24): a bug that repeats first asks whether the failing thing can be deleted or simplified, or common practice used (ER-44), before any new mechanism. A redesign (a new mechanism or ADR) comes only when that simple fix cannot hold for the long term, shown by a recurrence the simple fix did not stop or by a concrete reason, and the proposal states what it removes. Before building anything, walk the necessity ladder in PRINCIPLES.md (KISS and YAGNI). Why: on 2026-11-24 a coordinator proposed or approved over a dozen new mechanisms in one day (quarantine, C167, C168, dispatch guards, guards A1-A7 and B1-B2, train-first priority, worktree leases, host inventory, nightly issue filing, test cost classes, a CPU watchdog), while the cuts of 2026-11-11 had grown back because the rules only ever added.

### RULES.md: ER-22

- **ER-22. Share first.** Before building something, check whether a shared library or package already has it. If it does, use it; if it is missing, generic, or another project needs the same, build it shared instead of copying. Test shared behaviour once, in the shared code; consumers test only their wiring and domain logic. A value that another module decides (a size, a threshold, a count, a layout verdict) is read from that module, by a call or an exported constant, and never re-typed. Reviews check for it. Why: copies drift apart and get fixed in one place only. On 2026-11-17 Debrief's Explorer width constant copied the layout plan's rule and caused a 920-934 px jump, and an earlier 51 px placeholder had copied the filter bar's height. Shared crates, packages and commands are named by the concept, not by the first format or consumer (a diagrams crate with draw.io as one backend, not a draw.io crate), so the second use needs no rename (user, 2026-10-30).

### RULES.md: ER-23

- **ER-23. Every user-facing image (icons, store and README screenshots, product UI passes) gets an independent review** by someone who did not make it; ADR and plan diagrams are checked by their author. Why: authors stop seeing their own flaws in shipped art, while internal diagrams rarely need a second agent (narrowed 2026-11-12, user) (independent-review (engineering-playbook/skills/independent-review/SKILL.md)).

### RULES.md: ER-37

- **ER-37. Measure a design against common practice before paying for it.** Before an ADR or design is accepted, it states how comparable, well-known software handles the same problem (for example Visual Studio, VS Code, Chrome, Docker, Homebrew, git, the OS vendor's own tools) and what the platform vendor documents as the standard (Microsoft, Apple, Linux distributions), with sources. It then states the cost in agent-days, set against that baseline. A design that goes beyond common practice says why this project needs more, and the cheaper common-practice option is always offered as a decision. Personal, single-user tools default to common practice. Foundation work (the CI, merge, test and tooling base that later work stands on) is the exception for the recommendation: recommend the complete, correct option (migrate existing sites, not baseline them), still showing both costs (user, 2026-11-13); release and app feature scope is asked as before. Prefer a focused check over a new ADR, and add no register, gate or check without a recurring real failure behind it (user, 2026-11-11). No firm estimate before a design has work packages: undesigned items are quoted as a wide range and called a guess (a helper quoted at 5 to 8 agent-days came to 43 to 65 once designed). A design, mechanism or fix costing more than 1 agent-day beyond the common-practice option needs the user's yes, with both costs shown; a standing "build everything" OK does not cover it. Each release plan states its budget in raw agent-days when its scope is agreed, and growth beyond 20% goes back to the user. Each release gets one cut review, at scope freeze, by one reviewer, against this rule. Why: on 2026-11-11 a 23-31-day elevated-helper design for Debrief went through four review rounds before the user compared it with Visual Studio and VS Code and chose a half-day risk warning instead; several accepted process ADRs (signed approvals, decision registers, extra gates) were then cut as more than a personal tool needs. On 2026-11-12 a cut review found Debrief 1.2 grown to about 656 raw days and Pitcrew's 1-2 day caller check in its 8th review round. One in, one out (2026-11-24): a new check, register, hook, gate or ADR mechanism removes or replaces something of similar cost, or it names a recurring real failure and the common-practice comparison above. Every proposal states what it adds and what it removes. The "complete, correct option" for foundation work means a complete fix of the cause (ER-44), not more machinery. Walk the necessity ladder in PRINCIPLES.md (KISS and YAGNI) before proposing a mechanism. Why: see ER-21, 2026-11-24 (the user: "there are lots of overengineering ... we already cut a lot of stuff but it still grows back").

### RULES.md: ER-38

- **ER-38. Privileged services check the caller.** A service or helper that runs as administrator, root or SYSTEM authorises every request that changes something by the caller's identity, read from the OS (pipe client token, peer credentials), not by the pipe or socket ACL alone. A request that changes what runs elevated (a program path, a folder, a setting the elevated side acts on) needs an administrator caller. Read-only requests may take any local user the ACL lets in. Elevation the user chooses with a click (Run or Restart as administrator) needs only a clear risk warning, as tools such as Visual Studio and VS Code allow elevation with no further controls (they mark the window as Administrator). User-chosen elevation is governed by this rule, not by a project's rule that a process with more rights never reads what fewer rights can change (Paddock rule 75). Why: on 2026-11-11 a survey found that Pitcrew's LocalSystem service (shipped in pitcrew-v1.0.1) starts any program a same-user process names over its pipe, with no prompt, because ADR 0004 authorised by the pipe ACL alone. Dyno's helper already checks the caller per connection. The user chose "warn and accept" for click-to-elevate and a caller check for no-click paths.

### RULES.md: ER-39

- **ER-39. Hooks and gates are never bypassed.** A failing hook or gate is fixed, or its fix is cherry-picked. Never skip it with `--no-verify`, `-n`, `LEFTHOOK=0`, `LEFTHOOK_EXCLUDE` or similar. An agent that cannot fix it stops and reports. Agents never write an approval (`approved: user`, a waiver or a lowered minimum) on the user's behalf: only the user's own message approves, and the coordinator records it (user, 2026-11-04). Why: on 2026-11-12 two agents skipped a broken pre-push hook. Paddock's worktree-guard refuses these for agents (planned).

### RULES.md: ER-40

- **ER-40. Generated files are never hand-edited.** SVGs, lockfiles, synced copies and similar are regenerated from their source, and CI checks that they match. Why: on 2026-11-12 SVGs and synced AGENTS.md copies had been patched by hand.

### RULES.md: ER-41

- **ER-41. Checks run on every change that could bring in their class,** not only when their own files change (Paddock: conformance runs on every change since train 12, main 97176067c; its counting ci.yml run is 8177, green on 098a17e2e). Every new gate, CI job or check starts report-only and blocks only after its first green run on the real tree, recorded by run id where the gate is defined. Why: on 2026-11-12 four new checks were skipped on the very changes they guard; a nightly generator job was wired into the green-nightly mark before any run (it lacked the libduckdb setup and would never have passed), and registry check commands were copied from file headers without being run. A report-only check turns blocking in the same tool step that records its first green run, never by a later hand edit. Paddock C130, C137 and C139 each had their first green run recorded and stayed report-only (C139: run 8335, 2026-11-20). Time-based conditions (exception review dates, advisories, delete-by tags) never block an unrelated push: they warn on push, block a push that touches that entry, block tags and releases, run in the scheduled job, and send a reminder a week before the date (user, 2026-11-23). Why: on 2026-11-22 an advisory (RUSTSEC-2026-0592) and on 2026-11-23 an expired C50 review date each blocked every push of Paddock. A report-only gate puts its findings where people look: the job summary plus one `::warning::` per finding in CI, and the terminal locally. It has a test showing a planted finding appears there. A finding written only to a place the runner hides (a passing test's stderr under nextest, a log nobody reads) does not count as reported. Why: on 2026-11-24 Paddock's test-cost check (ADR 0121) first reported into passing tests' stderr, which nextest hides. Sunset by default (2026-11-24): every report-only check, register and hook carries a review date. If it caught nothing real by then, it is deleted, not extended; extending it needs the user. Why: see ER-21, 2026-11-24.

### RULES.md: ER-42

- **ER-42. Tests read declared data through its accessor.** A test, lint list or registry entry that needs data another part of the repository declares (a workflow's command line, a manifest's dependencies, a register's rows, where a file lives) reads it through the one accessor that owns that data, never by grepping or slicing that file's text. A source audit that must read another crate's code names the file through a path the owner exports and ends its span at an item boundary, not at a comment it remembers. A hand list that must equal generated data is generated, or its test prints the regenerate command (ER-40). A check that polices a tool's config, directives or output reads it through that tool's own parser or output (ESLint's suppressions, `cargo metadata`, a YAML parser for workflows), never a home-made regex over its text (user, 2026-11-18; seen three times: a check matching unrelated workflow text, a `sed` over `ci.yml`, a regex that missed three directive forms). Why: on train 8 (2026-11-13) a registry entry ran `sed` over ci.yml for a line that had moved while the accessor existed, a source audit ended its span at a comment the author remembered, and a hand list that had to equal `cargo metadata` went stale (Paddock ADR 0098, rule 79, check C121).

### RULES.md: ER-43

- **ER-43. A waiter never holds the capacity the work it waits for needs.** A wait on a queue, slot, lock or build releases (or never takes) any slot, permit or lock that the waited-for work could need, and a tool that waits takes no capacity for the wait itself. Why: on 2026-11-14/15 an agent waiting on the heavy queue held a slot the waited-for build needed, so both stood still.

### RULES.md: ER-24

- **ER-24. Scale parallel work to the machine.** Watch load and free disk continuously: start more agents when load stays low, hold or stop starting them when it stays high. A development or CI disk stays below about 70% full, and the tools warn when free space falls below the project's threshold; an SSD near full slows down badly (on 2026-11-22 a USB SSD at 97% full wrote at 0.02 GiB/s). Decide from the 15-minute load, the CPU idle and the free memory (free plus reclaimable, with a threshold set from measurements), not one reading, and count container runs; no new agent or heavy job starts while memory is below the threshold (on 2026-11-22 free memory fell to about 1 GB with 16 GB compressed while load and CPU still looked acceptable); run at most 5 builders while containers run. The load average misleads while a VM's threads count (on 2026-11-15 the load was 41 to 95 at 45% CPU idle, from OrbStack threads); use a shared build cache and per-agent build directories; never let tests crowd out a release. Only one train's CI runs at a time on each shared runner class; a dispatch waits while it is busy (Paddock: `./dev ci dispatch`, planned). Example (a 14-core Mac): at most about 5 parallel agents, each with `CARGO_BUILD_JOBS=2`, heavy steps through scripts/heavy.sh (engineering-playbook/scripts/heavy.sh) (which refuses a build dir inside `~`, ER-14); 7 to 8 agents once drove the load to 240. Why: an overloaded machine makes everything, including the release, slower than fewer agents would; on 2026-11-12 overlapping train runs on the one Mac caused timeouts. A train's CI holds its runner class for its whole sequence, including the gaps between workflows. Member checks, diagnostics and trial runs wait for the reservation (bounded) or report `not measured`; the train always goes first. On 2026-11-16 a member-gate trial run (Paddock run 8166) took the Mac runner between two of train 12's release gates and held Pitwall's gate for 8 minutes.

### RULES.md: ER-48

- **ER-48. Concurrency budget.** When concurrency goes up (CI runner lanes, test workers, parallel agents), the parallelism inside each unit goes down in the same change, so lanes times threads per job stay within the host's cores (and its RAM). The layout lives in the repository, not in a hand setting on one machine, and a job logs a warning naming both numbers when the host it sees does not match the layout. Why: on 2026-11-20 Paddock's Linux runner went from 3 to 6 lanes on 30 CPUs while each job still let cargo use every core; the same jobs ran 1.2 to 1.7 times slower (runs 8335 against 8346; Linux compile 9.4 to 17.6 job-minutes) and the host peaked at 96% CPU.

### RULES.md: ER-28

- **ER-28. For an intermittent failure, a cause is confirmed only when the reproduction, run without it, stays green as often as the failure rate requires (bug-fix step 6), and fails again with it put back.** Before fixing, list every plausible cause with the observation that would rule it out, measure them in the failing run, and record the list in the commit or lesson. A deterministic bug needs none of this: its failing test (ER-11) is the proof (narrowed 2026-11-12, user). "Flaky", "load" and "timing" are symptoms, not causes. A claim that a timing-sensitive test passes or is stable states its runs x workers x engines (or OS). E2e timing fixes need at least 20 runs per engine at 4 workers, or more when the measured failure rate requires it. A bare "N of N green" is rejected in review. A speed or timing claim made on a shared machine (a CI host, or a dev machine with other work running) compares CPU time, or interleaved A/B runs (A, B, A, B under the same load), never elapsed time alone, and states the load beside the numbers. Paddock is to get a `./dev bench` helper for interleaved A/B runs (planned). Why: four of five slow diagnoses in one day started from a wrong guess that one measurement would have refuted On 2026-11-16 a Debrief live-tail fix was reported "3 of 3" and was 3 of 7 red, and "12 of 12" was 4 of 150 red (fix/debrief-events-grid-live-tail, fix/debrief-live-tail-adr). On 2026-11-24 a coordinator reported that Paddock's graph train made a test 40% slower. That was elapsed time at load 42 to 121; CPU time over 5 interleaved rounds showed 11% (docs/benchmarks.md). (bug-fix (engineering-playbook/skills/bug-fix/SKILL.md)).

### RULES.md: ER-32

- **ER-32. An agent waits only on a real completion signal, and always with a maximum duration.** A signal is the tool's own notification, a line in a job's output, a pid (with its start time) or a CI run id. Never poll with `pgrep -f` or any loop that matches its own command line (it finds itself and never ends), and never stack several waiters for one event. A tool hook catches the common shape (Paddock: `.claude/hooks/no-pgrep-wait.sh`, tested by its `.test.sh`); the rule still holds where the hook misses. Paddock's implementation of the wait is `./dev wait` (`--plock`, `--pid`, `--file ... --line`, `--ci-run`, always with `--max`). Why: 36 stuck or stacked waiters were stopped by hand over two days (2026-11-03 and 2026-11-04; Paddock coordinator log, 2026-10-29-overnight.md:719, :750, :766) and held the machine's load and agents' attention. An agent sends one report per result. If the harness refuses a report, the agent resends it at once as a plain message, never as another hand-back. On 2026-11-16 one agent's reports were refused four times and its results went missing. Every test run is bounded by a timeout and a progress watchdog, in CI and for agents; an agent never runs an unbounded test command (plain `cargo test`, a bare runner call) and a hook steers it to the bounded runner (user, 2026-11-23). Why: on 2026-11-22/23 two Paddock tests hung 3.5 h (at 0% CPU) and 18 min under plain `cargo test --test it`, which has no nextest timeout, and test-spawned helper processes were orphaned four times.

### RULES.md: ER-50

- **ER-50. Use the connected tools first, and keep their view current.** Before reading or guessing, an agent uses the best tool connected to the session for the job: symbol-aware code navigation (Serena or the language server) for code, not whole-file reads or grep; the CI system's API and its verdict reader for CI state; the project's dashboards (for example Grafana through the browser extension) for host load and memory; the browser extension for web pages the user names; documentation tools for library facts. A tool's view must match what it claims to show: the checkout a code index reads is fast-forwarded after every landing, and a lookup states which tree or time it read. Briefs name the tools the agent should use. If a connected tool is missing, down or stale, the agent says so and falls back, never silently. Why: on 2026-11-20 nobody in a long Paddock session used Serena although it was connected, and the main checkout it indexes was 361 commits behind origin/main, so it would have served stale code; the same day, host-capacity decisions were first made from a single screenshot before the user pointed to the Grafana dashboard that showed a week of CPU and memory.

### RULES.md: ER-51

- **ER-51. Start, hold, watch, end.** Whoever starts something keeps the handle the start gave back and does everything else through it: waits on it with a bound, reads its result from it, and ends it through it. A process is held by its pid plus start time, a CI run by its run id, a container by its id, a lock or slot by its holder token. Nothing is found again later by name or by search (`pgrep`, `pkill`, `ps | grep`, "the newest run on this branch"). A unit of work that starts things (a CI job, a test, a tool run) has three parts, like a test fixture: prepare, execute and clean up. The prepare and clean-up halves come from one shared mechanism, so they cannot be split, and clean-up runs on failure and on cancel too, ending everything the unit started. Files the unit creates go under one folder it owns (its temp, caches, logs and outputs), which prepare makes and hands to every child through the working folder, `TMPDIR` and the environment; nothing writes anywhere else except declared outputs and shared caches named in the project, and clean-up removes the folder. Every shared cache, build folder and container volume is declared with an owner, a size limit and an eviction rule (oldest first), and one sweep enforces them. An agent's worktree with its build folders is a unit of work too: the project's worktree tool makes it, and it is removed with its build folders when its branch lands, unless it is locked; builds never write inside the checkout. A check flags a start whose handle is not kept. Why: on 2026-11-20 and 2026-11-21 CI jobs and agents left processes and slot holders running after they ended, and macOS hides the environment of Apple programs, so cleanup by marker missed the shell scripts (Paddock ADR 0112). On 2026-11-22 a 4 TB dev disk held 2.2 TiB of worktrees and build folders nobody removed, some with build folders inside the checkout, and the CI runner's caches had grown to 330 GiB, because only the sccache caches had a limit. ER-32 (wait on a real signal) and Paddock rule 53 (act on held identity) are parts of this rule.

### RULES.md: ER-30

- **ER-30. Retired 2026-11-12 (user): the wiki rule.** Why: the wiki was last ingested on 2026-11-09 and most pages were stale, so its writer, fact-check, lint and weekly pass bought nothing; memory and the project's status tool already cover it. A project may still keep notes that link their sources and carry a date, with no process around them. The `Wiki notes:` report line is gone.

### PRINCIPLES.md: clause

- **A gate's result comes only from the check.** "Passed" is a value only the check can produce (a private constructor or token type), and its tests delete the check and, separately, skip the gate, to show both fail. Why: on 2026-11-12 three Dyno rounds had refusals that only a surrounding `if` enforced.

### PRINCIPLES.md: clause

- **State another program owns.** An adapter that writes a config file, OS object or resource another program owns names that owner and the spec it follows, and either preserves everything it does not model (comments, order, unknown keys) or touches only items it marked as its own, refusing unmarked ones with a next step. An open-ended external format also gets a raw view, with secrets masked and the mask never saved. Why: on 2026-11-20 a partial settings form hid a runner's cache server and its raw view showed secrets, and a PerfMon install deleted any same-named collector set (Paddock ADR 0110).
Measuring and reporting (2026-11-24)
- Compare CPU time or interleaved A/B runs on a shared machine, never elapsed time alone, and state the load. A graph train was
  reported to make a test 40% slower: that was elapsed time at load 42 to 121; CPU time over 5 interleaved rounds showed 11%
  (docs/benchmarks.md; ER-28).
- A report-only gate must report where people look: the job summary, one `::warning::` per finding in CI, the terminal locally, with a
  test that a planted finding appears there. The test-cost check (ADR 0121) first wrote into passing tests' stderr, which nextest
  hides (ER-41).

## Text is LF in every checkout (user decision, 2026-11-25)
- **What.** `* text=auto` left the line endings of a checkout to the OS: Windows wrote CRLF, and tests that compare text or search for
  `\n` failed three times: the Windows portability lesson (CRLF checkouts change `\n`), the dyno-helper service file (a unit and a
  `#!/bin/sh` script with CRLF), and the `plan_graph_ci` fixture (the nightly's Windows leg, 2026-11-25). Each was fixed in its own
  file by a path rule in `.gitattributes` or a `replace("\r\n", "\n")` in a test.
- **Fix.** The root `.gitattributes` says `* text=auto eol=lf` (the apps' and the template's own files repeat it, because their
  `* text=auto` line overrides the root's `text`). Exceptions: `*.cmd` and `*.bat` keep CRLF for cmd.exe; byte-exact inputs are
  `-text` (the fixtures, goldens and corpora, and Debrief's three CRLF parser samples, which `git add --renormalize` would have
  turned to LF). The renormalise changed no other file. Git rewrites only what a checkout changes, so an existing clone keeps its
  CRLF files: after this lands, delete the Windows runner's kept clones once so the next job clones fresh.
- **Rule of thumb.** Never convert line endings in a test or a tool because of a checkout; that is the attributes' job. Convert only
  input a user or another program may send as CRLF. A new file that must be CRLF or byte-exact gets its own attribute line.
- **Class (ER-21).** Recorded as an instance of: a test that bakes in the author's OS (see the Windows portability lesson); this is
  its third instance, closed at the cause (the attribute) instead of at each test.

## A refused client's junk arrived after the close: `client-keeps-writing` depended on thread order (2026-11-25, run 9001)
Symptom (crates job, llvm-cov step, Linux container; FLAKY, green on its retry): `paddock-ipc` `endings::ipc_host_ends_every_connection_right_or_is_in_the_ratchet`
panicked with "stale ratchet entry I10: ipc-host / client-keeps-writing: reset no longer happens". The crate had not changed.
**Causes listed.** (1) The junk was not yet in the host's receive queue when the host closed: the harness wrote the hello and the junk
in separate writes, so the host could read the hello, refuse and close first, and Linux ends a stream in order when nothing is unread
(confirmed, below). (2) The kernel set the reset but the read ended in `eof` (no: Linux's `unix_release_sock` sets `ECONNRESET` on the
peer under its state lock whenever the closing side's queue is not empty, and `unix_stream_read_generic` reports the error before the
end). (3) The host read part of the junk with the hello (no: `frame::read_body` reads exactly the frame, no buffered reader). (4) A
drain on the host (no: the host has none, the end line says `drain=none`, ratchet entry WP-2).
**Evidence.** Unforced, the old order did not fail in 400 of 400 runs (1 test x 400 iterations, Linux arm64 CI image, 4 CPUs, 4 CPU
spinners, host load 18 to 40): p is below about 0.75 %, too low to count. Forced (a temporary gate: the client writes the hello, waits
for the host's end line, then the junk) it failed 20 of 20 with the CI message, the report then reading `client-keeps-writing:
drain-not-eof` (no reset). With the fix and the same gate after the first write: 200 of 200 green.
**Fix, one mechanism.** `raw::send_then_keep_writing` writes the hello and the first 1 KiB of junk in one write, then the rest; every
`client-keeps-writing` client uses it (paddock-ipc's black-box suite, which also drives ipc-link-server and dyno-agent; paddock-mcp;
pitcrew-service). The mini rig already wrote everything before it let its endpoint accept. `write_junk` no longer overshoots `total`.
**Class: a test or harness whose outcome depended on which thread ran first** (earlier: run 8174's `owner-close-while-peer-not-reading`
in the same harness, the Debrief Stop-button probe and the row-menu e2e, all above). Second instance in the endings harness: a scenario's
precondition (here, input unread at the close) was assumed, not established before the endpoint acted.

## Pre-push row reuse lost passes and saw dev's environment on macOS: two causes (fix/check-result-reuse-v2-macos, 2026-11-25)
Symptoms (paddock-dev on macOS, Linux green; train d pulled feat/check-result-reuse-v2 for them, 7c58c4008):
`pre_push::reuse::tests::a_changed_input_runs_that_row_again` failed with "the green result of fmt other was not stored for reuse: No
such file or directory", and `it pre_push::tree_a_run_never_sees_the_machines_environment_or_takes_a_real_slot` with "the child saw
variables nobody listed: [__CF_USER_TEXT_ENCODING, ...]".
- **Concurrent writers shared one temporary name.** reuse.rs had its own `write_atomic` that named the temporary file
  `.tmp-<pid>-<unix seconds>`. The pre-push workers store their passes from several threads of one process, so two stores in one
  second wrote the same temporary file: one rename moved the other row's bytes under its own key, the second found no file, and both
  passes were lost. Fix: the shared `paddock_env::write_atomic` (ER-22: a per-process counter in the name, one writer at a time);
  eviction matches its temporary names. Regression test `passes_stored_at_once_by_parallel_workers_all_land`, red before the fix.
- **A probe inherited dev's environment.** The version probes (`cargo --version`, `rustc -vV`, `node --version`, `docker --version`)
  started through a bare `paddock_proc::command`, which inherits the process's environment; the gates start through `ToolCall`, with
  the run's variables filtered by the named policy (ER-47, ADR 0100). macOS CoreFoundation adds `__CF_USER_TEXT_ENCODING` to dev's own
  environment, so the probe saw it. Fix: the probe is a `ToolCall` under the gates' PASS list.
- **Class (ER-21).** (1) A local copy of a shared mechanism (an atomic write) that lacked what the shared one had: a share-first miss.
  (2) A child started outside the one environment policy. Both showed only on macOS, so the train now runs the full nextest ci profile
  of every touched workspace on macOS and in the Linux CI image before a member stays (train d's retro). Train 2026-11-26-e reapplied
  the pulled work as a revert of the revert, then merged these fixes: paddock-dev 2444 of 2444 on macOS and in the CI image.

## Fix item: a FLAKY watch test on macOS in run 9011 (2026-11-25)
`paddock-watch::it native::a_real_folder_change_reaches_the_action_and_a_recursive_watch_sees_sub_folders` was FLAKY on macOS in ci.yml
run 9011 (failed once, passed on its retry; flaky-as-failure kept the run red, ER-12). Not fixed on train 2026-11-26-e: a fix item for
paddock-watch's owner, which starts with a reproduction under load and the list of causes with what rules each out (ER-28). No sleep or
raised timeout as the fix.

## An owner killed while its guardian was still starting left its children running (fix/guardian-three-children-workspace-run, 2026-11-25)
Symptom: `paddock-proc` `guardian::unix::tests::an_owner_killed_with_three_guarded_children_leaves_none_and_no_folder` failed both
tries at 40 s ("the orphaned children's groups did not end, or their folders stayed") in the whole-workspace nextest ci run in the
arm64 Linux CI image (4 of 4 tries), and passed in a paddock-proc-only run. CI's amd64 crates job passed it (run 9030, 0.17 s).
**Causes listed.** (1) Load from the whole run: no, the second try ran last and alone and still failed, and the test failed alone on
the whole-workspace binary (2 of 2). (2) Another test binary's state or processes (a shared path, a killed group): no, same reason; `-p
paddock-proc` and the workspace build differ only in the build, not in neighbours. (3) Root: the test acts as a user, and the log
showed the guardian acting. (4) PID reuse: the guardian's check reads its parent by identity; the log named the right owner. (5) The
40 s hang guard: the guardian had refused at once, so no wait would end green.
(6) **The owner died before its guardian had checked it**: confirmed. The guardian's log said "refused to serve: its parent (pid 1) is not
the owner it names"; a snapshot just before the kill showed the guardian still starting (no command line, running, not yet reading),
while the owner had registered three children and said "ready". `register` handed a child back as guarded as soon as it had written the
line, without knowing the guardian would take its owner; the guardian's start took 11 ms in the Linux image, longer than the owner's
path to its death there.
**Fix.** The guardian says `serving` on its standard error (a pipe the owner reads) once its check passed, then points standard error
at the null device; `start` waits for that word (at most 30 s, a hang detector; measured 3 ms on the Mac, 11 ms in the Linux image) and
treats a guardian that exits first as no guard, logged. A new regression test,
`an_owner_killed_the_moment_its_guarded_spawn_returns_leaves_no_child`, has the owner kill itself (SIGKILL) the moment its one guarded
spawn returns: no sleep, no reader in between. With the wait taken out it failed 8 of 8 on macOS and at least 3 of 4 in the Linux image
with the CI symptom; with the fix it passed 60 of 60 under `--stress-count` on macOS and 60 of 60 in the Linux image. Both owner tests'
failures now carry what is left and the guardian's log (ER-27: the old message said only that something stayed). The whole-workspace
run in the Linux image: 6 of 6 tries red before (whole run and the test alone on the workspace binary); 10 whole-workspace runs green
after (5 before and 5 after the test change, 5221 and 5222 tests; arm64 CI image, 4 CPUs, num-cpus threads). Train g's
integrator saw it red in 3 of 4 full container runs, so p is about 75 % to 100 % per run; 10 green runs exceed the 5 that p >= 50 %
needs.
**At the train merge** (train/2026-11-26-h, 2026-11-25) main already held ADR 0119 WP-1's own `serving` handshake (scope review 1,
reapplied in 6fe47386d after this branch was cut from a base where WP-1 was pulled): the train kept WP-1's implementation
(`SERVING_BOUND` 10 s, refusal exit 87, no answer logged and the start goes on) and this branch's regression test and failure
diagnostics, and dropped this branch's second copy of the handshake (`await_serving`, `SERVE_WAIT`).
**Class: a started helper was relied on before it said it was ready** (earlier: the webview ready handshake, memory "Webview paused
startup"; the Chromium start judge, ADR 0031). A start that hands back a handle should wait for the helper's own word.

## Writers that shared one temporary name lost data: every whole-file write goes through `paddock_env::write_atomic` (C169, 2026-11-25)

- **What.** A hand-written "write `<name>.tmp`, then rename" lost data twice when two writers shared the temporary name: Spotter's
  avatar `write_atomic` (`path.with_extension("tmp")`) and the pre-push reuse store. About sixty copies of the pattern existed across
  the apps, the shared crates and the tools, with 16 different temporary names, most without a flush and none with a counter.
- **Fix (the user's decision, 2026-11-25).** Each copy that writes a whole file now calls `paddock_env::write_atomic` (a name with a
  per-process counter, a flush, a rename, removal on failure); a file that needs a mode or a security descriptor uses
  `write_atomic_created`. `From<EnvError> for std::io::Error` keeps an `io::Result` at the call sites. A copy that kept a `.bak`
  copies the old file first and then writes. Streaming writers (downloads to `.part`, a segment written in pieces, the privileged
  file copy that hashes as it writes) and directory moves are not this pattern and stay.
- **Ban.** Conformance C169 (report-only, ER-41, register entry in docs/gates.toml) flags a `rename(` whose source is named `tmp` or
  `temp` in production code outside paddock-env; a rename used as a lock claim (`tools/heavy/src/lock.rs`), Dyno's privileged helper (its startup
  checks the fixed `config.json.new` name, ER-38) and the two streaming writers carry `// conformance: write-atomic — <why>`.
- **Rule of thumb.** A new file write reaches for `paddock_env::write_atomic` before any `File::create` and `rename`.
- **Class (ER-21).** An instance of: a mechanism copied per app and fixed one copy at a time (rule 55). Earlier: the hand-written
  process kill and the env-clear copies that C53 and the `disallowed-methods` entries retired.

## A test hook in a shipped build is public API (rule 99, C170, 2026-11-25)

- **What.** `paddock_ipc::Host::with_clock` (handshake.rs) was public with no gate, and an ADR draft copied the pattern for the
  privileged dyno-helper daemon. A sweep found the same shape across the family: public clock setters (`with_clock`,
  `with_time`), `for_tests` constructors (Pitcrew's `Http::for_tests` lets the service fetch plain `http://127.0.0.1`), a
  process-wide test setter (`dyno_agent::build_id::set_watch_every_for_tests`) and whole fakes (`FakeClock`, `FakeWire`,
  `FakePoster`, `FakeSource`, `fake_systemd`, `trust_fake`, Debrief's scripted LLM and fake Pitwall) compiled into every release.
- **Fix.** Each hook sits behind `#[cfg(any(test, feature = "test-support"))]` (ADR 0073's name; the `testing` of paddock-ipc,
  paddock-pitwall and paddock-siblings became `test-support` too, ADR 0073 WP-G); consumers enable it from `[dev-dependencies]`,
  a crate's own integration tests through a self dev-dependency. Where production wiring used the same setter
  (`Host::with_clock` from the link server, Pitwall's `Jobs::default`, Debrief's `AlertMutes::default`), it now calls a
  crate-private function. `./dev check test-features` (C170, in the conformance job, report-only first) runs `cargo tree -e
  normal` for every released binary and reports any crate with a test feature.
- **Rule of thumb.** A setter that exists so a test can swap a default is a test hook: gate it the day it is written. A check
  that reads a release build's features must use normal edges only: `clippy --all-targets` and nextest unify dev-dependency
  features and never see the shipped graph.
- **Not gated (open).** `paddock_service::testing` (`FakeSystem`) and `paddock_health::FakeToaster` are the shell demo's
  backend on purpose (ADR 0073 X2); config structs whose public `clock` or `sleeper` field production fills with the system
  implementation (12 fields in 11 structs) are ports, not setters, and were left as they are.
- **Class (ER-21).** Test machinery reaching a release build. Earlier instances: Dyno's fakes in the release build (Dyno ADR
  0033, 2026-11-08), Pitwall's fake engine behind a server flag (ADR 0073, 2026-11-09). ADR 0073's shared check (WP-0) was cut
  on 2026-11-11; C170 is that check, cut to the feature graph.

## OrbStack's bind mount served stale files to the Linux container (2026-11-25)

- **What.** After a file changed on the host, the CI-image container (`tools/linux-container.sh --id paddock --ci-image`, the push
  gate's `clippy-linux` row) saw the old size and mtime for over an hour, with the new text cut at the old length (OrbStack 2.2.5).
  A container row could lint or test the old version and pass. A restart of OrbStack cleared it.
- **Fix (user decision 2026-11-25: hash check).** Every push-gate row that runs in the container compares `git hash-object
  --no-filters` of the change's files (its own workspaces' first, at most 256) inside the container with the host's before it runs
  (`pre_push::mount_fresh`, set by `plan_gates` on every `Need::LocalCiImage` row). Any difference, or a probe that cannot look, is
  "not measured" (exit 6) with the files named and the next step "restart OrbStack, or the Mac"; the row never runs on that mount.
  The probe's duration and verdict are logged on standard error.
- **Rule of thumb.** A check that reads files through a mount or a copy proves the copy is current before it counts (ER-33).
- **Class (ER-21).** A check that ran on another version of its input than the one it reports on. Earlier instances: "Stale servers
  and stale builds (e2e and screenshots, 2026-10-28)" above (stale CSS, fixed by the build guard).

## The Linux container can see a stale copy of a changed file (OrbStack bind mount, 2026-11-25, feat/member-check-touched-tests)

- **What.** The member gate's `clippy-linux` and `tests-linux` rows failed with "unclosed delimiter" and "unterminated double quote
  string" in files that compile on the host. Inside the container (`tools/linux-container.sh`, OrbStack 2.2.5, the repository on
  /Volumes/vault-dev bind-mounted read-only) `stat` showed the size and mtime from before the edit, and the content was the new text cut
  at the old size. It stayed stale for over an hour; `touch` and replacing the file with a new inode did not refresh it. A fresh
  clone at a new path was seen correctly, until a checkout changed files there after a container had read them: the same staleness.
  The danger is a false pass: an older version that still compiles is linted and tested instead of the member.
- **Fix.** Not yet fixed. Proposed: each container row first compares the content hash of the change's files (`git hash-object`)
  inside the container with the host's and reports `not measured` ("the container sees a stale copy") on a mismatch (ER-33: the
  precondition is checked, never assumed). Restarting OrbStack is the user's call, not an agent's (ER-14).
- **Also found by the first real `tests-linux` run.** nextest keeps its run store in the workspace (`target/nextest`), which is
  read-only in the container (fixed: a tool configuration moves it into the build volume). `wrapper::the_cached_tool_holds_itself...`
  writes a waiter lock into the repository's own `.git/paddock/waits` (read-only there; a test that writes into the real repository,
  ER-45; closed by ba1eb09fc: the test runs `wait` in a repository of its own and asserts the lock lands there), and `host_steps::guardian_as_user_matches_the_shell` compares a printed duration (`1 s` against `0 s`, ER-12). Both are open
  fix items; until they are fixed, the Linux row of a paddock-dev member fails on them.
  **Closed for the second (2026-12-04, branch test/guardian-shell-linux-only, ER-12, ER-33, ER-52):** the printed durations are masked by
  `host_steps::norm` (`norm_masks_the_run_time_in_the_guardians_failure_line`), and the test is now `#[cfg(target_os = "linux")]` with no early
  return (it passed unmeasured on a bash older than 4.4); the `paddock-dev` job's Linux leg runs it. The first (the `.git/paddock/waits` write) is not part of that change.
- **Class (ER-21).** First instance of a stale container view; the read-only mount finding is an instance of "a test writes outside its
  own folder" (ER-45).

## `ci triage` read a skipped job as a pass (2026-11-25)

- **Symptom.** `./dev ci triage 9021` (nightly) called the "dialog commands (declared but never sent)" failure NEW. The last finished
  main nightly, 8284, had skipped every job (its gate found main unchanged); nightly 8226 had the same failure.
- **Cause.** `baseline_jobs` treated any job that was not `failed()` as passed, and `TimedJob::failed()` is false for `skipped`. It
  also compared only with one run, so a job that run did not run had no way to an answer but NEW or UNKNOWN.
- **Fix.** A job the comparison run skipped, lacked or cancelled before it ran is compared with the newest older main run of the
  workflow that ran it, or is UNKNOWN with that reason; a run named with `--against` is never replaced. Tests from recorded runs
  (`tools/paddock-dev/tests/ci-triage-skipped`, runs 9021, 8658, 8331, 8284, 8226).
- **Class (ER-21, ER-33).** A CI-run reader reads "skipped" as "passed". Earlier instance: `ci verdict` counted a schedule-skipped run
  (every job skipped) as full and green (ADR 0089's instance table, row 2; ADR 0113, 2026-11-12).

## A hung sccache server held every build and the heavy slot (2026-11-25, fix/sccache-detect-restart)

- **What happened.** At 22:39Z the local sccache 0.19 server (started by `./dev sccache env`, local disk plus the RustFS S3 level) hung
  after a burst of opendal S3 errors ("read failed / write close failed ... send http request"). It kept its port and took every
  connection, but answered nothing: every rustc client waited at 0% CPU, the builds holding heavy's slot never finished, and every
  agent's pre-push queued behind them until the coordinator restarted the server by hand. The tools had no handle on it:
  `sccache --start-server` forks a daemon whose pid nobody is told, and the only stop they knew (`--stop-server`) is a request the hung
  server never answers.
- **Measured** (docs/benchmarks.md, "sccache server hang: client behaviour and probe time"): a client waiting on a hung server waits for
  ever; when the server is stopped it fails the compile ("Connection reset by peer"), `SCCACHE_IGNORE_SERVER_IO_ERROR=1` or not, and
  never compiles locally. So a build that waited cannot pass after a restart.
- **Fix.** `tools/paddock-dev/src/sccache_server.rs` (its probe is also CI's, in `setup-rust` and `sccache-stats`, rule 55): the tools
  start the agents' server in the foreground of a process they spawn and record its pid and start time;
  they ask it for its statistics within 10 s; no answer, they stop it by that record (rule 53; a server they did not start is never
  touched), start a fresh one and ask again; still none, the build runs uncached with one warning. Detecting a hang in the middle
  of a build (a watchdog that gives back the heavy slot) was dropped by the user's decision of 2026-11-25: the probe runs when a build
  starts.
- **Rule.** A tool that starts a long-lived helper holds it by its identity from the start; a helper only reachable by its own request
  protocol cannot be repaired when that protocol is what hangs.
- **Redesign (user, 2026-11-25).** `TimedJob::failed()` and `RunJob::failed()` are gone: paddock-dev parses a job's conclusion once
  into `JobOutcome` (`tools/paddock-dev/src/job_outcome.rs`: Passed, Failed, Cancelled, Skipped, Unfinished, Unknown), and every
  reader matches on it, so the compiler makes each one decide skipped and cancelled on purpose. The sweep found a third instance:
  the member gate's other-OS row (`merge_check/other_os.rs`) read an OS whose every job was skipped as clean; it is not applicable
  now.

## A stuck sccache server held every build again, and nothing tested it (2026-12-20, fix/sccache-stuck-probe, decision 815)

- **What happened.** At about 08:13 the machine's server (0.20.1, port 4226) took connections, used 0% CPU and compiled nothing; every
  build waited. The shim only tests that the port accepts, which a stuck server does. `PADDOCK_SCCACHE=off` did nothing inside a worktree
  (the worktree's cargo configuration names the shim, and the shim never read the variable). The automatic restart of 2026-11-25 to
  2026-12-18 had been removed (it restarted a healthy server twice on 2026-12-18 and cut other builds).
- **What is proven about the cause** (a read-only sample of the stuck process, its sockets and the tail of its log, saved at 08:33): the
  process had 31 threads, all of them idle over 2363 samples: the main thread and all 28 async worker threads waited on condition variables,
  one thread that is not an async worker sat in a blocking `read`, one was parked in the OS work queue; one connection was
  established and the listener was open. The log's last lines were second-level (S3) reads answered "not found" at 08:12:49 local, with
  no error in the 400 saved lines. So: no thread was running and no request was being worked on. **Not proven:** what the blocking `read` was.
  It is consistent with a thread waiting for a job token (a jobserver helper reads a pipe for them), but the sample has no symbols and
  nothing in it names the pipe; and no repetition (docs/benchmarks.md, "sccache stuck probe": a mute second level did not stall a running
  server). The tool therefore proves "stuck" by what it can see and does not name a cause.
- **Class (ER-21).** A helper that is only reachable through its own protocol hangs, and the tool's test of it (a port accepts) cannot see
  the hang. Second instance after 2026-11-25. Removing the class: a probe that uses the helper's real function with a time limit; a
  restart that does not need the helper's help follows in its own change (branch `fix/sccache-stuck-restart`).
- **Fix in this change** (`tools/paddock-dev/src/local_sccache/probe.rs`): before a build, preparation sends one tiny real compile through
  the server, in the environment the server was started with (a probe with fewer variables made a server that had just gone start a
  default one, and read it as healthy: the review of 2026-12-20), with a 20 s limit; no answer, this build runs without the cache
  (the shim reads `PADDOCK_SCCACHE=off`, and a `bypass-<port>` file for builds the tool did not start, valid for 10 minutes) with one warning
  that names the command a person runs by hand. This tool never stops or restarts the server here (a sccache client that finds none listening may start one, now with the tool's settings).
- **What "stuck" means (wrong three ways so far; keep for the restart change).** Stuck is no FINISHED work (hits, misses, writes) between two looks at the statistics, never elapsed time alone: an open port was read as alive (the shim), a slow store as stuck (8 s a request, a working server ended), and a queue as stuck (60 waiting clients: statistics in 0.02 to 0.06 s, a test compile 68 s; the 20 s limit fired twice on 2026-12-20 at 05:55:50Z and 06:06:36Z while the server worked). `Compile requests` is not finished work: it rises when a request is taken in, also in a server that finishes nothing.
- **A test or scratch run of a client for a shared server keeps the tool's file name `sccache` and sets its own port, its own cache folder and an empty credential file before its first call, `--version` included (2026-12-20, twice in one day).** A copy under another name runs as a compiler wrapper and talks to the default port 4226 (the machine's server grew about 14 `-vV` children and lost slots), and a private `./dev sccache restart` without a credential-file setting read the default one and configured the private server for the real store. The private-run helper sets port, folder, `PADDOCK_DEV_HOME` and the empty credential file together and refuses 4226; use it, never set them by hand.
- **Out of scope: a server that gets stuck in the middle of a running build, and its restart.** Compiles already waiting in `rustc` wrappers would need
  a watchdog that sees "no progress on this build while the server does nothing" and a client time-out in the shim (a wrapper that
  gives up on the server and runs the compile itself); sccache has no such client time-out of its own (measured 2026-11-25: a client
  waits for ever). Not built: the probe runs when a build starts, as decided on 2026-11-25.

## Two of the Mac's three runners were unregistered for a day, and nothing said so (2026-11-25)
- **What.** While preparing ADR 0120's runner move (read-only), `d7-mac-mini-2` and `-3` had logged `fail to invoke Declare ...
  unregistered runner` at every start since 2026-11-24 10:35, the minutes after the WindowServer abort; launchd restarted them about
  every 10 s (KeepAlive; `-2`'s `logs/runner.log` held about 19,000 such lines, two per start). Gitea no longer knew them. The Mac ran 3 jobs at
  once, not 5. The user saw only "`-2` exited with status 1".
- **Why it was missed.** A runner that cannot register is not a failed job: nothing in CI turns red, and the runner list shows fewer
  runners only to someone who looks.
- **Outcome.** The user removed both on 2026-11-25 (ADR 0120: one daemon runner of capacity 4).
- **Fix in this change.** `tools/mac-runner-move.sh` treats a lane as up only when its log says `declare successfully` after the start,
  stops a lane that Gitea refuses (no crash loop) and prints the register command; its `status` shows each lane's last start line.
- **Open.** The cause of the lost registrations is not known (the server side was not read). A check that each declared runner is
  online belongs to ADR 0074's host inventory.

## The Mac runner's Full Disk Access ended with every update (2026-11-25, fix/mac-ci-stable-identity)
- **What.** The Mac CI runner and the test browsers it starts are ad-hoc signed: their designated requirement is their cdhash, so
  TCC treats each runner update and each new browser pin as a new program. On 2026-11-09 the system TCC database had Full Disk
  Access rows for all three runners that no longer matched (auth_value 0); Chrome for Testing and Playwright's browsers are
  ad-hoc too (`codesign -dv`: `Signature=adhoc`), and they are their own responsible process, so the runner's grant does not cover them.
- **Why it matters now.** Since ADR 0120 the runner is a LaunchDaemon: TCC checks go to the system `tccd` ("user tccd
  unavailable") and a missing grant is a silent deny on `/Volumes/vault-dev`, never a prompt. The first daemon run (9063, job
  50120, `dev-tool.yml` on main) was green with no Removable Volumes request, because the runner's current cdhash still had its
  grant; the next runner update would have lost it.
- **Fix in this change.** One self-signed identity (`tools/mac-ci-signing.sh`): `mac-runner-move.sh install` signs the runner,
  `install-test-browser.mjs` signs Chrome for Testing (CI jobs only, identity from its default keychain, no runner configuration), `dyno-screenshots.yml` keeps Playwright's browsers on the boot disk and signs
  them. The user grants Full Disk Access once by that identity (docs/dev-setup.md, "Full Disk Access by a stable identity").
- **Follow-up, 22:50 the same day.** `dyno-screenshots.yml` on main still installed Playwright into
  `<work>/tool_cache/paddock-playwright/<version>/`, on the external volume, and its `chrome-headless-shell` raised a Removable
  Volumes prompt. Every CI job now installs Playwright's browsers through one script, `conformance/ci/playwright-browsers.sh`:
  one fixed folder on the boot disk for every version, then signed through `mac-ci-signing.sh --ci-hook`, the one rule for
  "CI job, identity present" that the Chrome for Testing hook uses too.
- **Open.** Whether the TCC grant for the re-signed bundle holds was not measured before the user's one-time steps; the check is the
  TCC log after the first Mac run that starts a browser.

## 2026-11-26: two worktrees' container rows shared one target folder, and only the build was locked

- **What.** Train l's `tests-linux` failed 175 tests with "failed to exec .../it-<hash>: Permission denied". The kept volume
  `paddock-linux-target-arm64` is shared by every worktree per workspace (`/target/v3/<workspace>`) and cargo's lock covers the build
  only, so another worktree's row could replace a test binary between this row's build and its nextest run.
- **Fix.** `tools/linux-container.sh --lock v<version>/<folder>` holds one host-side kernel lock per folder for the whole container run
  (build and tests); `clippy-linux`, `tests-linux` and the guardian run pass it from the same slug as their `CARGO_TARGET_DIR`
  (`pre_push/gates.rs::lock_args`). Chosen over a target folder per worktree: the volume is 10.2 GB for all workspaces (docs/benchmarks.md)
  and every extra worktree would hold and cold-build its own copy, while the lock costs only a wait on the same folder.
- **Not this.** The coordinator found the failure also deterministic in the combined lib-plus-`it` run of one worktree; the lock does not
  claim that cause (a test touching the target folder, `current_exe` or permissions is being looked for).

## A push to main searched the train's line for its base and refused a landing run that covered it (2026-11-25, fix/ci-reuse-push-base)
- **What.** Push run 9056 (main fast-forwarded from 4284e23d5 to train g's head 4ca4c56ec) refused to reuse train g's green landing
  run 9054: 9054 had tested the diff from 4284e23d5, but the push's base came out as b3ad2dd2d (run 9030), two mains back, and the
  push ran every job again.
- **Why.** `ci reuse` and the plan job searched the push's base among `git rev-list --first-parent <head>^`. A train lands by
  fast-forward, so that line is the train's: its re-merge of main has main's previous tip as the second parent, and the search never
  met it. The landing dispatch searched main's own line (`origin/main`) and found 4284e23d5, so the two never agreed.
- **Fix.** Both read main's own line from the push event's `before` (`green::push_chain`, falling back to the old line without a
  usable `before`), and a landing run whose base is an older main is still reused when its diff holds every path of the push's
  (`green::diff_covers`). Tests read runs 9030, 9045, 9054 and 9056 as recorded (`tests/ci-runs/reuse-push-base`).

## Members on an old base were pulled from trains i, k and m (2026-11-25)
- **What.** Five members were pulled from trains i, k and m because their base was older than main. The five:
  - the `testing` to `test-support` feature rename (main, 031a79c02): `paddock-ipc`'s endings tests still gated on the
    old name (fixed in `3258361e7`);
  - the ADR 0119 job API;
  - the reuse-test fixtures;
  - the heavy share design (the lock folder moved on main: `cd8625db9`, `9d9dbd867`);
  - the gitleaks job.
- **Why.** The merge check diffed each member against the train and caught stale reverts (ER-8), but nothing refused a member whose
  base was older than main, so a member's green gates proved nothing about the tree it would be merged into.
- **Fix.** Rule 100: a member merges current main and re-runs its member gate on that tip before it joins a
  train; the merge check refuses a member on an old base (the stale-base check made blocking on `ci/old-base-block`).
- **Class: a green result on an old base was taken for a green result on the tree it joins** (earlier: ER-49 reuse of a landing run,
  ER-8 combined-tree failures, train 8's eight combination failures).

## 2026-11-26: `mac-runner-move.sh install` stopped a runner under a running job

- **What.** The install booted the runner out while a CI job ran. The runner logged "shutdown initiated, waiting 3h0m0s for running jobs",
  the job's helpers (slot hold, s3-guard) were left behind, and the new daemon was not started until a second install.
- **Fix (user decision: wait visibly, bounded).** Before any change, `install` and `rollback` find the lanes whose runner has job
  processes (the processes under the pid `launchctl print` gives for the lane's label), tell the runner to take no new job
  (`launchctl kill SIGTERM`), print which job runs, and wait up to `--wait-max` (default 3600 s) with a progress line every 30 s. At the
  end of the wait they fail with nothing changed. Nothing is ended by name or by pid: the job's own cleanup ends its helpers (ER-51). The
  verify step also requires launchd's `state = running`, and a failing `launchctl bootstrap` is a failed lane.
- **Not measured.** The log line the wait prints for "which job" (`task <id> ...`) and the rule that an idle runner has no child process
  were taken from the runner's behaviour as known, not read from a real run; the tests use stand-ins.
- **Follow-up, the same day.** launchd starts a runner that exited, and a restarted runner could take a job between the end of the wait
  and the boot-out. Every loaded lane is now told to take no new job at the start, and each lane's check for a job and its boot-out are
  back to back; a job seen there sends install back into the same bounded wait and tells the runner again. What stays is the time between
  that check and the boot-out call itself (milliseconds, against a runner that needs seconds to register and fetch a task).

## Fix item: a FLAKY sccache eviction test on Windows in run 9135 (2026-11-26)
`paddock-dev::it sccache_eviction::a_cargo_file_under_the_sccache_folder_is_evicted_once_the_cache_is_over_its_cap` was FLAKY on
Windows in ci.yml run 9135 (job 50993; failed once, passed on its retry; flaky-as-failure kept the run red, ER-12) and passed in the
failed-only round 9137. Train 2026-11-26-pq did not touch what it drives: the test runs the real sccache binary through paddock-env and
paddock-testkit, and the train's sccache change was in `local_sccache.rs` only, so it did not block the landing (rule 54 (4)). A fix
item for the test's owner, which starts with a reproduction on the Windows runner and the list of causes with what rules each out
(ER-28). No sleep or raised timeout as the fix.

## 2026-11-26: the Mac is the page's, not the test machine's: the lesson of 2026-10-29 again, and `isMac()` too (WebKit on Linux, nightly 9103)

The reference apps in WebKit moved from the CI Mac to Linux (ADR 0120, 2026-11-25) and their first run, nightly 9103, failed seven specs:
Playwright's WebKit on Linux has a Mac user agent and `navigator.platform` `Linux x86_64`, so the app binds `Mod` to Cmd and draws ⌘.
Five specs still pressed `ControlOrMeta` (the host's key, Ctrl) and `shell-demo-locale` chose its key by `process.platform`; the page object
`isMac()` read `navigator.platform` alone, so two specs expected `Ctrl+Shift+H` where the menu drew `⇧⌘H`. The 2026-10-29 rule (press an app
shortcut with `pressMod`) was written but nothing enforced it, and the macOS WebKit leg had hidden the rest. **Fix:** every reference-app spec presses
with `pressMod`; `isMac()` shares `isMacNavigator` with `modKey` (one definition, with a test). **Open:** a second occurrence (ER-21): 63 files of
the apps' own e2e (`apps/*/app/e2e`, 108 uses) still press `ControlOrMeta`; their WebKit legs are the Linux ones, so the same failure waits there.
A lint rule in `paddock/e2e-*` that refuses `ControlOrMeta` in a spec is proposed, not built (it needs the user's yes: one in, one out). The chart
spec `data.spec.ts:301` (theme switch redraws the canvases) failed in the same run for a cause not shown by the log.

## A git fixture helper sat in one tool's test folder and broke two rules (2026-11-26, perf/slow-git-tests-fixture)
- **What happened.** `perf/slow-git-tests` fixed 710 s of train n's Windows job by building each `ci_runs` git fixture once per machine
  and copying it per test. The helper (`template`, `copy_tree`) lived in `tools/paddock-dev/src/ci_runs/testutil.rs` and used
  `std::env::temp_dir` (the clippy disallowed method) and `remove_dir_all` (the `safe_remove_lint` test), so train pq pulled the branch.
- **Cause.** The helper was written where it was first needed, not checked against the shared kit (ER-22), and nothing told the next
  fixture author that a per-test git repository is the slow shape.
- **Fix (user decision 74).** The helper moved to `paddock_testkit::git_fixture` (temp folder from the kit, owner, size limit and eviction
  rule in its doc), and rule 102 with the report-only check C174 flags a fixture builder with six or more git starts per test.

## A link-server test read the server's refusals the moment its client saw the end, and macOS ends the client first (2026-11-26, fix/ipc-link-flakes)
- **Symptom.** ci.yml run 9150, job 51219 (`crate (macos-latest)`): `paddock-ipc::it edges::a_link_server_with_no_descriptor_left_to_accept_tells_the_waiting_client_why`
  failed at `edges.rs:470` "the server records why: refused: []" in 0.095 s and passed on its retry.
- **Hypotheses and what refuted them.** A free descriptor (the accept would have succeeded and the client waited seconds: the try took
  0.095 s), an accept thread that never ran (the client would stay queued until its guard), another error (the list was empty), shared
  paths or timing assertions (none in the test): all ruled out.
- **Root cause.** XNU's `accept` closes a connection it cannot give a descriptor ("Don't put this back on the socket ... Drop the
  socket", `bsd/kern/uipc_syscalls.c`), so the client sees its end inside the failed syscall, before the accept thread records the
  refusal. The test child printed `refused()` as soon as the client said it was done. A synthetic probe on this Mac showed the client
  pending before the accept and at EOF right after it, with the server doing nothing more.
- **Fix.** `LinkServer::wait_refused` (a `Condvar` the record notifies, bounded by a hang guard); the child and the two spin-waits in
  `edges.rs` and `clocked.rs` use it. Stress (12 loops plus 10 CPU burners): 7 of 3,600 before, 0 of 10,800 after, 7 of 3,600 with the
  wait removed again.
- **Class.** A link-server test uses a client-side OS event as the barrier for server state (with ADR 0122's busy rig on Windows,
  runs 8425 and 9156, the other direction). Redesign: ADR 0124 (accepted 2026-11-26, option C: `wait_peers` too, and a Clippy ban on the snapshot reads with a positive control).
  rule in its doc), and rule 102 with the report-only check C174 flags a fixture builder with six or more git starts per test.

## Fix item: a FLAKY paddock-ipc link-server test on macOS in run 9150, recorded by hand (2026-11-26)
`paddock-ipc::it edges::a_link_server_with_no_descriptor_left_to_accept_tells_the_waiting_client_why` was FLAKY on macOS in ci.yml run
9150 on 4ee7d98fc (train 2026-11-26-r's landed head): try 1 failed at `crates/paddock-ipc/tests/it/edges.rs:470`, the assertion that the
server records why it refused, with `refused: []` (no reason recorded), and try 2 passed. Train r did not touch paddock-ipc, so it did not
block the landing (ER-12). `./dev ci fix-items` could not record it because the push-reuse chain broke on that landing (a reused push
verdict, fixed on `fix/reuse-chain-reused-verdict`), so it is recorded here. Same crate as the `ipc-link-server busy` Windows flakes
above. A fix item for the crate's owner: a failing reproduction first, with the causes listed and what rules each out (ER-28); never a
sleep or a raised limit.

## A push to main took an older base than its own landing run (2026-11-26, fix/reuse-chain-reused-verdict)
- **What happened.** Train r landed on main (4ee7d98fc) right after train pq. Its push run 9150 did not reuse the landing run 9148: `ci reuse`
  said the landing tested the diff from 3258361e7 and the push's diff was from 62049e300. `ci fix-items` refused 9150 as well.
- **First hypothesis, refuted.** That a push run which itself reused another run (pq's 9140) does not count. It does not: the reader takes the
  deciding run of a commit from all its runs, and a landing run is never a base by design (review round 2, P1-A). The pre-push reuse store
  (`feat/reuse-member-audits`) is not involved.
- **Cause.** `green::main_line` filtered main's tips (the push runs' commits) by the 200 newest ancestors of `head` (`rev-list -n 200`). A
  train merges many commits, so tip 3258361e7 was commit 222 of the walk and fell out, and the line fell back to the first-parent line,
  which meets 62049e300 and never 3258361e7. The landing dispatch, from the older tip 42a884158, still saw it. A second copy of the
  line, `green::touched_in`, read the first-parent line only, so a FLAKY test of untouched paddock-ipc was measured from the older base.
- **Fix.** `main_line` reads every ancestor (about 30 ms for 10,000 commits; the candidates stay bounded by the tips and the first-parent
  line), and `touched_in` reads the same line through `green::touched_line`. `ci fix-items` reads the landing verdict, as `ci landing-held`
  and the queue do: a landed commit is decided by a landing run, so the plain verdict recorded nothing (also train a's 8983).
- **Class (ER-21, finished in the same round).** One candidate line, `green::candidate_line` (over `main_line`), is now read by the push's reuse, the
  planner, the landing dispatch, the touched measure and the verdict's "last fully tested commit" hint; the hint had named 62049e300. A test
  asserts the hint and the push base agree. Earlier instance: run 9056's first-parent line.

## Fix item: a FLAKY paddock-ipc link-server endings test on Windows in run 9156 (2026-11-26)
`paddock-ipc::it endings::ipc_link_server_ends_every_connection_right_or_is_in_the_ratchet` was FLAKY on Windows in ci.yml run 9156
(job 51298, crate (windows-latest); failed once, passed on its retry; flaky-as-failure kept the run red, ER-12). Train 2026-11-26-s did
not touch the code it drives (its only paddock-ipc change was `crates/paddock-ipc/fuzz/Cargo.lock`), so it did not block the landing.
Third Windows instance of this test after runs 8174 and 8425 (the Train A fix items above), and the same crate as run 9150's macOS
link-server flake. Fixed on train 2026-11-26-t by ADR 0122 WP-2 (`feat/adr-0122-wp2-probe-gate`: the rigs hold the endpoint at the act
gate and probe the queued bytes) and ADR 0124 (`fix/ipc-link-flakes`: `wait_refused`/`wait_peers`,
`Peer::when_closed`, stop ordering and a Clippy ban on reading the server's lists without a wait).

## The strict FLAKY reading held train t for a test it never touched, and the test read raw parent links (2026-11-26, fix/flaky-er12-and-proc)
- **What happened.** Train 2026-11-26-t reached the crates workspace through `crates/Cargo.lock` alone. ci.yml run 9168 (job 51509, crate
  (windows-latest)) had one FLAKY test, `paddock-proc usage::tests::the_os_source_lists_the_children_of_one_pid_without_a_table` (failed
  once, passed on its retry). The interim strict reading of 2026-11-23 (ADR 0117 section 6) treated every test of a reached project as touched,
  and a lockfile reaches the project for a reason that is not a Cargo reach, so the flake blocked a train that changed no source.
- **Cause 1 (policy, user decision 95, 2026-11-26).** The strict reading was a stop-gap until module edges landed; the package level was
  already built and graded report-only, but a lockfile reach never narrowed. **Fix.** ER-12 is the rule again: the package level decides
  (`PACKAGE_LEVEL_FIRST_GREEN_RUN` and `Touched::narrow` are gone), and a `Cargo.lock` change touches the workspace packages whose resolved
  dependencies changed: the planner diffs the lock before and after with the TOML parser (`plan_cargo_lock`: the dependency closure of each
  workspace package, entry by entry; a version, source or checksum that moved, or an edge added or removed, below the package touches it, and its
  dependents follow through the Cargo graph). A lock that is missing or unreadable on a side, or names a package the graph lacks, reaches the whole
  workspace as before (fail closed). CI still runs the workspace whole on a lockfile change (`cargoOnly` is unchanged; the plan's `lockGraded`
  list narrows only the grade). Any other FLAKY is a fix item, recorded from the landing run by `./dev ci fix-items`.
- **Cause 2 (the test).** The Windows branch of the test asserted that every pid listed under the test child's pid is `conhost.exe`. On
  Windows a parent pid is only a number and outlives its process (ADR 0033; the same class as run 8694): a process whose parent ended is listed
  under whatever holds that pid now. This crate's tests leave orphans on purpose (`Mode::Leave`, `Mode::Tree` sleepers), so a test child that
  receives a recycled pid is listed with a stranger. The product's tree walk already refuses a child that started before its parent; the test read
  the raw list. Ruled in by: a kid whose start precedes the child's. Ruled out by reading the code: a child not yet visible (the first assertion on
  the same list passed, or the test would have failed there) and a sleep child that ended (it lives for the whole test). Not provable from run 9168:
  its log reaches the reader without the assertion message, and Windows is CI-only here. **Fix.** The test keeps the children that started no
  earlier than the child (`real_children`, the walk's rule) and skips a host that ended since the listing; a portable test with a fake source (an
  orphan older than its parent, an ended child, an equal-tick child) pins the rule, and the assertion message names both pids.
- **Class (ER-21).** A test that asserts on live OS process state through the raw list instead of the product's identity rule (second instance:
  run 8694's runner counting an orphan's tree). No new check: the product's rule is the one definition, and the test now calls it.

## Fix item: a FLAKY paddock-proc child-listing test on Windows in run 9168 (2026-11-26)
`paddock-proc usage::tests::the_os_source_lists_the_children_of_one_pid_without_a_table` was FLAKY on Windows in ci.yml run 9168
(job 51509, crate (windows-latest); failed once at `usage.rs:1558`, passed on its retry; flaky-as-failure kept the run red, ER-12).
Train 2026-11-26-t did not touch paddock-proc. The failure: a listed child of the test's sleeping child was `sccache.exe`, not
`conhost.exe`. Windows keeps a dead parent's pid in its children's parent field and hands the pid on, so a process started before
the test's child (here a compile-cache server) can name the child's pid as its parent. `OsSource::children` is the raw listing; the
tree walks drop such a stranger by start time (ADR 0033, `orphan::descendants_skip_a_stranger_older_than_its_claimed_parent`), but
this test asserts the raw listing. Fix: the test keeps only children that started no earlier than its child (`ProcessSource::started`)
before it checks their names, with a failing test first (bug-fix skill). Open; not fixed on train 2026-11-26-u.

## The raw child listing of a pid is private to its filter, with a Clippy ban (2026-11-27, feat/proc-children-filtered, user decision 98)
- **What happened.** Runs 6603, 7448 and 9168 were three tests of `paddock-proc` that read `OsSource::children(pid)` raw and asserted on what it
  listed (the last: every child of a test child is `conhost.exe`). A parent pid is only a number and on Windows it outlives its process
  (ADR 0033), so the raw list can hold the orphans of an earlier holder of the pid. The tree walk already refused such a child; the tests did not.
- **Fix (ER-21, the class named, the simplest complete fix).** The trait method that lists is now `ProcessSource::listed_children` (hidden, raw,
  implemented by the sources). The only listing callers get is `ProcessSource::children(parent: ProcessId) -> Vec<ProcessId>`, which keeps a child
  that started no earlier than its parent and no later than the scan that listed it, and returns nothing when the pid now names another process;
  the tree walk uses it. `crates/clippy.toml` bans `paddock_proc::usage::ProcessSource::listed_children` everywhere (the one default body carries the
  `#[expect]`). The positive control is `usage::tests::a_raw_listing_is_what_the_clippy_ban_catches`: its `#[expect]` is unfulfilled, and Clippy
  fails, if the ban is removed or stops resolving the path. Callers checked across `crates/`, `apps/` and `tools/`: only `paddock-proc` itself
  (`usage.rs`, `tests/it/orphan.rs`) implements or calls the trait; Debrief's, Dyno's and Pitcrew's `ProcessSource` are their own ports.

## Three FLAKY tests of runs 9225, 9237 and 9238: identity read after the event, a limit over setup, a handle that keeps a process readable (2026-11-27, test/proc-state-waits-flakes-v2)
- **What happened.** (1) `guardian::unix::tests::an_owner_killed_the_moment_its_guarded_spawn_returns_leaves_no_child` was FLAKY on macOS (9225, 9238):
  "children []" in 0.03 s. The owner printed the child's bare pid and the test turned it into a `ProcessId` after the guardian had already ended
  the child, so `ProcessId::of` found nothing. (2) `session::tests::a_child_that_does_not_answer_is_ended_at_the_deadline` was FLAKY on Windows
  (9238): the 300 ms read limit also bounded the warm-up, and a slow start of a test binary met it. (3) `stable_workspace::tests::a_hung_phase_...`
  failed both tries on Linux (9237): the slot-folder phase does real work on disk and shared the hang's 1 s limit.
- **First hypotheses and what refuted them.** The owner dies before it prints: `println!` flushes per line and a pipe keeps what was written. The
  guardian leaves the child: the retry passes and child and folder are gone. A reused pid: no start time was read. For (2) the quiet read ending
  early: the panic is at the warm-up unwrap. For (3) the hang fake failing: the error line named the earlier phase.
- **Confirmed by** a run with the cause forced and a run without it: reading the owner's report only after the guardian finished fails 1 of 1 on
  the old reader and passes 300 of 300 (20 CPU burners, macOS) with the identity printed by the owner; the old hung-phase shape with a 0 s limit
  fails with the CI message and the new shape passes 100 of 100. (2) has no macOS reproduction; its evidence is the trial's Windows leg.
- **Two sub-cases of the class** (ADR 0124: a test reads live process state at one instant, after the event that can change it). (a) The target is
  named late: a pid looked up after the code under test acted; the identity must come from the holder while it lives (the owner prints pid and start
  time). (b) On Windows an ended process stays readable, and its state is `Unknown`, never `Exited`, while any handle to it is open (the test's own
  `Child` included): trial 9253's statewait test waited its 40 s bound until the handle was dropped.
- **Fix.** The three test shapes above, and a clock mark on every phase of the hung-phase run (ADR 0103). The mechanism that makes (a), (b) and the
  limit-over-setup case impossible is proposed on `test/proc-identity-ban`: a Clippy ban on `ProcessId::of` in test code, a `wait_ended` that drops
  the handle first, and the existing `no-clock-mark` check extended to every phase. Open until it lands.

## Per-member trials on a moving train cost more than they proved; one trial of the tip does (2026-11-27, docs/batched-member-trials, user decision)
- **What happened.** On train y each member's own CI trial ran on a train that kept moving: the trials went red on other members' defects, proved
  little about the member, and took about 30 minutes each. Train z (2026-11-27) merged 8 members in about 40 minutes with the fast static rows per
  member and one trial of the train tip, against about 90 minutes for one-by-one trials.
- **Rule 100 amended.** A member has its own trial on the train only when it has no green trial on main (a Linux trial with `--onto origin/main` on its
  head, or on a head whose only differences are merges of main); with one it joins with `--no-trial "trial <run id> green on main"`. One trial of the tip
  covers the rest; red means pull the member it points to (ER-8). The final full run and `landing-held` are unchanged (ER-49).

## Path-keyed registers follow a pure rename (2026-11-27, fix/registers-follow-renames, ER-21)
- **What happened.** The crate move `tools/throttle/src` to `crates/paddock-throttle/src` (45ec96c97, bf651d875) re-registered entries in the C53 baseline
  and the C30 allow list by hand and re-placed a C171 waiver: the allow-list growth guard read a rewritten path as a new entry (needing the user, ER-46),
  C171 asked `git diff --no-renames` and so read every line of a moved file as added, and rustfmt put a spread-out call's literal below its waiver comment.
  The paddock-dev crate split moves about 40 modules and would have hit this on every batch.
- **Fix (ER-21, the simplest complete fix).** One reader of git's own rename detection per host: `baseline::renames` (Rust, through the `git diff`
  parser of `merge_check::diff`, `Ctx::renames` once per run) and `renamedFiles` in `util/baseline.mjs` (`git diff -M --name-status -z`). The shared
  allow-list readers (C131, C173 on Rust; C30, C135, C140 on JavaScript) let an entry follow its file (an entry under the old path counts for the new
  one and a warning asks for the rewrite), and `baseline::growth_following` and `baselineGrowth({ rekey })` read both sides of the growth comparison under
  the files' current paths, so a rewritten entry is not growth. C135 and C104 pass a `rekey`; C53's liveness baseline already followed a move by hash
  (`moved`, not growth). C171 reads `git diff -M`, and its waiver may sit above the statement that holds the literal. A moved file's changed content is
  judged as usual: a new offending line still fails, and a new entry is still growth.

## A test that starts the push gate takes its locks in its own state folder (2026-11-28, fix/prepush-test-hang, ER-14, ER-51)
- **What happened.** `pre_push::tree_everything_that_runs_green_is_exit_0` timed out at 900 s with almost no CPU in a local member gate (train aa member 6)
  and passed in 8.5 s on the retry. The test starts the real `./dev check --pre-push` in the repository's own tree, and the run keeps its state (logs,
  step history, one lock per build folder) in `<git common dir>/paddock-pre-push`: the folder every worktree of the repository shares. Its clippy row
  took the build-folder lock of `<worktree>/crates/target`, the same key the member gate's own clippy row holds for the whole step, so the test waited
  for the real gate (a live holder inside its row cap is progress, so the wait is bounded only by the 30 min stall limit).
- **Evidence.** Holding that lock from another process made the test run 237 s instead of 14 s and end when the holder let go; the new test below was red
  before the fix. With the state folder given by the test, the same held lock leaves the test at about 10 s.
- **Fix (ER-44).** `PADDOCK_PREPUSH_STATE` names the state folder of a run (test-only in the settings register); `dev_heavy` in
  `tools/paddock-dev/tests/it/pre_push.rs` gives every run one under the test's own folder, which fixes all the `tree_` tests that run a gate row at once.
  `tree_a_run_takes_its_build_folder_lock_in_the_state_folder_it_was_given` fails if the variable is ignored.
- **The class (ER-21), closed in the same change.** Tool state under the git common dir (`<common>/paddock-pre-push`, `<common>/paddock/waits`) is
  shared by every worktree. Each such folder has a test-only `*_STATE` row in the settings register (`PADDOCK_PREPUSH_STATE`, read by `pre_push::state_dir`, which
  the test cache and the slow-row records use too; `PADDOCK_WAIT_STATE`, read by `wait_lock::dir_for`), and `paddock_testkit::process::STATE_FOLDERS` makes every
  `TestCommand` set all of them inside its private folder. `tests/it/state_folders.rs` fails when the register declares a `*_STATE` setting the harness does not
  set (shown red by dropping one). The owner map, the hook copies and the repository exclude file also live in the common dir, but only worktree, hook and disk
  commands touch them and their tests run in repositories they make. No test started `ci test-cache` or `landing-held` in the checkout.

## A held-back count with no reason hid a timed-out store lookup (2026-11-28, fix/test-cache-reasons, ER-27)
- **What happened.** Train aa's run 9329 reused 56 of 61 Linux packages in the shadow report and its landing run 9335 reused 0, on a tree whose
  `crates/` differed only in `paddock-throttle`. The record steps printed `recorded 0 packages (61 in the log; 14 held back: a trusted record, or no
  definite answer, ...)` and nothing more. The cause was in two places only: the plan job's one `::notice::` (`reuse is off for Linux-X64 crates: curl:
  (28) Operation timed out after 5002 milliseconds`, the plan step took 46 s against 3 s in 9329) and, in the record step, nowhere (it printed no
  shadow line and no notice when its own lookup failed). One request out of 61 timing out on the RustFS store turns the whole call off (ADR 0116 §5), so
  every package ran and none was replaced. macOS in 9335 was fine (50 matched, 50 held back because a trusted record exists, which is the write-once rule).
  The `61 in the log` was the candidate count, not what the log held.
- **Fix.** `test_cache::reasons::Tally` counts the decisions of a lookup by reason; the plan (per class, workspace and filter), a local lookup and the
  record step print `reused R of T; ran because: no record K, blind B, ... reuse off F (cause)`, the record line says `recorded N packages of T
  candidates (P passed here; not in this leg's partition ...: Q; failed or not clean: F); held back M: A already trusted, U undecided, B blind or never
  cached, S store lookup failed (cause)`, and a record step whose lookup failed prints its cause as a notice (and still no shadow line: nothing was
  measured, ER-33). A count in a log line always carries its reasons.

## A wait ended on a 401 its own token had not earned (2026-11-28, fix/ci-wait-token, ER-28)
- **What happened.** On 2026-11-27/28 five `./dev wait --ci-run` waiters (runs 9284, 9285, 9286, 9320, 9321) ended after five failed looks with
  `HTTP 401 invalid username, password or token`, while a fresh `curl` or `./dev ci trial-verdict` with the same `GITEA_TOKEN` worked.
- **Causes ruled out (ER-28).** A temp config file removed by a reaper: the main-tree client sends the token on standard input (`-K -`), there is no file (the
  `curl_config` writer on `fix/test-cache-windows-records` is for the S3 and download paths). A child that lost the environment: the token is read once and
  held in the probe; a running waiter's environment held the same token as `~/.zshenv` (hash compared, never printed), unchanged since 2026-11-14. A lazy
  or expiring secret: none exists. A per-wait-age timer: the failures end at the same wall-clock minutes for waiters that started at different times
  (about 00:08 and 00:29), so the cause is not the age of the process. Reproduction: a 10-minute `./dev wait --ci-run` and 17 minutes of the same
  request through `-K -` every 15 s stayed 200; the refusal did not recur, so it is a transient Gitea or proxy refusal (Gitea behind Caddy), not proven further.
- **Fix.** `CiRunProbe` holds through a 401 that follows a good look in the same wait (up to 40 looks, 10 minutes at 15 s; the length of a real refusal is
  not measured), writes one `::warning::` and one "answers again" line, and at the end prints one `::error::` naming the likely causes and the check to run.
  A 401 on the first look is a wrong token and ends as before.
- **Shared layer (same branch, coordinator's step, ER-22).** The hold also lives in the one HTTP layer: `CurlHttp` is now `Retrying<CurlOnce>`, so every
  READ caller (ci_runs client, trial-verdict, verdict, load, the artifact reader) holds and retries a 401 or 5xx with backoff (2, 4, 8, 16, then 30 s,
  at most 5 minutes in total) for a 401 once the process has had a good answer (a 5xx or a network failure, curl exit 6, 7, 28, 52 or 56, is retried on the first call too: the 2026-11-27 18:00 outage was connect timeouts), with one `::warning::`, one recovery line and one final error naming the causes.
  Writes (`send_json`, `post_json`: a dispatch, PUT, DELETE) are never retried, because a retried dispatch could start two runs; a test pins it. A 401 before
  any good answer stays a wrong token. `wait --ci-run` uses `CurlOnce` and keeps its own probe-level hold, which respects `--max` and the clock.
  `ci_runs::client::Client` lost its own 4-attempt retry and its `backoff_ms` (one mechanism, ER-22): a read through it is retried by the layer's schedule
  only, once. A first-call blip (before any good answer) is no longer retried at all; the layer holds only after a good answer.

## A curl config reads backslashes in quotes as escapes (2026-11-27, fix/test-cache-windows-records, run 9265)
- **What happened.** The Windows crate leg recorded 0 of 61 packages in a green train run: its store lookup failed (no `test-cache shadow:` line, which
  every other leg printed), so every record counted as "no definite answer" and was held back. The record step wrote the scratch paths
  (`D:\a\_temp\...`) into the curl config in double quotes; curl reads `\\ \" \t \n \r \v` there as escapes and drops a backslash before any other
  letter (curl `-K` format), so it wrote the answers to other files and the call failed. Linux and macOS paths have no backslash, and
  paddock-dev (never cached) asks no lookup, so nothing had shown it. The failed lookup printed no cause.
- **Fix.** One writer, `curl_config::line`, escapes every value paddock-dev writes into a curl config (the test-cache store, `CurlHttp`, the
  throttle download token), per the `-K` rules of the curl manual; a test per caller proves it uses the writer, a real curl run proves the read-back on
  a name with `\t\r`; the record step prints a `::warning::` with the cause when its lookup fails (ER-27, ER-44); the crate job runs
  `ci test-cache selfcheck --shared` on every leg before it records (ER-33). Not covered: the shell and Node scripts that write a config
  (`conformance/ci/dev-tool-publish.sh`, a token with no backslash or quote) are not Rust and still write their own line.

## A polling receive timeout leaves a Windows socket in an undefined state (2026-11-28, fix/chromium-new-tab-windows, ER-27, ER-28)
- **What happened.** `real_browser::a_new_tab_loads_a_page_at_once` failed once on the Windows crate leg of train run 9276 (job 53191, try 1,
  1.5 s: `b.new_page().unwrap()` gave `Err(Closed)`; try 2 passed, so the run read FLAKY). It is one hit in the ~400 CI runs read (since 2026-11-20); the
  earlier `ERR_ABORTED` failures of this test are the ones ADR 0033 disproved (pid reuse) and the lessons above explain (a replacing navigation).
  `Closed` has four sources (browser exited, connection ended, the new tab's session or target reported gone, the first-page watch ended) and the
  error carried none. 40 of 40 runs on macOS stay green, so the Windows cause is not reproduced here (no VM, rule 101).
- **Cause (documented behaviour, not reproduced).** `cdp::Connection` polled its socket with `set_read_timeout(20 ms)` and kept using it after each
  timeout. Winsock documents for `SO_RCVTIMEO`: "If a blocking receive call times out, the connection is in an indeterminate state and should be
  closed" (learn.microsoft.com, Winsock "Socket options", read 2026-11-28). A poll that races a reply can lose bytes; the next frame then fails to
  parse, the reader ends and every call is `Closed`. Ruled out by reading the code: `Page::attach` marks gone only on Chrome's own detach, destroy
  and crash events; `first_call` and `closed_wins` return `Closed` only for a gone page or an ended connection. Not ruled out: Chrome ending the
  connection itself (the first log line of the new `The DevTools connection ended:` says which).
- **Fix.** The connection has no receive timeout: a reader thread blocks in `read`, a writer thread sends what callers queue, and a drop shuts the
  socket down to wake the reader. Why it ended is logged once (`The DevTools connection ended: ...`, ER-27). Tests: `the_socket_has_no_receive_timeout`
  (red: `Some(20ms)`), a frame written in pieces, and a browser-closed connection.
- **Proof so far.** One Windows CI trial; one run cannot show a rate near 1 in 400, so the entry stays open: if `Closed` shows again, the new log line
  is the first thing to read.
- **Copies (rule 55, `browser-driver`).** Debrief's `chromium-driver/src/cdp.rs` got the same fix in the same change (red: `Some(20ms)`). The fake
  DevTools servers of `paddock-chromium` and Debrief poll a non-blocking socket after the handshake instead of a 10 ms receive timeout (red: the
  `the_fake_waits_for_a_late_handshake_and_then_ticks` test expected no timeout and saw `Some(10ms)`). Spotter's `cdp.rs` already polled a non-blocking socket.

## A test that builds inside its time budget fails together with its family on a cold build (2026-11-28, fix/nextest-build-cost-class, run 9371)
- **What happened.** CI run 9371 (a cold cache after a rustflags change) stopped ten plugin tests at the default 60 s (five of `cargo-paddock-plugin::it
  test_command` in one `crate` job, five of `paddock-plugin-host::it faults` in another); all passed on the retry in 37 s to 46 s, and flaky-as-failure turned the legs
  red. Every test that locates the plugin fixture starts `cargo build -p paddock-plugin-test --bin ...` when the program is not built (CI selects the two
  packages without `paddock-plugin-test`), the children wait on one build, and a cold build is longer than the limit meant for the test's own work. The
  census found 54 such tests in `crates`, 21 in Pitcrew and 1 in Debrief; the stand-in compile (`rustc`, 0.3 s) is no member.
- **Fix.** One cost class, `build` (ER-12, ER-44): a test that starts a compiler or `cargo build` has the name prefix `build_`, each workspace's default
  nextest profile gives that filterset a budget from the measured cold time (docs/benchmarks.md, "test build cost class"), and every place that starts a build
  calls `paddock_testkit::build_cost::charge`, which fails a test of another name under nextest. paddock-dev's `build_cost` tests check the places and the
  overrides by `syn` and the TOML parser, with positive controls. Not fixed here: the child `cargo build` does not get the parent's `--config` flags, so a
  rustflags change makes it a full rebuild (the class takes the cost, it does not remove it).

## A golden went stale and the push passed (2026-11-28, fix/prepush-golden-rows, trials 9286, 9327, 9360)
- **What happened.** Three times in two days a change altered what a golden records and only a CI trial went red: `fix/sccache-start-reliable` and
  `fix/pipefail-grep-q` changed setup-rust shell steps and left `tests/golden/ci-run/commands.tsv` stale (9286, 9327); `fix/flaky-touched-grading`
  changed the planner's output and left the planner goldens stale (9360). The push gate ran no golden test, and the member gate's `tests` row only
  runs for a workspace with a changed file of its own: an action file belongs to no Cargo workspace.
- **Fix.** The generator registry already declared the ci-run golden's inputs; it now declares every golden (`golden = true`: `ci-run-golden`,
  `planner-golden`, `ci-host-golden`) and the push gate's `goldens` row runs `./dev gen check --only <the goldens the change reaches>`, planned from the
  same registry and model (no second mapping, ER-22); a stale golden prints its entry's bless command. A test fails when a file holding a golden test is
  marked by no golden entry, with controls (ER-33). Cost: docs/benchmarks.md, "the golden row in the push gate".

## A lost final report made a green run read as red (2026-11-28, fix/verdict-proven-lost-report, run 9388)
- **What happened.** Train ad's run 9388 ended success, but its `ui` job (54599) was marked failed on attempt 1 although all 18 of its steps ended `success`
  and its log ran to the container clean-up: the runner's final report was lost. The job was rerun (attempt 2, green) and the verdict and landing readers
  refused the run, because any failed job of an earlier attempt made it red (ER-15's "in-place retry").
- **Fix (user decision 137, 2026-11-28).** `verdict::read_earlier` accepts an earlier attempt's failed job only when that attempt proves a lost report: its
  own step records list steps and all ended `success`, and its own log has no failure line and ends with the clean-up. It is read, never assumed. One
  `::notice::` line names each accepted job; a failing, cancelled, skipped or missing step, a failure line, a log that stops early, or an unreadable
  log (not measured, never a pass: ER-33) still blocks. Replay shapes `lost-report-rerun` (9388) and `failing-step-rerun` (9280). Gitea's raw log has no
  per-step result line for a main step (only `Success - Post ...`), so the step results come from the job's step records.

## A job's work finished and its result or log was lost (2026-11-29, feat/job-result-records, runs 9501 and 9502, ER-33, ER-27)
- **What happened.** Train al's run 9501: the `ui` job had all 18 steps green and was marked failed five minutes after its log ended. Run 9502: `quick checks`
  had every step failed in the same second and Gitea had no log (`unable to open task logs ... .log.zst`). Both were the runner's report or the
  server's log, not the code (decision 137's class, now in the deciding run, with nothing later to rerun and prove it). A reader that has only the server's
  records cannot tell them from a failure.
- **Fix (user decision 172, 2026-11-29).** Each graded job of ci.yml ends with the `job-record` action (`if: always()`): `./dev ci job-record write` records the
  job's name, run, attempt, `job.status`, the steps that have an `id` and the time, and the pinned v4 fork uploads it as `job-record-<job>-a<attempt>`. The
  verdict, landing and trial readers ask `job_record::lost_report` for a failed job whose log is missing, or whose log and step records show every step passed (run 9280's `crates` job had failing steps and a log ending `Job succeeded`: its failure was real, so a log alone proves nothing): success is a proven
  lost report (a `::notice::` line), a failing step is red, a missing or unreadable record stays not measured, and a log that shows a failure is never
  overridden. A test (`ci_job_model`, `tests/it/job_model.rs`) fails when a graded job lacks the step or its `job-name` drifts from its `name:`. Replay shapes
  `lost-report-ui-failed` and `lost-log-quick-failed` (9501, 9502), `lost-log-record-all-passed` and `lost-log-record-step-failed` (synthetic).
  The runner's `steps` context lists every step by its number (trial run 9516: `0`, `1`, `10`, ... with their outcomes), so the record holds all of them; a skipped step
  ran nothing and counts as no failure; `job.status` is the job's own aggregate.

## Files moved and the path registers still named the old path (2026-11-28, feat/moved-path-check, C183)
- **What happened.** During the paddock-dev split, files moved twice and registers keyed by path kept the old path: conformance's `mention` lines and
  `conformance/ci/checkout-profiles.txt`, the `ci-runs-reader:` test list and paddock.ci.json `hostTests` entries. Only a full conformance run saw it, and each
  time it cost a gate round (user, 2026-11-28, in chat). The conformance engine's allow lists and baselines already follow a rename
  (`baseline::renames`); the hand-kept registers did not.
- **Fix.** C183 (report-only, ER-41) reads git's own rename detection for the change range once (`git diff --name-status -M`, `Git::moves`, ER-42) and
  names every line of the declared path registers (`c183::REGISTERS`, one list, ER-22) that still has an old path: "moved to <new path>" or "deleted", with
  file:line. The push gate's `moved-paths` row runs it only when the push renames or deletes a file. Cost: docs/benchmarks.md, "the moved-path row in the
  push gate".

## A row's child queued behind the rows that spawned it, and the gate called it run time (2026-11-28, fix/gate-rows-child-queue)
- **What happened.** The member gate's `goldens` row took 424 to 589 s although its build was 12 to 23 s. The row starts `./dev gen check`
  without the gate's `--priority train`, so the child's throttled build queued at normal priority while every train-lane row overtook it.
  The row is not heavy, so no `throttle` timed it: `row-timings.tsv` counted the queue as run time, and the watchdog (a build's output is
  buffered by `gen check`) saw "no unit finished for ~313 s, 0.1 s CPU" and could have stopped a row that was only waiting. The class is
  "throttle queue time counted as run time": train i's row study (64% queue) and member-audits' 156 s and 370 s queues are earlier instances.
- **Fix.** Every row whose `./dev` child takes a slot (`gates::SLOT_TAKING_DEV_COMMANDS`) passes `Priority::args()` on; a test reads the
  planner's rows against that list. Such a row gets a per-row status file (`THROTTLE_STATUS_FILE`); throttle appends queued, admitted and done
  as JSON lines (`paddock_throttle::status`, one definition for writer and reader, no text parsing, ER-42). The watchdog judges a queued child
  as waiting, the row cap and the table leave the queue out of run time, and a wait is not quiet time in the stall report. Such a row is never
  heavy itself (a test asserts it, ER-43). Cost and numbers: docs/benchmarks.md, "Gate rows whose child queues".

## Every new check edited the same six lists, and parallel branches conflicted on them (2026-11-28, feat/generated-check-lists)
- **What happened.** A Rust check was named by hand in six places: `register_checks!` in `check/mod.rs`, a `mod check_c<n>;` line in `tests/it/main.rs`,
  `BORN_IN_RUST` in `check_engine.rs`, `conformance.rust` of `conformance/paddock.ci.json`, the id list in the README and the file itself. Train ag's
  C181, C182 and C183 each added a line at the end of the same lists and conflicted twice (user, 2026-11-28, in chat). The JavaScript checks had
  already been fixed this way (`paddock-check-lists.mjs`); the Rust host still had hand lists, and a test that printed the block to paste.
- **Fix.** A check declares itself once, in its `impl Check` (`origin()` is new: ported or born in Rust). `build.rs` writes the registry and the test
  module lines into `OUT_DIR` from the file names (`check::scan`, shared by the build script and the tests), so no committed list exists to conflict on or
  go stale; `./dev check lists` writes `conformance.rust` and the README's table of Rust checks from the registry, and `./dev gen check` (entry
  `rust-check-lists`, ER-40) flags a stale one. A new check is one `c<n>.rs`, its `tests/it/check_c<n>.rs` and its `docs/gates.toml` entry (kept by hand:
  it holds approvals). The class is "a list that must equal the files is kept by hand" (ER-42): the JavaScript lists, the CI golden and the
  `mod` lines of other test binaries are the earlier instances. Cost: docs/benchmarks.md, "The Rust check lists".

## A test read the real CI server and held 300 s when Gitea was down (2026-11-29, fix/tests-never-reach-ci)
- **What happened.** `plan --ci` run as a push in the golden tests had no `GITHUB_SERVER_URL`, so `plan_cmd::green_base` read the real Gitea. With Gitea
  down the retrying reader (`wait::READ_HOLD`) held each such test 300 s and the member audits timed out for everyone. Ten places defaulted to the real
  server, each with its own literal; the test kit's `TestCommand` clears the environment, so nextest's own marker never reached the child.
- **Fix (ER-14, ER-22, ER-33).** One seam, `ci_server::resolve` (explicit value, then `GITHUB_SERVER_URL`, then the real server), refuses the real server under a
  test run (`PADDOCK_TEST_RUN`, which `TestCommand` now gives every child, `NEXTEST_RUN_ID`, `RUST_TEST_THREADS` or a `cfg(test)` build), and the same
  refusal stands in the one curl transport so a clap default cannot bypass it. The shared stand-in is `paddock_testkit::ci_server::url()`. A test that
  sets no server fails at once with the fix named; a positive control runs the same plan on the stand-in.

## A kept folder shared by several worktrees, with no per-worktree key and no lock (2026-11-29, fix/shared-folders-audit, ER-51, ER-21)
- **What happened.** `./dev gen check` kept one build folder per workspace for every worktree (`<dev-targets>/gen-check/<workspace>`, no key, no
  lock). Cargo's mtime check skipped recompiling paddock-dev's `build.rs` when an older tree had built there first, so `check_registry.rs` was never
  written (train ai). The per-worktree build-folder rule before it was the first instance. The audit of every kept folder the tools and scripts pick
  (docs/kept-folders.toml) found one more shared, unlocked folder: the trial clone `<dev-targets>/trials` (one clone for every agent's
  `ci dispatch --trial`, `merge sync-member` and `ci trial-prune`, each fetching, merging and moving its `trusted` worktree).
- **Fix.** The gen-check folder is per worktree (`kept_folders::worktree_key`) with an owner record whose `link` names the worktree, so
  `./dev worktree drop` and `clean` remove it (`kept_folders::evict_for_worktree`, through `safe_remove`) and `./dev disk clean` finds it (container
  `gen-check`). The trial clone is taken under one lock (`clone.lock`) for the whole use and released before the dispatch waits for a runner (ER-43).
  The register names every kept folder with its sharing, key, lock, owner, cap and eviction; a test fails when production code derives a kept folder's
  root that the register does not name (or names and no longer does), and the number of declared gaps only shrinks (`MAX_GAPS`).

## A new env var and a new job in ci.yml made every crates test "touched", and two untouched paddock-proc flakes blocked train al (2026-11-29, fix/flaky-grade-untouched-crate, ER-12, ER-21, decision 173)
- **What happened.** Train al (run 9503) changed no file of paddock-proc, but ci.yml's header gained an env var and a new job. The planner could not split that
  change into jobs (`gitea_targets` gave `None`), planned everything with a reason that can alter a test, and the grade (`Touched::reaches_test`) read "every test of crates
  is touched": two paddock-proc tests that failed once and passed on the retry blocked the landing.
- **Class (ER-21, third instance).** The FLAKY grade's "every test of a reached project" reading, narrowed one reason at a time: a lockfile (decision 95), ci.yml's plan job and
  upload steps (run 9329, `ci_change_is_inert`), now ci.yml headers and new jobs. Each fix classified a smaller set of reasons.
- **Fix (user decision 173).** Every reason from a `.gitea` workflow or action or a `conformance/(ci|release)` script is `Alters::No` when the planner read the file's two revisions
  and they differ, also when nothing narrows it to jobs. `ci_change_is_inert` and `without_uploads` are deleted (they were the per-reason classification this replaces). A
  Rust build input (toolchain, `.cargo/`, `lint/`), a UI file, a global file, a file with no reader, and revisions with no difference stay whole (fail closed).
  The real run is the replay shape `flaky-ci-header-reach`.

## Two paddock-proc run tests failed once on Windows: a timeout that ran before the child started, and a read right after the return (2026-11-29, fix/proc-run-windows-flakes, ER-12, ER-28)
- **What happened.** In train al's run 9503 (`crate (windows-latest)`) `a_run_tells_its_caller_who_it_started_while_the_program_runs` (`id.has_ended()`,
  run.rs) and `an_endless_writer_without_stop_on_cap_is_truncated_until_the_timeout` (`o.truncated`) failed their first try and passed the retry.
- **Causes.** (1) The endless child is this whole test binary re-executed; `run_bounded` starts its timer after the start, so on a loaded Windows
  runner (image load, antivirus scan) the 800 ms timeout can end the run before the child has written 1000 bytes. Reproduced on macOS with a child
  that starts 1.5 s late: the old test fails at the same line, the new one passes 20 of 20. (2) The run returns when the pipes closed and the
  status arrived, but Windows lists an ended process while any handle to it is open (the run's own waiter thread drops its `Child` a moment later),
  so a table read right after the return can still say "running"; the documented signal is the process handle (`WaitForSingleObject`, Microsoft
  Learn: Terminating a process; "TerminateProcess is asynchronous"), which `statewait::wait_exited` already waits on (trial run 9253).
- **Rejected.** Pipe handle inherited by a concurrent spawn (it would delay EOF, not hide the bytes; test 2 failed after 1.4 s, inside the pipe
  grace); a product bug in `run_bounded` (its outcome and output were right for what the child had done).
- **Fix.** Test 1 waits on `wait_exited` with the hang guard. Test 2 gates the start on a ready file the child writes after its first block
  (`run_bounded_noting`'s callback returns before the timer starts), so the timeout always ends a child that has written. No sleep, no longer timeout.
- **Class.** A test that asserts what a child produced inside a short run timeout. `a_hung_program_and_its_grandchild_are_ended_at_the_timeout` (1.5 s,
  needs the child's pid line) has the same shape and has not failed yet.

## File-watcher tests assert the product promise on one real-OS smoke test, not one event within a time (2026-11-30, feat/watcher-tests-c, ER-12, ER-21, ER-28, ER-33)
- **What happened.** The class of the 2026-11-21 lesson came back three more times (run 9011 on 2026-11-25, run 9539 and train ap's member gate on 2026-11-30) **after** the probe of
  `4dd73bcd6` had proven the stream live: a later change was still not reported for 30 s, so the fix that waited out a slow start did not cover a change lost on a live stream.
  Five instances in all (docs/adr/0127-a-file-watcher-test-asserts-what-the-watch-promises-the-logic-on-the-fake-source-the-os-watch-in-one-smoke-test-per-os-in-a-quiet-lane.md); the retry kept each run red under flaky-as-failure.
- **Cause (not told apart, ER-28).** fseventsd delayed the event past 30 s, or FSEvents dropped it and notify 8.2 discarded the ancestor-path drop notice (notify issue 1018). Neither can be
  made on purpose without loading the user's Mac (ER-14); the fix does not need them told apart: a test that does not depend on one event passes under both while the stream stays alive.
- **Fix (user, 2026-11-30, in chat; D1 option C, D2, D3).** The packs real-folder test is deleted (its logic stays covered by `reload::the_watcher_thread_applies_a_change_a_break_and_a_delete_without_a_restart`
  on `FakeSource`). The paddock-watch test is split into two `os_watch_` smoke tests that rewrite the path under test every 250 ms until the action sees it and fail only after 30 s
  with nothing reported, naming fseventsd's CPU, memory and uptime; the recursive one pre-creates the sub-folder and rewrites only the file inside it, so a root event cannot pass it. The
  group `os-watch` (one thread) is in `crates/.config/nextest.toml`; the planner already reaches the test target through the graph (a change to `native.rs`, a dependency of the package or the
  `notify` lock entry), and a full run and the nightly run it on every OS. The rule is rule 103 in docs/rules.md.
- **Controls (ER-33).** A source that never reports fails the wait at its guard and names what it waited for; the daemon-state reader says "not measured" when fseventsd is not in the listing.
- **Class (ER-21).** "A test of an OS notification assumes it is prompt and lossless" (2026-11-21), five instances; the redesign is the ADR's, this is its first half (notify 9 for the drop notice
  is a separate branch, the fseventsd research a separate note).

## Two readers of one question: what a change reaches was answered by the rule tables and by the graph (2026-11-30, refactor/delete-rule-planner, ER-21, ER-22, decisions 161, 173, 178)
- **What happened.** `plan.rs` held rule tables (`affected()`, `GLOBAL`, `OWNERS`, `DOC_INPUTS`, the `.gitea` readers) and the repository graph (ADR 0117) answered the same
  question. Readers of a plan went to one or the other until decision 178 made `plan::planned` the one entry; `--compare` and `--replay` and a `[planner] mode` switch kept
  the tables alive beside it.
- **Instances of the class (ER-21).** Decision 161 (the plain `./dev plan --files` answered `ui: false` from the tables for a declared input the plan job marked); decision 173
  (a workflow, action or CI script edit was graded "alters every test" by one reader and "alters none" by the other, so train al's two paddock-proc flakes blocked a landing);
  decision 178 (the grade fields `docs`, `gradePackages` and `packageGraded` existed only in the tables until the graph learned them); and the edited-job fail-open of the same class (named in decision 178's brief). Each fix made one reader agree with the other for one more reason.
- **Fix (user decision 178, 2026-11-30, step c).** One planner. `plan::planned` is the one entry; the rule tables, `plan_for`, `PlannerMode::Rules` and `[planner] mode`,
  `plan --compare` and `--replay`, `repo_model::compare_targets` and `repo_model/replay.rs`, the rules fallback of `plan --ci` and the parity goldens are deleted. The shared
  rules both readers called (a manifest edited in its metadata tables only, a lockfile's changed packages, `repo_model/grade.rs`) stay with their own tests. When the model
  cannot be built, `--ci` plans everything (`plan_graph::whole`) and says why in a `::notice::` line. The D12 gate (five clean nightlies before the tables go) is retired with them.
- **Rule.** A question the planner answers has one reader. A second answer to it (a table, a script, a "compare" mode kept for safety) is not kept beside the first: it is
  deleted when the first is proven, and the proof is a golden of the one answer, not a comparison of two.

## The fleet layout file was not in the host runners' sparse checkout: every Windows and macOS job ran on every core (2026-11-30, fix/fleet-layout-host-root, ER-33, ER-48, ER-27)

- **What happened.** Train ao made `docs/ci-fleet.toml` the one source of the runner layout (decision 175). The `build-jobs` step on the Windows and
  macOS hosts runs in the bootstrap checkout (sparse: `.cargo .gitea conformance scripts tools crates`, before the kept clone exists), which has
  no `docs/`. Every host job printed "the fleet layout is not held (docs/ci-fleet.toml cannot be read (os error 3 / 2))", set no
  `NEXTEST_TEST_THREADS` or `CARGO_BUILD_JOBS`, and nextest ran 16 threads on the 16-vCPU Windows VM with 3 jobs at once. Process-spawning tests went
  from 2 to 6 s to 20 to 60 s and timed out (runs 9530, 9532; run 9533 had 62 slow tests). Linux containers have a full checkout and read it.
- **Cause.** The checkout root was right; the file was not there. The first guess (the root found from the current folder) was wrong, and the
  error line did not say which folder it had tried. Nothing failed: an unreadable layout was a warning, so the step "passed" without the
  limits it exists to set.
- **Fix.** `docs/benchmarks` joins the bootstrap list (cone mode also checks out the files directly in `docs/`, 1.6 MiB, which holds the
  layout file; kept equal to the six workflow lists by `conformance/test/kept-clone.test.mjs`, which now also tests that `docs/ci-fleet.toml` is in the
  bootstrap). On a CI runner (`GITHUB_ACTIONS=true`) an unreadable layout is an `::error::` and the step fails; off CI it stays a warning. The
  error names the path it tried (`tests/it/ci_fleet.rs`). No limit was raised (ER-12): the numbers are in docs/benchmarks.md.
- **Class (ER-21).** A guard that cannot confirm itself must fail closed (ER-33): the second oversubscription of a host after runs 8335 and 8359, and the
  same shape as any "not held" warning left in a CI step. The Linux shell route (`conformance/ci/build-jobs.sh`, used when the tool cannot run:
  tag and release runs) still warns and leaves the cores unset; it has no layout without the tool.

## Debrief's `isMac()` read `navigator.platform` alone: 201 WebKit failures in run 9485, the third "Mac" definition (2026-11-30, fix/debrief-one-mac-definition, ER-21, ER-22)

- **What happened.** Debrief's `isMac()` (`extensions/keybinding.ts`) tested `navigator.platform`, which is `Linux x86_64` in Playwright's WebKit on a Linux
  runner while the user agent says Macintosh. The shell (`currentPlatform`) and the e2e helpers (`isMacNavigator`) take the Mac from either, so the page drew
  Ctrl hints and bound Ctrl where the specs pressed Cmd: 201 failures in run 9485. `windowing.e2e.ts` and `workbench-demo`'s `onMac()` carried the same
  platform-only read.
- **Fix.** The platform question has its own light entry, `@decryp7/paddock-ui/shell/platform` (`currentOs`, `currentPlatform`, moved out of `shell/menu/src/keys.ts`; pure, no
  import at all; `shell/menu` re-exports them). First version imported `currentPlatform` from `shell/menu`, which pulled the menu and startup code and 16
  `pd.menu.*`/`pd.startup.*` messages into Debrief's bundle: `./dev gen check` reported i18n-debrief STALE (train as pulled the branch). `light-entries.test.mjs`
  now declares `shell/platform` import-free. `isMac()` is `currentPlatform() === 'mac'`; the spec and `ShellPage.isMac()` use the new `pageIsMac(page)` of `@decryp7/paddock-e2e`; `onMac()` is
  `currentOs() === 'mac'`. For real users nothing changes on the three webviews: Rust sets `data-platform` before the page boots (`macos`, `windows`, `linux`), which
  `currentOs` reads first, and the navigator fallback gives the same answer as before on WKWebView (MacIntel), WebView2 (Win32, no "Mac" in its user agent) and
  WebKitGTK (Linux, no "Macintosh"). What changes is a browser or a test page whose platform and user agent disagree.
- **Class (ER-21).** One question ("is this a Mac") answered in several places: 2026-10-29 (run 7134), 2026-11-26 (nightly 9103), now. The check:
  `paddock/no-navigator-platform` refuses a direct `navigator.platform` read outside `shell/platform/src/platform.ts` and `paddock-e2e/src/keyboard.ts`. Report-only
  (ER-41; `PADDOCK_BULK_LINT=warn`, the lint:report step), zero findings on the tree when it landed; it blocks after its first green run.

## C186 read a CI host's generated `.cargo/ci.toml`: the check walked the file system, not what git tracks (nightly 9555, 2026-12-01, fix/c186-tracked-files, ER-62, ER-22)

- **What happened.** Nightly 9555 (main at 51f3f1bd4) is the first nightly with C186 (9523 predates it). On both host runners (macOS, Windows) its live test
  failed with one finding: `tools/paddock-dev/.cargo/ci.toml` line 3. `ci build-folder` writes that file into a host job's kept checkout (git-ignored) with
  `build.target-dir` set to the job's kept build folder, a path on that machine's disk. A Linux container writes only the path remap, which names no machine, so the
  Linux legs were green.
- **Cause.** `Tree::files()` is a file-system walk (it skips `node_modules`, `target` and the like, not what `.gitignore` names), so a check that judges the repository also
  judged what a machine adds to its checkout. C173 already read git's list through a private `tracked()`.
- **Fix.** The one reader is `Ctx::tracked_files` (C173's code moved there); C186 uses it, and a git that cannot list is a not-measured error. Test: an ignored and an
  untracked file naming a machine are not found, the same text in a tracked file is.
- **Class (ER-21).** A check that judges the repository reads the walk. The other checks that read `ctx.files()`: C39, C53 and its liveness, C120, C123, C131, C139,
  C141, C145, C154, C174, C175, C176, C177, C178, C179, C180, C181, C182, C184. None is changed here; each is exposed only where a host checkout holds an ignored file
  its patterns reach (a `.cargo/ci.toml`, a machine-written config).
- **Closed for the class (user decision 196, 2026-12-01, fix/checks-tracked-files).** `Ctx::files` and `Ctx::tree_files` (and the JavaScript host's `tree.files()`) now
  return the files git tracks; `Ctx::tracked_files` and the guard at C173 and C186 are deleted. A check whose input is an ignored or untracked file asks for
  `Ctx::files_on_disk` (`tree.filesOnDisk()`) by that name; none does today (audit 2026-12-02: the walk already skipped `node_modules`, `dist`, `target`, `.angular`, `coverage` and test output; the only other ignored files it reaches in a built checkout are `ui/projects/paddock-ui/css/*.css`, `.cargo/ci.toml`, `.DS_Store` and the owner note, and no Rust or JS check names them). A `--files` run also reads the files it names, tracked or not, so a new file is judged when its
  author names it; a git that cannot list a work tree is one `FILES` not-measured error. Test: `the_shared_file_list_is_what_git_tracks_and_untracked_files_come_by_a_second_name`.

## A live check test forgot the "shrink-only rule is not enforced here" note: every test filtered it on its own (nightlies 9578 and 9661, 2026-12-03, refactor/live-check-base-notes, ER-21, ER-42, ER-44)

- **What happened.** On a shallow checkout (a host runner's kept clone was depth 1 until `ci/kept-clone-has-main`) `baseline::merge_base` has no `HEAD^1` on main, so every baseline-type check reports
  "<list>'s shrink-only rule is not enforced here". C186's live test did not filter that note and went red on nightlies 9578 and 9661; C173's live test and C186's fixture
  tests each had their own `message.contains(...)` filter.
- **Fix (user decision 225).** The finding carries a typed marker (`Finding::base`, `BaseFinding::Note` set by `baseline::unmeasured_finding` and `BaseFinding::Growth` by the allow list; not in the report JSON), and one test helper,
  `check::split_base_findings` (`tests/it/check.rs`), splits a report into the findings about the base and the check's own findings; the per-test filters are gone. Test: a one-commit repository
  with a machine in its code reports the note and the own finding apart, and a finding that only repeats the note's words stays the check's own. The host's kept clone already has the first parent: `ci/kept-clone-has-main` fetches the commit's whole history and main's (`tree:0`, `--unshallow`)
  and fails the step with no merge base; the test `kept_clone_has_the_first_parent_of_main_tip_after_a_reused_clone_and_several_landings` (`tests/it/host_steps.rs`) shows `HEAD^1` there on main's tip, with a depth-1 clone as its control.
- **Class (ER-21).** A message text re-matched by each reader: C173's live test, C186's fixture tests and then C186's live test (two nightlies). A new baseline-type check's live test uses the helper (AGENTS.md, "A new conformance check").

## Tests filtered findings by their message text where a typed field should carry the fact (2026-12-03, refactor/check-tests-typed-filters, user decision 236, ER-21, ER-42, ER-44)

- **What happened.** The class seen on 2026-12-03 in C173's live test, C186's fixture tests and live test (nightlies 9578 and 9661) and the "grew" match: a test decided which findings it counted by
  `message.contains(..)`. The first fix (decision 225) typed the base notes only. An inventory of `tools/paddock-dev/tests` and the tests in `src` found 7 more selections of the same kind: C173's
  "new non-Rust" and "grew" filters, the growth-approval test's marker, C183's "matches no tracked file", the CI job model's `plan_gitea::CI_JOBS` filter and its job-record and unreadable
  filters, C100's "sunset rule" filters and the commit match of the date history test, and `recorded::normal`'s refused-finding match. C139, C53 and C155 built growth findings with no type, so a test could only read their words.
- **Fix.** Reused the typed fields (`base`, `outcome`, `severity`); `BaseFinding::Growth` is now set at every growth finding (C53, C139, C155 as well as the allow list), `BaseFinding::Note` also on C183's
  "moves could not be read"; `ci_job_model::Finding::part`, `gates::Finding::sunset` and `register::date_history_by_commit` are the new typed readers. One redundant filter (C178's) was deleted. Guard:
  `tests/it/check_test_filters.rs` (a member audit, with a positive control); it was red on the 7 selections of the old tests before they were fixed.
- **Class (ER-21).** Three instances were seen before the inventory (C173, C186 twice); the inventory found the rest. The guard keeps it checked; wording assertions are not selections and stay as they are.

## Readers took the graph plan's empty `packages` for "no Cargo workspace": the push gate's rows, then the overlap row (2026-11-30, fix/one-workspace-accessor, ER-21, ER-33, ER-44)

- **What happened.** For a change to a crate's test files only, the graph plan says `crates: true` and narrows by test target (`graph.crates`), and its
  `packages` is `{}`. Instance 1 (6909d89ac): `pre_push::gates::workspaces()` read `{}` as "no workspace" and skipped the fmt, Clippy and lockfile rows;
  `gates::with_changed_workspaces` patched the one place the push gate plans. Instance 2: `pre_push/overlap.rs` read `plan["packages"]` as it stood, so a
  member that edited only a crate's tests while main changed that crate's code got an empty overlap and the `overlap-tests` row skipped those packages.
  Applying the first patch there would not have helped: its `[]` means "narrows nothing", and `of_plans` intersected it to empty.
- **Cause.** One field meant two things (the packages whose code changed, and the workspaces the plan reaches), and every reader re-derived the second.
- **Fix.** `plan::reached_workspaces(plan)` is the one reader of the plan's package lists: per workspace `Members::All` or `Members::Named(set)` (an
  enum, so "all" and "none" cannot be confused), from `packages`, `all`, `packageGraded`/`gradePackages` and the new `graph.<project>.targetPackages` (the
  packages of the reached test targets, written by `plan_graph::plan`). The push gate (`gates::workspaces`, `Facts::reached`), `plan_ci::package_filter`,
  `plan_cmd`, the overlap (`Members::intersect`) and `green.rs` (older recordings, `recorded_packages`) use it; `with_changed_workspaces` is deleted.
  `plan::tests::no_source_file_reads_the_plans_packages_outside_the_accessor` (a member audit) fails on a `plan["packages"]` read anywhere else, with a positive control.
- **Rule.** The reach of a plan has one reader; a new reader of the plan's package lists calls it.

## `./dev`'s toolchain lock lost a live owner: an `ps` that lists nothing, a start stamp in local time, two takers of one dead record (2026-12-02, fix/toolchain-lock-owner, ER-33, ER-44, decision 194)

- **What happened.** The `mkdir` lock of a toolchain install (`toolchain_lock`) judged its owner by `kill -0` and the `ps -o lstart` text. Reproduced four times (case E11 of the reviewed ADR
  0136): a live owner of another account (`kill -0` fails with EPERM) was judged gone; the same live owner read under another `TZ` was judged gone; two takers of one
  dead record both ended with the lock (the second's `rm -rf` removed the first's folder). Each of the three lets two installs of one pin run in one `RUSTUP_HOME` and corrupt it.
- **Fix.** A kernel lock (`perl` flock on descriptor 9 of `<lock>.flock`, 0600) in front of the `mkdir` lock; "live" is `kill -0` or `ps -p`, and a `ps` that cannot list this shell is
  unknown, never gone; new records carry a line 3 (`flock` or `mkdir`) and a line 4 (where `/proc/<pid>/stat` is readable the boot id and the start ticks, field 22 counted after the last `)`, because procps lstart adds the ticks to btime and can move by a second for one live process; elsewhere the `ps` stamp under `TZ=UTC LC_ALL=C`; a line 4 of the other form is unknown and keeps the lock); the record is read again just before the `rm`;
  `release` removes only its own record and closes descriptor 9 (so does every failed return). Tests: `tools/paddock-dev/tests/it/dev_toolchain_lock.rs`, each guard red when only it is deleted.
- **Cause of the review findings (the primitive used without its contract).** In POSIX sh a failed redirection on `exec` ends a non-interactive shell (dash; macOS `sh` does not), so
  the fallback is `command exec` inside an `if`, and its test runs under dash. A `ps` that exits 0 and lists nothing is not proof that a process is gone.
- **Costs, accepted.** An `./dev` of an older commit ignores the kernel lock and judges by its local-time stamp: against it the exclusion is narrowed (re-read before the `rm`), not closed.
  A leftover record of an older `./dev` (no line 4) whose pid was reused blocks up to `PADDOCK_DEV_TOOLCHAIN_TIMEOUT` (900 s) and then reports; its stamp is local time of an
  unknown zone, so it is never judged on the stamp (the reading that never takes a live owner's lock). Without `perl` the lock is the `mkdir` lock alone, as before. Whether Git for
  Windows' perl can lock an inherited descriptor is measured only in the CI trial; if not, Windows keeps the warning and the `mkdir` lock.
- **Trial 9591 (red on all three OS).** (1) `mod dev_toolchain_lock` stood out of order in tests/it/main.rs (cargo fmt). (2) `wrapper::a_lock_of_a_gone_owner_or_of_a_reused_pid_...` planted an old two-line record with a live pid and expected a take-over, which the design refuses by rule: the reused-pid case now uses the new record (`flock`, or `mkdir` with the UTC stamp). (3) macOS: `command exec 9>>file` corrupts the memory of bash 3.2 (`/bin/sh`), which ended `./dev` by SIGSEGV, SIGBUS or SIGABRT later in the same run (status None at wrapper.rs:518; reproduced here as 139, 138 and 134). The open is now tried in a subshell, then `exec` plain. My tests had called the functions with no `set -eu` and no work after the lock, so they could not see it; the rig now runs under `set -eu` and `a_shell_that_took_the_lock_goes_on_running_to_its_own_exit` goes on running after the lock under sh and dash.
- **Why the push did not run these tests.** A change to `dev` alone plans `packages: {}`, and the push gate skipped fmt, Clippy and the tests as "reaches no workspace"; docs/repo-graph.toml has no `[[input]]` whose files name `/dev` and reach `project:paddock-dev`, although wrapper.rs:55 and dev_toolchain_lock.rs read it (the fix is on another branch).
- **Rule.** A lock's judge of "gone" needs a probe that has shown it can see (ER-33), and a shell fallback is tested under the shell that exits (dash).

## `prune_instances` read a live pid with a moved start time as a reused pid (2026-12-02, fix/prune-instances-live-pid, ER-11, ER-21, ER-44)

- **What happened.** A marker in `instances/<pid>/` records the start time of its process, and `prune_instances` removed the folder when the process now
  holding the pid started more than one second away from it. A start that moves (a stepped Linux clock is the suspected cause; the test injects the process table, so it shows
  the loss, not its rate) made a running instance lose its folder. The test `a_start_time_that_moved_keeps_a_live_instance` failed on the code at `c1951dbba` in both copies (the crate and
  Debrief's, rule 55) before the change.
- **Cause.** The folder is disposable, but the judgement used a second fact (the start time) that can disagree with the first (the pid is alive); a sweep
  that deletes must be wrong only towards keeping.
- **Fix.** Only a pid seen `Gone` (or this process's own pid) loses its folder; the start time is no longer read for this. A reused pid keeps a small
  folder until it is free. `previous_run` keeps the start comparison: a marker is information and nobody deletes by it.
- **Rule.** A sweep that deletes judges by "seen gone" alone; an unreadable look keeps (rule 53).

## Tool-cache holds of killed runs piled up: a hold ends by its run's identity, not by age (ER-51, 2026-11-30)
`~/.paddock-dev/held` had 588 hard links back to 2026-11-25 (511 `paddock-dev-*`, 42 `throttle-*`, 35 of the retired `heavy-*` name), so
`./dev`'s prune kept every tool past the five newest (1.7 GB) and printed one line per kept tool (176 on one `./dev setup`). Cause: a hold
ends by `Drop` or `release_self` on a normal exit only; a run ended by SIGKILL, SIGTERM or Ctrl+C on a command without the stop handler
(and a panic, which skipped `release_self`) never removes it, and the only sweep removed a hold after a week by its name's time, which no
hold of those five days had reached. Fix: `tool_cache::sweep_holds` removes a hold whose pid plus start time
(`ProcessId::recorded_presence`, never the name) is gone, keeps one it cannot verify and counts it; `./dev` runs it (`self sweep-holds`)
before the prune and prints one summary line; `main` releases its hold on a panic too.
A pid means something only on the machine and pid namespace that made it, so a hold names both
(`<tool>-<pid>-<nanos>.<boot id hex><pid-ns inode hex>`): Linux `/proc/sys/kernel/random/boot_id` and `/proc/self/ns/pid`, macOS
`kern.bootsessionuuid`. The inode alone is not enough: the first pid namespace has the same inode on every Linux kernel
(`PROC_PID_INIT_INO` = 0xEFFFFFFC, include/linux/proc_ns.h), so two hosts or VMs sharing one folder would judge each other's live holds by
a local pid. Only a hold with this machine's id is judged by pid; another id, an older name format (no id, or the inode-only or
boot-seconds id of the first two commits of this branch), or an id that cannot be read goes only after a week, and is counted apart.
CI's Linux containers keep their own `~/.paddock-dev` (ADR 0111) and host runners have one pid table, so no CI lane shares a folder across
machines; the rule covers a folder a person shares by mount or network.
**Class: a state file ended only by its owner's clean exit (ER-51): sweep by the owner's identity.**

## The tool offer's "at most once in 30 s" re-read ran twice when the first read was still running (run 9602, 2026-12-02, fix/dyno-agent-disk-reread-race, ER-11, ER-12, ER-28)

- **What happened.** `dyno-agent::agent asking_for_the_tool_offer_reads_the_disks_again_at_once_and_not_more_than_every_30_seconds` failed once and
  passed on retry (rule-54 run 9602, job 57401, `left: 2, right: 1` at the last assert); the same race was seen earlier as the "Dyno agent SSD-wear
  re-read race". The agent's log showed `a re-read was asked for but one ran or is running`, then `asked again while reading; reading once more`.
- **Hypotheses and what ruled each out.** (1) The test's wait ended early or the fake counted twice: the counter is bumped once per `read`, and the log shows two
  `slow_cycle` runs, so two real reads. (2) The scheduled slow cycle ran beside the request: its `begin_reread(ZERO)` would log "the scheduled read found one running", which is
  absent, and it first runs 5 s after the start. (3) Two `ToolOffer` requests both started a read: the log has one "reading again on request" line. (4) The remembered request
  (`Reread::again`, Dyno ADR 0034): the second ask came while the first read had incremented the counter but not yet ended (`end_reread` runs after `slow_cycle`), `begin` found
  `running` and set `again` before it looked at the gap, so a second read followed. Confirmed by a clock-free unit test that is red without the change and green with it.
- **Root cause.** `Reread::begin` tested `running` before the gap. The ADR 0034 rule "a request that arrives while a read runs is not lost" was written for requests with no gap (a tool
  installed or removed) and applied to every caller, including the poll that is promised "at most once in 30 s". Whether the second read ran therefore depended on whether the
  first had ended, a window of microseconds that a loaded runner widens.
- **Fix.** `begin` judges the gap first: a request the gap refuses starts nothing and is not remembered; a request with no gap, or one older than its gap, is remembered as before.
  The test `a_request_inside_its_gap_is_not_remembered_by_a_running_read` uses a one-hour gap, so no clock or sleep is involved.
- **Why the logs showed it.** Both reads and the "asked again" line were logged; only the missing reason (which request set `again`) needed the code.
- **Class: two rules on one guard (a rate limit and a never-lose-a-request rule) whose order decides the result; the order was never tested for the pair.** One earlier instance: Dyno ADR 0034 item 12.
- **Rule.** Rule 107: a guard of several rules is one pure decision, tested over every combination (here the rate limit and the remembered request).

## A guard of several rules is one pure decision, tested over every combination (ADR 0135, user decision 233, 2026-12-03, ER-11, ER-21, ER-44)

- **What happened.** Dyno's re-read guard (`Reread::begin`) was fixed twice: `9df254216` put "remember a request that meets a running read" before the
  gap rule and made run 9602 flaky; `7500f273d` put the gap first. Each order was wrong for one combination (running and no gap, running and inside
  the gap), and neither fix had a test over all four. Reading the repository found two more guards whose precedence nobody had written down:
  `paddock-assistant` `Gate::wait` (a late choice beat Stop) and Debrief `LogWatch::poll` (matches in the cooldown are consumed).
- **Root cause.** Several rules guarded one decision as a chain of early returns, one with a side effect, so the first match won and its side effect fired
  before the later rules were seen. Each rule had its own test and the pair had none; cargo-mutants does not reorder statements or early returns.
- **Fix.** Each guard is a pure `decide(facts) -> Decision` with an exhaustive `match` and a hand-written table of every combination: the Dyno
  re-read guard (`fix/dyno-reread-decide`), `Gate::wait` (`fix/assistant-gate-stop-wins`, user D2: Stop wins) and `LogWatch::poll`
  (`fix/debrief-logwatch-decide`, user D3: matches in the cooldown are dropped).
- **Class: two or more rules on one decision whose order decides the outcome, with no test of the pair.** Instances: Dyno ADR 0034 item 12 (twice),
  `Gate::wait`, `LogWatch::poll`. Common practice: DMN's Unique hit policy, tokio's documented `select!` order, Rust's exhaustive `match`.
- **Rule.** Rule 107. The one-instance rule line of the 2026-12-02 lesson "The tool offer's at most once in 30 s re-read ran twice"
  ("A guard with a rate limit judges the limit before it remembers a request") is replaced by a pointer to it when that lesson and this one are both on
  main (that lesson is on `fix/dyno-agent-disk-reread-race`, not on this branch's base).

## A guard was proven on its helper, not at the call site that uses it (2026-12-02, docs/guard-call-site-rule, ER-11, ER-33)

- **What happened.** Two review rounds of the pipe work on 2026-12-02 each found guards whose tests passed on a helper or a stand-in (`spawn_holding`,
  `Guarded`, `Slots` without `Served`) while the production call site could be broken or unguarded and every test stayed green.
- **Cause.** A test names what it exercises only by habit; a hand mutant put in the helper goes red in the helper's test and proves nothing about the caller.
- **Fix.** Rule 106: the test's doc comment names the production call site it covers, and the mutant goes there; the review and work-package
  skills carry the same line.
- **Rule.** Break a guard once at its real call site; the named test must go red (ER-33).

## Three priority tests read a just-released slot lock as held (2026-12-03, fix/throttle-priority-lock-flake, ER-12, ER-28, ER-44)

- **What happened.** `a_killed_train_waiter_frees_the_queue`, `a_waiting_high_priority_run_takes_the_next_free_slot_before_a_normal_waiter_and_normal_goes_after` and
  `a_normal_step_that_arrives_while_train_work_waits_queues_behind_it` (crates/paddock-throttle/tests/it/priority.rs) drop a real slot lock and expect the next poll to
  say `Held`. 9 of 25 runs of the suite binary failed on main; 2 of 25 on a quieter machine at the start of this fix.
- **Causes listed, each with what would rule it out.** (1) The lock fd is inherited by children (missing CLOEXEC): ruled out by `slotfile.rs` using `std` opens
  (close-on-exec) and by the probe below, where clearing CLOEXEC made it far worse, so it was on. (2) A product race between `drop` and the probe: ruled out, the probe
  with no concurrent spawn gave 0 of 40000 held-after-drop. (3) Two tests sharing a lock folder: ruled out, every test has its own temp folder. (4) A fork or spawn
  from another test thread copying the descriptor table: confirmed, below.
- **Cause.** flock(2): the lock belongs to the open file description, which `fork` and `posix_spawn` share with the child until `exec` closes the close-on-exec copy
  (fcntl(2) F_SETFD/FD_CLOEXEC, posix_spawn(3)); other tests of the binary start processes at the same moment, so a freed slot reads held for that window. Probe (a
  standalone program, release build, 4 threads spawning `/usr/bin/true`, 20000 take/drop/probe cycles, two repeats): no spawns 0 held and 0 blocked takes; with spawns
  about 4.7% held after drop and 14% of the next takes blocked (CLOEXEC on); with CLOEXEC cleared 1.8% held and about 80% of next takes blocked. A positive control
  (a probe while the lock is held must read held) ran in every cycle. The product is correct (the lock is not inherited past exec); `paddock-proc` already judges
  a lock only after `HELD_CHECKS` observations for this reason.
- **Fix.** The three tests run on `Rig::mem()` (no file descriptor, so nothing to copy); the lock rules on real files stay tested in slots.rs. No sleep, no longer timeout.
- **Rule.** A test that frees a real OS lock and asserts the freed state at once either runs on the in-memory store or waits for the event that settles it (ER-12).

## 267 of 280 worktrees were never dropped; their build folders filled the disk (2026-12-03, feat/worktree-drop-after-landing, user decision 235, ER-2, ER-51, ER-21)
Builders handed back locked worktrees and nobody dropped them after the train landed (a builder cannot: its branch lands later, by the
integrator), and cleanup never removes a locked one. Agents also passed build folders of their own (`--config build.target-dir=
<dev-targets>/<name>-<workspace>`), which have no owner record, so `drop` and `disk clean` never found them. vault-dev reached 72% and
about 520 GiB was dropped by hand. Fix, one mechanism each: `./dev worktree clean --landed <train> --member <branch>...` is the last
step of land-train (the integrator owns the exception to "cleanup never removes a locked worktree"; it keeps, with the reason, a
worktree that is dirty, has a commit no remote has, is named by a stash, is not in the base or has a process inside), and
`./dev worktree build-dir <workspace>` is the only documented way to get a build folder: it prints the folder and records it linked to
the worktree (`kept_folders::record_owner`), so every drop removes it. The playbook's work-package skill is outside this repository and
still says nothing about build folders; its hand-back needs no drop step because the landing step drops members.
**Class: state a step creates but nobody ends (ER-51): the step that makes the state names who ends it, and a record links it.**

## docs/benchmarks.md conflicted on most trains: it takes the lessons merge driver, and the trial merge reads attributes (ER-44, 2026-12-03)
Every branch appends a results section to docs/benchmarks.md (85 `##` sections, 3,889 lines), so two members of a train conflicted at the end of the
file most of the time. User decision 232: keep both sides. Git's built-in `merge=union` (gitattributes: "take lines from both versions") needs no
configuration, but it is not enough: on two appended sections it drops the blank line both sides added and glues the second heading to the first
section's last line, the drop the lessons log lost four times (2026-11-21); `tests/it/benchmarks_merge.rs` keeps that as its control. So
`/docs/benchmarks.md merge=lessons`, the driver that exists (`./dev merge lessons-driver`: git's union, then the blank line back), and no second one.
Where the driver runs: `./dev merge member` and `sync-member` merge in the integrator's clone, whose `merge.lessons.driver` `./dev hooks install` sets
(checked: set here); a clone without it conflicts, loud. The trial merge (`ci dispatch --trial`) is made by `git merge-tree` in the tool's own clone, which
has no checkout and no configuration, so git read **no** `.gitattributes` there (measured: even `merge=union` conflicted in a bare clone) and docs/lessons.md
and every file with a driver conflicted in trials. `ci_runs::trial::merge_tree_args` now passes `--attr-source <the tree merged onto>` (the branch cannot
pick its own drivers) and names the tool's own driver with `-c` (`exe merge lessons-driver`). Union keeps both versions of a block that was corrected in
place without a conflict: a results block that is edited, not appended, is re-read after a merge (as the lessons log is).
**Rule: a file whose sections are only appended takes a merge driver that keeps the separator; every merge made outside a worktree reads attributes from an explicit tree.**

## One yanked crate turned `cargo deny` red on every branch: a yanked version is a warning on branches, an error on the nightly and tags (ER-33, ER-62, 2026-12-03)
pin-project-lite 0.2.17 was yanked from crates.io, and `yanked = "deny"` in the deny.toml files made `cargo deny` fail on every branch, trial
and train with no change in the code (the same class as the advisories of 2026-11-18, which the push hook already scopes by what a push changes).
A yanked version is a maintainer's withdrawal, not a vulnerability: it needs a `cargo update`, not a blocked branch, and the nightly and the
release steps still have to refuse it. Fix (user decision 227): the deny.toml files keep `yanked = "deny"` (the strict policy every run gets by default,
so a step that never asks stays strict); a branch, trial, train or push to main appends cargo-deny's own `--warn yanked`, chosen by
`deny_policy::run_kind` from the event and the ref (`schedule`, a `refs/tags/` ref, `PLAN_FULL_OS`, `PLAN_RELEASE` are strict), not from a machine fact.
CI steps write `cargo deny check ${GITHUB_WORKSPACE:+$("${PADDOCK_DEV:-$GITHUB_WORKSPACE/dev}" ci deny-flags)}` (no workspace, no flag: strict); the push hook's row calls the same function.
The first trial (run 9678) stayed red on the yanked crate in all three deny jobs because the steps asked for `$PADDOCK_DEV`, which those jobs do not export: the flag was empty, i.e. strict. The expression now falls back to the checkout's `./dev`, and `deny_flags.rs` runs the expression itself in bash against the real binary.
`tests/it/deny_flags.rs` fails when a branch-capable deny step lacks the expression, when a deny.toml loosens `yanked`, or when a release-only
workflow is no longer tag-started; the nightly audit (`./dev audit nightly`) reads deny.toml unchanged and keeps yanked an error.
**Rule: a withdrawn dependency version is judged by the kind of run, by cargo-deny's own lint level from one function, never by filtering its text.**

## 2026-12-02: a recorded start that says gone is not proof on Linux (ADR 0136 P10, E17)

`ProcessId::recorded_presence` says `Gone` when the pid's holder started after the record's time. A forward clock step on Linux moves the
start of a live process past an older record, and in a container small pids are always alive, so a caller that DELETED on that verdict could
remove the state of a running process (`tool_cache::sweep_with`, `heavy_install::sweep`, `pre_push::exec::prune_run_logs`; the others,
`paddock-ipc` discovery and the `crates/` tests, only judge and delete nothing). Fix at each deleting call: on Linux, while
`paddock_proc::presence(pid)` is not `Gone`, a record younger than `tool_cache::FOREIGN_HOLD_MAX_AGE_MS` (7 days, one place) is kept; older is
removed, so files do not pile up. Kills stay exact; off Linux the recorded start judges as before. Each caller's look and the OS are injected,
one pure test each ("running, started later": kept under a week, removed over it, unchanged off Linux).
**Class: a delete judged by a clock-derived identity (ER-51): require the alive check or an age before removing.**

## State that only its owner's clean exit removes: a sweep or a takeover judged the owner gone and removed what a live process used (2026-12-01, feat/owned-records-check, ER-21, ER-33, ER-51, decision 194)
Eleven rows of one shape were reproduced by a test that failed on unfixed code (ADR 0136, "Evidence"; macOS, the pid table, the clock
or the interleaving injected, so each shows that the code loses the state, not how often). Landed or pending is read on `origin` at `b4bb34e2a`
(`git branch -r --contains` and `git merge-base --is-ancestor <branch> origin/main`):
- **E1, E2, E3, E5, E6 (Debrief).** A safe-mode start after a crash, `--new-instance`, `restart_app(safe_mode = true)`, `auto_clean_stores` and the over-7-days
  extracted bundle each swept a store or source that a recovered session or a live separate instance had open. Fix: `fix/debrief-main-only-sweep`
  (only the main instance sweeps; its keep set is the union over every instance). **Pending** (on origin, not in main). E4 (`restart_app` with `safe_mode = false`) was **not reproducible**.
- **E7 (Debrief browser profile over 24 h in use).** Fix: `fix/debrief-profile-owner` (the profile's name carries its owner). **Pending.**
- **E8 (debrief-agent lock).** An empty file taken over, two takers, a one-second start difference, a drop that removes another run's file. No branch yet:
  the fix (a kernel lock, package P3) waits for the shared private claim of `fix/socket-live-owner`. **Pending, no branch.**
- **E9 (throttle status row).** A killed queued child hid the row from the cap and the stall watch. Fix: `fix/throttle-dead-wait`. **Landed** (in train at, on main).
- **E10 (sccache `start.lock`).** A start over two minutes lost its lock and the launcher started twice. Fix: `fix/sccache-start-lock`. **Landed** (in train at, on main).
- **E11 (`./dev` toolchain lock).** Two takers, an unsignallable owner, a time-zone difference. Fix: `fix/toolchain-lock-owner`. **Pending.**
- **E18 (sockets).** paddock-ipc and Pitcrew took a live owner's socket or folder. Fix: `fix/socket-live-owner` (an owner lock). **Pending.**
- **E19 (tool holds).** One Linux pid-namespace inode on every kernel, so a hold named no machine. Fix: `fix/tool-hold-leak` (boot id plus namespace). **Landed** (on main).
- Not in the eleven rows but the same class and on origin: `fix/prune-instances-live-pid` (E16, not measured) and `fix/etw-session-owner` (the ETW
  session sweep, A9), both **pending**.

**Cause.** A dead pid or a free lock was read as "nobody wants this state". It proves only that one holder is gone; whether another instance,
a recovered session or an older binary still wants the state is known to whoever made it. Each site also judged by one look at a pid, or by a start time
that moves, or took a file by existence alone.
**Fix.** Per row, the branch above. The rule is 105 in docs/rules.md: one process class sweeps with a keep set covering every instance;
mutual exclusion is a kernel lock; a live pid keeps, whatever the start time says; a lock is taken settled and private to its account; an identity that
crosses machines names the boot and the namespace. The guard against a new instance is **C187** (report-only, review 2026-12-16): a delete beside a
bare-pid or recorded-start judgement without `Gone`, and `create_new(true)` on a `.lock` or `.take` name, in one function. Approved report-only (user, 2026-12-02, in chat, decision 217); a removal by age alone is accepted. On the live tree it still reports three real `paddock-throttle` sites (`live_high_markers`, `queue` on a dead pid, `live_drain_marker`: lost priority, lost queue place, a drain after a clock step over 2 s), left for a later branch.
**Class: state removed because its owner looked gone (ER-21, ER-51): the owner's identity is judged once, as `Gone`, or the state is kept.**

## The macOS kept clone had no usable `origin/main`: C186's live test was red in three nightlies (2026-12-02, ci/kept-clone-has-main)
- **What happened.** C186's live test ran `git merge-base HEAD origin/main` on the host legs and failed in nightly 9578, job 56989 (macOS
  paddock-dev): "a shallow, sparse checkout with no `refs/remotes/origin/main`". Linux and Windows jobs never saw it: Linux runs a
  whole-history `actions/checkout` (`fetch-depth: 0`), and the same test had earlier failed on the host legs for two other properties of
  the reused kept clone (an ignored file a host job had written, nightly 9555, and a machine config file).
- **Cause.** `kept-clone` brings the slot's clone to the job's commit with `fetch --depth=1 --filter=blob:none origin <sha>` and names no
  branch, so the clone's `origin/main` is only what `clone --depth=1` took at creation (one commit, cut from its history), and a
  depth-1 commit has no parent for `merge-base` to walk. Depth 1 was chosen for speed (ADR 0025: a job fetches only what changed). No test
  of the produced checkout asked what a job asks of git.
- **Fix.** The fetch phase now also fetches the commits (`--filter=tree:0`: no trees, no blobs, `--unshallow` when the clone is shallow)
  of the job's commit and of `+refs/heads/main:refs/remotes/origin/main`, and refuses the phase when `git merge-base <sha> origin/main`
  fails (ER-33: a clone that cannot tell its fork point is not held; the retry and the work-folder fallback apply). Rust and the shell
  twin (`conformance/ci/kept-clone.sh`), held equal by `host_steps.rs`. Regression test
  `kept_clone_has_the_servers_main_and_a_merge_base_with_it_for_a_branch_commit` (the parity fixture's `facts` now include the merge base).
  Cost, measured: [docs/benchmarks.md](benchmarks.md#kept-clone-history-fetch-for-originmain-2026-12-02-cikept-clone-has-main).
- **Rule of thumb.** A job's checkout is tested against what the job's tools read from it, not only against its tree. A speed-motivated
  shallow or sparse checkout names which refs a job reads and fetches those.
- **Class (ER-21).** The macOS or Windows host checkout differing from Linux's: the third instance in one test (the three red nightlies
  above; the first two were properties of the reused clone's state, this one of its history). Proposed: the host legs' checkout
  contract (a clean tree, no host-written files, `origin/main` with a merge base) is one conformance test of the produced clone.

## A project reached in full named no workspace in the plan's `packages`: `./dev check --pre-push` said "Safe to push" for a `dev` change (2026-12-02, fix/empty-reach-is-everything, ER-21, ER-33, ER-44)

- **What happened.** On fix/toolchain-lock-owner (5f875a959) `./dev check --pre-push --only fmt --base origin/main` was `0 passed, 1 skipped` ("the change
  reaches no Cargo workspace") while `cargo fmt --check` was red; the branch's trial 9591 was then red on three OS. The branch changes the root file `dev`, which the
  planner reaches through the `dev-wrapper` input (`project:paddock-dev`) and the CI job text, with no crate: `plan` answered `crates`, `paddockDev` and every
  app as reached and `packages: {}`.
- **First hypothesis, refuted.** The accessor reads an empty map as none (instance 2's accessor). It does so on purpose for a plan that reaches nothing (its
  positive control); the other readers (`package_filter`, `plan_cmd`) read "not named" as "no narrowing" and stay safe. The wrong side is the planner: `packages` is
  built from the reached *crates* only, so a project reached whole by a file that is no crate names no workspace, and "absent" and "reached in full" look the same.
- **Cause.** `plan_graph::plan` wrote `packages` from `reached.crates` alone. A project the plan runs in full (`selection full` or a narrowing that fell back to
  whole, no `graph.<id>` record) with no reached crate had no entry, and `plan::reached_workspaces` has one meaning for an entry with no names: "in full".
  Probing every `[[input]]` row of docs/repo-graph.toml (one tracked file each, before the fix): 21 of 51 left at least one reached project's workspace out of the
  plan (the toolchain, the root `package.json`, `.cargo/`, `dev`, nine registers under `docs/` that reach paddock-dev, `workflow-templates`,
  `generated-bindings`, `shared-crate-features`, `icon-tools`, `e2e-guards`, `notices`, `templates`, `conformance-parity`, `ci-files-planner`); the first four
  left out every workspace the plan reaches (crates, paddock-dev and nine apps). `plan_graph::whole` (the unowned-file answer, `all: true`) wrote `packages: {}` too.
- **Fix.** The planner names the Cargo workspace of every project it runs in full (`plan_graph::primary_workspaces`: `crates`, `tools/paddock-dev` and each app's
  contract workspace; a fixture, fuzz or research workspace has a job of its own or none) with an empty list, the accessor's "in full", when the plan names none of it (a workspace
  that names packages keeps them). `whole()` names them all. After the fix the same probe leaves only pacenotes and sighter out, which have no
  Cargo workspace. Three more changes follow: the input `paddock-dev-reads` (docs/repo-graph.toml) names the repository files paddock-dev's tests read that no input reached
  paddock-dev with (`conformance/paddock.ci.json`, the parity corpus, the IPC endings corpus), found by `plan_reach::graph_every_file_a_paddock_dev_test_reads_reaches_paddock_dev`
  which derives the list from the tests' `repo_root().join(..)` reads; the root file `dev` already had its input (`dev-wrapper`). Two readers: `gates::touched_workspaces` also tests a workspace the plan reaches in full
  (`Members::All`), as `.cargo/` already did for `crates`, because its tests read the file that changed (a register under `docs/`, `dev`); and, guard at the call, the push gate's "reaches no Cargo workspace" row
  is `not measured` (never a skip) when `plan::whole_reach_without_workspace` finds a project reached in full and no workspace named.
  Tests: `plan_reach::graph_*` (the exact shape, an apps shape, a control that reaches nothing), `a_whole_reach_with_no_named_workspace_is_not_measured_and_never_a_skip`
  and `a_workspace_reached_in_full_is_tested_whole_though_no_file_of_its_own_changed`; the recorded plans of the fixture changed because the planner's answer was wrong.
- **CI.** Run 9575 (train at) ran every job its plan flags named (c99, conformance, crate and paddock-dev on three OS, crates, eslint, icons, tools, ui): CI reads the
  flags and `cargoOnly`, never `packages`, so the full runs were not short of a row. Only the local push gate and the member gate's rows were.
- **Class (ER-21, third instance of "the planner's reach read as none").** Instances: 6909d89ac and the overlap row (one accessor), this one (a reach the planner
  never wrote). The invariant is now in the planner: every project the plan runs in full names its workspaces.

## Stacked `./dev wait` processes on one worktree: the guard was per target (2026-12-04, ER-32, decision 260)
- **What happened.** Three agents each ran several `./dev wait` processes at once on one worktree (a wait on a log line, another on a pid, another on a CI run),
  which ER-32 forbids ("never stacked waiters"). Each wait held capacity and polled; none was wrong alone.
- **Cause.** `wait_lock.rs` allowed one waiter per target (a hash of the pid, file and line, plock job or CI run). Two waits on different targets in one worktree
  each held their own lock, so the guard never fired. The rule was written for one event; the failure was one agent waiting on many.
- **Fix.** `./dev wait` also takes a kernel lock keyed by the worktree root (`wait_lock::acquire_worktree`): held for the whole wait, freed by the kernel on any exit, and
  a second wait from the same worktree is refused at once with one `::error::` line naming the first (pid, start time, target, `--max`, time left). Another worktree
  is unaffected; a dead holder's lock is taken over. A kernel lock rather than a pid file judged later (ER-51, rule 53). Tests: `wait_lock::tests::*worktree*`,
  `wait::tests::a_second_wait_in_one_worktree_is_refused_*` and `tests/it/wait_worktree.rs` (real binary: refusal, another worktree, a signal frees the lock).
  Rule 110; `docs/kept-folders.toml` entry `wait-locks`.
- **Class (ER-21).** A guard written for one key (the target) while the failure came from the actor (one agent, many waits). Earlier instances of "stacked waiters": the
  per-target lock (43c43031f, 5c3ee8c7a) and the `pgrep -f` loops it replaced.

## Five nextest runs, one `junit.xml`: a flaky test lost from the results (2026-12-18, run 10803, user decision 738, ER-33)
- **What happened.** Run 10803's `crate (ubuntu-latest, 1/3)` job was graded not measured: "the nextest results show no failing or flaky test but the log names
  one". The first nextest run had a test that failed and passed on its retry (`FLKY-FL`), and the results file did not have it.
- **Cause.** Not the adapter (`results_adapt.rs` reads `flakyFailure` as FLAKY). The job runs nextest's `ci` profile five times in `crates/` (the main run, then
  four runs with optional features off), and each run writes the same `<build folder>/nextest/ci/junit.xml`; the `job-record` action found only the last one
  (129 tests). The reader was right to refuse a grade.
- **Fix.** `./dev ci test-results keep --label <l>` renames the report of the run that ended to `junit-<l>.xml` before the next run; the crate job keeps each,
  goes on after a red run and fails at the end; `job-record` reads `junit*.xml`. Guard: `results_adapt::tests::a_job_that_runs_nextest_more_than_once_keeps_each_runs_report`
  (a job that writes results and runs the `ci` profile more than once keeps every report but the last). Replay shape `results-overwritten-flaky` (run 10803).
- **Class (ER-21).** One fixed output path written by several runs of one tool in one job (the same as the Playwright reports before `playwright-<n>.json`).

## A stopped `ci rule54` left its running record and landing-held read the tip as not held for ever (2026-12-18, user decision 738, rule 53)
- **What happened.** A `ci rule54` waiter was stopped. It left `<state>/rule54/<sha>.running.json` (and its `.lock`), and `ci landing-held` read the tip as
  "has not finished" however long ago the command died, though the release runs it dispatched had finished on the server.
- **Cause.** The reader judged the running record by the file's existence. Nothing in it said who ran it or what it had dispatched.
- **Fix.** The running record names its owner (pid and start time, `paddock_proc::ProcessId`) and each dispatched run (`record::dispatched`, through the
  `Ports::sent` hook). `landing_state_with` reads it as still going while the owner is not proven gone; once the owner is gone it reads each dispatched run's
  result from the server and judges it as the command would (`real::finished`: unfinished, unreadable or infra-only red is not measured). The reader never
  deletes the file. The `.lock` is a kernel lock, freed when its holder ends, so a left file holds nothing. Test:
  `rule54::tests::a_running_record_whose_owner_is_gone_is_read_from_the_dispatched_runs_and_a_live_one_is_still_going`.
- **Class (ER-21).** A state file judged by its existence instead of its owner (rule 53; the same class as rule 105's owned records).

## A newer `./dev wait` ended the running one: "superseded by pid" (2026-12-18, user decision 738, ER-32)
- **What happened.** Three agents' waits on 2026-12-18 ended `superseded by pid:<n>` (exit 6) when another wait started in the same worktree: the wait each of them
  relied on measured nothing, and the work behind it stalled.
- **Cause.** Decision 403 let a newer wait of the same owner (`PADDOCK_AGENT_ID`, often unset, so every agent looked like the coordinator) end the running one and take
  its slot. One worktree, one owner as far as the tool could tell, so a second wait for the same CI run killed the first.
- **Fix.** `wait_lock::acquire_worktree_waiting`: a second wait never ends another and is never refused. For the same target it joins the running one and ends with
  the result the holder shares in `<lock>.result` (keyed by its pid, start time and target; only an event that ended is shared, so a holder that hit its `--max`
  leaves the joiner to look itself); for another target it waits for the kernel lock. One line names the running wait; the second wait's own `--max` bounds it.
  Tests: `wait_lock::tests::a_wait_for_*`, `wait::tests::a_second_wait_for_*`, `tests/it/wait_worktree.rs` (real binary: join and share, wait for another target).
- **Class (ER-21).** A guard that ends work it did not start (here, a newer wait ending an older one) instead of waiting for it or sharing it.

## A test that could not measure: nextest counted it as a pass (2026-12-04, feat/testkit-not-measured, ER-33, ER-21, ER-44, build decision 255)

- **What happened.** The store-worker test (408a78528 on feat/dev-debrief-test-setup, not landed) printed `NOT MEASURED` and returned when nextest did not pass cargo's `[env]` on,
  so the run was green; only its time, 0.03 s instead of 1.4 s, showed it. Debrief's real-browser tests do the same with no pinned browser (`browser_or_skip`), with
  `DEBRIEF_REQUIRE_TEST_BROWSER` as a CI-only switch to a panic.
- **Cause.** nextest knows pass, fail, skip and flaky, not "not measured"; a test that cannot look has no state to report but a pass.
- **Fix.** `paddock_testkit::not_measured!` records the test in a per-run file (`paddock_env::not_measured`); the push gate's host-test rows read it and are `not measured: <n> tests (<names>)`;
  `ci test-cache run` stores no pass for a recorded package; C188 flags the bare print. Debrief's real-browser tests use the call.
- **Rebase note for feat/dev-debrief-test-setup (408a78528).** Replace the `eprintln!("NOT MEASURED ...")` plus `return` of the store-worker test in
  `apps/debrief/app/src-tauri/src/health/commands/tests.rs` with `paddock_testkit::not_measured!(reason, next_step)`; the `paddock-testkit` dev-dependency is already in that crate's graph through the shared crates.
- **Not done here (the next step).** CI's nextest steps (about fifteen `cargo nextest run` sites in `.gitea/workflows/` and `.gitea/actions/app-gates`) do not set the variable or read the file.
- **Not migrated, a decision for the user.** `tools/paddock-dev/tests/it/host_steps.rs` `guardian_as_user_matches_the_shell` returns early when bash is older than 4.4
  (every Mac here has 3.2). With the call it would make `tests tools/paddock-dev` `not measured` on every Mac push of a paddock-dev change (the push gate then needs
  the logged `PADDOCK_ACCEPT_NOT_MEASURED` or a bash 4.4). C188 reports it until the user decides (install bash 4.4 for the tests, or accept).

## Cues that passed their token checks failed as drawn (2026-12-03, docs/rule-rendered-review, rule 108, ER-23, ER-33, decision 252)
- **What happened.** Three cues in the charts passed the token checks and failed on screen: Debrief's Other outline, the Failed hatch (measured
  2.1 to 2.7:1 against what it borders) and a 1 px outline that Chromium blurred at a 48 px height. A fourth gap: contrast-light Warning and Error were
  never compared, because the colour-vision pair list held only the pairs a change touched.
- **Cause.** The reviews and checks read tokens and code, not the drawn pixels, and compared a cue with its own token pair rather than with the
  mark it borders on the surface it is drawn on. The pair list was kept by hand and followed the change, not the drawn order.
- **Fix.** Rule 108: the review judges the rendered screen first at each theme and pixel ratio; every cue and every touching pair is
  measured as drawn on every surface; a check limited to what a change touched does not count; the pair list is generated from the drawn order. The
  reviewer role carries the same line.
- **Rule of thumb.** A cue is what the eye sees against its neighbour, so it is measured there, never from its token alone.
- **Class (ER-21).** A check that passes on inputs and fails on output: instances here are the three cues and the untouched pair list; none earlier
  recorded as one class.

## d-gtr9's runner stalls in a job's teardown and the job is closed as failed (2026-12-06, fix/ci-teardown-stall-infra, ER-21, ER-22, decision 289)
- **What happened.** Trial 9837's `ui` job concluded `failure` with all 19 steps `success`. Its log ends at `Cleaning up container for
  job ...`; a job that ends well goes on to `Cleaning up network for job ...` and `Job succeeded`. The server closed it 5.5 minutes after
  that last line. Run 9795's `paddock-dev (ubuntu-latest, 2/3)` (4 minutes) and run 9501's `ui` (recorded as `lost-report-ui-failed`) have
  the same ending. In 40 failed runs read on 2026-12-06 these were the only jobs failed with green steps, all on d-gtr9.
- **Cause.** Infrastructure (user decision 289): the act_runner on d-gtr9 stops in the container teardown and the server times the task
  out. Agents do not touch the runner; the user reads its logs.
- **Fix.** One infra-fault classifier, `tools/paddock-dev/src/ci_runs/infra.rs` (it was rule54's upload-timeout check alone): an upload
  timeout, or a teardown stall (every step `success` or `skipped`, at least one `success`, no failure line, and the clean-up line is the
  log's last). `ci rule54` reruns a red whose failed jobs are all infra once, as before; `ci triage` shows such a job as INFRA with the next
  step. The verdict's own copy of the lost-report log reading now calls `job_record::log_shows`. A green-steps job whose log ends otherwise
  (`Job succeeded`, the network clean-up, a step) is not infra; tests and the replay shape `teardown-stall` hold both.
- **Class (ER-21).** A job's result lost by the runner after its work finished: decisions 137 (run 9388) and 172 (runs 9501, 9502) read
  it as a lost report for a landing; this is its third and fourth instance.

## An inactive app's test that reads shared files as text ran nowhere: trial 9746 green, rule-54 run 9765 red (2026-12-05, feat/plan-text-audit-inputs, ER-21, ER-33, ER-52, decision 270)
- **What happened.** A change to `crates/paddock-proc/src/identity.rs` passed its own CI trial (9746) and failed only on rule-54 run 9765:
  Pitwall's `service::tests::the_elevated_registration_touches_no_folder_the_user_controls` reads the non-test text of that file, and Pitwall is
  inactive, so the plan removed every job of it.
- **Cause.** The graph already sees `include_str!` as a reads edge, but `active_apps::apply` strips an inactive app from the plan after the reach is
  computed, so the reached test was dropped with the app. The planner selects projects and packages, never one app test.
- **Fix (option B, user decision 270).** The rule that inactive apps run nothing in CI stays. Each such test is declared once in `textAudits` of the
  app's `paddock.ci.json`; the plan names it NOT MEASURED in CI (`::notice::`, `--explain` `textAudits`); the push and member gate run it (row
  `text-audits`); conformance C189 (a gate since 2026-12-16) finds an undeclared outside read. 14 tests of 5 apps (Pitwall, Dyno, Pitcrew and the two demos) were found and declared.
- **Rule of thumb.** What an inactive app's tests read from the shared tree is a declared input, never an accident of what the plan kept.
- **Class (ER-21).** A selection removed by a policy after it was computed: this is the first instance recorded; the rule-54 throwaway run is the
  safety net that found it.

## A reader skipped the line it could not read (2026-12-04, fix/readers-report-unparsed-lines, rule 111, ER-33, decision 268)
- **What happened.** Two readers skipped a line they could not parse and answered from what was left. `ci triage` read a skipped job as a
  pass (2026-11-25, above), and `wait_status` in `tools/paddock-dev/src/throttle.rs` skipped a line with a second ` waiting ` and showed an
  older load-gate line as the live queue reason (fix/gate-shows-live-queue-reason, 69398f961).
- **Sweep.** The same shape (`filter_map`, `find_map` or `.ok()` over lines, then the answer from the rest) was in seven more readers whose
  answer a skipped line changes: heavy's timing line (`parse_throttle_timing`, the last line was skipped for an older one), the pre-push
  stdin readers (`main_guard::check`, `push_shape::classify`, `parse_push`: a line of a push to main that did not split into four words was
  dropped, so the push skipped the landing check), the test-cache shadow lines (`read_shadow`, a line with an unreadable count was left out of
  the sums the switch reads), the cache audit (`cache_audit::parse`), cargo deny's JSON lines (`parse_deny`: an unreadable advisory line was
  left out of the findings) and the mutants result line (`parse_result`: a later unreadable line gave way to an older one).
- **Fix.** Rule 111: a line that names what the reader looks for and does not parse is `not measured`, with the
  line named; "the latest" is the last such line; skipping is allowed only for free-form output whose skipped lines cannot change the answer,
  with a `// skip-ok: <why>` comment. Each fixed reader has a test that feeds it an unreadable line and fails when the skip is put back.
- **Class (ER-21, ER-33).** A reader answers from the lines it could read. Instances: `ci triage` (2026-11-25), `wait_status`, and the seven
  above; this is the third time the class is written down, so it is now a rule and not another fix.

## A probe's failure never reached the log: `df`, `id -u`, the nextest probe and the boot-volume probes (2026-12-06, feat/hidden-probe-failure-check, ER-21, ER-27, ER-33, decision 291)
- **What happened.** `fix/probe-exit-status-logged` found four probes whose failure left nothing in the log: a `df` that could not run read as "disk full",
  an `id -u` that could not run read as "not root", the `cargo-nextest --version` probe and the boot-volume probes. Each threw stderr away
  (`2>/dev/null`) or read a `Command`'s output without its exit status, so the log showed the wrong answer and no cause.
- **Cause.** A probe is written as a question with a yes/no answer; the failure of the question itself is a third answer that no line of code names.
- **Fix.** The shared wording `ci_tool::probe_failure` and the shell function `probe` log how the command ended and its last stderr lines. Report-only
  C191 (rule 116) finds the next one in shell (tree-sitter-bash) and Rust (syn); a quiet probe says why in `probe-quiet`.
- **Rule of thumb.** A command that decides something is run through the shared probe, or says in a comment why its failure may stay unlogged.
- **Class (ER-21).** A failed question read as an answer: four instances in one branch (above); earlier cousins are the skipped unreadable lines of
  rule 111 and the `not measured` of ER-33.

## A `./dev` call with its stderr discarded built the tool in a CI step and logged nothing (2026-12-13, fix/fleet-load-no-build, ER-27, ER-21, decision 394)

- **What happened.** The shell `build-jobs` step read the fleet layout with `bash ./dev ci fleet 2>/dev/null`. On the Mac and Windows legs, which have no built tool, that built it from source
  inside the step: 59 s and 158 s (run 10233), with no line in the log. The same class as the first-`./dev` build WP-C found (175 to 245 s), so the second hidden build of the tool.
- **Cause.** The call was written as a read of a file's contents; that it can start a build is not visible in the line, and the discarded stderr removed the only trace.
- **Fix.** The script reads `docs/ci-fleet.toml` itself (`fleet_read`, equal to the Rust reader by a parity test) and logs what it read and how long it took.
  C194 (rule 116, a gate, zero findings) fails any `./dev` call in `.gitea/` or `conformance/ci` that discards its stderr.
- **Rule of thumb.** A call of the tool keeps its stderr in the log, or the step does not call the tool.
- **Class (ER-21).** A hidden build or failure of the tool behind a quiet redirect: two instances (WP-C's first build, this one); C191's probe class is the near cousin.

## A FLAKY test outside the change blocked the local gates (2026-12-07, fix/flaky-outside-reach-not-blocking, ER-12, ER-22, decision 292)
- **What happened.** ER-12 and rule 5 (4) let a FLAKY test (failed once, passed its one retry) block only a change that reaches its package,
  and CI graded it that way (`ci_runs::green::grade_flaky`). The push gate and the member sync and gate ran the host tests with
  `flaky-result = "fail"` and no grade, so every FLAKY test ended its `tests <ws>` or `overlap-tests <ws>` row red, whatever the change was.
- **Fix.** The rows read the whole nextest output through the one reader (`nextest_log::read`) and the change's reach through the one
  definition CI uses (`Touched::reaches_workspace_test`, the package level of `reaches_test`, from the plan the row's narrowing comes from).
  A row that failed only by FLAKY tests outside the reach passes with one `FLAKY (outside this change): <test>` line each, and the tests are
  filed as a fix item here (`fix_items::record_local`, once per test and commit; the file is changed in the working tree and not
  committed). A FLAKY test inside the reach, a test that failed both tries, a failure the summary counts and the log does not name
  as flaky, and a reach that cannot be told (not measured) all keep the row from passing. A row that passed this way is never stored for reuse.
- **Fix items, open (each FLAKY: failed once, passed its retry; reproduction first, ER-11, ER-28):**
  `paddock-ipc` `peer::tests::the_open_phase_code_comes_from_the_call_site` (fixed 2026-12-20, `fix/ipc-close-reason`: "The log named the
  wrong side of a close" below);
  `paddock-chromium` `launch::tests::a_browser_stopped_at_start_is_paused_and_waited_for_not_called_idle`;
  `tools/paddock-dev` `setup_rust::...` and `ci_host::host_tools::...` (the exact names are in the failing rows' logs). The last two are
  probably the macOS hard-link kill that train bb fixes (`fix/no-exec-via-shared-hard-link`); the cause is not confirmed (ER-28), so they stay open
  until a row of a train after bb passes them.
  Next: a failing reproduction for each first.
- **Class (ER-21).** A rule applied by one reader and not by its sibling readers of the same question (CI graded the FLAKY test, the local
  rows did not): the second instance after "two readers of one question" (rules.md, rule 5).

## The log named the wrong side of a close (2026-12-20, fix/ipc-close-reason, ER-11, ER-12, ER-28)
- **What happened.** `the_open_phase_code_comes_from_the_call_site` failed once with an empty last line (run 11116, job 80295; listed since
  2026-12-07). `Peer::fail` shut the outgoing queue and recorded the reason after it. The shut queue ends the writer, the writer shuts the
  socket, the reader reads the end, and when it came first the close was recorded as the other side's: `code=closed` in the end line, and "the
  other side closed the connection" as the error of every call, for a close this side decided. A send in that window got "the connection
  is gone". The test saw nothing at all, because it read the end lines of its own thread and the reader had written this one.
- **Fix.** `mark_closed` records the reason, then shuts the queue, then cancels the served calls (the last two keep the order run 7761
  needed). The tests read the one line of a connection by its id, whichever thread wrote it (`endlog::the_one_line`), and fail on two.
- **Shown both ways.** Two seams guard the two steps: `the_reason_is_recorded_before_the_queue_shuts` is red when only the shutdown moves
  before the reason, `close_shuts_the_queue_before_a_served_call_can_see_its_cancel` when it moves after the cancel (the first fix had a test
  seam that moved along with the shutdown, so the tests stayed green; the review found it).
  Under load the old order failed the listed test in 1 of 1,500 runs, the new one in 0 of 15,000.
- **Class (ER-21).** A state others can act on was changed before its reason was recorded. Record who decided first, then make it visible.
  Debrief's own copy (`debrief-ipc`, `Peer::close`, gone by debrief-v1.2.0) has the same order and is not changed here.

## Mutants measured nothing for a week behind green runs (2026-12-06, fix/mutants-control-shows-cause, fix/broken-check-not-green, decision 285)
- **What happened.** Every mutants.yml run on main from at least 9521 (2026-11-30) to 9826 ended each shard in 0.2 s with
  `CHECK BROKEN: the control crate ... showed 0 missed and 0 caught mutants`, and every run was green: the workflow is report-only and
  `mutants_gate::report` and `mutants record` exited 0 whatever they saw. The cause (fix/mutants-control-shows-cause, trial 9830): `MUTANTS_ENV`
  sets `CARGO_INCREMENTAL=1`, CI builds through `RUSTC_WRAPPER=sccache`, and sccache 0.20 refuses incremental compiles unless
  `SCCACHE_ALLOW_INCREMENTAL` is set; the control also dropped cargo-mutants' exit code and output, so the log never named it.
- **Fix.** Rule 113: one exit policy for report-only checks (`locks_guard::Mode::exit`): broken is 7 and nothing
  measured is 6 in either mode, findings stay warnings. The mutants shard, the mutants record and the locks guard use it; ci.yml's job-model
  step drops `continue-on-error`, since its tool already exits 0 on findings and 6 when it cannot look.
- **Class (ER-21, ER-33).** A report-only check whose broken state reads as green. Instances: this one, and C186 on nightlies 9578 and 9661,
  where the conformance host's own exit 7 is what made it visible. Seen twice, so a rule.

## A removed hard link of a program gets its siblings killed on macOS (2026-12-06, fix/stand-in-sigkill, ER-28, ER-21, decision 282)
- **What happened.** Twice on 2026-12-05 a stand-in died with signal 9 at its start and passed on the retry:
  `host_tools::a_failed_download_is_one_error_line_with_its_next_step` (curl) and
  `setup_rust::a_host_slot_gets_its_own_folder_port_and_share_of_the_budget` (sccache; the same program had answered `--version` a moment before).
- **Cause.** `StandIn::install` hard-linked the kit's one compiled binary, so every stand-in of every test process was one inode, and each test
  removed its own link with its scratch. Files written under `./dev` carry `com.apple.provenance`, and syspolicyd scans such an ad-hoc signed
  program when it starts (the kernel's AppleSystemPolicy holds the exec meanwhile). When the path it scans is gone it does not fail the scan: it
  ends a process that shares the inode. The log of a reproduction: `syspolicyd: Unable (errno: 2) to read file at <private> for pid: N`,
  `Error performing Yara scan ... Code=3`, `Terminating process due to Malware rejection: N` (or `Gatekeeper rejection`), then
  `kernel: ASP: Security policy would not allow process: N, <the stand-in>`. The same report, with hard links from a build cache, is
  <https://developer.apple.com/forums/thread/663456> (the author's fix: `clonefile(2)` instead of hard links). Ruled out: a changed or half-written
  file (the binary is published once by a hard link after rustc ends and never written again; the kills came with no write), an invalid ad-hoc
  signature (`codesign -dv`: adhoc, linker-signed; copies of it run), and quarantine (no `com.apple.quarantine`). The unified log of 2026-12-05
  no longer held those minutes, so the two CI-side kills are matched by shape, not by their own log lines.
- **Measured (script, 16 to 24 workers, interleaved).** Install by hard link and remove the folder: 14 kills in 26,000 starts. Hard link, folders
  kept: 0 in 26,000. Copy (an APFS clone) and remove: 0 in 26,000. The binary itself, no install: 0 in 26,000. With the kit itself, nextest
  `--stress-count 150` of the 59 `stand_in::` tests: hard links, 5 tests killed; copies, 0 (and 0 in a second 150).
- **Fix.** On macOS `StandIn::install` copies (`std::fs::copy` clones on APFS, so it writes no bytes); elsewhere it still hard-links.
  `on_macos_an_installed_stand_in_shares_its_file_with_no_other` fails on a hard-linked install.
- **Rule of thumb.** On macOS never run a program through a hard link whose other links can be removed while it starts: copy (clone) it.
- **Class (ER-21), closed by decision 283.** Hard links of a program that other runs remove: the same shape was in `./dev`'s holds
  (`tools/paddock-dev/src/tool_cache.rs`), `crates/paddock-shim/src/install.rs` (Windows only) and the Debrief plug-in host's fake
  (`apps/debrief/crates/debrief-plugin-host/tests/it/manifests.rs`). All four now go through one function,
  `paddock_env::program_file::place` (a copy on macOS, a hard link elsewhere); rule 112 says so and C190
  (report-only) finds a bare `hard_link`. A hold now sits in `held/<entry>/`, since a copy adds no link for the prune to count: the
  prune keeps an entry whose folder there holds a file (and still one with a file of more than one link, an older flat hold).

## Tests that need admin rights ran nowhere (2026-12-07, decisions 301 312 313 314)
- **What happened.** `crates/paddock-setup/tests/vm/windows.rs` held 27 tests, the only tests of the elevated updater's refusals (hard link, junction,
  wrong key, downgrade, hostile folders). They made folders under `%ProgramFiles%` and values under HKLM and were written for a Windows VM that was removed on
  2026-11-24 (6c03e7eb5); `docs/gates.toml` carried them as "VM-only; no harness line runs them yet" for a month. Wiring them to the Windows runner (decision 301)
  failed four times on the real cause, found only by printing evidence: Git for Windows' `whoami` shadowed the Windows one on the job's PATH, then run 9884 showed the
  runner's token is `BUILTIN\Administrators ... deny only` at Medium integrity, a filtered administrator. An elevated second runner (decision 310) was proposed and
  replaced (decision 312) by moving the tests off administrator rights.
- **Cause.** The program reads Program Files from HKLM, trusts a fixed set of accounts (SYSTEM, Administrators, TrustedInstaller) and creates its protected folders with
  `O:BA` descriptors, so nothing of it can run for a standard token; the tests had no seam.
- **Fix, staged (rule 117, docs/plans/setup-vm-tests-unelevated.md).** Stage 1: the 5 tests that need nothing run now; the other 21 are registered as
  not run, and every job prints `elevated properties not measured: G1 to G7`. Next: S1 (a registry root) and S2 (trusted accounts as a value) behind a cargo feature
  that is off in shipped builds and checked absent by the release gate, then the 21 tests ported.
- **Rule of thumb.** A check that needs a privilege the runner does not have is a design question about the code under test, not a runner question: give the code a
  seam first. And a test list that says "runs somewhere else" with no harness is a test that does not run.
- **Class (ER-21).** "A test or check exists, is registered not-gated, and runs nowhere" (the VM-only entries of docs/gates.toml; decision 301). Also: a bare Windows
  program name resolved through the PATH of a Git-for-Windows job (`whoami`); `./dev` now names `whoami`, `reg` and `cmd` by their System32 path, the other spawns were
  not checked.

## The trial's synthetic merge could not carry the member's own answer (2026-12-08, fix/trial-carries-member-answers, ER-21, ER-22, ER-33, decision 322)

- **What happened.** `./dev ci dispatch ci.yml --trial <member> --onto origin/main` writes its own merge of the member and judges it with
  `merge check`. A member that deletes lines an earlier commit added (chore/gates-review-deletions removing C183 from
  `tools/paddock-dev/src/git.rs`) got `[backwards] ... removes 67 of the 67 lines commit 1d5a7af51 added (a revert of it?)`, and the trial
  was refused before the dispatch. The merge message could carry `Reverted:` lines only through `--reland`, which names a revert of the target.
- **Class (ER-21), second instance.** A tool writes a synthetic merge that a check then judges, and the check cannot take the answer. The
  first was the member's own `docs/ci-active-apps.toml` activation (decision 309, rule 114).
- **Fix.** One generator, `merge_check::reland::lines`, now also ties a backwards finding to the member's own deletion (the member's
  commits change the file and the target has not changed it since the merge base, so every lost line is the member's removal) and carries the
  `Reverted:` or `Hunks-dropped:` line a member commit's message gives. `merge member`, `--write-reverted` and the trial use it (the trial through
  `merge_check::answer_lines`, which reads the merge as made and writes the lines into the message that is checked and pushed). A stale revert
  (the target changed the file after the fork) gets no generated line and stays refused: `a_stale_revert_gets_no_generated_answer_and_stays_refused`.
- **Other synthetic merges.** `merge ready-check` commits a scratch merge but judges it by the member-gate rows, which run no merge check; the
  parked queue (`queue/real.rs`) merges with its own message and runs the merge check, and nothing runs it (parked since 2026-11-24).

## The activated trial was never run through the real merge check (2026-12-07, decision 306, rule 114)

`ci dispatch --trial --activate` rewrote `docs/ci-active-apps.toml` in the trial merge, and its unit test passed an `ok` closure as the merge
check. The real merge check (`backwards`) refused the file ("the branch never touched it, but the merge changed it"), so no activated trial
could be dispatched. **Rule:** a tool path whose output another check judges is tested through that real check, with positive controls.
The check now accepts the change exactly when `Paddock-Trial-Activate` names the apps newly switched on and nothing else of the file
changed (`backwards::activation_only`; test `the_real_merge_check_accepts_exactly_the_activation_the_trailer_names`).

## Locks nobody released piled up a second time (2026-12-11, decision 380, ER-21)

Decision 235 (2026-12-03) dropped 267 locked worktrees by hand and made only the landing step drop a train's. Eight days later 215 of 235
worktrees were locked again (1.6 TiB of worktrees, 714 GiB of gen-check folders, the dev disk at 92%): a lock records who a worktree is for,
never whether that someone still exists, and no cleanup may remove a locked worktree (ER-2). Class: a **hold with no liveness**, seen twice.
**Rule:** a lock carries its owner's process identity (`session=<pid>@<start>` in the note, `paddock_proc::ProcessId`), and `clean` releases it
only when that identity is proven gone and the work is pushed, clean, unstashed and unused; unknown owners wait 7 days. The kept folders that
serve worktrees carry a cap with least-recently-used eviction that spares live ones (`gen-check`, 200 GiB). Tests: `tests/it/worktree/expiry.rs`.

## Report-only phases ended with their findings untouched (2026-12-11, decision 375, rule 118)

C172, C176/C177, C179 and C174/C175 were each registered report-only with findings on the real tree and reached their review date (14 days, then
the user's one extension) with those findings still open, so the phase gave a date and no fixes. Class: a **gate that is allowed to start
failing**. **Rule:** a new check lands with zero findings; the fixes go in its branch or before it. C100 now refuses a new `[[report_only]]`
entry whose check reports any finding on the real tree (or cannot be counted), reading the count from the same conformance run a person
uses; report-only remains for the first green run at zero. Test: `a_new_report_only_entry_with_findings_is_refused_...` in
`tools/paddock-dev/src/gates/register.rs` with its positive controls.

## Four tests read the live active-apps registry (2026-12-07, decision 316, rule 115)

Run 9891, the activated trial of a serde_json bump, switched apps on in `docs/ci-active-apps.toml`; four tests of `fix/rule54-review` read that
live file and failed on two Ubuntu shards. **Rule:** a unit test reads its own fixture (`active_apps::TEST_FIXTURE`), and a test of the live
tree says `live` in its name. C192 found the pattern (350 live-tree findings) and was deleted (decision 932 of 2026-12-23): a check that reports a pattern nobody fixes is not a check. The same run showed that Debrief has no `app debrief (...)` legs in `ci.yml` (its CI is `debrief.yml`) and that the demos have
only Ubuntu legs by their contract: the activation was right, and `ci trial-verdict --needs-apps` now asks only apps with `ci.yml` legs.

- **From the gates register (ER-41), entries whose review_by is within a week; they block the day after it:**
  `[[not_gated]] C03` review_by 2026-12-13.
  `[[not_gated]] C04` review_by 2026-12-13.
  `[[not_gated]] C32` review_by 2026-12-13.
  `[[not_gated]] C33` review_by 2026-12-13.
  `[[not_gated]] C78` review_by 2026-12-13.
  `[[not_gated]] apps/dyno/scripts/check-logon-entry.mjs` review_by 2026-12-13.
  `[[not_gated]] apps/dyno/scripts/check-shipped.mjs` review_by 2026-12-13.
  `[[not_gated]] apps/dyno/scripts/check-wording.mjs` review_by 2026-12-13.
  `[[not_gated]] apps/pacenotes/scripts/release/publish.test.mjs` review_by 2026-12-13.
  `[[not_gated]] apps/sighter/scripts/release/publish.test.mjs` review_by 2026-12-13.
  `[[level]] conformance/ci/check-tag.mjs` review_by 2026-12-13.
  `[[planned]] C58` review_by 2026-12-13.
  `[[ignored]] apps/spotter/crates/spotter-render/tests/install.rs` review_by 2026-12-13.
  `[[ignored]] crates/paddock-setup/tests/vm/windows.rs` review_by 2026-12-13.
  Next: delete each entry, or move its date with a `Gates-date:` trailer and a user decision.

## ready-check measured a stale local branch (2026-12-10, fix/member-commit-resolver, ER-21, ER-22, ER-33, decision 364)

In trains bh and bi `merge ready-check` reported `chore/gates-review-deletions` as a conflict; the integrator's `git merge-tree` of origin's
head was clean. The tool looked the name up as a local branch first, and the main checkout still had the branch at e88784ad7, two days
behind origin's a4fbfd272 (before it merged main for decision 339), whose old head does conflict. `merge member` and sync-member each had
their own lookup too (train ak's wrong `Paddock-Member` from a flat local branch was the first instance of the class). **Rule:** a member's
commit is read in one place, as origin's pushed head; a differing local copy is named with both commits and the fix, and a name with no
pushed copy is not measured. Tests: `a_stale_local_branch_behind_origin_is_not_measured_origins_head_is_and_the_line_names_both` (the replay,
red on the old resolver with `conflict`) and `the_three_tools_resolve_a_member_only_through_this_module`.

## A test that meets the real clock (2026-12-10; user decision 358)
Nightly 10023 started `ci_runs::rule54::tests::the_rerun_posts_to_that_runs_own_rerun_failed_jobs_url_only` at 21:08 UTC. The code under test asks the
clock whether it is inside the nightly's quiet window (20:30 to 22:30 UTC) and refused the rerun, in both tries; the same test passed all day. It
read the real clock through `jiff::Timestamp::now()` inside the window code. The fix of that test (fix/rule54-test-clock) passes the time in as a
port. The class is wider: production code in `crates/` and `tools/` holds about 330 reads of the OS clock, five crates keep their own `Clock`
trait, and a test that depends on any of them depends on the hour it runs in. One port now exists, `paddock_env::clock::Clock` (the real clock in
`crates/paddock-env/src/clock.rs` only, `ManualClock` for tests), and a check (to land at zero after the migration) will list each remaining read; a true use that no test needs
to set carries `// conformance: clock — <why>`. Rule 119.

## gen check counted the queue against the run's hang guard (2026-12-10, fix/gen-check-cap-run-time-only, ER-12, ER-43, ER-44)

On feat/charts-round-10, `./dev gen check` reported `publish-dry-run` and `i18n-debrief` NOT MEASURED without ever starting them:
`publish-dry-run` waited 1850 s for the heavy slot, then ran in 9 s. Each generator's hang guard (1800 s for a heavy one) was the process
timeout around `throttle`, so it counted the wait for the slot as run time. The push gate had already split them (`--run-max` and
`--queue-stall`); gen check had not. **Fix:** gen check gives our `throttle` the guard as `--run-max` (counted from the slot taken) and the
wait its own bound (`--queue-stall`, `PADDOCK_QUEUE_STALL`), with the process timeout only a backstop of the wait; throttle's run limit
(exit 80) is a timeout and its stalled queue (exit 79) is a slot wait that names the holder. A wrapper that is not our `throttle` is still
bounded from its start. **Rule:** a hang guard counts run time only; a caller that queues for a slot bounds the wait apart (ER-43).

## The landing left the train's sync scratch behind (2026-12-10, fix/clean-landed-sync, ER-21, ER-51, decision 357)

`./dev worktree clean --landed` dropped only worktrees in the base, so a pulled member's sync worktree and every sync branch with no
worktree (`sync/<member>`, `sync/<member>/<sha>`, the integrator's `wip/integrator-<label>-sync-<n>`) stayed after each train. A flat
`sync/<member>` left that way then made the next train's `sync/<member>/<sha>` fail with git's bare "cannot lock ref", and when it was
checked out in an old worktree, the delete sync-member named (`git branch -D`) was refused too. **Rule:** what a train makes per train is
dropped by its landing whether its member landed or not, kept only for work no remote has; a leftover that blocks a later step is named
with the command that removes it, at the first step that can see it. Tests: `a_landing_drops_the_trains_sync_worktrees_and_branches_of_every_named_member_landed_or_not`,
`a_flat_sync_branch_left_in_another_worktree_is_named_with_the_worktree_drop`, `a_leftover_flat_sync_branch_is_named_even_when_the_trial_is_skipped`.

## A missing prerequisite read as "the code does not compile" (2026-12-10, fix/gate-rows-prepare-needs, ER-21, ER-22, ER-45, decision 356)

Only `merge sync-member` and `merge ready-check` made a tree ready before their rows; the push gate and the member gate ran rows on whatever the
worktree held. In a worktree without libduckdb the goldens row ran `ts-debrief-wire`, cargo printed both "library 'duckdb' not found" and
"could not compile", and the sign list matched the second first, so the row said "the code does not compile". **Rule:** every entry that runs
rows prepares their needs first through one shared function, and a missing prerequisite is reported by its id and the command that makes it,
before any row and in any order of the tool's output. Tests: `the_push_entry_prepares_the_rows_needs_first_and_a_missing_one_is_named_by_its_id`,
`a_missing_prerequisite_is_named_by_its_id_and_the_command_that_makes_it`,
`a_missing_libduckdb_is_named_as_the_prerequisite_even_when_cargo_says_it_could_not_compile`.

## A red nightly did not hold the next train (2026-12-10, feat/red-nightly-holds-trains, ER-33, ER-41, decision 359)

Nightly run 10023 was red in five jobs. The green-main guard reads the nightly only when a train is dispatched (and is still
report-only), and nothing at the landing asked about it, so a red night could stay red with no fix branch named for it. **Rule (decision 359):**
`./dev ci landing-held` holds a train's landing while the newest finished scheduled nightly on main is red and a red job has no fix branch
(`./dev ci nightly-ack "<job>" --fix-branch <branch>`), until a later nightly is green; `./dev ci fix-items --nightly` files one fix item
per red job with its failing step's first error. A nightly that cannot be read, or none whose commit carries the rule, is not held. The hold
blocks (decision 932 of 2026-12-23): `./dev land` reads it before it dispatches CI, the record is by job and covers its run and the next night, and a night that cannot be judged goes on `./dev ci nightly-ack --unmeasured "<why>" --run <id>` for that run only.

## Two holds of one tool got one name and the first drop took the second's binary (2026-12-11, fix/tool-hold-unique-name, ER-51)

On train bi every slow row after the first was NOT MEASURED ("throttle ... is not installed"): two slow rows held throttle at the same
moment and `tool_cache::link` named both `throttle-47144-18eff7118eb7bca0` (pid plus the clock in nanoseconds, and macOS's clock gives
microseconds). The copy checked that the name was free and then copied, so both rows got the same file, and the first row's drop removed it
under the second. **Fix:** a hold's stamp is unique per hold within the process (a process-wide atomic: the clock, or one past the last
stamp), and the hold never replaces another holder's file: on macOS its name is claimed with a create-new open before the copy is written
into it (no hard link: rule 112), elsewhere the hard link itself fails on a taken name. The clock stays in the name because the sweep judges the hold's pid by it (rule 53). **Rule:** a name that two holders
must never share comes from a counter or a create-new, never from a clock reading alone.

## A check made blocking by one member flagged another member's code only on the train: `merge member` re-checks at the join (2026-12-10)

- **What happened.** One member made C169 blocking while another member added code it flags. Both were synced against the same train
  tip, so neither sync tip held the other member: each `merge sync-member` (whose `conformance` row runs every check on the sync tip)
  passed, the member's first green run was on an older main, and the combined train went red.
- **Why.** The sync tip is the member plus the train as it was; members synced at the same time never meet before the train itself.
- **Fix (user decision 333, option 2).** `./dev merge member` runs the rows the row table marks `join` (conformance) on the new train
  commit right after its merge check (`merge_check/join_rows.rs`); a finding stops the join with the merge in place and names the
  member, the row and its log, and a row that did not answer is NOT MEASURED, never a pass.

## A job whose runner went away read as an unknown red or "not measured", and a dispatch waited silently for an offline runner (2026-12-13)

- **What happened.** Run 10237 (a train's full run) lost the Windows runner in the middle of `app spotter (windows-latest)`: the log stops
  inside the test step, every later step is `failure`, no result record was uploaded. The readers could say only "not a test step" or "log
  cannot be read", the train tools did not rerun it, and the next dispatches waited behind the queued Windows jobs for hours with nothing
  naming the offline runner.
- **Fix (user decision 393).** `infra::runner_lost` (the one classifier, ER-22): a failed job with a runner, no end line, no result record
  and a runner the server lists as offline is `infra: runner <name> lost` (`Fault::RunnerLost`); the verdict reader's red says so and
  `ci rule54` reruns the failed job once, never counting it as a pass without that rerun. The runners come from the read-only
  `GET /api/v1/admin/actions/runners` (the repository's own list is empty on this server; the answer has the status now, no time of the
  last contact, so a runner that came back reads as an unknown red, ER-33). `./dev ci dispatch` asks the same list up front and ends with
  `runner offline: <name>`, sending nothing, when every runner of a class the workflow needs is offline (since 1 January 2027 it warns,
  names them and sends: roadmap 2036). Replay shape `runner-lost`
  (run 10237, with `runners.json` as the fake API).

## Gitea's state disagreed with the job's log, and one such job had been ruled a real failure (2026-12-12, fix/ci-gitea-state-mismatch, ER-33, user decision 388 over 137)

- **What happened.** Run 10149's `crate (ubuntu-latest, 1/3)` was marked failed although its log ran every step and ended `Job succeeded`
  with no failure line: the server recorded the running step and the three after it as `failure` at 17:26:06, 8.5 minutes after the log's
  last line. Run 10144's `app dyno (ubuntu-latest, e2e-1)` was marked failed with no log and every step "failed" in the same second:
  nothing ran. The readers called the first red (the server's records showed failing steps, so no result record was asked) and the
  second an anonymous "no result record".
- **The reversal.** Run 9280's `crates` job (the replay shape `failing-step-rerun`) has the same shape: a clean log to `Job succeeded` at
  15:31:19 and failing steps closed by the server at 15:37:18. Decision 137 had ruled that failure real, and nothing in the records tells
  the two apart. The user ruled (decision 388, option a) that this shape is Gitea's state disagreeing with the log, 9280 included.
- **Fix.** One shape in `ci_runs::infra::classify` (`state_mismatch`, "infra: Gitea state disagrees with the log"): a log with no failure
  line that ends `Job succeeded` beside at least one passed step, or no log and every step zero seconds long. The readers keep decision 172:
  a result record that shows every step passed is green with no rerun; without one the job is not measured (ER-33) and the next step is
  one rerun of that job alone. The readers stay read-only (ER-45); rule 54 reruns a sole such job through Gitea's per-job rerun (it starts
  the next attempt and reruns the jobs that need it: Gitea's `services/actions/rerun.go`), and `read_earlier` accepts an earlier
  attempt's mismatch once that job passed in the deciding attempt. Triage shows it as one INFRA row, a job that never ran included.
  Recorded as the replay shapes `gitea-state-log-succeeded` (10149) and `gitea-state-no-log` (10144).
- **Lesson.** A ruling that a red is real is evidence about one run; when a later run of the same shape is plainly the server's, the
  earlier ruling is re-read against the records, not kept by default.

## A hang detector ended a stub look on a slow Windows runner, and the test read "no answer" (2026-12-12, fix/health-tests-deterministic, ER-12, ER-27)

- **What happened.** Train bk's full run 10153 marked two paddock-dev tests FLAKY on Windows (job 67771):
  `health::tests::a_push_of_the_train_tools_is_never_sent_while_gitea_answers_502` (the push hold named "no answer", not HTTP 502) and
  `a_real_outage_then_recovery_holds_and_goes_on_through_the_stub_server` (`Done` after 45 s, where three looks give 30 s).
- **Cause.** Each test started real `curl` at a local stub server and assumed every look returns. On the loaded runner one look outlived
  its 15 s hang detector (`run_bounded`'s limit, above curl's own `--max-time 8`), so its tree was ended: `Outcome::TimedOut`, no exit
  code, no stderr, which `classify` reads as the anonymous "no answer". The failing try took 19.8 s against 3.0 s for a pass. Ruled out:
  a reset from the stub (curl would print `curl: (56)`) and a wrong URL or proxy (the first look of the same test read 502). Reproduced on
  the Mac with a stub that loses one answer: both old bodies failed with the CI symptoms.
- **Fix.** The push test runs the hold on a scripted look and a fake clock through a seam (`GitTrain::gitea_look`, a fn pointer like
  `planner`; `real_gitea_look` outside the tests). The outage test counts the looks real curl made and asserts the mechanism (held while
  down, on at the first answer, elapsed = interval x holds, the inner probe asked once) over stubs that lose an answer in different
  places. `read_look` names an ended look ("curl did not finish within 15s and was ended ...") instead of "no answer" (ER-27). No limit
  was raised; the product has no fixed bound against the real Gitea (the hold is the caller's `--max`). Stress: 30 of 30 at load 18
  (macOS); trial 10162 green on Windows.
- **Class.** ER-12: a test whose outcome depends on how fast a real process starts on a busy machine, through a wall-time bound (here
  inside the product's hang detector). User decisions 358 and 363 add the clock and elapsed check that flags such bounds in tests. Assert
  the mechanism on a fake clock; keep one real-process test per probe, whose only bound is the hang detector.

## Train bk's phase 1 hung 3 h with no output and read three green trials as "not measured" (2026-12-11)

- **What happened.** `./dev merge ready-check` on 9 branches (started 10:57Z) printed nothing until it ended, and was judged hung at 13:52Z.
  Lane 3 (ci/rule54-not-a-release) had a throttle child (`ci test-cache run --workspace crates`, the overlap-tests row) logged as
  "queued", `High: false`, never admitted in 34 minutes at 0% CPU, 2 h 52 min into its lane; lane 0 had written nothing since 13:07Z;
  lanes 1 and 2 had finished but their verdicts were lost because the lines print only when every lane ends. A re-run with
  `--stall 3600` took 23 minutes. It also read "the trial was not measured (run null)" for port-conformance-1, delete-dead-tooling and
  rule54-not-a-release, whose apps-on trials 10112, 10122 and 10125 `ci trial-verdict` reads as green, and `sync-member` started trials
  10139, 10141 and 10144 for nothing.
- **Why.** The rows ran in throttle's normal lane under a 15-minute load of 27 to 38, and a lane waited with no end but the row's own
  queue-stall; the command printed per branch only at the end. The "run null" lines were the trial reader answering `not-measured`
  because `GITEA_TOKEN` was not set in that process (the reader says so only in its text, which the JSON caller did not read): the same
  reader, a different shell from the one that ran `sync-member`.
- **Fix (user decisions 386 and 387).** `--priority train` for an integrator; a second run waits for a free lane (`--max`) and names the
  holder; a result line per branch as its lane ends and a heartbeat for branches in their rows; the reader's `why` travels in its JSON;
  a run with no token says so before it starts; a branch with no trial of its head gets the apps-on trial dispatched once through the
  function `sync-member` uses, and a running one reads `waiting: trial <id>`. **Rule:** a reader that cannot look says why in the field
  its caller reads, and a long run says where it is.

## A volume-cache test counted listings while its own polling asked for another one (2026-12-12)

Symptom: `disk::centre::tests::the_cached_volumes_never_list_on_the_request` failed again as FLAKY (ci.yml run 10152, Windows Dyno leg): `a cached read within the freshness window never asks the system again`, left 2, right 1. Earlier sightings: runs 7767, 8495, 8576, and `cached_volumes_refresh_once_they_are_older_than_the_freshness_window` on 2026-11-09.

Cause (confirmed, ER-28): `wait_cached` polled `cached_volumes()` while the list was empty, and each such ask starts a listing or, while one runs, makes it run once more (the single-flight rule: the last change is never missed). The first answer was therefore visible before the second listing began, and the test took its call count between the two. Reproduced on the unchanged code: 1 of 40 iterations of the whole dyno-agent lib at 14 workers; 400 iterations of the test alone never failed (no load, no overlap). A new test holds the lister's calls at gates and fails deterministically on the old helper (`nothing runs when the helper returns`); with the helper waiting for the background listing to end, 100 of 100 iterations of the lib at 14 workers pass. No sleep, no longer timeout, no product change: the product rule is right, the test helper returned too early.

Class: a test that counts calls into a fake after waiting for the first result of a background job must wait for the job to end (second sighting of the 2026-11-09 lesson). Use `wait_cached` for every volume-cache test.

## Fifty gate entries came due together because most were not checks at all (2026-12-16, user decision 446, ER-41)

Symptom: on 2026-12-20, 50 entries of `docs/gates.toml` (49 registered 2026-11-08, one 2026-11-12, all `approved = "coordinator"`) reached their review date and would have blocked every push from 2026-12-21. None of the 43 skipped tests or 7 unrun scripts had a recorded catch since it was registered.

Cause: the register took every skipped test and every unrun `check-*` script as a missing check. Most were something else. Fifteen were picture captures, twelve were by-hand measurements, two were the child half of a test that does run, five read the real machine (ER-14), and four were VM rows nobody had run since 2026-11-20. A review date on those buys nothing; it only comes back every 60 days. Three were real guards that never ran: the Pitwall wire contract passed without looking (it returned when `PADDOCK_PITWALL_HTTP_RS` was unset, and nothing set it; ER-33), and the two deep model checks.

Fix: make the kind structural, so no date is needed. A capture is tagged `@shot` and leaves the test projects (`grepInvert`); a `capture` project runs it on request and a capture without its folder variable fails (never skips). A measurement is `gate = "measurement"` with a results block that names it (rule 48); wall-clock asserts became recordings (ER-12). A child probe says it is the "child half of `parent`" and C100 counts it through the parent when the parent is a test CI runs and starts the child by its path (`scan::child_probes`, fail closed). C07 and C08 run in the release workflow of each app on the tagged commit. A test that guards something runs, and a check never reads a pass from a missing input.

**Rule:** before a skipped test or an unrun script goes into the register, name its kind; only a guard that should run and does not belongs there, and it is fixed or deleted, not dated.

## Dates in the registers stopped trains and were moved instead of the cause being fixed (2026-12-17, user decision 526, ER-41)

Cause: 55 gate-register entries carried a `review_by`; dates stopped trains on 2026-12-06, 12-07 and twice since, and each time people moved the date. The waiver file, the rule 54 register, the npm audit exceptions and the known-failing list each had their own date as well. A date is a deadline nobody owns, so it measures the calendar and not the thing it was meant to watch.

Fix: every register entry lost its date (`since` stays as history), and an entry that still has one is refused, so dates cannot creep back. The lists only shrink (ER-46). A security exception ends by condition: an npm audit exception turns red as soon as `npm audit` shows a fixed version inside the allowed range, and the nightly turns it red when no lockfile reports the advisory any more; a `fixAvailable` that cannot be read is not measured, never a pass. `./dev gates due`, `./dev gates review-ahead`, the sunset rule, the `Gates-date:` trailer for dates and the land-train date step are deleted (the trailer stays for a ratchet's target).

**Rule:** a register entry names a cause and an owner, never a day; what makes it end is a condition a tool reads, or a list that only shrinks.

## The runner's job count was typed in four files and none of them was the machine's (2026-12-17, user decision on "no typed limits", ER-22, ER-62)

Cause: `conformance/ci/runner-slots.json` said 3, `docs/ci-fleet.toml` 6, setup-rust's shell fallback 6 and the runner itself 8. The cache lanes were counted from a typed number, so a job on an eighth lane was refused with "All 6 slots are busy" while eight jobs ran, and the dispatcher kept a train's waiting runs below a typed count.

Fix: a lane is the first free one by lock, else a new one (a safety bound of 64, not a capacity); a lane has a fixed size and the job logs the lane, its cores and the free memory it saw; the dispatcher no longer counts waiting train runs (the server queues them). `runner-slots.json` and its test are deleted.

**Rule:** a number the machine knows (its capacity, its cores) is read from the machine or not needed at all; a repository never types it, and a log line says what a job saw.

- **From the full ci.yml run 10762 (637b2fef9), in crates and apps the change did not reach (each FLAKY: failed once, passed its retry):**
  `paddock-dev release_isolation::tests::a_ci_toml_as_build_folder_writes_it_passes_and_a_foreign_remap_or_flag_fails` (job 75683, paddock-dev (windows-latest); log https://dev.decryptology.net/decryp7/paddock/actions/runs/10762/jobs/75683).
  Measured cause (branch fix/nightly-10759-windows-paddock-dev, not removed there): `npm config get globalconfig` of the probe did not
  finish within its 10 s limit (`src/release_isolation/config.rs`, `npm_get`). The Windows job ran with no NEXTEST_TEST_THREADS since
  ab8e341af (user decisions 605-607: nextest's default, 16 threads on the 16-core runner, against 5 before), and the release_isolation
  tests went from 1.1 to 4.8 s (run 10407) to 21 to 53 s (run 10762); even the pure `path_door` test went from 0.05 s to 0.38 s. The
  same load stopped `golden::recorded_command_line_cases_match_the_planners_answers_on_the_fixture_repository` at its 300 s limit in
  nightly 10759 (174 s in run 10407). The fix (a hang-detector limit for the probe, or test concurrency for the Windows job) is the
  user's decision, not taken here.
  Next: a failing reproduction for each first.

## `fetch`'s fixed 10 s connect timeout failed a server that was up on a starved runner (2026-12-18, user decision 711, ER-12, ER-28)

CI run 10845, job 76668 (ui, d-gtr9, `npm run test:scripts`, about 11:18:42 UTC; the job's load went from 9.6 at the start to 91.2 at
the end): `serve-prod.test.ts` "the server sends the CSP and the SPA entry point" failed with undici's `ConnectTimeoutError` (10000 ms)
against its own listening server, and `server-ready.test.ts`'s "fails fast" control failed its "< 10 s" check at 11.96 s. Both passed
in runs 10837 and 10808 on the same runner. Both ways: `fetch` with libuv's one thread held busy 12 s (`UV_THREADPOOL_SIZE=1`, a long
`pbkdf2`; the `localhost` lookup waits there and undici's connect timeout covers it) fails with the same error at 10.55 s, and
`node:http` passes with the pool busy 19 s. A 10.5 s stall of the process fails the old "fails fast" check (10.9 s) and passes the new
one. A stall of the event loop alone does not trip undici (it looks at the socket again after the I/O phase).

**Rule** (for Node tests, whose kit went with them, roadmap 1706): a test request is bounded by the one hang guard, 300 s, never `fetch` with its built-in clock; a "fails fast" test proves the path from the message (the exit
status, not "did not answer within"), never by how long it took. The same file had more races, found by 5 and then 20 local runs:
a pid file read between its creation and its write (pid 0), a tree identified after its parent or a 300 ms timer had already ended
it, and `allGone` deciding on a second sample of `ps` that disagreed with the first while the process exited (macOS stat `E`). A
failed test also left its parent process running, which held node --test open with no end (ER-51). Now the pid file is written by
rename, leaders and parents exit on the test's word (SIGUSR2, stdin), one sample decides, a failed `ps` throws instead of reading as
"gone", and an `after` hook ends every parent a test spawned.

## A full drain pool closed refused MCP clients undrained, and drains that had not run yet filled it (2026-12-19, ER-12, ER-28)

CI run 10915, job 77753 (`crate (windows-latest)`): `paddock-mcp::it transports::a_client_turned_down_for_lack_of_places_reads_the_refusal_not_a_reset`
failed at attempt 48 of 50 with os error 10053 (`ConnectionAborted`) on the first read, before the refusal, and passed on its retry. The
branch under test changed only `paddock-env` and `paddock-testkit` code that paddock-mcp never calls. Every busy refusal starts a drain
thread under one of 16 drain places; the client of each attempt leaves at once, but on a loaded runner the drain threads had not run yet,
so they still held their places when the next refusals came, and with none left the listener closed the connection at once with the key
line unread. A close with received data pending resets the connection (RFC 1122 §4.2.2.13), and the reset discarded the refusal. The same
class was fixed three times before (2026-11-07 the first drain, 6ce5d6953 and 29990de5f a separate pool of 16), each time by giving more
places; ADR 0072 I19 had listed the "closed at once" path as at risk. Both ways on macOS: a unit test that holds every place with refused
clients (drains that have not run) and gates the late client's key line in failed 50 of 50 runs on the old code (reset after the refusal)
and passed 200 of 200 runs with the fix.

**Rule:** a refusal that finds every drain place taken waits for one to be given back (`DrainPool::take_within`, bounded by the drain time
and the stop) instead of closing undrained: lagging drain threads slow the next accept, never reset a client. A bound that exists to
limit threads is met by waiting, not by dropping the work on the floor.

## A Pitwall spec waited 80 ms for Run all, and a loaded runner left a benchmark running past the test (2026-12-19, fix/pitwall-benchmarks-spec-leak, rule 49, ER-12)

Nightly 10916 on main b308d0ef7 (job "app pitwall (ubuntu-latest)", host load 39.75 and 67.84 at the job's start; the test took 804 ms):
`benchmarks-page.spec.ts` "has one primary Run all, ..." failed with the leak detector's "left a live setTimeout(1) started at
mock-backend.ts:526". The spec clicked Run all, which runs every model one after the other (each run waits the mock's 1 ms latency),
then waited a fixed 80 ms; on a loaded runner the chain was still running when the test ended. Its last check (`rows > 5`) passed with
nothing run, since the page starts with 7 rows. First hypothesis, a regression in the 136 commits since green nightly 10759: refuted,
no file of Pitwall's UI, its test helpers, the paddock-ui testing kit or the vitest set-up changed in 8b29c9a90..b308d0ef7. Both ways:
with the 80 ms cut to 0 (what a slow runner amounts to) the same leak error comes back at once; with the waits on conditions the spec
passed 30 of 30 runs (8 tests each, one worker, one engine, macOS). The logs showed it: the leak detector names the timer and its line.

**Rule:** rule 49 (a) already forbids it; the spec now waits with the kit's `until` (event-loop rounds, no clock) until no run spins and
Run all is enabled again, and counts the new rows. Class: a spec waits a fixed time for async work (rule 49 (a)); about 17 app spec
files still define a `wait(ms)` helper and nothing checks for it.

- **From the full ci.yml run 10938 (5f2673ec0), in crates and apps the change did not reach (each FLAKY: failed once, passed its retry):**
  `paddock-download::it http::errors_on_a_range_or_a_stream_are_typed` (job 78060, crate (windows-latest); log https://dev.decryptology.net/decryp7/paddock/actions/runs/10938/jobs/78060).
  Next: a failing reproduction for each first.
  **Cause (fix/download-freeze-not-a-stall):** the whole Windows runner stood still for 11.6 s (no log line from 00:47:47.22 to
  00:47:58.84; tests that start nothing took 11.6 to 13 s), and the downloader judged a stall as "no byte for `stall_timeout`" on
  a monotonic clock that counts the pause (QueryPerformanceCounter counts sleep and hibernate, Microsoft Learn "Acquiring
  high-resolution time stamps"), so a machine waking from sleep failed its downloads the same way. The supervisor now leaves a
  gap between two of its own looks longer than 1 s out of the idle time. Both ways: SIGSTOP for 11.6 s mid-test gave `Stalled`
  in 20 of 48 runs before, 0 of 32 after. **Class: a watchdog that counts time in which nothing it watches could run.**

- **A scanner that cuts Rust source at the first `#[cfg(test)]` (2026-12-19, decision 785, rule 131).** C172, a blocking
  gate, read only the text before the first `#[cfg(test)]` and so missed 42 files, where a `#[cfg(test)] mod tests;` or a test `use`
  near the top hid all production code below it (a container start there would have passed rule 101). The temp-prefix scan of
  ci-actions.test.mjs missed 35 files the same way, C123 judged production code below a test item as test code, and the role-single-reader
  lint wrote a third private blanker (28 files) although `without_test_items` had existed since 2026-11-17. Eight instances since
  2026-10-30 (C45, C56, C71, C172, ...). The JS twin also counted UTF-16 units in one place and code points in another, so offsets drifted
  after an astral character (one corpus row now holds it). **Class: a text landmark used as an item boundary.** The fix is one reader
  (`without_test_items`, `production_lines`, `only_test_items`; JS `withoutTestItems`, `productionLines`, `onlyTestItems`) over one corpus, and
  C199 (a gate, at zero findings) that refuses the landmark cut; the app self-scans and the private copies are the follow-up
  (docs/known-copies.toml, `test-item-blanker`).
- **From the local gates on d2bf6ede3, in packages the change did not reach (each FLAKY: failed once, passed its retry):**
  `paddock-testkit-start reap::tests::wait_ends_at_its_bound_while_a_child_runs_and_reports_gone_after_the_end` (gate row tests crates, commit d2bf6ede3); log /Volumes/vault-dev/dev.decryptology.net/paddock/.git/paddock-pre-push/logs/10233-18f29376fb7132c8/tests-crates-31b291b80da5.log.
  Next: a failing reproduction for each first.

## A browser closed a moment after a denied download never quit: Chrome on macOS held the quit on a modal alert (2026-12-19, fix/chromium-cancelled-load, ER-12, ER-28)

ci.yml run 11032 (job 79207, crate (macos-latest), b3cd8750f): `paddock-chromium::it real_browser::a_cancelled_load_says_whether_it_was_a_download_or_replaced`
failed once and passed its retry: "answered = Some(true), exited by itself = false, waited 300.1 s". The earlier failures of this test
(macOS 6662, Windows 6726) were slow exits judged by the 5 s grace; this browser never quit.

**Root cause:** the test's first load is a zip. The page denies downloads (`Browser.setDownloadBehavior`), but Chrome starts a denied
download and cancels it only after `Page.navigate` has answered. A `Browser.close` in between finds a download in progress, and Chrome on
macOS puts up a modal alert (main thread in `[NSAlert runModal]`, by `sample`) that nobody answers, headless or not.

**Hypotheses:** a root stuck in the kernel's exit: refuted, the macOS unified log shows it alive and idle until the forced end. The held
`/held` socket: refuted, a test without one closes with the same times under the same load (100 runs each, at most 10.5 s). The
temp-folder read at quit: `MAC_CHROMIUM_TMPDIR` is set. The alert: the CI browser left the same trace in the unified log as a probe
browser known to sit in the alert (a glass window made key, WindowServer's "AppVisible"); the passing retry and a control left neither.
IconServices faults (ExcUserFault reports) are noise: the passing retry had one too. **Not shown:** in CI two more loads ran between the
download and the close, and the longest cancel measured here was 86 ms, so why it took that much longer in CI is inferred from its load.

**Both ways (pinned Chrome 156, one Mac, one worker, interleaved):** close on the answer of the load: 7 of 20 never exited; close after the
browser's own `canceled` report: 0 of 20. **Fix:** the page asks for download events, a load that became a download returns only once the
browser reported that download ended, and `close_gracefully` cancels the downloads in progress, closes the tabs and cancels what began meanwhile, before `Browser.close`. A first
version that looked only at close time still hung once in 60 runs: the event that a download began can come after the answer too. A
second version cancelled the known downloads but left the tabs open: a page that started 20 downloads still held the quit, because the next
one began after the last look. So the source goes too: the tabs are closed before the last look (9 of 12 closes hung without that, 0 of 60 with it, same page).
Nothing helps afterwards: once `Browser.close` has met a download, Chrome answers no DevTools command (a cancel sent 30 or 500 ms later: no
answer and no exit, 10 of 10). A browser's very first download can still
begin between the look and `Browser.close`.
**Open:** the page with 20 downloads still held the quit in 3 of 980 closes with all of this (2 of 60 and 1 of 120 with three and four
browsers at once, 0 of 800 in other runs). The driver's log of one: all 8 reported downloads ended, no tab left after 48 ms, `Browser.close`
answered, no exit. Not known: whether that browser sat in the same alert (none was sampled), or had a download it never reported. A 500 ms
pause after the tabs closed showed no late report in 180 runs. The real-browser tests now print the driver's log when they fail.

**Why the logs did not show it:** the close logged its result only; the driver now logs each download's begin and end and what a close ended.
**Class: a DevTools answer comes before the browser has finished what the command started** (a new tab's own first navigation cancelling the
load, Spotter Windows runs 6473 and 6563; the replaced navigation's barrier in `Page::navigate`; now a denied download). **Rule:** wait for
the browser's own report of the end, never for the answer. Spotter's and Debrief's driver copies have the same gap (docs/known-copies.toml, `browser-driver`).

## A tool's exit code changed with the OS: curl `--retry` exits 0 after a failed transfer (2026-12-19, fix/download-honest-exit, ER-12, ER-22, ER-33)

The Mac was updated to macOS 27.3 at 21:34 on 2026-12-19; the Mac CI runner is the same machine. Its `/usr/bin/curl` 8.14.1 exits 0
after a FAILED transfer when `--retry N` (N > 0) is given and the error is not one curl retries. Measured on that machine:

| Case | Without `--retry` | With `-f --retry 1..3` |
|---|---|---|
| HTTP 404 (`-f`) | 22 | **0** |
| Refused port | 7 | **0** |
| Missing `file://` | 37 | **0** |
| Unknown host | 6 | 6 |

`%{exitcode}` in `-w` also said 0. Every download of ours read a failure as a success and went on to a checksum of a file that was not
there: `heavy_install::a_bad_checksum_is_refused_with_an_error_line_and_installs_nothing` and
`setup_rust::without_sccache_the_job_builds_without_the_cache` went red on main's code, and so did every landing and the nightly on macOS.

**Class: a program's exit code trusted as the whole verdict.** An OS update changed what a tool's exit code means, and no line of ours had
changed. The fix is one function, `paddock_dev::download::fetch` (ER-22): no `--retry`, one curl per try, our own bounded retry (4 tries,
1, 2 and 4 s through the `Clock`; since December 2026 five minutes of pauses, roadmap 1855) only for what curl calls transient (timeouts, connection errors, HTTP 408, 429, 5xx), success only when
curl exits 0 AND the file exists, no partial file left, every try logged. The shell sites use a small bounded loop with the same file check.
`tests/it/download_lint.rs` refuses a `--retry` in tracked source (positive control on a real file's text). A fake curl that prints an
error, writes no file and exits 0 is a failure in `download::tests::fake`.

## 2026-12-20: five checkouts for four edits, and a look at a lock that came too late (nightly 11064, windows-latest)

Three tests of `tools/paddock-dev` failed at first and passed on the retry (job 79629).

- **A test paid for files nobody read.** The two live narrowing tests of `tests/it/golden.rs` made five full checkouts at once, 584 to 874 s
  each on the Windows disk, and met the 900 s guard. The planner reads a commit range from git, so each edit is now a commit on one
  copy per test with no checkout (only `docs/repo-graph.toml`, the `paddock.ci.json` contracts and the edited files are written). The plans
  of all 23 edits were the same JSON both ways. Third slow copy of this class (ADR 0095, cause 3, removed the hashing, not the writing).
- **"It was held" read after the fact.** `slots::a_holder_lets_go_at_its_lifetime_cap_while_the_job_folder_still_exists` looked at the lock
  after `acquire` had returned; with a 1 s cap the hold was over and it waited 300 s for a state that had passed. A short-lived state
  is taken from the command that made it (its exit code and answer), never from a probe afterwards.

## The throttle queue test took the holder's ticket for the next run's, and a slot given back could be overtaken (2026-12-20, fix/throttle-queue-order, ER-12, ER-21, ER-28, ER-44)

- **What happened.** `contenders_are_served_in_queue_order_whatever_their_poll_rate` (tools/throttle/tests/it/real.rs) was served A, C, B once in CI run
  11053 (Linux) and passed on the retry. Its log has the cause: "B queued" was true 33 microseconds after its wait began, before a new process can queue.
- **Causes listed, each with what ruled it out.** (1) The branch under test changed the load reader: ruled out, it adds a method this program never calls, and the
  test runs with `--no-gate`. (2) C overtook a queued B: not needed to explain the run, and refuted by the gated runs below, where the same product code serves A, B, C once
  the wait is right. (3) The wait for B was met by something else: confirmed, below.
- **Cause.** A take writes the lock record first and removes the run's ticket after it. The test waited for the record, then for "at least one ticket", which A's own
  ticket met, so B and C started together. With both steps held 300 ms the old test failed 20 of 20 times with CI's output; with the fix it passed 20 of 20.
  Held the same way, `a_queued_run_stopped_by_sigterm_leaves_no_ticket` failed too (B was signalled before it had queued and died of the signal).
- **Found beside it, in the product.** `Acquirer::step_back` (a slot taken just as the load rose) freed the slot and then wrote the ticket back; a younger run that
  polled between the two overtook. The ticket now comes back first.
- **The rest of the class, found by the review.** A claim could vanish from the others' view in three more ways: `step_back` never put back a high marker or a drain
  marker (and wrote a placeholder path for a run without a ticket); a missing ticket was made anew under a younger name; and a ticket or marker that was there but
  could not be read was skipped as if it were gone. Now a claim comes back whole, under its own name and age, before the slot goes; only "not found" means gone, and an
  unreadable one counts while the process its name gives lives (`crates/paddock-throttle/tests/it/claims.rs`).
- **Fix.** `World::queued("B")` asks for the ticket by the run's name, and `World::locked()` also needs the holder's own ticket to be gone, so every test that uses them
  waits for the settled state. `53d53b41c2` (2026-12-18) had fixed the same window in one shim test only; that special case is now the shared helper.
- **Rule.** A wait names the thing it waits for (whose ticket, whose lock), never a count that something else can meet (ER-12). A reader treats only "not found" as
  absent; "cannot look" is never "not there" (ER-33).

## A plan asked git for every file by a branch name, and derived an answer nobody had asked for (2026-12-20, perf/plan-process-starts, ER-20, rule 85)

- **What was found.** The in-process git reader answers full object ids only. The planner named files as `HEAD:<path>`, so all 3,964 reads of a
  plan went through the pipe of `git cat-file`, one wait each, and no test saw it: the budget counted process starts (1), not round trips.
  `read_graph` derived the OS placement for every caller (92% of its time); a plain plan never reads it.
- **Also found.** A name asked for at several steps can name several commits. A `HEAD` that moved during a plan gave the changed files of one
  commit and the model of another.
- **Rule.** Turn a revision into a commit id once, where it enters (`repo_model::pinned`). A budget test counts the waits as well as the
  starts. What only some callers read is worked out when it is first asked for.
- **From the scheduled nightly run 11079 (95dca8df6), red; each job holds the next train's landing until it has a fix branch (`./dev ci nightly-ack`) or a later nightly is green:**
  `paddock-dev (windows-latest)` (nightly run 11079): error: test run failed (step "Tests" exited with code 100). Fix on main: a8def12b9d.
  `app dyno (windows-latest)` (nightly run 11079): failed (exit 100): cargo nextest run --workspace --profile ci. Fix on main: c40fc09eed.
  `app dyno (ubuntu-latest, e2e-webkit)` (nightly run 11079): command failed (exit 1): PW_PORT=4362 npx playwright test --project=webkit --workers=1 (in apps/dyno/app) Next step: run `PW_PORT=4362 npx playwright test --pro.
  `flows.spec.ts:743` passed on the retry: cause found, "Dyno's Health page pushed its filters down" below. `page-layout.spec.ts:59` (run 11064) is still open. A failed attempt now leaves its page and browser errors in the log.

## A spec file left a dead requestAnimationFrame for the next file of the worker, and the dock lazy-import wait is open (2026-12-20, fix/debrief-unit-waits, ER-12, ER-21, ER-28, ER-33)

- **What was found.** Debrief's spec files share one jsdom window per worker (`isolate: false`). `dialog-windows/dialog-fit-fonts.spec.ts` stubbed `requestAnimationFrame` under
  `vi.useFakeTimers()` and ended with `vi.useRealTimers()` before `vi.unstubAllGlobals()`: the stub's saved original was the fake frame function, so it was written back
  after the fake clock was gone and no later frame in the worker ran. `throttle.spec.ts:51` then waited 1 s for a frame (nightly run 11095, 1006 ms, event loop alive).
  Reproduced both ways: the old fonts spec followed by the old throttle test fails with the same assertion after 1002 ms; with the order swapped it passes. The earlier
  guess (a busy runner) and the jsdom-interval route (a first frame requested while only `setInterval` is faked) did not explain it; the second is a real route of the same
  class and has a control test, but no Debrief spec takes it.
- **Rule.** Every app and `paddock-ui` now call `installTestKit()` from `test-setup.ts` (before `installLeakDetector`). The kit puts back any replaced timer global after
  every test and fails that very test, so the wrong order is named at once and no later file sees a dead frame function; it now also unstubs globals before it puts real
  timers back. It also installs `installFrameCheck()`: after each file one real frame must still come, whatever the route, and the first file after which none does is
  named (its hook unstubs first, so a file that never undoes its stub is judged like the next one). Debrief had not used the kit; its own hooks do the same jobs, and the
  kit adds only what is missing (matchMedia, ResizeObserver, pointer capture), so adopting it needed no spec change. Controls: `frames.spec.ts` (a window with only
  `setInterval` faked and a closed window, each on a window of its own; the stub order; the hook with an injected `afterAll`: order, limit, blame once, throw without
  `afterAll`), and in each of Debrief, Dyno, Pitwall, Pitcrew, Spotter, `paddock-ui` and workbench-demo a throwaway spec that closes the shared window failed with the
  check's message. The old fonts spec under the kit fails its own two tests with "left requestAnimationFrame replaced". Unstub globals before restoring real timers.
- **Open fix item (cause not proven, ER-28).** `dock-features.spec.ts:630` waited 1 s for a lazy chunk (`import('./dock-commands')`) in run 11095. The dead frame function does
  not explain it: that file finished before `dialog-fit-fonts.spec.ts` in the run. Warm, the import takes 11 to 160 ms; its cold time on the runner was not measured. The
  spec now loads the chunk before the wait, so a slow import shows as a slow test: if the test is slow again, read its duration in the run and the time of the
  `await import('./dock-commands')` line, not the wait that follows it.
- **Other apps, full unit suites with the kit and the check (one run each).** Dyno 168 files, Pitwall 92, Pitcrew 64, Spotter 63, `paddock-ui` 225, workbench-demo 1 and Debrief 474: all green, no file named, no spec changed. Not found in one run each; the throwaway specs above show the check was live in each run's setup. Re-run on the final commit with the final ui/dist (setup of Debrief and the four apps reduced to what the kit does not cover): Debrief 474 files, Dyno 168, Pitwall 92, Pitcrew 64, Spotter 63, `paddock-ui` 225, workbench-demo 1, all green (logs in the agent's scratch folder).

## 2026-12-20: install scripts could read the download token of `./dev` (fix/ci-app-legs-token)

- **What.** Eleven jobs gave the read token of the build-inputs store to the whole job, so the install scripts of every npm package could read it. `npm ci`
  also saw `ACTIONS_RUNTIME_TOKEN`, which the runner puts into every step. Found by review of `run-test.yml`, which had copied ci.yml.
- **The rule (ER-54, decision 820 of 2026-12-20).** A secret goes only to a step that runs no foreign code and leaves no process behind. In a job that
  runs package code, only the steps that make `./dev`, all before the first package step, get the download token, and from that step on every `run:`
  step has `ACTIONS_RUNTIME_TOKEN: ''` in its `env:`, those inside shared actions too. `tools/paddock-dev/tests/it/job_credentials.rs` checks it in every
  workflow; its header says what it does not see.
- **Judge by position, not by what a step runs.** The check first knew package code by its words (`npm ci`, `npx`). Two reviews found 78 steps it passed:
  `npm run`, `./dev ci run ui`, a list of commands that looked harmless. A process a package leaves behind reads the environment of any later step, so
  what a later step runs does not matter, only that it is later. `npm ci --ignore-scripts` counts as well: its packages are imported later.
- **`unset` and `env -u` are not enough.** They clean the child. The step's shell keeps the runner's value in its starting environment, and an install
  script can read its parent's (`/proc/<pid>/environ`). The first version of this fix used them in 20 places; review found it.
- **A step that loses the token does not fail, it gets slow:** it builds the tool from source. The first step with the token records the job's answer
  (`PADDOCK_DEV_JOB_DOWNLOAD`), and later steps run the tool it fetched. A step that did not find it prints `dev: building paddock-dev <hash>`.
- **Open:** the two lines of `job_credentials_open.txt` (the signing job); actions
  of others after the packages, which keep the runner's cache token; the kept `./dev` tool, which any job of a host can replace (branch
  `fix/kept-tool-not-writable`, after the signing job and before the first release:
  [amendment to ADR 0085](adr/amendments/0085-2026-12-21-before-the-first-release.md)); and Rust build scripts, which are foreign code
  too and which the check does not count.

- **A helper that outlives its step keeps that step's credentials (2026-12-20).** CI's slot holder and the guard in front of the compile
  cache were started from steps that have the download token, the runner's token or the store's keys. Both inherited all of it and ran until
  the job ended, so any later step of the job, an install script included, could have read them from `/proc/<pid>/environ`. Scoping a secret
  to one step does not scope it when that step leaves a process behind. Now `paddock_proc::spawn_detached` has no default environment: the caller names what the child sees
  (`DetachedEnv::Only`) or says why it gets the session's variables less the credentials (`Session`), and clippy forbids the raw ways to detach a child in the shared crates and the tools.
  **Still open:** the job's sccache server keeps the store's keys until the job ends, because it uses them. The download token is set for the
  whole job in many jobs (`ci.yml`, `app-release.yml`, `debrief.yml` and others), so every step there has it, whatever a helper keeps. Clippy sees
  only the raw flags, not a plain `spawn()` whose `Child` is dropped, a shell's `&`, `posix_spawn` or `setsid`, and the apps' workspaces do not have
  the ban (`lint/clippy.toml`).
- **Taking a variable away is silent too; the second time (ER-47's lost `PADDOCK_DEV_DOWNLOAD=0` was the first).** The first version of this fix also
  took `GITEA_TOKEN` from the detached slow run. Its remote rows would have run on this machine, and only a log would have said so
  (nothing was lost: that run has had no caller since e40dcd92be). Now a run names the
  credentials it uses itself (`child_env::spawn_own_run`), and every detached caller has a test of both sides: what must arrive and what must not.

## Jobs that can publish ran install and build scripts beside their credentials (2026-12-20, fix/publish-credentials, ER-54)

- **What was wrong.** `publish.yml`'s publish job had a git token with write access on disk and ran `npm ci`; its last step ran the UI build and
  cargo's verify build with the registry password in the environment. `debrief.yml`'s release job ran `npm ci` and an unpinned `npx --yes`. One
  bad package could have pushed to the repository or published one. Found by reading; no sign it was used.
- **The rule (ER-54, decision 820 of 2026-12-20):** a secret goes only to a step that runs no foreign code and leaves no process behind.
- **Now.** The gates job builds and checks what a tag publishes, without a credential; the publish job receives two packed npm files by name
  (`conformance/ci/receive-artifacts.mjs`), compares name, version and npm settings, installs and builds no package (`--no-verify`,
  `--ignore-scripts`). Debrief's notes and SBOMs come from its licences job, with a tool the lock file pins. `tests/it/write_jobs.rs` reads
  every job that names a write permission or a secret that can publish: no git token left by the checkout, and only commands and actions it knows.
  Every job names its rights in a `permissions` block and keeps no git token on disk (`tests/it/job_permissions.rs`). The places still open are listed there with what closes each.
- **The first repair compiled `./dev` beside the password (found in review).** On a tag `build-jobs` takes the shell kit and builds nothing, so the
  publish step was the first to start `./dev`. A comment said the opposite, and the test looked for known bad words, not for `./dev`. Now a step
  without a secret builds it, and `./dev` itself refuses to compile beside a secret that can publish.
- **A package also brings settings.** npm applies everything in a package's `publishConfig` to the upload, a proxy and `strict-ssl` included:
  a package with a proxy of its own got the (dummy) login in a trial. So `./dev` refuses a `publishConfig` that is not the repository's.
- **Found on the way.** 17 crates used `log` features (`kv`, `std`) that only the workspace hack switched on, so built from their packages
  several did not compile. `./dev ci run crates packaged` builds every crate from its package, with all features, in the nightly and on a tag. And 47 of 61
  crates had other files than at v0.3.0 under the same version: a tag would have skipped them as "already published". It now stops and names them.
- **Still open:** Debrief's, the demos' and the shared release job still unpack artifacts with the download action (the list in
  `workflow_steps.rs`). On a tag the updater's signing key is in the step that runs `npm ci` (`tauri-bundle`, `debrief.yml`), and `tauri build` hands it to
  every build script; `app-release.yml`'s release job compiles git-cliff when the image lacks it. Our Linux runner mounts the Docker socket into
  every job's container: a hostile job beside the publish job could read what it holds (ADR 0022, amendment of 2026-12-20).

## The token that writes `./dev` was in the step that compiled it (2026-12-20, fix/dev-tool-publish-token, ER-54)

- **What was wrong.** `dev-tool.yml` ran `cargo build` with `DEV_TOOL_PUBLISH_TOKEN` in the step's environment, so every dependency's build
  script could read it. The token writes the binary every CI job runs. Found while taking tokens away from install steps; no sign it was used.
- **The rule (ER-54, decision 820 of 2026-12-20):** a secret goes only to a step that runs no foreign code and leaves no process behind.
  `unset` in the script does not help: the shell that had the secret keeps it in its starting environment, which a child can read.
- **Now.** The build jobs have no write token; one job that compiles and installs nothing checks the files and uploads them. What a build
  job hands over is data there: compared, never started. The script's `--plan` and `--build` modes refuse to run with the write token.
- **The first repair had a hole of the same class.** The download action unpacks before anything is compared. An archive entry
  `x/../../conformance/ci/dev-tool-publish.sh` replaced the script that then ran with the token (found in review, reproduced with the pinned
  version). Files from another job now come through `conformance/ci/receive-artifacts.mjs`: the caller names artifact, entry and path.
- **The script's own test was green for a route that cannot work in CI (ER-33; found in review).** The stand-in was one simple server that wanted no token
  for the download, and a test even required that none was sent. With its cache server on, the real runner puts itself in front of Gitea: it answers 401
  without the job's token, and 307 to Gitea when Gitea has an http address. The stand-ins now follow the sources of the runner and of Gitea and name
  them. Class: a stand-in simpler than the real service proves nothing about it; build it from the real one's source, and run once against the real one.
- **`ubuntu-latest` without `container:` is no fresh machine here.** The job runs in the Linux runner's own environment, which every such job shares and which
  has no node. The publish job stood there with the write token, under a comment that said "fresh container", which nobody had checked.
  The proof run against the real service found it (run 11149). Every Linux job names its container now (`tests/it/workflow_steps.rs`).
- **Still open.** `ci.yml` gives the CI tier's write token to a step that starts `./dev` and the tool it uploads (`dev-tool-publish.sh --ci-tier`).
  The role and hash checks belong in a step without the token; planned with the jobs whose read token is job-wide.

## Dyno's Health page pushed its filters down 308 px under a click (2026-12-20, fix/dyno-webkit-flakes, nightlies 10038 and 11079, ER-21)

- **What happened.** `flows.spec.ts:743` reloads Health and clicks "Hide signed apps". Twice the box stayed unchecked on WebKit.
- **Cause, from both traces.** The click was aimed at y 257 while the score above was a three-line skeleton (box at y 243). The snapshot before the click has the
  skeleton, the one after it, 47 and 60 ms later, has the score and its reasons, with the box at y 551. The browser sends no click when press and release land on
  different elements. The trace does not say which of the two missed; both follow from the same move.
- **Reproduced on purpose.** With the score's answer held until the mouse button is down, the old page fails every time in WebKit and Chromium (+308 and +309 px).
  100 plain repeats on a Mac had all passed: waiting for two moments to meet is no reproduction.
- **Fix, in the product.** A person loses the click the same way. The score is as tall as its reasons, so no reserved space is right for every machine: the filters are
  disabled until this visit's reads of the score and of their own counts have answered or failed. A Playwright click waits for that by itself, so the flaky spec is unchanged.
- **Class: a control that moves under the pointer while its view loads** (Debrief's ADR 0061; before it the timeline header, the toasts and the AI chip). The test for it is now one
  kit helper, `pressAcrossLoad`, used by Debrief and Dyno. Open, all in Dyno: Network (44 px down, when the summary arrives) and Counters (27 px right, when the number
  of sets arrives), found by a probe of 21 pages with the mock's data; and, below the same score on Health, the list's sortable headers, "Try again" and "Turn on
  administrator readings". Those still move: `dy-reading-source` and `pd-table` have no input yet
  to disable them while the page loads (the table's `loading` state swaps its rows for a skeleton and leaves the headers usable), and hiding the list
  until the score is there would take away what can already be read.
- **"It is loaded" is not "this visit has its answer".** The first fix asked the shared store whether there is a score. Coming from the Dashboard there is one, and Health
  reads it again: the filters were usable at once and the new score could still push them. A page waits for the end of its own read, and the store ends a read only when the
  newest one has answered: an older answer that arrives last is dropped (it used to win).

## A computed import in a spec turned a landing red though no push row could see it (2026-12-20, landing run 11113; ER-21, ER-33)

- **What happened:** a frame-check spec loaded `jsdom` through `await import(/* @vite-ignore */ NAME_VAR)`. The planner's model counts a computed
  `import()` as an unresolved reference of its file, so the plan runs everything, and four `tree::graph_` tests of paddock-dev failed on the
  landing. The push of that change had no Rust file, so no row ran those tests, and they are too dear for the push (about 185 s plus a build).
- **Class (second sight of "a change the planner cannot read widens the plan, and only the landing finds out"):** the planner's unresolved
  references were read by the plan and by those tests, and by no row of the push.
- **Fix:** the row `unresolved-imports` (`./dev check unresolved --range <base>..<head>`) reads the planner's own model
  (`repo_model::build_world`, no second reader) at the merge base and at the tip; a reference only the tip has is red with file, line, the
  import and the next step (a literal import, or `graph.reads`); one main already has does not block; an unreadable side is not measured. It
  runs for every push that has a commit, so also for a change with no Rust file and in `./dev land`'s push check. No conformance check could
  carry it: none builds the model, and one would add the model build to every CI conformance run. Cost: `docs/benchmarks.md`, 2026-12-20.
- **Review rounds (6e90d38b0f):** a model builder does not fail when one of its readers does, it lists the file in `world.errors` and returns a
  model with a hole, so the row reads `errors` and a side with one is not measured (a Rust file that was not UTF-8 had turned a new computed
  import green); the count of computed imports is compared per file (removing one of two is not red); a file the range only renamed keeps what the
  base knew of it (git's rename list for the range, one call); and the advice is by kind of reference, not always "write a literal import". A
  test runs the command on a four-commit repository (base and tip read apart; a mutation that reads the tip twice is red).

- **A checkout that lost the server is infra, and a shared checkout action is not built (run 11269, 2026-12-20; decisions of the coordinator):** git's lazy
  fetch of the blobs inside `git checkout` is one request that `actions/checkout` does not retry; the rerun table of `ci_runs/infra.rs` now settles
  it for the rerun and for the landing (one job's rerun, not a second full run). A shared action would live in the repository it fetches, so it
  does not exist before the checkout, and the measured gain of the other options is small (docs/benchmarks.md, "Checkout split of run 11271").

## A wait ended on five failed looks while the server was only slow (2026-12-21, fix/wait-survives-slow-server, ER-12, ER-21, ER-27)
- **What happened.** Landing 53's `wait --ci-run 11228` ended "not measured" after five looks that each timed out after 20 s (about 2m55s of failed looks, 17m57s into
  the wait); Gitea's healthz and version answered at once while every read of the repository took up to 28 s (00:01 to 00:10), and the reads worked again about two minutes later.
  The landing needed a hand for a run that was fine. Second time a count of failed looks, not their duration, ended a wait (2026-11-28 was the 401 version).
- **Fix.** For a CI run the wait gives up on failed looks by time (`wait::CI_OUTAGE_BOUND`, 30 minutes: at least double the longest outage measured, about 5 minutes, always cut by
  `--max`), with pauses that double from the interval to 60 s; 403 and 404 end at once, a 401 before any good look keeps five looks. The health gate (`health::Held`, the one reader of the server's health) logs "server slow" once per outage when the version
  address answers while the read fails, and, when the version address does not answer, the gate's own "Gitea is down" hold line; a hold is no answer, so the outage clock runs through it; the answer after an outage logs how long the
  server was gone. Every probe states its `wait::Policy` (no default), so a wrapper cannot drop it: the first version of this fix passed its own tests and never ran,
  because the real command wraps the probe in the gate and the wrapper forwarded only four of the policy methods. A 401 before any good look keeps five looks; 403 and 404 end at once. `land` waits on the same run again by itself (three waits in all, `MAX_OUTAGE_WAITS`, sharing the one `--max` budget) and its
  not-measured stop names `./dev land <branch>` and `./dev wait --ci-run <run>`. Other probes keep the count of five.

- **A merge check that only the landing ran (2026-12-20, ER-21, third instance).** Three branches had a green pre-push and a red merge check at
  the landing (docs/gates.toml, an old base, c2e97c99bd): no row of the push check read the branch's merges, so a merge that took one side of a
  file whole was found last. The push now has the `merge-check` row: `./dev merge check --no-generators --range <base>..<tip>`, the merges of the
  range that `origin/main` lacks, through the one selection (`merge_check::merges_not_in`) that `./dev land` uses too. A reason line
  (`Hunks-dropped:`, `Reverted:`, `Tests-removed:`) counts only in the merge commit's own message, so the red text says the merge is made again with
  the line in it; a line in a later commit answers nothing.

## A list of Dyno's contract never ran: its key was in the file twice (2026-12-20, fix/ci-contract-duplicate-keys, ER-21, ER-33)

- **What happened:** `apps/dyno/paddock.ci.json` held `rustChecks` twice. Two branches had each added the key, d6b913a770 (a line that prints the
  open-file limit) and 3a3345a7b4 (three Cargo checks); the merge 604b70997e of 2026-11-09 kept both without a conflict. JSON takes the last one,
  so the first list did not run for six weeks, and nothing said so.
- **Fix:** one list, in the file's order. The readers of a contract of the checked-out tree refuse a key that one object holds twice, at any depth,
  with the file, the key and both lines: `ci_run::contract::parse` in Rust, `parseContract` in JavaScript, held to the same old file and the same
  cases (`conformance/contract-key-cases.json`). The CI model is one of them, so the push and CI are red on it.
- **Left lenient:** the readers of another commit (the planner's model, rule 54, C155's merge base, a tag request), because older commits hold
  such a key. At the call both kinds look the same, a path and a text: the strict reader went into rule 54 and the tag request by mistake. Before
  a reader gets stricter, ask of each call which commit its text comes from, and say it there when it is not this tree.

## A slot's next holder waited 5 s for the old holder's second file (2026-12-22, fix/slots-race-wait, run 11651, ER-12, ER-21, ER-28)

- **What happened:** `paddock-slots::it races::many_racing_acquirers_never_hold_one_slot_twice` failed once on `crate (windows-latest)` of full run 11651 with
  `LiveBusy { slot: "s2", waited_ms: 5000 }`. `FsGuard` declared `lock` above `_live`, so a drop unlocked and closed `sN.lock` first. The next holder
  could take it at once, then had to take `sN.live`, which the old holder's thread had not yet unlocked and closed; a busy runner kept that thread away
  for the whole grace. The test only unwrapped what the product returned; no fixed wait of the test was at fault.
- **Fix:** `_live` is declared above `lock` (Rust drops fields in declared order), with the reason beside it. The race test takes a zero grace, so no
  clock decides it and it runs on the real drop: with the old order 53 of 200 runs went red on this Mac, with the fix 0 of 200.
- **Rule for next time:** a guard that holds two locks lets go of the one that others wait on last; a wait bounded by a wall clock inside the product
  is a place a loaded machine can fail, so the test that races it takes the smallest grace and judges the order, not the time.

## A test's own `GIT_CONFIG_GLOBAL` switched git's background maintenance on again (2026-12-20, landing run 11219; ER-21, ER-33)

- **What happened:** `worktree::expiry` was red once: `worktree clean` kept a worktree because "a process has its current folder inside", not for its
  unpushed commit. The process was git's own. `git commit` starts `git maintenance run --auto --detach`, which outlives it in the worktree. The
  testkit's git config turns that off, but the fixture named its own file in `GIT_CONFIG_GLOBAL`, which hides it.
- **Shown both ways:** with a due and slow gc planted, 7 of 10 runs were red with that reason; with the testkit's text in the fixture's file, 0 of 40.
- **Class (second sight, after the kept-clone fixture of `host_steps.rs`):** 22 more Rust files gave git an empty global config. They start git
  through `TestCommand` without the variable now; only the worktree fixture keeps a file of its own, which starts with `process::GITCONFIG`.
- **Check:** C123 refuses `GIT_CONFIG_GLOBAL` given to a child in Rust test code, unless `conformance: test-env` and a reason stand beside it. Not
  covered: JavaScript and shell tests, and a plain `command("git")` in a test, which reads the machine's own git config.
- **Third sight (2026-12-27, run 12801, roadmap 1846):** `conformance/test/kept-clone.test.mjs`, whose git has a HOME of its own. Shown on Linux (run 12806): the
  lock was there after 240 of 960 commits, after none of 960 with the two settings; and beside a maintenance that comes and goes, 1 of 150 clones
  failed with run 12801's error and 19 copied the lock. The JavaScript tests that commit get the settings from `conformance/test/helpers.mjs` now. git takes
  them away from the side that receives a local push, so a test that pushes keeps them in a config file: `kept-clone.test.mjs`, and
  `run-latest.test.sh`, the one shell test that commits. No check for these: they go with 1707.
- **Fourth sight (2026-12-29, run 13108, roadmap 1861 and 1886):** a golden test copied a template while a folder of its objects went away. `git()` of
  `tests/it/golden.rs` is plain git, so the kit's settings didn't reach it. Git judges by one folder, `objects/17`: a second object there means "too
  many", and the commit's date decides whether one lands there. Shown on Linux (run 13131): with such a date 194 of 400 templates were hit, with
  another date or without the maintenance none.
- **Rule:** the default holds for every test, not only for one that uses the kit. The root `.cargo/config.toml` gives the two settings to every
  program that cargo or nextest starts, and `git_fixture::REPO_CONFIG` writes them into the repositories of the templates, for the side that receives a
  local push. Tests: `crates/paddock-testkit/tests/it/git_upkeep.rs`; git's own trace says whether the maintenance was started.

## A control measured on Windows showed a design's count was wrong: measure a positive control once on the real OS before it goes into a design (2026-12-02, fix/pitcrew-pipe-owner, ER-33, ER-28)
The pipe-owner design expected 42 pipe instances after 40 rounds in which the server end dropped without `DisconnectNamedPipe` while the clients kept their handles, from the vendor text ("an instance exists as long as a server or client process has an open handle"). The control test of the first CI trial (run 9595, Windows) got 2: `GetNamedPipeHandleState` stops counting an instance when its server end is closed, whatever a client holds. The test with the disconnect was green, but would have been green without it. The earlier fake that freed the count on drop was the same mistake in the other direction: an author's assumption about the OS written into a test double. The disconnect's real job (fact 2) is to finish a pending write that holds the server handle (T4), and the old 33-handle stop (ratchet I26) is the instance cap of 33 with live server ends (probe `i26_...`), not kept client handles.
Rule: a check's positive control (the case where the signal must show) is run once on the real OS before the check or its expected number goes into a design or an ADR; a design states which numbers are measured and which are read from vendor text. Also: the Windows condensed run logs of `./dev ci triage` and `record-fixture` drop assertion text; the raw job log needs the API.
**Class: an expectation read from vendor text or a fake, never shown on the real OS (ER-33, ER-28).**

## Main's reader looked for its register in the branch's tree (2026-12-23, landing of batch 2, run 11771; ER-21, ER-22)

- **What happened:** the landing's verdict runs main's code in the landing worktree. The branch had deleted `docs/ci-scope-first-runs.toml`, which
  main's code still read there, so a full green run was "not measured" and the landing stopped.
- **Second sight:** on 2026-12-22 a new key (`nightly_demos`) in a file that main's tool reads strictly stopped a landing too (roadmap 1082).
- **Rule:** a step's code and the registers it reads come from the same commit. Main's tool judges the run from what the server says and reads
  main's state at `origin/main`; the merged tree's tool reads the tree's registers. The landing no longer runs the generator checks with main's
  tool: the push check's `goldens` row does it with the tree's.
- **Test:** `a_landing_verdict_needs_no_register_of_the_tree_it_judges`.

## Any logged-on user could end a service through its pipe (2026-12-23, review of fix/finished-fixes-1; ER-21)

- **What happened:** three accept loops ended or gave up on what one client can cause: the shared listener kept a dead instance (fixed before),
  Dyno's helper counted clients that leave at once as its own failures, and Pitcrew's service took a 33rd client for which its pipe had no instance.
- **Rule:** an accept loop takes a client only when it has a place for it, goes on after a failed accept, and gives up only when the endpoint itself
  fails many times in a row.
- **And a place is free only when the OS has let the connection go.** tokio drops a pipe with its write still pending, and that write keeps the handle and
  the instance while the client does not read; so Pitcrew's places limited nothing. `Pipe::end` ends such a write first. The shared listener of
  `paddock-ipc` (Dyno's helper) cancels every operation before it returns and has no such write.
- **A name is claimed closed.** `PipeName::claim` made its first instance open to clients and disconnected it a moment later; Pitcrew's ending tests,
  whose client asks without a pause, were cut off on every round (run 11782, Windows). The first instance now lets nobody in until it is disconnected,
  and `ask_again` tells a client to repeat a refusal for 250 ms.
- **Check:** a listener outside `paddock-ipc` needs an entry in docs/ipc-endpoints.toml (C102), which now also sees `PipeName::claim`.

## Git bash's `/tmp` is one table for all jobs of a Windows runner (2026-12-24, nightly 11848; run 11070; ER-21)

- The first bash of an installed Git builds the mount table from its own `TMP`; every later bash shares it. A job folder as `TMP` is deleted
  with the job, and the other jobs' bash then warns `could not find /tmp`.
- A copy of Git has its own table (ADR 0138). The first fix after run 11070, a temp folder per job, caused the second case.
- A test about file times passes values and a `now`: a Mac moves a file's creation time with its changed time, Linux and Windows do not.
- **Check:** the Windows test in `ci_isolation/git_copies.rs` shows the fault and the fix; `folder_time_lint` refuses a file that reads a
  creation time and also sets file times.

## A test's folder that nobody could delete, and nobody said so (2026-12-25, runs 12292 and 12295; ER-21)

- One macOS test put `everyone deny delete` on a file of its temp folder. `TempDir` is silent when it cannot remove its folder, the job's clean-up
  threw the error away and the disk clean said only "Permission denied". 581 folders piled up on the Mac runner and 110 on the development Mac.
- 12 more folders lay on the runner. Nine hold a read-only folder that a test of the branch `batch-0-disk` had not opened again. In three no rights are
  missing; why they stayed is not known.
- A folder without rights to read or write does the same when the test fails before it gives them back. A locked file does not: a delete asks its folder.
- **Rule:** a test takes a folder's rights away with `paddock_testkit::shut_folder`, which gives them back in every ending, or gives them back
  before the first check that can fail.
- **Check:** the release step of a Mac job is red when the job's folder stays, and names it.

## "Could not look" was shown as "nothing" (2026-12-25, `feat/run-visible-errors`; ER-21, ER-33)

- **What happened:** `Path::exists()` answers no when it may not look, or when a link leads nowhere. The clean-up of the run logs removed a record
  on that answer while its log was there. The views of `run` left out what they could not read or showed 0, and a red job in the CI whose log
  names no cause was shown without a word about it.
- **Rule:** ask with `paddock_env::there`. It has three answers: there, not there (only `NotFound`) and not known, with the error. Nothing is
  removed on "not known", and a view says `not measured: <what>: <why>`.
- **Check:** each place has a test that is red when "not known" is read as "not there". The Clippy ban of `Path::exists`, `is_file`, `is_dir` and of
  a dropped `Result` in `paddock-run` and `paddock-proc` follows (roadmap 1719).

## One signal to a process group misses a program that is being started (2026-12-25, macOS; review of `run` part 7)

- **Seen:** after TERM to `./dev run`, a step whose programs start one another went on, though the log said it had ended.
- **Cause:** macOS copies the list of a group's members and signals them afterwards (`pgrp_iterate` in xnu's `kern_proc.c`). A child that
  joins the group after the copy isn't signalled, and its parent's start isn't broken off. Linux breaks such a start off itself
  (`copy_process` in `kernel/fork.c`).
- **How we know:** 200 rounds each. One signal left somebody in 79 when the programs kept starting others, and in 0 when 30 idle ones
  ran. No survivor was on the list taken before the signal, and 69 had started before the call. Through `./dev run`, 17 of 200 chains
  reached their own end with one signal, 0 with the fix.
- **What let it through:** every test of a group's end used programs that start nobody.
- **A look can miss it too:** `ps` right after the end missed 5 of those 17. The sure witness is a file that the last link of the chain leaves.
- **Check:** the two tests `..._is_ended_whole` and `a_chain_of_programs_ends_...` in `paddock-proc`. A group is ended only through
  `tree::end_whole_group`, which signals until whoever is listed had ended before the look.
- **It came back the same day, on a busy Mac:** with 24 such tests at once, 12 had a chain that went on after its end, and the end said
  "nobody". Two causes. The end stopped after 16 signals, though the group still changed (6 to 15 different sets of members); and the
  programs that the last look had named were asked again a moment later. They had ended, but whom they had started was on no list.
- **Fix:** only looks without a change count towards the 16 (480 ends of 480 whole under the same load, 28 signals at most), and the last
  look at the group is the answer. **Rule:** that everybody on an old list has ended doesn't say that nobody is left.

## A look at a group that is made of two steps can miss the only one in it (2026-12-27, Linux run 12703; ER-21)

- **Seen:** a step's end said that nobody was left, and its chain of programs went on. Red in 5 of 240 runs under load, and once in a run of the whole crate.
- **Cause:** on Linux the look read the pids in `/proc` first and asked each one for its group afterwards. The only link of a chain can start the
  next and be gone in between, so nobody was found. An end asks before it signals, and "nobody" ended it before its first signal.
- **How we know:** run 12708 asked the kernel right after such an end. With 30 ms between the two steps, 10 of 10 ends had sent no signal and said
  "nobody", while `kill(-group, 0)` still found the group and the chain went on. With the moment as it is, 10 of 10 had sent 2 or 3 signals and were whole.
- **Fix:** nobody at all counts only when the kernel says that the group is over (`ESRCH`). Otherwise the look says "not known", and an end signals and
  looks again. **Rule:** a list that isn't made in one step can't say "none" on its own.
- **Not seen:** a member that is missed while another one is listed, such as the keeper of a guarded group. An end signals then, so it isn't fooled;
  what a step left behind can be named too few.
- **Check:** `a_look_that_misses_whoever_is_in_a_group_does_not_say_that_nobody_is` and the chain tests in `paddock-proc`.

## In a CI container nobody reaps an orphan, so a group is never empty (2026-12-25, Linux runs 11984 and 11988)

- **Seen:** two tests waited 300 s for a step's process group to be empty, and a third said that a chain of programs had outlived its step.
- **Cause:** the first process of the job's container is `sleep`, which reaps nobody. All 1000 processes listed were zombies. They also pile
  up: with 3,400 to 55,000 of them `Supervised::kill`, which reads the process table before it signals, took 0.2 to 2.9 s, and the short
  chain had reached its own end by then. After the end nobody was left, so the product was right and the tests were wrong.
- **Hidden behind it:** `dash` nests no function deeper than 1000, so the shell chain of 1500 had never reached its last link on Linux.
- **And after it:** the first repair left its zombies too, until the container had no process number left (`EAGAIN`, run 11989).
- **What let it through:** the tests ran on a Mac only, where `launchd` reaps orphans and `sh` is another shell.
- **Collected too late:** collecting after the end isn't enough. An end reads the whole process table and every member of the group first,
  and with 12,000 ended links that took 6 s (run 12029), so the chain was over by itself. The links are collected while the chain runs.
- **Rule:** judge a group by who runs, not by who is listed, and an end by what goes on after it, not by how far the step had got.
  A test that starts many programs makes itself their reaper on Linux (`own::become_child_subreaper`) and collects them.
- **Check:** `testchild::chains_end_whole` counts the links after the end. A chain goes on until it is told to stop, so every round must
  have been cut on its way; the test asserts that and prints the number.

## A file that all worktrees share changed with an unlanded branch (2026-12-24; ER-21)

- **Seen:** 10 of 16 gate runs of other worktrees built without the compile cache for an evening.
- **Cause:** all worktrees used one wrapper file, a gate accepts only its own tool's exact text, and `./dev sccache env` of any branch
  with a higher format number replaced the file. The advice printed, to run that command, never replaces a newer file with an older one.
- **What let it through:** the tests looked at one tool alone, never at two tools of different branches on one machine.
- **Rule:** what a branch can change lies under a key made from its content; a pointer that everybody reads moves only by a command that
  says so (`./dev sccache restart` in the main checkout), or when what it names is gone. That command itself still moved it from any
  branch until the review of 25 December 2026: a rule about who may move something is checked at every way of moving it.
- **Check:** `sccache_env_of_a_branch_leaves_the_wrapper_of_the_others_and_their_configuration_alone` runs the real tool beside the files of an older one, and `a_restart_in_a_branch_moves_the_server_and_nothing_that_the_other_worktrees_use` does it for `restart`.

## "Not known" was read as an answer, or not read at all (2026-12-25, review of `run` parts 7 and 8; ER-21, ER-33)

- **A name cut in the middle of a letter:** Linux keeps 15 bytes of a program's name. The line of `/proc/<pid>/stat` was read as UTF-8 text, so
  such a program had no identity, and the end of its group said that nobody was in it (run 12047, 3 of 3 red). It is read as bytes now, in one place.
- **A program on its way out:** macOS still lists it, and `getpgid` no longer finds it. The end of a group counted it as running, the last look as
  gone, so a busy machine got "not known" (8 of 48 programs of the chain test). Both ask one function, `Listed::judge`, now.
- **Dropped:** `kill_tree` knew who was left, and most callers threw that away. It writes the warning itself now.
- **Announced once:** work that goes first took its lock with one try, and those who asked "is somebody first?" took the same lock for a
  moment. The try failed without a word, and nobody waited (run 12039; 1,651 of 10,000 tries). It is tried again in each round.
- **Looks that did not come were "alive":** the launcher added up processor time and looks by itself. The judge got the most time ever seen,
  so a step that worked was stuck after a helper had ended; and one slow look stretched the wait without a bound. The launcher hands in what
  one look saw now, one pure function decides, and time that nobody saw is taken back from a silence.
- **A sentence was a proof:** any digit in a cell of `docs/benchmarks.md` let the judge end programs. The proofs are named numbers beside the
  setting now, and the reader of the settings makes "end" from them alone.
- **"Alive" from the share of looks:** a step that worked for 3 hours and then could not be read for nearly as long was alive, and so was one
  that did nothing while it was paused now and then. It is alive only when a look saw a sign of life within the limit.
- **Rule:** "could not see" has a value of its own up to where somebody decides on it, and two questions about one thing ask one function.

## A program started twice in the record: a look after the last one (2026-12-25, `run`; ER-21, ER-28)

- **Seen:** `a_helper_goes_on_after_a_good_step_and_ends_with_a_failed_one` failed with "the program starts twice" on 23, 24 and twice on 25 December,
  on busy Macs.
- **Cause:** after its last look the watcher looked again a second later, while the launcher was ending what the step had left. The helper was
  gone by then: its end was written and it was forgotten. The launcher's list still named it, so it was written a second time as new.
- **What it is not:** d2c688b8fd (24 December) says that the helper still ran and that a look had missed it. It did not run: its log says that the
  step left one program that is ended. That commit treats another fault, a look that misses a program that runs. It stays, and it did not fix this.
- **Proof:** with 1.5 s added to the step's end every run failed (52 of 52), and none without the late look. Green runs of the plain test
  prove little: 0 of 120 failed on part 8 with the fault in it.
- **Rule:** the look that finds the command ended is the last one, for the record and for the judge. One decision is not made from two looks at different
  times.
- **Check:** `a_look_after_the_last_one_writes_nothing_and_no_program_starts_twice` and `the_watcher_waits_for_the_end_without_a_look`.

## One cut coverage profile failed the measurement of all crates (2026-12-27, roadmap 1823; ER-21, ER-28)

- **Seen:** the nightly 12570 was red with "no profile can be merged" although every test had passed. Run 9011 had shown the same; it was repaired
  for one test only (65b99021d3).
- **Cause:** a program writes its profile when it ends. The chain test of `paddock-proc` ends its programs in that moment, and a file that is cut
  there fails the merge of all 7500 (48 of 120 runs of the test left one; none of 120 when the children wrote no profile).
  An empty file fails nothing: the merge skips it without a word, so it has to be counted too.
- **Repair:** the children made by `testchild` write no profile. Other programs, also ones that `paddock-proc`'s tests start without it, can
  still leave a cut one, so the report leaves out what can't be read, and `./dev coverage-profiles` says before that what it was. More than
  10 is "not measured".
- **What nobody can count:** a program that is ended before it begins to write leaves no file.
- **Rule:** a test that ends a program by force starts it with `LLVM_PROFILE_FILE` set to `/dev/null` (`NUL` on Windows).

## A test looked while something was being made or was ending (2026-12-27, roadmap 1821; ER-12, ER-21, ER-33)

**What happened.** Tests looked once at a thing that changes by itself: files that another process deletes, a program between its fork and its
exec, a program that is written but may not run yet, a server that ends. Whatever was half done then read as a fault. The other way round, the
sccache client prints counters of 0 when no server answers, and four readers took that for a cache without hits.

**What we learned.**
- Make a thing beside its place and rename it, in the one function that writes it. Then no reader needs to know about the moment in between.
- Whoever walks a folder that others change leaves out what is gone (`NotFound`), and nothing else.
- To find a state that comes about, wait for it; look once only at what nobody changes any more.
- Before you trust a tool's zero, ask it with the other side switched off. sccache tells the two apart only in `--show-adv-stats`.
- A program that was told to end is ending, for as long as the machine needs. `ci_host/phase.rs` waited 10 s for it by the clock and then
  said "still running": in run 12655 the end took 13.7 s, and the test was red. Why programs took so long on that Windows machine is not
  known. Wait for the end itself, by the program's identity; give up only when nothing has moved for the time that counts as a hang, and
  then say "not known to have ended".

**Enforced by:** conformance C203 for programs, `tools/paddock-dev/src/sccache_answer.rs` as the one reader, and the tests of
`paddock_testkit::path` and `paddock_testkit::exe`. Nothing finds the single look by itself: a check would have missed four of the five places.

## A question that failed was read as "no" (2026-12-27, roadmap 1817; ER-21, ER-33)

**What happened.** A look at a file, or a question to git, has three answers: yes, no and "not known". About a hundred places had room for two.
A folder nobody may open then counted as gone, and a git that could not read its settings as one without settings. Some of these answers led to
a delete, a clean or a skipped check.

**What we learned.**
- Only `NotFound` is a no. Ask through `paddock_env::there`, which keeps the three apart.
- git says no with exit code 1, and with the same code that it can't read a ref. `tools/paddock-dev/src/git_ask.rs` knows the difference; ask there.
- A copy that can be cut off gets its "finished" sign last.
- A reason without a next step leaves the person alone. The place that knows what failed writes both.

**Enforced by:** conformance C204 for the questions to git in `tools/paddock-dev`, and the tests at each place. Since roadmap 1835 C202
finds a new file look that drops its error in that tool, in the modules that are held.

## An answer with too few places tells something untrue (2026-12-27, roadmap 1822; ER-21, ER-33)

**What happened.** Four places in `paddock-service` knew more than they could hand on. A step that is tried again gave its answer and a number, and each
of nine callers had to think of what "refused, but not at the first try" means. A `bool` stood for three answers, so "nobody knows who can start the
service" was followed by "only an administrator can start it". A failed write lost its kind on the way, so missing rights read like any other fault.
And a removed unit file was taken for a service that doesn't run.

**What we learned.**
- When an answer has a third case, give it a name in the type at once. A number, a `bool` or a text beside it is forgotten by the next caller.
- A text at the end of a chain says only what the value holds. When it isn't known, leave the sentence out and let the cause speak.
- An error that is wrapped keeps its kind: `.map_err(std::io::Error::from)` (paddock-env has the conversion), not `io::Error::other(e)`, when somebody decides on it.
- The file of a service says how it starts, not whether it runs. Ask the service manager.

**Enforced by:** the types `Answer` and `CanStart`, whose callers match every case, and the tests of each place. No check finds a new `bool` for three
answers.

## A lock that held only inside one copy of a program (2026-12-27, roadmap 1778; ER-28, ER-33, ER-51)

**What happened.** On Windows two CI jobs built the same `./dev` at the same time, although the build has a lock. Git's Unix layer keeps such a lock in
a list of its own installation, and since each job may have its own copy of Git, each copy had a lock of its own. The lock on installing a compiler was
worse: it took "I got the kernel lock" for "the other one is gone" and took over from a living run, 3 times of 3 on a Windows runner (run 12774). No
compiler folder that was damaged by it is known. The old locks had tests, but only for macOS and Linux: none
ever ran on Windows, the one system where they didn't hold.

**What we learned.**
- When a job gets a private copy of a program, ask what that program shares between its processes: locks, sockets, lists of processes. That is now split.
- Test a lock on each system that relies on it. A test that is left out on Windows says nothing about Windows, and nobody sees that it is missing.
- Test it with the two sides started the way two jobs start them, not twice from one shell.
- "I got the lock" proves that the other is gone only where both ask the same lock keeper, and the run that is judged holds it during the whole work.
- A checksum that can't be read is not equal to another one that can't be read. Two empty texts are, so ask first whether there is an answer.
- A guard in one step of a workflow is passed by the steps that always run, and by the next workflow. It belongs in the program that all of them start.

**Enforced by:** `tools/paddock-dev/tests/it/dev_lock.rs`, which on Windows runs with two copies of Git and says "not measured" where there is only one.
No check finds a new `flock` in another script.

## A folder was deleted although somebody might still use it (2026-12-27, roadmap 1814; ER-21, ER-28)

**What happened.** The wait for a program that can't be ended got an end, and the code after it had always read "the wait is over" as "the program is gone".
So it would have deleted profiles, scratch folders and plugin files under a running program. We made the delete after each kill ask first. Three
reviews then found more places. Each one deleted, cleared or reused the same thing by another way, and nobody had asked there: an update, a
failed start, the next start of the app, "Clear" in Settings.

**What we learned.**
- For each thing that is kept, list everybody who deletes, clears or reuses it, not only who kills. Make the list before the first repair.
- Whoever ends a program hands out who is left (`paddock_proc::Leftover`). A `bool` or nothing at all leaves the next one guessing.
- A record of something that stays is forgotten only when the thing is gone.
- When a refusal has a new reason, look at what the window shows in that state. Debrief had the right text, and the button that leads to it was switched off.

**Enforced by:** `Leftover`, which has to be used, and a test at each delete that this change repaired. No check finds a new place that deletes without
asking; what is still open is in roadmap 1839.

## One fetch failed, and a landing stopped (2026-12-28, roadmap 1815; ER-20, ER-33)

**What happened.** The audit started `cargo deny` once per lockfile, and each start fetched the same list of security advisories from GitHub. In run 12482
one of those fetches failed, so the audit had not measured one lockfile and `./dev land` stopped for a person. The repair fetches the list once and lets
the audit answer for the plain deny steps too. A review then found that those steps had asked with every feature and the audit had not: a dependency
behind a switched-off feature would have been seen by nobody until the tag.

**What we learned.**
- When one step takes over the question of another, compare the two calls option by option, and let a test hold it.
- A program that knows that only the network failed says so in its type and in one line. Its caller then needs no guess from the text of git.

**Enforced by:** `the_audit_sees_all_that_the_plain_steps_leave_to_it` in `tools/paddock-dev/tests/it/deny_flags.rs` for the options and the folders, and the
tests of `Unmeasured` and of `ci_runs/infra.rs`. No check compares two other steps that take over from each other.

## A clean-up took what it couldn't read for old, empty or nobody's (2026-12-28, roadmap 1850; ER-21, ER-33)

**What happened.** Seven places of the developer tool dropped a read error and went on with a number or an empty text. A time that couldn't be read became 0,
so a folder counted as unused since the older time in its record. An unreadable list of ignored files became an empty one and was written over. An unreadable lock was a
lock whose owner is gone, and could be taken. The review then found that some of our new messages named a next step that didn't work: "delete the record",
where the worktree was gone and nothing would ever come back to the folder.

**What we learned.**
- The value that stands for "not known" decides what happens. 0 is "long ago" to whoever deletes what is old, and "" is "nobody". Hand on the error.
- Add a line to a file of the user by appending it, not by writing the whole file again: then no fault in the reading can cost the other lines.
- What stays because it can't be read stays for ever if nobody hears of it. Say its path, the cause and how a person clears it. A limit that leaves
  such things out says "at least".
- Try each next step in the very situation that prints it. The same fault needs another step when the thing it belongs to is gone.
- "Gone" is not "empty" either: whoever takes "gone" for the old empty file deletes the new one that somebody made in between.
- Look at who asks "is it free?" too. A refusal that was read as "busy" would have ended the daily clean without a word.

**Enforced by:** `state::mtime` and `LockError::NotKnown`, which a caller has to answer, and a test for each of the seven faults. Nothing finds a new one;
what is still open is in roadmap 1835.

## A view said "not full" of a time that nobody had looked at (2026-12-28, roadmap 1830; ER-21, ER-33)

**What happened.** `./dev runs log <run> --errors` got sentences about the machines, the disk and the tests that could not look. Two reviews found the
same fault in them several times: a number or a sentence was right about what had been read, and silent about what had not. Four examples: the disk's
longest answer without the readings that had none; "not full at any of its readings" across 21 seconds without a reading (run 12655); a machine
whose record was cut and looked calm; a closing line that a test had printed and that counted as the step's own.

**What we learned.**
- For every sentence a view prints, write down what it says when the reading is missing, cut, late or partly there. Do it before the first review.
- Beside a smallest or largest value stands how many readings did not have one.
- A place in a log does not prove who wrote a line: nextest prints the output of a failed test again, behind its sum. Ask for something that only the
  writer can print.
- Call a line an error only when it is known as one. A list of lines to pass over is never complete: the last line of a step was taken for its error
  again inside the repair of that very fault.
- A view that shows the first lines of something says how many more there are. In run 12822 a check named eight places, the view showed two, and two
  were passed on as all of them.

**Enforced by:** `FirstError`, which keeps an error apart from "no error found", and tests of these sentences in
`tools/paddock-dev/src/runs/` (`machines.rs`, `programs.rs`, `log_tests.rs`) and in `ci_runs/step/looks.rs`. No check finds a new sentence that leaves it out.

## Four shipped files had the name of a test, and no check read them (2026-12-28, roadmap 1835; ER-33)

**What happened.** `ci_setup_windows_tests.rs`, `cmd/ci/setup_windows_tests.rs`, `host_tests.rs` and `merge_check/lost_tests.rs` are code that the
developer tool ships. Ten checks leave out a file named `*_tests.rs`, so they had never read these. After the renames C175 found 15 places at once.

**What we learned.** A rule by name is only as good as what makes the name true. Where a check passes over a file, something else has to say that
the file really is what its name says.

**Enforced by:** C201, which asks how the compiler builds the file, in the whole tree.

## A folder was "clean" because git had been told not to look (2026-12-29, roadmap 1855; ER-33)

**What happened.** Before a worktree is deleted, git is asked whether something is left in it. A person's own settings, a mark on a file
(`assume-unchanged`, `skip-worktree`), a file monitor and a filter that doesn't exist each make git answer "nothing", although a changed file lies
there. An unfinished bisect, a stopped rebase, references of the worktree's own and a whole clone inside were not asked for at all.

**What we learned.**
- An empty answer means "nothing" only when the one who was asked could look. Say in the question which settings may not count, and ask separately
  what git was told to leave out.
- List what is proven harmless. A list of the dangerous things was too short in three reviews in a row.
- Ask the folder itself what is asked of the folders inside it.
- "It is on the server" is what this clone heard last. For a clone that a person made, that is no proof.
- Git's index is also a memory: a list of new files, the marks, the times. A look before a delete takes a new index. For every other look git is told
  not to believe it (`git_env::PLAIN`, with a test for each setting).

**Enforced by:** the table in `tools/paddock-dev/src/safe_remove/cases.rs`, `tests/it/worktree/list_clean.rs`, and `git_env::git`, the one start of
git, with its audit.

## An install of the compiler that was cut off broke every later one (2026-12-29, roadmap 1855; ER-44)

**What happened.** `./dev` ended an install after 15 minutes and then removed what was there. Rustup writes a toolchain straight into its place, so
one that was cut off stays half made, and rustup itself then says "up to date". The removal could have hit an install that somebody else had
just begun, because rustup has no lock.

**What we learned.**
- Don't repair a half-made thing afterwards; let none come into being. Make it beside, check it there, and move it in one step.
- What was not made by us is not removed by us. Where nobody can tell whether it is in use, go around it: ours stands beside, and a warning names the
  one line that repairs theirs.
- A stand-in for rustup that was kinder than rustup had hidden this: it never left anything half made. Measure the real program first.
  It happened twice more in the repair: its compiler ran without a toolchain, and its failed install did not remove the folder, as the real one does.

**Enforced by:** `tests/it/wrapper.rs` (`a_toolchain_comes_to_its_place_only_when_it_is_finished`, `what_is_there_already_is_never_removed`,
`a_half_made_toolchain_is_left_alone_and_gone_around` and their neighbours). The real rustup needs the network, so its proof is no kept test.

## A `--max` that was handed on as a new time counted twice (2026-12-29, roadmap 1855; ER-32)

**What happened.** Fixed times in the waits for the CI server were replaced by the caller's `--max`. Each step then began that time anew: the wait
for a runner, the search for the run, the rerun. The program around it ended after one `--max`, so its own "do not dispatch again" never came out,
and one run that nobody could find kept all other apps waiting.

**What we learned.**
- A maximum is a moment, not a duration. Make it once, where the setting is read, and hand on that moment.
- Before a time is made longer, look at who waits outside it. That one gets some minutes more, so that the inner one can say why it ended.
- Send all first, then look for all together. What can't be found holds up nothing else.
- An answer that got lost doesn't say "not done". Look for the thing by its own mark, and never do it again blindly.

**Enforced by:** `wait::Until`, which only `wait::begin` makes and which can only come sooner; `a_run_that_nobody_finds_blocks_no_other_app` and
`a_dispatch_whose_answer_got_lost_is_not_known_and_never_sent_again`.

## A clock's end was taken for an answer (2026-12-29, roadmap 1855; ER-21, ER-33)

**What happened.** A wait of 0.3 s for the compile server said "nobody is there". On Windows the system needs 2 s for its own "no", so all 900 tries were ended by the
clock and none was an answer; on a busy Linux machine 3 of 2000 tries missed a server that was alive (docs/benchmarks.md). A download was given up after 7 s of pauses, a program file that was
still held open after 1.3 s, and a compiler that was slow to answer was called broken. The start check of a job stopped it when the results service needed more than 8 s: that time stood in curl's
configuration, where C201 did not look.

**What we learned.**
- Ask how long the other side needs for its own "no". A shorter wait never hears one.
- Three answers, not two: yes, no, and not known. Whoever starts, deletes or takes over does it only after a certain "no".
- A server that sends nothing and a server that is slow are two things. Give up the first after five minutes, and wait for the second.
- A certain refusal ("not found", "no right") is not tried again for five minutes.
- A limit hides where a program reads it: in its arguments and in its configuration.
- "It has ended" and "it can't be looked at" are two answers too. Keep a process by its number and its start: Windows gives the number to somebody else a moment later.

**Enforced by:** C201, now also for `connect_timeout` and for curl's and ssh's limits in a text, and `paddock_env::patience`, which holds the one number.

## A window test saw an answer only when the machine was fast (2026-12-31, roadmap 2041; ER-12, ER-21)

**What happened.** Tests of Dyno's windows failed now and then, each time another one. An answer came from another thread; the test ran the window until nothing moved and looked. On
a fast machine the answer was there by then, on a busy one it wasn't. Each test was repaired by itself, and the next one failed a few days later. Tests that say "nothing
happens" were worse: they were green because they looked too early. In the same days a picture test stored the picture of another page: its check looked for
a word that stands in the bar at the left of every page, so it was green on all of them.

**What we learned.**
- A test that forgets to wait has to fail at every run, not at one in a hundred. So the gate stays shut until the test waits or acts.
- "Nothing is on its way" has to be counted at the one place where work for a window begins. Silence for a moment says nothing.
- A question to a person is not on its way: nobody knows when it is answered. It is marked where it is asked.
- A check has to be seen red. Ask the program which page it shows; no word on it proves that.

**Enforced by:** the gate in `paddock_kit::test_support::news` and `paddock_desktop::beside`; Clippy's ban of `advance_clock` in Dyno; `a_thread_without_a_reason_is_found` and
`work_for_a_window_goes_through_the_one_door`; `a_picture_of_another_page_is_refused`.

## A program that was still ending was taken for one that had ended, or still ran (2027-01-02, roadmap 2131; ER-12, ER-21)

**What happened.** Three landings stopped on it, and each was repaired by itself. A test on Windows read a process that had ended as running (run 11747). A test on macOS asked its own
compile server while that one was ending (run 12543). Dyno's stopped agent still had its saved maps open when the next agent wanted them (run 15644; the cause is very likely, not proven).
And one look at a process never got the repair of 11747, because it reads the system's list by itself: `os_probe`, by which Dyno's agent judges the run before it. It said "still running" of
a program that had ended and was only still listed.

**What we learned.**
- "Listed" isn't "running". A program that has ended stays in the list until somebody collects it, and on Windows while anybody holds a handle to it. Ask `paddock_proc::presence`.
- "Stopped" means that everything is closed: the file, the folder, the port. Whoever gets that answer starts the next one at once.
- A search for "stop, and a look right behind it" finds mostly right code, because the call itself waits. So there is no check on that form; a review asks when `stop` comes back.

**Enforced by:** `a_program_that_ended_is_gone_while_the_system_still_lists_it` and `what_runs_without_a_start_time_is_unknown_and_what_ended_has_none` in paddock-startup. Debrief's copy of
`os_probe` follows with its own branch.

## Two tests from the landings' note file (2026-12-22, noted here 2027-01-02, roadmap 2131; ER-12)

- **Run 11498, `after_the_start_a_browser_that_stopped_working_ends_the_wait_as_stalled_on_the_clock` (paddock-chromium).** The test counted the looks, then moved the clock, then let the answer go.
  Between count and move two looks could pass, so the answer came before anybody had looked at the new time. And the program read the time of its question only after it had sent it. Now it
  reads the time first, and the test lets the answer go only when the wait has ended (`43beafeb2b`, `512bde5dd1`). Lesson: a test doesn't hurry past what it waits for; it holds the
  answer back until the end has been seen.
- **Run 11530, `build_settings_a_restarted_process_will_not_take_do_not_stop_it` (paddock-plugin-host).** A plugin had 15 seconds to start, and a busy Windows machine needed more. A start is now
  given up only when the program does nothing (`d8d3ac41f2`). Lesson: the rule for a command, "judge by progress", holds for the start before it too.
- **Run 11552, two tests of `reap` on macOS, stays in the note file:** a grandchild was still listed after 20 seconds, and the cause isn't known. The tests say more now when it happens again
  (`1b9f561f20`).

## Git's "could not remove" after half the folder was gone (2027-01-02, roadmap 2173; ER-21)

- `git worktree remove` deletes first and forgets then. With one file that it can't delete (on Windows an open one) it ends with an error, has taken a part of the folder and its `.git`, and has
  forgotten the worktree. `worktree drop` read the error as "git would not remove it", said that nothing was removed and named a command that could no longer work.
  Now the folder is moved away whole, everything is asked again there, git forgets the worktree, and only then something is deleted (`tools/paddock-dev/src/worktree/away.rs`).
  Also a commit made since the worktree was judged keeps it: without a branch nothing else names it. One kernel lock holds from the first look until git has forgotten, so nobody takes a removal that
  works for one that stopped. And the undoing is tested at each command that does it, not only where it is written.
  Lesson: an error of a command that changes something doesn't say that nothing was changed. Look at what is there, or order the steps so that the question can't arise. The tests let each
  call to git of a removal end badly once, with the real git behind it (`git_played::watch`).
- The other way round, git can end well and have left something out: a folder that it can't look into (`ls-files --others`), a damaged branch (`for-each-ref`), a file whose object is gone
  (`grep`). Only its error output says so. First the callers had to know that and ask in a special way, and the fourth one didn't. Now `Git` itself takes no answer
  with words beside it, whoever asks (`git::left_out`); 1657 starts of git in seven ordinary commands had none. A push also read git's words "not in" as
  "the file is not there", and the file's own name had them: ask git for the list instead.
