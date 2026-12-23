# Web tests removed (decision 938 of 2026-12-23)

The apps move to GPUI and the Angular apps are frozen. The browser tests, most Angular unit tests and ESLint are gone.
The last commit that holds them is `fec45d056d`. The tree at that commit is the source of each app's behaviour list
for GPUI, not an ADR text: `git show fec45d056d:<path>`.

## Bring one app's tests back

```sh
git checkout fec45d056d -- apps/<app>/app/e2e apps/<app>/app/playwright.config.ts apps/<app>/app/src
```

`apps/<app>/app/src` brings the unit specs back (and the sources of that commit: take only the `*.spec.ts` files if the
app changed since). The packages (`@playwright/test`, ESLint) and the `package.json` scripts come from the same commit.
The browser command was tried once in a scratch clone for `apps/dyno` and `ui/e2e` (46 and 48 files).

## Folders

Browser tests, read from the tree at `fec45d056d` (spec files / test titles):

| folder | specs | titles |
|---|---|---|
| apps/debrief/app/e2e | 149 | 584 |
| apps/dyno/app/e2e | 36 | 206 |
| apps/pitcrew/app/e2e | 1 | 19 |
| apps/pitwall/app/e2e | 27 | 119 |
| apps/spotter/app/e2e | 6 | 44 |
| ui/e2e | 44 | 387 |
| ui/projects/paddock-e2e | 34 | 164 |

Also gone: `apps/debrief/app/scripts/screenshots`, `apps/debrief/app/scripts/visual-qa`, `eslint/`, each app's
`eslint.config.js` and `eslint-suppressions.json`, `ui/eslint.config.cjs`, and the `*.spec.ts` files of
`apps/*/app/src` and `ui/projects` that are not listed below.

Kept outside the automatic runs: `apps/debrief/app/e2e-tauri` (the one test that starts the built app with its
sidecars), run by `debrief.yml` for a `debrief-v*` tag or a manual run only.

## Unit specs that stay

- `apps/debrief/app/src/app/ai/ai-backend.spec.ts`: IPC: command names and arguments the UI sends
- `apps/debrief/app/src/app/core/backend.spec.ts`: IPC: command names and arguments the UI sends
- `apps/debrief/app/src/app/core/files-backend.spec.ts`: IPC: command names and arguments the UI sends
- `apps/debrief/app/src/app/core/skew-backend.spec.ts`: IPC: command names and arguments the UI sends
- `apps/debrief/app/src/app/core/tools-backend.spec.ts`: IPC: command names and arguments the UI sends
- `apps/debrief/app/src/app/dialog-windows/dialog-commands-boot.spec.ts`: IPC: the commands a dialog sends are the declared ones
- `apps/debrief/app/src/app/dialog-windows/dialog-contracts.spec.ts`: IPC: the contract file Rust reads matches the registry
- `apps/debrief/app/src/app/dumps/dumps-backend.spec.ts`: IPC: command names and arguments the UI sends
- `apps/debrief/app/src/app/investigate/investigate-backend.spec.ts`: IPC: command names and arguments the UI sends
- `apps/debrief/app/src/app/popout/popout-backend.spec.ts`: IPC: command names and arguments the UI sends
- `apps/debrief/app/src/app/profiling/profiling-backend.spec.ts`: IPC: command names and arguments the UI sends
- `apps/debrief/app/src/app/timeline/runs-backend.spec.ts`: IPC: command names and arguments the UI sends
- `apps/debrief/app/src/app/updates/updates.spec.ts`: update
- `apps/debrief/app/src/app/video/video-backend.spec.ts`: IPC: command names and arguments the UI sends
- `apps/debrief/app/src/app/windowing/windowing-backend.spec.ts`: IPC: command names and arguments the UI sends
- `apps/dyno/app/src/app/core/tauri-backend.spec.ts`: IPC: command names and arguments the UI sends
- `apps/dyno/app/src/app/features/settings/settings-dialog-commands.spec.ts`: IPC: the commands a dialog sends are the declared ones
- `apps/dyno/app/src/app/shell/contributions.spec.ts`: IPC: the manifest Rust reads matches the registry
- `apps/pitcrew/app/src/app/core/tauri-backend.spec.ts`: IPC: command names and arguments the UI sends
- `apps/pitcrew/app/src/app/features/updates/updates-page.spec.ts`: update
- `apps/pitwall/app/src/app/core/tauri-backend.spec.ts`: IPC: command names and arguments the UI sends
- `apps/pitwall/app/src/app/features/playground/chat-backend.spec.ts`: IPC: command names and arguments the UI sends
- `apps/pitwall/app/src/app/shell/contributions.spec.ts`: IPC: the manifest Rust reads matches the registry
- `apps/spotter/app/src/app/core/tauri-backend.spec.ts`: IPC: command names and arguments the UI sends
- `ui/projects/paddock-ui/ipc/testing/src/counting-backend.spec.ts`: IPC: command names and arguments the UI sends
- `ui/projects/paddock-ui/shell/jobs/src/jobs-backend.spec.ts`: IPC: command names and arguments the UI sends
- `ui/projects/paddock-ui/shell/notify/src/cause-codes.spec.ts`: wire: every Rust health cause code has UI words
- `ui/projects/paddock-ui/shell/settings/src/settings-backend.spec.ts`: IPC: command names and arguments the UI sends
- `ui/projects/paddock-ui/shell/src/dialog-commands.spec.ts`: IPC: the commands a dialog sends are the declared ones
- `ui/projects/paddock-ui/shell/src/manifest.spec.ts`: IPC: the manifest Rust reads matches the registry
- `ui/projects/paddock-ui/shell/startup/src/backend.spec.ts`: IPC: command names and arguments the UI sends
- `ui/projects/paddock-ui/shell/testing/src/reference-apps.spec.ts`: IPC: the manifest Rust reads matches the registry
- `ui/projects/paddock-ui/shell/testing/src/reference-dialogs.spec.ts`: IPC: the commands a dialog sends are the declared ones
- `ui/projects/paddock-ui/workbench/assistant/src/backend.spec.ts`: IPC: command names and arguments the UI sends
- `ui/projects/paddock-ui/workbench/testing/src/reference-dialogs.spec.ts`: IPC: the commands a dialog sends are the declared ones
- `ui/projects/workbench-demo/src/app/demo.contributions.spec.ts`: the one spec `scripts/new-app.mjs` copies into a new app
- `ui/test/tokens/`: token and contrast tests (node only)

