# The web part and Tauri are gone (2026-12-30): what the older family ADRs still speak of

This list says which parts of older records have lost their subject. It changes no decision; where a row and a record disagree, the record holds.

- Status: Proposed, as a list. That the web part and Tauri go is the user's decision of 24 December 2026 (roadmap 1706); on 30 December 2026 the user put the
  GPUI kit and Dyno right after it.
- Belongs to: the records in the table. No sentence of them is changed.
- Enforcing checks: none, because it only describes. What each removed check read and what follows it stands under `[[retired]]` in `docs/gates.toml`.
- Evidence head (ADR 0091), read 2026-12-30: `origin/main` = `83564d5af6`, and the branch that removes the web part. No claim here is about released code.

## How to read an older record

"The kit" is the GPUI kit (roadmap 1928). It is not on main yet, so what stands under "What stays" for it is what the record asks of it, not something that holds today. An app's own records
(`apps/<app>/docs/adr`) are not in this table; each app's move to GPUI goes through its own.

| Record | Has lost its subject | What stays, or comes back |
|---|---|---|
| [0002](../0002-declarative-views.md) | – | the pages of a plugin stay data; the GPUI kit draws them (already in the record since 28 December 2026) |
| [0004](../0004-paddock-pitwall-client.md) | the shared Angular component for the state of the AI | `paddock-pitwall` and "Pitwall is optional" |
| [0006](../0006-rollout-versioning-consumption.md) | the npm package as a carrier of shared code | see [the crates are released without npm](0012-the-crates-are-released-without-npm-2026-12-30.md) |
| [0008](../0008-long-operations.md) | the component `pd-job`, the Tauri adapter of `paddock-jobs` | phases, progress, cancel, nothing slow on the thread that draws; the kit draws jobs |
| [0009](../0009-dialogs-kinds-and-declared-contracts.md) | `DialogService` and `defineDialog` in the web package | dialogs are windows of declared kinds; the contracts in `paddock-dialogs` |
| [0010](../0010-notifications-and-service-health.md) | the notification parts of the web package | cause keys and the model of a service's health in `paddock-health`; the kit draws them |
| [0011](../0011-layout-by-declared-constraints.md) | `planLayout` in TypeScript and its page test | a layout by declared limits, one pure function; the kit brings it |
| [0012](../0012-paddock-app-shell.md) | the Angular shell, the Tauri plugin of `paddock-shell` with its commands and rights, sections 3 to 7 as far as they name them | one shell for every app: the kit; section 8 see [the crates are released without npm](0012-the-crates-are-released-without-npm-2026-12-30.md) |
| [0013](../0013-paddock-workbench.md) | the Angular workbench, its plugin | one workbench for all apps, its layout rules in `paddock-workbench`; the kit's dock |
| [0014](../0014-monorepo-under-paddock.md) | the `ui/` folder and npm in the layout, Tauri's part in the plan, the demos, the updater's page part | one repository, one Cargo workspace per app, tags per app |
| [0015](../0015-assistant-memory.md) | the memory's parts in the web package | the decision; memory is per app and off until the user turns it on |
| [0016](../0016-dialog-window-sizing-contract.md) | the size measured in a page, the footer's Angular part, tests in a browser and through WebDriver | a dialog fits its content; sizes and limits in `paddock-dialogs`; the kit measures |
| [0017](../0017-viewport-and-selection-survive-refreshes.md) | `rowKey`, `KeySelection` and `ViewportAnchor` in TypeScript, tests in a browser | the place and the selection survive new data; the kit's lists and tables |
| [0018](../0018-bounded-loading-everywhere.md) | virtual lists in TypeScript, tests in a browser, the check over Tauri commands | limits or pages on every query; the kit's long lists |
| [0019](../0019-limits-explain-themselves.md) | `LimitNotice` in the web package | one typed error with the value and the way to Settings; the kit shows it |
| [0022](../0022-rust-developer-and-ci-tool.md) | what stays in TypeScript (browser tests, ESLint) and the rows of the inventory on web scripts | all tooling in Rust |
| [0024](../0024-background-work-contract.md) | the clocks of a page | background work through `paddock-proc`, the other checks |
| [0025](../0025-ci-job-isolation.md) | the Angular cache, the test browser and the ports of WebKit | each CI job has its own folders |
| [0026](../0026-shared-dialog-api.md) | contracts written out as TypeScript, the page's `invoke`, sections 4 and 6 as far as they describe a page | contracts live in Rust; one confirm; dialogs through one function: the kit's `windows` |
| [0027](../0027-table-layers-and-sticky-headers.md) | the whole table (`pd-table`, Angular Material) and check C43 | nothing paints over a table's header: the kit's table has to keep this |
| [0028](../0028-about-and-deps-crates.md) | About as a Tauri feature and page; neither crate was ever built | one inventory of dependencies for the notices |
| [0029](../0029-the-shell-owns-the-start.md) | the start through Tauri's builder and its set-up, the tests on Tauri's stand-in, check C50 | one owner of the start: `paddock_desktop::app::run`; every app sets up its log first (decision 5); each app tests its start (roadmap 1928) |
| [0032](../0032-windows-binaries-link-the-c-runtime-statically.md) | Tauri's `staticVCRuntime`, the check of the finished installers (`windows-crt-imports.mjs`) | `+crt-static` for every Windows program in `.cargo/config.toml`; the check of the finished program comes back with the bundler (roadmap 1597) |
| [0035](../0035-widget-layouts-are-shared.md) | the widgets' parts in the web package, their generated TypeScript | layouts in `paddock-widgets`; the kit's board |
| [0036](../0036-logging-for-root-cause.md) | the lines a page wrote, the log at a Tauri command | one log per process, typed events, the cause chain |
| [0037](../0037-app-composition-contract.md) | the whole contract as written: `compose` over Tauri, commands with their state, page calls checked against a contract, check C50 | what a part needs is known when the app is put together. In Rust without a page the compiler sees most of it; the kit's design names the rest |
| [0038](../0038-ci-parity-before-push.md) | the browser and Angular rows of the push check | the rows for Rust |
| [0039](../0039-release-gates-inspect-the-artifacts.md) | the checks of finished installers | see [no app releases until its GPUI version](web-release-path-removed-2026-12-30.md) |
| [0041](../0041-deterministic-timing-in-tests.md) | the test kits for Vitest and Playwright | no waiting on real time in tests; the clocks of `paddock-testkit` |
| [0043](../0043-dialogs-size-to-content.md) | measuring a page and turning its size into that of a window, tests through WebDriver | a dialog is as large as its content, on every display; the size rules in `paddock-dialogs` |
| [0044](../0044-widget-grid-free-size-and-arrangement.md) | the widget grid's parts in the web package | the grid's rules in `paddock-widgets`; the kit's board |
| [0051](../0051-paddock-tools-external-tool-manager.md) | the Tauri adapter and `pd-tool-card`; not built before | one manager for outside tools |
| [0052](../0052-wired-features-visible-outcomes-real-layout.md) | check C85, tests of the layout in a browser (C86 to C88 were never built) | a feature counts when it works against the real engine and the user sees how it ended |
| [0053](../0053-per-machine-windows-installs.md) | check C91, Tauri's NSIS settings and updater | installs for all users; the parts in `paddock-setup`; the bundler uses them itself |
| [0057](../0057-no-blocking-keychain-on-macos.md) | what C99 reads of a page (`.ts` files, Tauri's rights): the check still looks and finds none | no blocking call to the keychain; C99 over the Rust code |
| [0058](../0058-failed-reads-retry.md) | the stores of the web package (`withRequestStatus`) and check C98 | a failed read is tried again unless it says why not; the kit's data parts have to keep this |
| [0059](../0059-installer-glue-as-declarations.md) | Tauri's configuration as the source of the installed names, C91's part | installer steps as data in `per-machine.json` |
| [0060](../0060-every-check-runs-somewhere.md) | its rows for removed checks | every check runs somewhere (`docs/gates.toml`) |
| [0061](../0061-jobs-carry-the-instance-that-runs-them.md) | the page's store of jobs, the TypeScript side of the job id | a job carries the instance that runs it |
| [0062](../0062-no-release-depends-on-a-live-download.md) | the inventory of Tauri's own downloads (AppImage, NSIS), of Playwright and tauri-driver | no release depends on a live download; the bundler starts from this list |
| [0071](../0071-ready-or-exit-never-a-fixed-start-budget.md) | the page's handshake and the shared waits in `paddock-e2e` | ready or exit, never a fixed time for a start |
| [0073](../0073-no-test-doubles-in-a-shipped-build.md) | the mock backends of the pages, Tauri's configuration as the list of what ships | no stand-in for tests in a shipped build; the scan `./dev check test-features` (C170) runs and blocks |
| [0076](../0076-owned-background-work.md) | the rows for Tauri's own tasks | every piece of background work has an owner |
| [0077](../0077-tests-never-reach-system-services.md) | the login item of Tauri's plugin, the settings of the browser tests | tests never reach a service of the system |
| [0078](../0078-one-shared-test-scratch.md) | the helper for TypeScript | one place for the scratch folders of tests |
| [0080](../0080-ci-at-the-speed-of-the-critical-path.md) | the browser and WebKit jobs, D13 | CI at the speed of its slowest needed job; see [no app releases until its GPUI version](web-release-path-removed-2026-12-30.md) |
| [0082](../0082-tests-wait-on-events-not-tick-windows.md) | section 3, `settle` for Angular | tests wait for an event |
| [0085](../0085-release-builds-never-consume-caches-branch-runs-can-write.md) | the parts on Angular's and Tauri's caches | a release build uses nothing that a branch run could have written; a tag still gets a new npm folder (rule 78 (b)); see [no app releases until its GPUI version](web-release-path-removed-2026-12-30.md) |
| [0089](../0089-a-measurement-that-did-not-happen-can-never-pass.md) | the rows for Playwright and Vitest | a measurement that did not happen never passes |
| [0105](../0105-scrollers-our-code-positions-make-no-scroll-moves-of-their-own.md) | the whole decision (`PdOwnedScroll`, check C138) | a list whose place our code sets has one owner of it: the kit's lists |
| [0108](../0108-bulk-apis-one-call-for-many-items.md) | the counters for calls of a page, the TypeScript twin of the bulk answer | one call for many items, in every interface |
| [0109](../0109-os-portability.md) | the rows for WebKit and the browser containers | one portable layer |
| [0110](../0110-adapters-to-config-another-program-owns-preserve-what-they-do-not-model.md) | the shared editor in the web package | state that another program owns is kept; the editor needs a GPUI part |
| [0111](../0111-no-writable-folder-is-shared-between-concurrent-ci-lanes.md) | the Angular cache | no writable folder is shared between jobs that run together; for the npm cache decision 4 holds |
| [0113](../0113-a-run-declares-its-scope-as-data-and-one-reader-decides-complete.md) | the WebKit part of a complete run | a run says what it covers |
| [0115](../0115-every-cache-step-reports-what-it-restored-and-saved-from-its-own-outputs.md) | the Angular cache's report | every cache step reports what it did |
| [0116](../0116-a-test-target-whose-inputs-did-not-change-reuses-its-pass.md) | the browser targets | a target whose input did not change reuses its pass |
| [0117](../0117-the-repository-graph-is-the-one-model-and-every-plan-is-a-query.md) | the edges of Tauri, tsconfig and Angular and the browser targets: the code is there and finds nothing to read | the graph of the repository is the one model |
| [0118](../0118-one-record-per-ci-job-written-by-one-wrapper-and-read-by-one-accessor.md) | the readers for Playwright and Vitest stay only for old runs | one record per CI job |
| [0120](../0120-one-browser-pool-per-mac-and-the-ci-runner-leaves-the-users-session.md) | the pool of browsers and Tauri's DMG through Finder | CI leaves the user's desktop alone |
| [0123](../0123-the-ci-job-model-lives-in-one-pure-crate-and-every-reader-asks-it.md) | the npm part of the publisher | see [the crates are released without npm](0012-the-crates-are-released-without-npm-2026-12-30.md) |
| [0131](../0131-hangs-are-found-by-progress-no-wall-clock-decides-a-result.md) | waits in Playwright, the helper for Tauri's listeners | a hang is found by missing progress |
| [0134](../0134-worktree-ready.md) | `./dev deps ui` and `ui/dist` among what a worktree needs | one list of what a worktree lacks (`docs/prerequisites.toml`); a check prepares nothing |

Only the examples, paths or evidence of these records name the web part; their decisions stand unchanged:
[0001](../0001-plugin-platform-crates.md), [0007](../0007-mcp-servers-across-the-family.md), [0020](../0020-shared-executor.md),
[0021](../0021-portable-tests.md), [0023](../0023-tests-never-free-a-port-they-probe.md),
[0031](../0031-patience-not-wall-clocks.md), [0034](../0034-one-implementation-per-mechanism.md),
[0049](../0049-small-merges-behind-switches-and-wire-notes.md), [0050](../0050-per-crate-coverage-gate.md),
[0056](../0056-service-repair-one-declared-state-machine.md), [0072](../0072-every-connection-end-says-why-in-order.md),
[0081](../0081-process-liveness-is-three-valued.md), [0088](../0088-ratchets-fail-on-stale-entries.md),
[0092](../0092-trust-bearing-files-are-created-owner-only-through-one-shared-type.md), [0103](../0103-tests-bound-each-step-on-progress-and-reap-every-process-they-start.md),
[0112](../0112-job-owns-its-processes.md),
[0135](../0135-guard-order.md), [0136](../0136-owned-records.md),
[0137](../0137-test-scratch-root.md).

Records that are withdrawn, retired, deferred or superseded are not listed.

## How the list was made

A script read every record in `docs/adr` for the names of the web part (Angular, Tauri, the npm package, `pd-...`, Playwright, WebKit) and of the 18 removed checks. Each record it found stands
above, with a row or in the list of examples. What a row says was written by hand.
