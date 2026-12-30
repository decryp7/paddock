# Web tests removed (decision 938 of 2026-12-23)

The apps move to GPUI and the Angular apps are frozen. The browser tests, most Angular unit tests and ESLint are gone.
The last commit that holds them is `fec45d056d`. The tree at that commit is the source of each app's behaviour list
for GPUI, not an ADR text: `git show fec45d056d:<path>`.

**Since roadmap 1706 (30 December 2026) the kept specs of `ui/` and of Debrief are gone too.** Where a table below says "stays" for one of them, read
it at the last commit that holds it, `793879de58`: `git show 793879de58:<path>`. What they checked and where it comes back is in the notes of roadmap 1597.

## Where the pages and their programs are

Roadmap 1706 also deleted the pages themselves, the shared package `ui/` with its gallery, `tsconfig/`, `icons/tools`, `spikes/`, the scripts that only the pages needed and the programs that drew the diagrams.
**The last commit that holds them is `d4a3f7b985`.** A few parts of the pages went earlier in the same work: tests, linting, the
demos, release programs. The commit before all of it is `2844d08895`; take that one to see how an app looked and behaved.

```sh
git show d4a3f7b985:<path>                                   # read one file
git ls-tree -r --name-only d4a3f7b985 apps/dyno/app/src      # what was in a folder
git checkout d4a3f7b985 -- apps/dyno/app/src icons/tools     # bring folders back, into a scratch copy
```

The last command was tried once in a scratch clone (328 files). How the icons were made: [icons/README.md](../../icons/README.md).

## Bring one app's tests back

```sh
git checkout fec45d056d -- apps/<app>/app/e2e apps/<app>/app/playwright.config.ts ui/projects/paddock-e2e ':(glob)apps/<app>/app/src/**/*.spec.ts'
```

Only the `*.spec.ts` files come back from `app/src`, never the sources; a spec may need a change where the app changed since.
`ui/projects/paddock-e2e` is the browser kit the specs import. The packages (`@playwright/test`, ESLint) and the
`package.json` scripts come from the same commit.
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

`git ls-files '*.spec.ts'` lists them. A spec stays when one of these holds:

- it holds a command name or argument the page sends: nothing compares them with what Rust registers. A spec that
  names a command as a literal string does not notice a rename in Rust; it only holds the page to what it sends;
- it reads data Rust writes or reads (wire files, generated fixtures and command tables, case tables, contract files,
  manifests);
- it guards security, privacy or file safety (sanitising, redaction, secrets, permissions, overwrite);
- it alone protects a confirmation or what the user typed.

A renamed command reaches the specs that can see it this way: a Rust test fails until the generated names are
regenerated, and that file is the page's; until roadmap 1706 Debrief's `dialog-contracts.json` ran both halves of the app. The product apps are inactive, so their specs run in the weekly run and
on a release, not on a branch.

The class "a list of what stays, made by hand" missed files twice. This command finds the removed specs that may be of
it; every line it prints is to be read:

```sh
kw='sanit|javascript:|redact|secret|token|path|overwrit|delet|discard|unsaved|encrypt|permission|ask|confirm|revoke|unsafe|refuse'
git diff --no-renames --name-only --diff-filter=D fec45d056d -- '*.spec.ts' ':!*e2e*' | while read -r f; do t=$(git show "fec45d056d:$f"); why=
  printf '%s' "$t" | grep -qE "\.json['\"\`]|/generated/|readFileSync|(\.\./){4}" && why="$why data"
  { printf '%s\n' "$f"; printf '%s' "$t" | grep -E "^[[:space:]]*(it|test|describe)[.(]"; } | grep -qiE "$kw" && why="$why word"
  printf '%s' "$t" | grep -qiE "javascript:|<script|onerror=" && why="$why script"
  printf '%s' "$t" | grep -qE "invoke|mockIPC|Backend|bridge" && printf '%s' "$t" | grep -qE "['\"][a-z]+(_[a-z0-9]+)+['\"]" && why="$why command"
  [ -n "$why" ] && echo "$f:$why"; done
```