A spec that names a command as a literal string does not notice a rename in Rust; it only holds the page to what it
sends. Only the specs that read a file Rust writes or reads (dialog contracts, `paddock-manifest.json`, cause codes)
notice a Rust change. A Rust-only change does not run any of them today.

## Specs matched as data safety

"first": goes, and is read first for the GPUI behaviour list. "page only": no Rust test was found that protects it.

| spec | what it guards | result | Rust test |
|---|---|---|---|
| debrief ai/chat/chat-panel.spec.ts | delete or export the chosen chat | stays | page only |
| debrief ai/chat/chat.store.spec.ts | which chat is open after a delete | stays | page only |
| debrief core/mock/mock-import.spec.ts | mock backend only: overwrite refusal of the mock | goes (first) | none needed: no shipped rule |
| debrief diagnostics/report-problem.spec.ts | a declined overwrite writes nothing | stays | page only |
| debrief diagnostics/view.spec.ts | the selected reports are the ones deleted | stays | page only |
| debrief dock/dock-features.spec.ts | closing a popped-out panel (window only) | goes (first) | none needed: no data operation |
| debrief dock/dock-ui.spec.ts | the chosen saved perspective is renamed or deleted | stays | page only |
| debrief dock/dock.spec.ts | Delete key closes a tab (layout) | goes (first) | none needed: no data operation |
| debrief extensions/keybinding-overrides.spec.ts | key recording | goes (first) | none needed: no data operation |
| debrief investigate/playbooks/playbooks.spec.ts | the chosen playbook is edited or deleted | stays | page only |
| debrief layout-plan/layout-plan.spec.ts | layout geometry | goes (first) | none needed: no data operation |
| debrief lenses/lenses.spec.ts | the chosen lens is deleted | stays | page only |
| debrief lifecycle/lifecycle.spec.ts | autosave held while a crash restore is offered | stays | page only |
| debrief live/live-tail-settings.spec.ts | a setting does not overwrite what is being typed | stays | page only |
| debrief markers/markers-manager.spec.ts | the chosen marker rule is deleted | stays | page only |
| debrief markers/runs-editor.spec.ts | the chosen run rule is deleted | stays | page only |
| debrief notes/notes.spec.ts | the chosen note is deleted, only after yes | stays | page only |
| debrief popout/popout-shell.spec.ts | a pop-out window does not autosave over the session | stays | page only |
| debrief popout/popout.service.spec.ts | pop-out window lifecycle | goes (first) | none needed: no data operation |
| debrief profile/history/history.spec.ts | no restore over unsaved edits | stays | page only |
| debrief profile/pipeline-editor.spec.ts | a "not run yet" label | goes (first) | none needed: no data operation |
| debrief projects/projects.spec.ts | the unsaved flag the close question reads | stays | page only |
| debrief schedules/schedules.spec.ts | an invalid schedule draft is kept, not saved | stays | page only |
| debrief settings/engine-settings.store.spec.ts | settings drafts until applied | stays | page only |
| debrief share/redacted-copy/redacted-copy.spec.ts | second write needs overwrite | stays | page only |
| debrief shell/menu/recent-opener.spec.ts | open a recent project only after the unsaved question | stays | page only |
| debrief shell/shell.spec.ts | shows the unsaved dot | goes (first) | none needed: no data operation |
| debrief tools/perfmon/perfmon.spec.ts | the chosen collector run is deleted | stays | page only |
| debrief tools/provide-tools.spec.ts | autosave is started | stays | page only |
| debrief undo/integration.spec.ts | profile draft kept when the profile cannot be read | stays | page only |
| debrief video/mock/mock-video-backend.spec.ts | mock backend only | goes (first) | none needed: no shipped rule |
| debrief video/video-format.spec.ts | wording of a removal | goes (first) | none needed: no data operation |
| debrief video/video-settings.spec.ts | the chosen video build is deleted or rolled back | stays | page only |
| debrief video/video-view.spec.ts | an unsaved note is kept | stays | page only |
| debrief video/video.store.spec.ts | the chosen ffmpeg build is deleted | stays | page only |
| debrief windowing/window-title.spec.ts | window title mark | goes (first) | none needed: no data operation |
| debrief windowing/windowing.service.spec.ts | quit only after the unsaved question | stays | page only |
| dyno core/mock-backend.spec.ts | mock backend only | goes (first) | none needed: no shipped rule |
| dyno core/mock/widgets.spec.ts | mock backend only | goes (first) | none needed: no shipped rule |
| dyno features/alarms/alarms-page.spec.ts | the named alert rule is deleted, only after yes | stays | page only |
| dyno features/extras/extras-page.spec.ts | settings draft discard | stays | page only |
| dyno features/map/map-page.spec.ts | licence credit line (matched by name, not data safety) | stays | page only |
| dyno features/power/wake-devices.spec.ts | shows unsaved computers (display) | goes (first) | none needed: no data operation |
| dyno features/settings/settings-page.spec.ts | a stale save keeps the draft | stays | page only |
| dyno features/settings/widget-choosers.spec.ts | a second edit does not undo the first | stays | page only |
| dyno state/bench.store.spec.ts | the chosen bench run is deleted | stays | page only |
| dyno state/counters.store.spec.ts | the chosen counter set is replaced or deleted | stays | page only |
| dyno state/extras.store.spec.ts | a slower answer does not overwrite a newer one | stays | page only |
| dyno state/rebase-draft.spec.ts | draft rebase on a reloaded copy | stays | page only |
| pitcrew features/runners/runner-config.store.spec.ts | raw runner edits kept until saved or discarded | stays | page only |
| pitcrew features/settings/channels/channels.spec.ts | the chosen channel and its secret are deleted | stays | page only |
| pitcrew features/storage/engine.store.spec.ts | nothing is pruned unless the selection was previewed | stays | page only |
| pitcrew shared/policy/policy-editors.spec.ts | policy draft discard | stays | page only |
| pitcrew shared/policy/process-policy-editors.spec.ts | policy draft save or discard | stays | page only |
| pitwall core/mock-backend.spec.ts | mock backend only | goes (first) | none needed: no shipped rule |
| pitwall features/apps-page.spec.ts | the chosen app is deleted, only after yes | stays | page only |
| pitwall features/apps.store.spec.ts | the chosen key is revoked | stays | page only |
| pitwall features/models/models-page.spec.ts | the chosen model is deleted | stays | page only |
| pitwall features/models/models.store.spec.ts | the chosen models are deleted, failures named | stays | page only |
| pitwall features/models/presets-tab.spec.ts | the chosen preset is deleted, only after yes | stays | page only |
| pitwall features/models/presets.store.spec.ts | the chosen preset is deleted; a failed save keeps the editor | stays | page only |
| pitwall features/settings/settings-page.spec.ts | unsent settings edits are not lost | stays | page only |
| pitwall features/settings/settings.store.spec.ts | settings edit journal | stays | page only |
| pitwall features/tray/tray-widgets.store.spec.ts | an older answer does not overwrite a push | stays | page only |
| spotter core/mock-backend.spec.ts | mock backend only | goes (first) | none needed: no shipped rule |
| spotter features/context-menus.spec.ts | the named watch is deleted, only after yes | stays | page only |
| spotter features/editor/editor.store.spec.ts | the editor draft | stays | page only |
| spotter features/watch-detail/watch-detail-page.spec.ts | the open watch is deleted, only after yes | stays | page only |
| ui schedule/src/schedule-editor.spec.ts | Escape key in a time field | goes (first) | none needed: no data operation |
| ui shell/channels/page/src/channels-page.spec.ts | the channel draft survives a refusal | stays | page only |
| ui shell/channels/src/channels.spec.ts | the chosen channel secret is removed | stays | page only |
| ui shell/menu/src/keys.spec.ts | key recording | goes (first) | none needed: no data operation |
| ui shell/notify/src/components.spec.ts | the selected messages are deleted | stays | page only |
| ui shell/notify/src/stores.spec.ts | the selected messages are deleted | stays | page only |
| ui shell/settings/src/settings.store.spec.ts | settings drafts across changes | stays | page only |
| ui shell/settings/window/src/settings-close.spec.ts | closing with unsaved settings asks first | stays | page only |
| ui shell/settings/window/src/settings-ui.spec.ts | closing with unsaved settings asks first | stays | page only |
| ui shell/storage/dialog/src/storage-confirm-dialog.spec.ts | wording and focus of a confirmation | goes (first) | none needed: no data operation |
| ui shell/undo/src/undo.store.spec.ts | undo memory (hint) | goes (first) | none needed: no data operation |
| ui src/lib/layout-plan.spec.ts | layout geometry | goes (first) | none needed: no data operation |
| ui widgets/src/grid.spec.ts | the chosen widget is removed | stays | page only |
| ui widgets/src/widgets.spec.ts | the chosen widget preset is deleted | stays | page only |
| ui workbench/assistant/src/assistant.spec.ts | the chosen conversation is deleted or restored | stays | page only |
| ui workbench/assistant/src/assistant.store.spec.ts | a deleted conversation does not come back | stays | page only |
| ui workbench/dock/src/dock-features.spec.ts | the named layout is saved or deleted | stays | page only |
| ui workbench/dock/src/dock-review2.spec.ts | layouts deleted elsewhere are forgotten | stays | page only |
| ui workbench/dock/src/layout-dialogs.spec.ts | the chosen layout is deleted and undone | stays | page only |

## Update specs

Pitwall's three update specs go: the rule is tested in `apps/pitwall/crates/pitwall-core/src/update_state.rs` and
`apps/pitwall/crates/pitwall-server/src/updates.rs`. Debrief's `updates.spec.ts` stays because it holds the command
names (its rule has `apps/debrief/app/src-tauri/src/updater/tests.rs`). Pitcrew's `updates-page.spec.ts` stays: the
confirmation before "Update all" is held by the page alone.

## For a later step

- Conformance checks about TypeScript that still have a subject and stay for now: C45 and C48 (dialog windows), C71 (test
  timing), C98 (read retry opt-outs), C138 (scrollers), C154 (specs wait on a condition). C137, C139, C156 (browser tests)
  and C140 (opt-outs of an ESLint rule) are retired.
- Code with no user left: the planner's and the app workflows' browser leg and shard handling (`e2e`, `e2eShards`,
  `webkit`), the `eslint-files` light command, the browser parts of the CI image (`ci-image/Dockerfile`, `verify.sh`),
  test helpers under `ui/` and `apps/*/app/src` that only removed specs imported.
- The pictures of the manuals stay; nothing can take them again until the GPUI kit can.