On 23 December 2026 it printed 245 files (word 221, data 27, script 3, command 3; a file may have several). Read, and
left removed: the word is a design token, a model's token count, a displayed or drawn path, a window or layout action,
"asks the engine" for a figure or again after a failure, a load or save error shown with Retry, or a part of another
word (task, mask); the data is a fixture's file name or the page's own sources read by a lint; the command or script
hit is in a mock backend's spec. The files that `ask`, `confirm`, `revoke`, `unsafe` and `refuse` added were read by
the parts of their bodies that confirm, refuse, ask consent or must not call, the mock specs aside.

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
| debrief extensions/keybinding-overrides.spec.ts | key recording | stays | page only |
| debrief investigate/playbooks/playbooks.spec.ts | the chosen playbook is edited or deleted | stays | page only |
| debrief layout-plan/layout-plan.spec.ts | layout geometry | stays | page only |
| debrief lenses/lenses.spec.ts | the chosen lens is deleted | stays | page only |
| debrief lifecycle/lifecycle.spec.ts | autosave held while a crash restore is offered | stays | page only |
| debrief live/live-tail-settings.spec.ts | a setting does not overwrite what is being typed | stays | page only |
| debrief markers/markers-manager.spec.ts | the chosen marker rule is deleted | stays | page only |
| debrief markers/runs-editor.spec.ts | the chosen run rule is deleted | stays | page only |
| debrief notes/notes.spec.ts | the chosen note is deleted, only after yes | stays | page only |
| debrief popout/popout-shell.spec.ts | a pop-out window does not autosave over the session | stays | page only |
| debrief popout/popout.service.spec.ts | pop-out window lifecycle | goes (first) | none needed: no data operation |
| debrief profile/history/history.spec.ts | no restore over unsaved edits | stays | page only |
| debrief profile/pipeline-editor.spec.ts | a "not run yet" label | stays | page only |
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
| debrief video/video-format.spec.ts | wording of a removal | stays | page only |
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
| dyno features/power/wake-devices.spec.ts | shows unsaved computers (display) | stays | page only |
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
| ui shell/storage/dialog/src/storage-confirm-dialog.spec.ts | wording and focus of a confirmation | stays | page only |
| ui shell/undo/src/undo.store.spec.ts | undo memory (hint) | stays | page only |
| ui src/lib/layout-plan.spec.ts | layout geometry | stays | page only |
| ui widgets/src/grid.spec.ts | the chosen widget is removed | stays | page only |
| ui widgets/src/widgets.spec.ts | the chosen widget preset is deleted | stays | page only |
| ui workbench/assistant/src/assistant.spec.ts | the chosen conversation is deleted or restored | stays | page only |
| ui workbench/assistant/src/assistant.store.spec.ts | a deleted conversation does not come back | stays | page only |
| ui workbench/dock/src/dock-features.spec.ts | the named layout is saved or deleted | stays | page only |
| ui workbench/dock/src/dock-review2.spec.ts | layouts deleted elsewhere are forgotten | stays | page only |
| ui workbench/dock/src/layout-dialogs.spec.ts | the chosen layout is deleted and undone | stays | page only |

A "goes" row has nothing to lose: it is a mock backend's own behaviour (no shipped rule), or layout, wording or window
behaviour with no data operation. The table was made by hand and missed confirmations the page alone holds (stopping a
process, pruning, removing a runner, a parser, a channel, stored data or a client, replacing a file, approving a
pairing or a plugin's permissions, closing over unsaved edits); those specs are back and `git ls-files` lists them.

## Update specs

Pitwall's `update-banner.spec.ts` and `updates.store.spec.ts` stay: asking before a download is held by the page. Its
`update-text.spec.ts` goes (wording); the schedule rule is tested in
`apps/pitwall/crates/pitwall-core/src/update_state.rs`
(`nothing_is_due_until_the_user_turns_it_on_then_the_first_run_is_immediate`,
`weekly_and_daily_schedules_run_after_their_interval`, `a_failed_attempt_retries_after_an_hour_not_every_tick`) and
`apps/pitwall/crates/pitwall-server/src/updates.rs`. Pitcrew's `updates-page.spec.ts` stays: the confirmation before
"Update all" is held by the page alone.

## For a later step

One entry. What is left of the removed tools and still has a subject or is more than a deletion: the conformance checks
about TypeScript (C45, C48, C71, C98, C138, C154); the planner's and the workflows' browser leg, shard and `webkit`
handling (`e2e`, `e2eShards`); the browser parts of the CI image (`ci-image/Dockerfile`, `verify.sh`; the image is not
rebuilt now); and rule 120, which has no subject
(retired by the decision of 30 December 2026, roadmap 1959). The pictures of the manuals stay; nothing can take them again until
the GPUI kit can.
