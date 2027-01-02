# Paddock: rules for coding agents and contributors

The Paddock app family in one repository (ADR [0014](docs/adr/0014-monorepo-under-paddock.md)): the shared Rust crates
(`crates/`), the conformance checks, the family docs (`docs/`) and the apps under `apps/<app>/`. See README.md.

Read this file and the nearest `apps/<app>/AGENTS.md` (an app's own part: its architecture, where its logic lives, its
own checks). Where they disagree, the rules win, then this file, then the app's.

## Paddock rules (binding)

The family's binding rules are [docs/rules.md](docs/rules.md), the one source (ADR 0014 §9: included here by link, not
copied). Read them before any change; their reasons are in [docs/lessons.md](docs/lessons.md).
The design principles are PRINCIPLES.md of the engineering playbook.

## Layout

```
crates/          shared Rust crates, one Cargo workspace (crates/Cargo.toml); paddock-slots, paddock-repo-files and
                 paddock-repo-graph are the libraries under tools/paddock-dev
kit/             the GPUI kit: a Cargo workspace of its own (paddock-kit, paddock-desktop, the sample program); its CI job is `kit`
apps/<app>/      one app each (debrief, dyno, pacenotes, pitcrew, pitwall, sighter, spotter), its tree
                 unchanged below its folder, its own Cargo workspace and Cargo.lock, and paddock.ci.json (its CI contract)
conformance/ lint/ icons/ templates/            shared checks, presets, the icon pipeline, templates of repository files
docs/            family docs: rules, lessons, ADRs, plans, research; an app's docs stay in apps/<app>/docs
tools/paddock-dev  the Rust developer and CI tool (ADR 0022: its own Cargo workspace and lockfile; run it with `./dev`, which
                 builds or fetches the binary its inputs name)
scripts/         family scripts
.gitea/          ci.yml (the plan job and the per-project jobs), nightly.yml, each app's <app>.yml, the shared actions
package.json     the one npm workspace and package-lock.json (conformance)
```

## Working in the monorepo

- **Worktrees (rule 2).** Every agent works in its own worktree of `paddock`; make it with
  `./dev worktree add`: a full checkout (`--profile gates`, the default), because conformance, `./dev plan` and
  `./dev gates check` and `./dev plan` read most folders, and a sparse cone makes them stop with an `::error::` line naming the
  missing folders (measurements: [benchmarks](docs/benchmarks.md#2026-11-12-full-against-sparse-worktree-checkout-fixworktree-gates-profile));
  `--sparse` is only for a `--detach` review copy, and `-b <branch>` attaches to a branch that already exists.
  `add` also prints a WARNING (never a refusal) naming another locked worktree, its owner and the shared files when it changes files the new base
  carries or its branch has the same topic (`tools/paddock-dev/src/worktree/overlap.rs`).
  Never work in the main checkout; never `git stash`.
- **One roadmap (decisions 909, 910 and 913 of 2026-12-22): `./dev roadmap`.** Decisions, work and todos are entries of one type in one folder
  (`git config devkit.roadmap <folder>`, else `roadmap/` in the main checkout; without either, nothing here applies). `./dev worktree add <name>
  [--entry <number>] [--urgent "<reason>"]` starts the entry and is refused, before anything is made, while every place in building is taken (`limits` in the folder's `settings.toml`; rule 121 says what may stand side by side);
  a branch `measure/<name>` never lands, so it takes no place and has no entry (decision 1827 of 2026-12-27);
  `./dev worktree drop` of a pushed branch hands it back for review; `./dev roadmap cleared <number> --head <commit> --review <file>` records the
  one commit a review cleared, and `./dev land <branch>` lands at that commit and closes the entry; a decision stays open under "judge" until a person closes it. What
  brings an entry on from every state is one table (`crates/devkit-roadmap/src/ways.rs`), and `./dev roadmap show <number>` prints its row. The
  files and their fields: [crates/devkit-roadmap/FORMAT.md](crates/devkit-roadmap/FORMAT.md); a hand edit is checked and committed by the
  next command. **Before you ask the user something:** `./dev roadmap ask "<question>"` searches the entries, the decision records and the notes
  first and prints what is written already; when an entry is among it, or a place could not be read, it writes the question only with `--new "<why that does not answer it>"`;
  `./dev roadmap answered <number> --by <decision>` closes it. `./dev roadmap find <words>` is the same search; `./dev roadmap show --adr <number>`
  names the entries, texts and unmerged branches of a decision record. The page and `./dev roadmap check` warn of a branch without an entry, an end
  date in a file or an entry, an entry that does not move and an accepted record without an entry; a warning stops nothing, and its text holds the
  command that settles it (the days, words and folders are in the folder's `settings.toml`). `./dev roadmap --board` writes the entries as cards into
  one HTML file and prints where it is, with a search, links and how long landed work took; the file is a picture of that moment, only for reading
  (`--tag <tag>` shows a part).
- **What stands still: `./dev next` (roadmap 1880).** It names cleared work that nobody lands, a red nightly or a red Windows run after a landing (roadmap 2144) without a fix and a free building place, each with its next step.
  It also says when the CI server starts no waiting job (roadmap 2039). Only the user repairs or restarts that server; a run that was left over is ended with `./dev ci cancel <run> --force`.
  Red runs, stopped landings, branches that changed after their review and begun work are named when the entry shows no sign of work: a command or a change in its checkout, a CI run or a landing of it.
  Without one for 15 minutes the entry stands under MAY STAND STILL, for 30 minutes, 60 in review (`git config devkit.silence 45m`), among what stands still. It changes nothing in the roadmap, on the server or in a branch. What is under NOT KNOWN is not an answer; `./dev next --why` says more. The judgement is `crates/devkit-next`.
- **When the devkit wakes you (roadmap 1880): run `./dev next`.** The message begins with "From the devkit: a program, not the user." Give each finding its next step inside
  the rules that always hold, or say why it has to wait. Then look at what no program sees: idle helpers, a part without a reviewer, a red run without somebody on it, the next plan.
  A wake-up is no approval: no release, no delete, no switch, no answer in the user's name; a question that is open stays open. If nothing is to do, end in one line. When you begin
  coordinating work, run `./dev next --here`, so that your session is the one that is watched. Keep one half-hourly prompt of your own that runs `./dev next`:
  after a turn that ended with an error nothing starts the watcher. It and a check-in can both wake you within one half hour; that is meant so. The user switches the watcher on and off in a terminal of their own, never an agent:
  [docs/dev-setup.md](docs/dev-setup.md#the-watcher-that-wakes-a-session).
- **Command rules for agents: one file, one program (1554).** [.agent-commands.toml](.agent-commands.toml) says which commands an agent must not run, and what to do instead. The rules hold
  from the copy in the common git folder, taken from `origin/main`; a change on a branch changes nothing until it has landed. `run rules status` shows what holds and what nobody sees. A new
  rule is one entry there with rows in `tools/paddock-dev/tests/fixtures/command-rules/samples.tsv`; code only when words are not enough (`crates/paddock-run/src/rules`). A refusal names
  its way out: take that, never a way around it.
- **A worktree is made ready from one register (user decision 263, 2026-12-04; ADR 0134).** [docs/prerequisites.toml](docs/prerequisites.toml)
  declares what a fresh worktree lacks (`node_modules`, the sccache wrapper, libduckdb, the Debrief test binaries, cargo-about): what each
  provides, how to tell it is there, its setup command and its lock and owner. `./dev worktree add` makes the eager ones (`node-modules`, `sccache-config`),
  the push check makes those and what the generators its change makes due `need` before its rows, and
  `./dev worktree ready [--needs <id>,...]` makes any of them by hand, once each under one lock of the worktree. A generator's `needs` names the
  ids; its NOT MEASURED line says `./dev worktree ready --needs <ids>`. **A check never prepares anything (ER-14):** no install, download or build runs
  inside `gen check` or a push row. npm goes through `./dev deps install`, never a bare `npm ci`; a machine tool
  (cargo-about) is checked and named, never installed. A new prerequisite is one entry there, not a `setup` string in a check.
  **The entry prepares, before its rows (user decision 356):** `./dev check --pre-push` makes the eager prerequisites and
  the `needs` of the generators its change makes due ready through the one function `prerequisites::before_rows::prepare`. A prerequisite it
  cannot make is named by its id with `./dev worktree ready --needs <ids>`, and no row runs (each NOT MEASURED, never "the code does not compile").
- **A landing drops the worktrees of its branch (user decision 235, 2026-12-03).** The last step of `./dev land` is
  `./dev worktree clean --landed <branch> [--member <branch>]...`, run **from outside the branch's worktree** (a process inside keeps it). It drops the
  branch's own worktree and those of the side branches that it names, with their recorded build folders and branches, once the branch is in `--base`
  (`origin/main`). **This is the one exception to "cleanup never removes a locked worktree" (ER-2):** only `./dev land`, the integrator that owns the
  branch or the coordinator may run it, and only for the branches it names. Each is kept, listed with its reason, when it is dirty, has a commit no
  remote has, is named by a stash, is not in the base or has a process inside; its lock is put back when git refuses. A builder does not drop its own
  worktree after hand-back: the landing step does it (one mechanism, ER-22). `./dev worktree clean` without `--landed` is unchanged: unlocked, merged,
  clean, unused ones only. `--dry-run` shows the plan.
- **A lock whose owner is gone expires (user decision 380, ER-21, 2026-12-11).** Decision 235's landing step drops a landed branch's worktrees, but
  a builder's, a reviewer's and a scratch worktree were still never dropped: 215 of 235 were locked, the dev disk was 92% full, with 1.6 TiB
  of worktrees and 714 GiB of gen-check folders. `worktree add` now writes the owner's session into the lock note
  (`session=<pid>@<start µs>`, a `paddock_proc::ProcessId`, rule 53: `--session-pid <pid>`, else `PADDOCK_SESSION_PID` (`none` records no session),
  else the nearest `claude` ancestor of the command). `./dev worktree clean` releases and drops a **locked** worktree when all hold: the
  session is proven gone (`ProcessId::presence` says `Gone`; an unreadable table is alive, ER-33) or the note names no session and the lock is
  7+ days old; its HEAD is on a remote branch (no commit "on no remote branch"); it is clean; no stash names its branch; no process is
  inside. Anything else is listed with its reason and kept, an unpushed one never removed. `./dev disk clean` releases
  no lock and removes no worktree (roadmap 1116). The worktrees of a landed branch keep following `clean --landed` above. The
  code is `tools/paddock-dev/src/worktree/expiry.rs`; do not add a second liveness test for a lock (ER-22).
- **New rules take their number at landing (user, 2026-11-25; `./dev land` does it).** A branch writes a new rule in docs/rules.md
  as `NEW-<slug>.` and cites it as `rule NEW-<slug>`, and never picks a number. `./dev land` numbers it on the merged tree, after the merge check
  and before the push check, in one commit on top of the merge: the one function `rules_number::number_tree` (also `./dev rules number [--dry-run]`)
  gives each placeholder, in file order, the next number above every number used by the merged tree, `origin/main` and `docs/rules.md` of every open
  origin branch (read live with git, read-only, as `./dev check new-id` reads ids), replaces every mention of the slug in tracked Rust, JS, TOML and
  md files (`rule NEW-<slug>`, a bare `NEW-<slug>`; an `ADR NEW-<slug>` stays), sets the rule field of a check that names it and refreshes the
  generated check lists. Each assignment is an event `rule-number` in events.clef. C31 warns about a placeholder on a branch and refuses it on the
  main role (read with `ci_runs/role.rs`, never a branch name). A branch that already holds main is numbered the same way (the step runs on
  the landing tree in every case; no placeholder means no commit), and its numbering commit is push-checked and pushed.
- **Build folders.** One build folder per app per worktree, kept between tasks for the same app (reusing it is what makes
  rebuilds fast). **Get the folder from `./dev worktree build-dir <workspace>`** (it prints `<dev-targets>/<worktree>-<hash>-<workspace>`
  and records it with an owner record linked to your worktree): `./dev worktree drop` and `clean` remove it with the worktree, and
  `./dev disk clean` empties it when nothing was written in it for 7 days and nobody uses it. A folder you name yourself has no record, which
  is how about 520 GiB piled up (user decision 235): the clean takes it only when it lies directly below `<dev-targets>` and holds nothing but
  build output. The push check of your worktree builds in the same folders, so name the workspace as it does: its path without `apps/` or `tools/`
  (`crates`, `paddock-dev`, `debrief`; the path itself works too). Pass it to cargo as `--config build.target-dir='<dir>'` **behind the last word of the
  subcommand:** `cargo nextest run --config ...`, `cargo xwin clippy --config ...`, `cargo clippy --config ...`; in front of the
  subcommand (`nextest`, `xwin`, `clippy`) it is lost without a word. The Windows lint has a folder of its own (`build-dir <workspace> --windows-lint`). Example:
  `(cd crates && cargo clippy --config "build.target-dir='$(../dev worktree build-dir crates)'")`. Pass it
  **never as `CARGO_TARGET_DIR` or `CARGO_BUILD_TARGET_DIR`**: sccache 0.19 puts every `CARGO_*` variable into its cache key, so
  the variable gives 0% hits across worktrees and the configuration gives about 82% (ADR 0014 §1; docs/benchmarks.md). The
  tools do this themselves (push gates, `./dev gen check`, `./dev`'s own build). Your own cargo calls need nothing in a fresh shell: `./dev sccache env`
  (made by `./dev worktree add` itself, as the `sccache-config` prerequisite of [docs/prerequisites.toml](docs/prerequisites.toml); run it by hand only on a machine without a worktree) installs the pinned sccache, starts the one local server and writes
  `<worktree root>/.cargo/config.toml` with `build.rustc-wrapper`, so every cargo below the worktree root compiles through it; the
  wrapper starts the server again if it is down and runs plain rustc when it cannot, and an explicit `RUSTC_WRAPPER` wins
  ([docs/dev-setup.md](docs/dev-setup.md#local-sccache)). `eval "$(./dev sccache env)"` still sets the variables for one shell. Worktrees and build folders go in
  `<dev-targets>` (the parent of the worktree root; this machine's folders are in
  [docs/dev-setup.md](docs/dev-setup.md#where-things-live), the one place that names a disk, rule 40). The worktree root is
  machine config, not code: `git config paddock.worktreeRoot <dev-targets>/wt` (repo-local, so it covers every worktree), or
  `PADDOCK_WORKTREE_ROOT`, or `--root`; the flag wins, then git config, then the variable.
  **Every kept folder is declared in [docs/kept-folders.toml](docs/kept-folders.toml)** (ER-51: who shares it, its key, the lock held for the
  whole build and use, its owner, its size limit and its eviction). A folder made for one worktree carries the worktree in its name
  (`kept_folders::worktree_key`) and an owner record whose `link` names it, so `./dev worktree drop` and `clean` remove it with the
  worktree; a folder shared by several worktrees is keyed by content or held under one lock for the whole use. Code that derives a
  new kept folder's root has to name its entry (`kept_names::For`), else it does not compile (a folder put together by hand from git's common folder is not seen); a script without an entry fails the test in
  `tools/paddock-dev/src/kept_folders/tests.rs`.
- **The disk cleans itself once a day (ER-62; roadmap 1116 and 1734).** The first heavy `./dev` step of the day starts
  `./dev disk clean --apply --scheduled` detached (nice 10, one lock, never waited for), however full the disk is; only main's tool starts it,
  never CI or a test run. It deletes only build output and test leftovers with nothing written for 7 days and nobody using them: our build
  folders, `target` and `node_modules` inside worktrees that are idle for 7 days (the next build makes them again), and `tt`. **It never
  removes a worktree:** it lists old ones with their size; `./dev worktree drop <path>` removes one. Every question is asked by the function
  that deletes (`tools/paddock-dev/src/safe_remove/leftover.rs`; ask there, never in front of it). Do not keep notes or results only in a
  build folder or in `tt`: files without a repository go with it. Details:
  [docs/dev-setup.md](docs/dev-setup.md#the-disk-cleans-itself-user-decision-2026-11-29-er-62).
- **`./dev health` reads the machine once and replaces fixed folder caps (decision 805, decision 804).** `./dev health` shows disk, load and CPU, memory
  and swap, the open-file limit, the sccache server, whether the CI server answers and the size of each kept build folder (read-only);
  `./dev health check` warns at 70% disk naming the biggest kept folders and deletes nothing, prunes the oldest build output at 85% and
  says what went (incremental caches first, never a folder in use, a job's own folder never whole), and only warns on load, memory, swap
  and the rest. **It never turns a code check red** (exit 0, `env_health::check::Outcome::exit_code`). It runs at the start of each CI job
  with a kept build folder (the `build-folder` action; there is no fixed cap on that folder any more), at the first heavy `./dev` step of a
  process beside the disk self-clean (`env_health::on_heavy_step`) and as one line of `./dev land`'s summary. Thresholds are the machine's:
  `git config paddock.health.<key>`, then `~/.config/paddock/health.toml`, then defaults in code (`disk-warn-percent`,
  `disk-emergency-percent`, `load-warn`, `memory-low-mib`, `swap-used-percent`, `open-files-min`; `env_health/config.rs`), never a repository
  file. `env_health::read` is the one reader (ER-22): `./dev load` and `./dev disk` call it, and it reads load, idle share and
  memory through `paddock_run`'s own `SysLoad`.
- **Cargo.** There is no root Cargo workspace: `crates/` and each app are their own workspaces, so each app builds with
  its own features and lockfile. Shared crates are path dependencies (`../../../../crates/<crate>` from
  `apps/<app>/app/src-tauri`). Run cargo inside the repo: it reads the root `.cargo/config.toml` (the `decryp7` registry,
  the Windows linker) from the current folder upwards.
- **Rust version.** The root `rust-toolchain.toml` pins the exact version of the CI image (rustup reads it in every workspace;
  `setup-rust` reads it in CI). Upgrading Rust is one change: bump that file, rebuild the CI image, re-capture the
  Rust-tool rows (ADR 0090) and reformat with the new rustfmt. The pinned toolchain starts without extra targets: for the
  Windows lint (`cargo xwin`) run `rustup target add x86_64-pc-windows-msvc --toolchain <the channel in the file>` once.
- **npm.** One workspace and one `package-lock.json` at the root: `./dev deps install` (a clone of the shared, content-keyed cache, or `npm ci` once, [docs/dev-setup.md](docs/dev-setup.md#shared-npm-cache-dev-deps)) or `npm ci` there, never in a package folder; add a
  dependency with `npm install <pkg> -w <workspace>`. The one workspace left is `conformance`; npm goes with its last JavaScript check (roadmap 1705).
- **Affected tests (rule 3).** `./dev plan origin/main --explain` lists the projects a change reaches (the
  Cargo and npm graphs, declared doc inputs). Run those. CI runs the same plan; nightly.yml runs everything of the foundation and the active apps, and weekly-apps.yml every app once a week (user decision 892, 2026-12-22: `docs/ci-active-apps.toml`, docs/ci-schedules.md "Active apps").
  Only `rust-toolchain` still marks everything (`all`); the root `package.json`, `package-lock.json`, `.npmrc`, `.nvmrc` and `.gitattributes` reach the projects (and, for the two npm files and `ci-image/**`, the installers of every app that declares them: decision 784 (e)) through their
  `[[input]]` entries, as the plan's `installers` list shows; the `[[input]]` entries of `docs/repo-graph.toml` (read through `tools/paddock-dev/src/repo_inputs.rs`) say what every other former global reaches:
  `tools/paddock-dev/src/plan*.rs` mark paddock-dev (the planner's tests are its own; the recorded answers in
  `tools/paddock-dev/tests/golden` are its reference), `.cargo/` and `lint/` the Rust builds (`lint/` also conformance), a `ci.yml` change only
  the jobs whose text changed (everything if the file cannot be split into jobs, uses YAML anchors, its header changed or
  the `plan` job changed), a shared action or a script of `conformance/ci` only the jobs and
  workflows that use it, following scripts that import or name it (imports built at run time are not seen), reusable
  workflows to their callers, and ignoring mentions in comments and README prose; an action nobody uses marks everything. A changed script the model owns only as a script (`.sh`, `.mjs`, `.cjs`, `.js`, `.ts`) whose two revisions differ only in comments and blank lines reaches nothing, and `--explain` names it as `comment-only change: <path>` (`commentOnly`; user decision 257, 2026-12-04; `tools/paddock-dev/src/repo_model/comment_only.rs`: tree-sitter-bash for shell, oxc for JavaScript, a string, template or here-document is data, never a comment). A language without a reader (PowerShell, Python), text that does not parse, a script some other node reads as data and one an `adds` input names (a declared reader of its text, e.g. `conformance/src/util`) stay changed.
  `--files` means working tree against HEAD and takes uncommitted files only: a committed workflow, action or traced script cannot be read that way, so it is refused (`<path> is committed; plan it with a base`), never planned as everything; plan committed changes with a base (`./dev plan <base>`), as `./dev check --pre-push` does for a pushed commit or a clean tree. Users that run only
  nightly, on a tag or manually are named as such in `--explain`; no app has a job for browser tests of its pages any more (decision 938). `./dev plan`
  (`tools/paddock-dev`) is the one planner, the repository graph's (`plan::planned`, user decision 178, 2026-11-30): CI, the gates and the FLAKY grade read its answer, and the rule tables of `plan.rs` and their `--compare` and `--replay` are deleted. Its recorded answers are `tools/paddock-dev/tests/golden`.
- **Text audits of an inactive app (user decision 270, 2026-12-05, option B; ER-7, ER-22, ER-33).** CI plans nothing of an inactive app, so a
  shared file that one of its tests reads as text (Pitwall's `service::tests::the_elevated_registration_touches_no_folder_the_user_controls`
  reads `crates/paddock-proc/src/identity.rs`; trial 9746 green, rule-54 run 9765 red) changed with no test run. The rule that inactive apps run
  nothing in CI stays. Instead each such test is declared once, with its name, in `textAudits` of the app's `paddock.ci.json` (`package`, `test`
  as the path nextest prints inside the package, `reads`: repository-relative paths or globs; read only through
  `tools/paddock-dev/src/text_audits.rs`). The planner puts the audits a change reaches into the plan as `textAudits`, so `./dev plan <base> --explain`
  shows them; `./dev plan --ci` prints `::notice::<app>: text audit <test> NOT MEASURED in CI` for each one of an inactive app; and the push
  gate runs exactly those tests for an inactive app in the row `text-audits <workspace>` (host target, through the test
  cache and `run`, filterset `package(=<p>) & test(=<t>)`; a missing nextest is not measured, an active app's audits are CI's). Conformance
  C189 (a gate) finds a test in `apps/<app>` that reads a path outside the app (`include_str!`, a
  `..` literal joined to `CARGO_MANIFEST_DIR`) with no declaration, and a declaration whose test does not exist. A new test that reads an
  outside file adds its entry in the same change. Cost of the row: docs/benchmarks.md, "text-audits row".
- **One branch lands at a time, with `./dev land` (user decision 709).** Trains, their member gate, the merge queue and the remote gate rows are gone
  (roadmap 1556); what they asked is asked once now, by the complete green CI run on the exact merged commit (ER-8). A note, an ADR or a lesson that
  tells how a train was built, synced, checked or landed again tells history.
- **`./dev branches open` lists the finished work that has not landed (user decision 423).** Every pushed branch that is not in `origin/main`, except `measure/*`, which never land (one line gives their number and the age of the oldest), with its head, last commit date, owner (the worktree's lock note) and whether the head has a green pre-push pass record (`--trials` also asks for a green trial). One `git for-each-ref` for all branches (`merge_check/branches_open.rs`, a budget test); it never fetches. Look at it for your topic before starting a work package.
- **Registers have no dates (user decision 526, 2026-12-17).** `docs/gates.toml`, the rule 54 register, the npm audit exceptions, the waiver file and the known-failing lists carry no `review_by`, `reviewBy`, `expires` or `remove_by`; a file that still has one is refused with a message that says so. Nothing expires and no landing, push or tag waits on a day. What stays: lists only shrink (ER-41, checked against the merge base), and an npm audit exception ends by condition (it turns red as soon as `npm audit` shows a fixed version inside the allowed range, and the nightly turns it red when no lockfile reports the advisory any more; an unreadable `fixAvailable` is not measured). The commands that listed due dates are gone.
- **The push runs the merge check on every merge it adds (ER-21, 2026-12-20).** The row `merge-check` of `./dev check --pre-push` runs
  `./dev merge check --no-generators --range <merge base>..<tip>`: the merges of the range that `origin/main` (as fetched; unreadable is NOT
  MEASURED) lacks, four at a time, the same selection `./dev land` uses (`merge_check::merges_not_in`). It blocks and runs first. A red merge needs the reason line in its own message (a later commit does not count), so the merge is made again. The same command refuses
  a merge that loses work because one of its sides had undone it (`merged-revert-intake`). There a later `git revert <undo>` counts; if the work should
  go, the merge says `Revert-accepted: <undo>: <why>`. A plain commit that main took back is not seen.
  A push's base is the nearest commit the remote already has, so a merge that is already pushed is not read again at the next push; `./dev land`
  reads every merge the branch adds that main lacks, on both its paths (it holds main, or main was merged in).
- **One reading of git's own merge, and one check of lines the target removed (user decisions 337 and 408).** The merge check judges against git's
  merge of the two parents, and every tool asks git for it through `Git::merge_probe` (C204 finds another start of it; the trial's tree, `merge check --branch/--target`, `Git::auto_merge`):
  the target's `.gitattributes` (`--attr-source`) and the tool's own drivers (`merge=lessons`, `merge=append`), so the trial's check in a clone with no
  checkout gives the answer the integrator's worktree gives. A driver keeps both sides of a conflict, so git calls a merge clean that brings back a section
  the target had removed (`docs/benchmarks.md`, train bm's `feat/tool-publish`): the detector `merge_check/readded.rs` reads only the lines and flags a
  file whose result adds back at least two lines (and half) that the first parent removed since the merge base, kind `readded`, answered by `Reverted: <path>: <reason>`.
- **A push to main is held by the pre-push hook (user, 2026-11-28).** `./dev check --pre-push --refs-from-stdin` (the hook) refuses a push to `refs/heads/main`
  unless it is a fast-forward and `./dev ci landing-held --sha <pushed sha>` says it may land (the complete green CI run on that exact commit, plus rule 54 when it is due,
  ER-8); an unreadable verdict refuses too (ER-33). **A push to main runs only the rows CI does not run for their reach** (user decision 550, review P1-3; `Shape::Main`, `pre_push/push_shape.rs`): `text-audits`, `goldens` and `member-audits` when CI plans no paddock-dev (`gate_rows::runs_at_main_push`), when they are due, measured from main's old tip, and `conformance`, because CI leaves to the landing whether an entry of a list that only shrinks ever stood on main (a record of `./dev land`'s own push check holds the row); a due row that is not measured refuses the push. Every other row ran on the branch and is CI's on the landing commit. A push that carries main and another ref is refused (`main_guard`): main goes alone. Deletes and other refs are unaffected (`tools/paddock-dev/src/pre_push/main_guard.rs`).
- **One queue for trials (user decision 390, 2026-12-12).** `./dev ci dispatch --trial` takes its turn in one shared queue before it pushes anything
  (`tools/paddock-dev/src/ci_runs/dispatch_queue.rs`, the module doc has the rules and the common-practice comparison with GitHub's merge queue and Bors):
  a landing run or a rule 54 throwaway run (`goes_first`, read from the run's role) on any workflow holds every trial back; trials go in the order they came,
  and at most 2 builder trials run at once (the unfinished `trial/*` runs on the server plus the trials this machine admitted whose run is not listed yet).
  A queued trial prints its place and what it waits behind, and **does not give up
  while queued**: the wait ends only at its backstop (`TURN_BACKSTOP`, ER-32) and `--max` counts from the dispatch, as `./dev gen check` counts a
  generator's hang guard from its slot. Each trial holds one ticket file under `<lock root>/../ci-dispatch-queue` (`PADDOCK_CI_QUEUE_ROOT`) with a kernel
  lock for its whole life; a ticket whose lock is free belongs to a holder that ended and is removed by the next scan (ER-51). Do not dispatch a trial by a bare API call.
  `./dev ci run-test` on Linux has a line of its own there (roadmap 2163): at most 4 such runs at once, and none starts while a landing still needs a place on that machine; this wait ends with `--max`.
- **The foundation phase: minimum CI until the foundation is done (user decisions 431 and 432, 2026-12-16).** One switch, `phase = "foundation"` in
  [docs/ci-rule54.toml](docs/ci-rule54.toml) (read only through `rule54::Register`, with its apps, decision and day; remove the keys to ask the full rule 54 again).
  While it is set: a landing's rule 54 (`ci rule54 --train`, the planner's reach and `--all`) plans only the phase's apps (none since 23 December 2026, when the demos left CI), and the
  apps it leaves out print as `skipped:` with the phase as the reason; `landing-held` requires a
  rule 54 record only for those apps, so while the list is empty none is required (`Register::in_phase`, `release_in_phase`); `mutants.yml` runs once a night (cron `33 22 * * *`,
  after the nightly's start) instead of after each landing, still yielding to landings. A landing's full `ci.yml` run is already complete
  (below), without Windows jobs; the nightly runs every OS and gives way to nobody (no installers: only an app's release workflow builds them), and a red job of the foundation still stops every landing.
  A red job of the app in work holds only branches that change that app's files, until its fix is recorded (decision 2159 of 2027-01-02, in place of 410 and 508). A waiting app's red is a weekly fix item (decisions 892 and 907 of 2026-12-22). **A product tag needs a full rule 54 on its exact commit:** `ci rule54 --apps <app>` (an explicit list is built whatever the phase says) and
  `conformance/ci/request-tag.mjs` refuses an app tag without a full green run of the app's release workflow on that commit. Today only Dyno has a release workflow (`dyno-release.yml`); no other app can be tagged until its GPUI version brings one (roadmap 1706).
  Of an inactive app a push runs only the declared `textAudits` (decision 270). Its security tests run in the weekly run: that a push runs them too (decision 447)
  was never built and is dropped (decision of 1 January 2027, roadmap 1899). The ADRs that assumed a product release build at each landing: [docs/adr/amendments/rule-54-foundation-phase-2026-12-16.md](docs/adr/amendments/rule-54-foundation-phase-2026-12-16.md).
- **A run's role is read in one place (build decision 784(a), ER-21; 2026-12-19).** The role of a CI run (`landing`, `trial`, `main`,
  `scheduled`, `rule54`, `other`) is `tools/paddock-dev/src/ci_runs/role.rs`'s to say, from the ref, the event and the dispatch token. `./dev land`
  dispatches with `./dev ci dispatch ci.yml --ref <branch> --landing`, which puts `.landing` after the kind in the token
  (`<nonce>.full.landing`, the run's title and its `dispatch_id` input; ci.yml passes it to every `./dev` step as `PADDOCK_DISPATCH_ID`).
  Four mechanisms read it: the test-cache records (`write_allowed`, the trust
  check of `test_cache/trust.rs`, which trusts the records of a main or landing run's job and no other), the landing scope (`landing_base` and the reached apps), the
  yielding of scheduled runs and trials (`schedule-skip`, `goes_first`); a workflow step asks `./dev ci role`. Only the
  token makes a landing, never a branch name. `tools/paddock-dev/tests/it/role_single_reader.rs` (a member audit) fails on a new test of a `train/` branch name outside
  `role.rs`; its list of what remains only shrinks. By hand `--landing` is refused while `./dev land` would still add a commit to
  the branch (a merge of main, a rule number, the removal of a used-up growth record): such a run counts for nothing, and `./dev land <branch>` starts the right one.
- **Dispatching workflows.** Integrators dispatch through `./dev ci dispatch <workflow>.yml --ref <ref> --max <duration>`, never by a bare API call: it never waits for another run on a runner (build decision 783: each runner queues its own jobs by its own capacity; the Mac runner's overlapping runs 7960/7961 and 7969-7971/7967 that timed out tests are the cost accepted). A dispatch that is not a landing's first waits while a landing or rule-54 run of the same workflow is queued or running, at most `--max`, and ends with an `::error::` naming that run. The dispatch log records which other unfinished runs were in flight on the workflow's macOS or Windows runner (`dispatch: <workflow>: N other run(s) in flight on <class>: ...; not waiting`). A full landing dispatch of `ci.yml` (no `base`, no `since_run`) is complete, so the landed branch's push to main can reuse it (ER-8, docs/ci-schedules.md). It prints `run <id>`: the run whose title carries the `dispatch_id` token it sent (never "the newest run", ER-51). A
  full run of a branch whose last run was red runs those failed tests first ("Failed tests first", below).
- **One command lands a branch: `./dev land <branch>... [--max <dur>] [--dry-run]` (user decision 758).** Run it from a checkout of main (its
  binary is then main's tool), with `GITEA_TOKEN` (write scope); `--dry-run` shows what each branch would take. Per branch, in the order given:
  fetch; when the branch lacks main, merge it in a landing slot `<worktree root>/land-<k>` (fixed, kept between landings, switched to the commit; `paddock.landSlots`, default 2; `tools/paddock-dev/src/land/slot.rs`), run the merge check, the push check with
  MAIN's tool binary (`<tool cache>/bin/<hash of origin/main's tool>/`, never the branch's `./dev`) and push the branch (fast-forward). **The push check is
  slim (decision 788 b, build 2026-12-19):** `check --pre-push --set land` runs the fast rows only (the rows `gate_rows.rs` does not mark `slow`, and not `conformance-tests`, whose home is `LANDING_CI_HOMES`); each host-test
  row and `conformance-tests` is listed as `skip` with the reason "left to the landing CI run" and the step's end event names it as SKIPPED, never passed (ER-33), because the landing
  CI run runs those tests once on the exact commit (ER-8); **the dev tool's own tests are CI's too (decision 861 of 2026-12-21, replacing the local row of decisions 837 and 840):** `tests tools/paddock-dev` is left to the landing CI run like every other host-test row, and the counting run's `paddock-dev` job runs it whole (with its `graph_` and `tree_` classes) whenever the plan reaches `tools/paddock-dev`, because its contract declares `graph.whole` (the planner never narrows a project that declares it to a smoke or an affected set; the field was read first and declared after, because main's tool refuses an unknown `graph` field), so the one CI verdict and the main guard cover it; **A branch can be named at the head it was cleared at (`./dev land a@<sha> b@<sha>`, decision 846 of 2026-12-21; 7 to 40 hex digits):** just before it starts, origin is fetched and the branch must still be at that head, else the queue stops there with nothing of it started and the branches after it untouched (a dry run checks it too, a branch listed twice is refused, a head that is only a merge of main into the cleared head (what an earlier `land` run pushed before it stopped) is accepted, checked by content: two parents, one the cleared commit, the other held by main, and the tree equal to their clean `git merge-tree --write-tree` (`Ports::merges_cleared`), and every round of the landing requires the cleared head or the merge this run pushed, so a push in the gap or after round 1 is never landed); the queue lands the list in order, starts the next at once and stops at the first red, refusal, held or not-measured branch, each step logged (`land::land_queue_cleared`). **The next branch is prepared while this one is in CI (decision 788 a):**
  once this branch's head is final, a second world (`Ports::fork`: its own landing worktree and log folder `overlap-<branch>/`) merges THAT head (the tip main will
  have if it lands) into the next branch, runs the merge check and the slim push check, and pushes and dispatches nothing. When this branch has landed, the
  prepared merge is used only if main is exactly the head it merged and the next branch has not moved (`land::usable`); when the branch before it changed the tool the push check ran with, the prepared merge is still the one pushed (no second merge, merge check or numbering) and only its push check runs again with the new tool (`land::tool_changed`; the recorded pass of that head is not reused); each branch prints `land: <branch>: landed <sha> on main` as it lands; a queue whose branch names make one worktree name (`fix/a-b`, `fix-a/b`) is refused before anything starts; a red or skipped branch before it,
  a main that moved another way or a branch pushed again sends the next branch back to a merge of the real main, as before. The next branch's push and its CI
  dispatch come after the landing, so its counting run is on its exact final merged commit and one branch is pushed to main at a time; the overlap's
  events (`overlap` step, `Branch` of the prepared branch) are in `events.clef`; reuse the
  exact head's green landing verdict, wait on its run still going, or dispatch ONE full `ci.yml` run (after a red run on the branch, the tests
  that failed there run first in it); for a branch that holds main and gets no commit of its own from `land`, the run starts first and the push check runs beside it (roadmap 1881):
  both must be green, and a red push check cancels the run that this landing started, never one that somebody else did; a red whose failed jobs are all infrastructure faults is rerun once, any other red stops with its
  job, first error and link; rule 54 once, with `--gates` unless the counting run tested every app it builds (the reading `landing-held`
  holds); `landing-held`; main fetched again (a moved main sends the branch back to the merge); a fast-forward push of main confirmed with
  `git ls-remote`; `ci fix-items --run <counting run> --note` into the one note file outside every worktree (`<git common dir>/paddock-pre-push/fix-notes/fix-items.md`, declared in docs/kept-folders.toml as `land-fix-notes`; no worktree is left dirty); the landing worktree and `worktree clean --landed`; the
  leftover remote refs listed for the user's delete script. It never forces or deletes a ref, and the first red, refusal or not-measured
  step ends the queue; a branch that conflicts with main is skipped (the merge undone, the landing worktree checked clean) and listed at the
  end with its next step, and the queue goes on (decision 772 b; exit 4 when some were skipped and nothing was red). **Two tools (decision
  766 a):** what touches shared state runs with main's tool; what reads the merged tree's own registers (the push check's `gates-register`
  and `goldens` rows through `check --pre-push --tree-tool <bin>`, rule 54's plan and run, `landing-held`) runs with the merged tree's own
  tool, built or fetched by that tree's `./dev --print-binary`. Main's tool judges the CI run and opens no register of the tree for it, and reads main's state at `origin/main`;
  both must say yes, so the tree's tool can only add a no. A new key that main's tool refuses in a file it reads for the push check still needs two landings: the reader first, the key second. A landing never waits for the nightly, at any hour (decision 926 of 2026-12-23; `git config paddock.landQuietWindow` is no longer read). Each step writes start
  and end events (CLEF, one id, UTC, the tools it ran with their hashes) and its own log under
  `<git common dir>/paddock-pre-push/land/<run id>/`.
- **Failed tests first, inside every full run (decision 1994; it builds decision 757 and replaces the interim round of 759).** Repair, push, and send the full run again: a trial or a landing.
  `./dev ci dispatch` finds the branch's last red run by itself and gives its number to the new one. In the jobs `paddock-dev`, `kit`, `crate` and `app` of ci.yml, the step "Failed last time" runs the tests that failed there, and then the job does everything.
  When one of them fails at both tries, the job ends there. When one passes at its second try, the step is red and the job goes on whole. It only saves time: what can't be read is said (by the dispatch, the plan or the job), and the run does everything in its usual order.
  A job that left steps out is never green for a landing or a trial, whatever ended it early: each job says in its last step whether it did them all (`tools/paddock-dev/src/job_end.rs`).
  `since_run` is still an input for a run by hand that repeats only what failed; such a run never counts for a landing.
- **The first real red is told at once (decision 1994; decision 933 of 2026-12-23).** `./dev wait --ci-run <id>` ends with 5 at the first job that is really red, while the run still goes, and names the run, the job, the test, the first error and the next step.
  A trial goes on, so its other faults are found too: `--to-end` waits for them, and sending the trial again cancels the old run. `./dev land` stops at the first real red whose reason is known and cancels the run when this landing started it.
  A fault of the server or a runner ends nothing, and a log that can't be read is "not known", never red and never green. The nightly, a run on main and rule 54 always go to their end. A test that passed at its second try is told only when the change reaches it.
- **Rule 54 is `./dev ci rule54` (user decision 271, 2026-12-05), once per landing.** `./dev ci rule54 --train <branch> --max <duration>` (add `--dry-run` to
  see the plan first) does what the integrator did by hand: it asks the planner which apps the branch reaches (`--apps a,b` or `--all` instead), makes the throwaway ref
  `throwaway/rule54-<branch>-<short sha>-<apps>` (the branch's tip plus one commit that makes those apps active; the same tip and apps make the same commit, a ref that exists at another commit is never moved, a run of other apps gets another name; pushed from the tool's own clone, never by hand) and dispatches each app's release workflow (its `workflow` in `apps/<app>/paddock.ci.json`, else `<app>-release.yml`; today only Dyno has one) on it all at once
  through the same held dispatch as `ci dispatch` (the runner-busy guard, the run id held by its dispatch token), dispatched in the order of
  [docs/ci-rule54.toml](docs/ci-rule54.toml) (Pitcrew last). The workflows, the register and the active apps are read **at the branch's tip**, never from the working checkout.
  **What a pass must show is declared per app (user decision 307):** `releaseProof` in `apps/<app>/paddock.ci.json` names the gates' jobs and legs and the bundle jobs (`gates.jobs`, `gates.legs`, `bundles.legs`, or `none` with the reason when the app releases nothing; `tools/paddock-dev/src/ci_runs/rule54/proof.rs`, [.gitea/actions/README.md](.gitea/actions/README.md)), and `tools/paddock-dev/tests/it/contracts.rs` checks every release app declares it and the jobs exist. A run is `green` only when its `success` shows them (the gates' jobs and at least one `app <app> (...)` leg when the gates are on, an installer built, nothing unsettled); otherwise `not measured`. A red the register accepts (`accepted:`, decision 226) needs the same proof except the failed stage's caller, and the failed job's one failed step must be its nextest step alone (its `::error::failed (exit N): <command>` annotations exactly that one nextest command) with no flaky test in its log: the act-gate test beside a C13 failure or a `FLKY-FL` test is red.
  A run whose failed jobs are all infra faults (`ci_runs/infra.rs`: the artifact upload timing out, the runner stalling in its teardown, a job whose runner the server lists as offline (`infra: runner <name> lost`: no end line in its log, no result record; user decision 393, read-only `GET /api/v1/admin/actions/runners`), and the follow-ons that only report them, such as `installers verdict` after a bundle job's upload timed out, run 9859) is rerun once; any other red is red.
  It prints one line per app: `green`, `red: <job>: <first error>`, `accepted: <reason>` (a red the register lists with its user decision; an
  agent never adds one), `not measured: <why>` or `skipped:` (and `verdict` in `--json`); exit 5 on a red, 6 on a not-measured. **`--no-gates` is refused for an app that is neither active in the tip's `docs/ci-active-apps.toml`, nor a phase app of `docs/ci-rule54.toml`, nor tested by the counting run** (no `ci.yml` run of it runs its gates, rule 54 (a3)), and a record of a run with its gates off is held by a landing only when the counting run tested the app. A product keeps its gates until the counting run has tested it, an active one too. `./dev land` dispatches `ci.yml` first and `./dev ci rule54` second; `landing-held` needs both green on the exact commit (ER-8). On the first live use the integrator checks how Gitea treats the skipped `gates` job (the bundles must run and the run must end `success`) and records that run as a fixture (`./dev ci record-fixture`, [docs/testing/ci-replay.md](docs/testing/ci-replay.md)). It never deletes the throwaway ref: it lists it, and the
  user removes it. It records the result per tip in the repository's state folder, **merged per app** (a later `--apps` run adds to the record, a start never overwrites a finished one, one lock per tip is held for the whole run), and `./dev ci landing-held` then needs rule 54 green or accepted when the branch reaches an app with a release workflow (red refuses, missing, uncovered or gates-off is not held); an earlier tip of the same branch keeps its pass for an app when `plan(earlier..tip)` reaches nothing of it (and no shared crate, and not everything). It refuses the commit of a `measure/*` branch that no other branch on origin holds. By hand it needs `GITEA_TOKEN` (write scope).
  **No quiet window (decision 926 of 2026-12-23, replacing decisions 305 and 390):** rule 54 and its dispatches start at any hour, also while the nightly runs; they wait only for a free runner slot.
  **The landing's counting run tests the foundation and the active apps; a waiting app runs once a week (decision 2060 of 2027-01-01, which replaces decision 382 of 2026-12-11 for waiting apps).** What 382 built is still in the code, off while the foundation phase is set, and has to go before the phase ends: a landing run (its role, `PLAN_LANDING_BASE` set) switches on every inactive app the diff reaches (`::notice::landing run: <app> is switched on`), as a trial with `--activate` does, so the run that counts for landing tests them. `landing-held` reads that run's declared scope (`verdict::apps_tested_by`) and holds a rule 54 record of such an app made with `gates=false` (installers only); an app the run did not test is not held with its gates off. `./dev ci rule54` defaults to gates off only for apps the counting run tested and for the phase's apps (decision 509; `--gates` forces them on, `--no-gates` still needs an active, phase or tested app). **While the foundation phase is set** (`phase` in docs/ci-rule54.toml, decision 431's one switch), a landing run switches on only the phase's apps (none today); products are left to the weekly run while inactive and to the nightly while active, where a red one holds only that app's landings (decision 2159 of 2027-01-02) (user decision 508, 2026-12-17; `plan_cmd::phase_landing_apps`).
  **Before it lands (decision 2100 of 2 January 2027; it changes decision 2060 of 2027-01-01 in this point):** one full run per branch is enough, and that is the landing's own. No trial goes before it. A fault then shows in the landing and stops it. A trial goes first only for a command that drives CI (rule 135) and for what the coordinator or the reviewer calls risky. Landings and trials have no Windows jobs (roadmap 2144): real Windows runs after each landing, every night and before a release. Who wants to know earlier asks with `./dev ci run-test --os windows`. Send a trial with `./dev ci dispatch ci.yml --trial <branch> --onto origin/main --max 2h`. It builds the foundation and the active apps, also when the branch reaches a waiting app: that one runs once a week, and in full before the first change at its turn. For that turn there is `--activate <apps>`: the trial's tree then differs from the plain merge only in `docs/ci-active-apps.toml`, and the merge keeps its two parents and a `Paddock-Trial-Activate` trailer. `./dev ci trial-verdict --needs-apps <apps>` reads such a trial: a green one whose declared scope has no leg of a required app proves nothing. Nothing dispatches a trial by itself ("Before hand-back").
- **A red nightly holds landings (user decision 359).** `./dev ci landing-held` reads the newest finished scheduled `nightly.yml` run on main that measured something (never `weekly-apps.yml`, the weekly run of the inactive apps: `nightly_hold::is_a_night`)
  (`ci_runs/nightly_hold.rs`): while it is red, a red job with no fix recorded holds the landing until a later nightly is green, and `./dev land` reads the hold BEFORE it dispatches CI (step `nightly-hold`). Record a fix, once it
  is pushed, with `./dev ci nightly-ack "<job>" --fix-branch <branch>` (or `--commit <sha>`; by JOB in `<state>/nightly-fix/by-job.json`, decision 932: a new red run has a new id and needs no new record; the record ends when its commit is in the tree the red run tested, so a fix that did not work holds again). A red job of an app holds only a branch that changes a file under `apps/<app>/` (texts aside); the foundation's landings don't wait for it. File the red jobs with their first errors
  with `./dev ci fix-items --nightly` (`--weekly` for this week's runs of the inactive apps, which hold nothing). While the nightly can't be read, or none has run with the rule, nothing lands; the same where a job was cancelled and every failed one has its fix. `./dev ci nightly-ack --unmeasured "<why>" --run <id>` records a reason for that one night, and then it goes. It blocks (decision 932); `nightly_hold::judge_red(source, run, sha, red, acks, in_tree)` is the one judge, generic over a source name.
- **The push hook skips a push that sends no commit (user, 2026-11-29).** `git push origin --delete <branch>` prints `pre-push: deleting <ref>, nothing to check.` and runs no gate; a delete of `refs/heads/main` is refused with its reason (`pre_push/main_guard.rs`), and from a coding agent every push that deletes or replaces a branch or tag on the server (`pre_push/agent_guard.rs`). A push that also sends a commit is gated as before.
  **A push that sends nothing starts no tool (roadmap 1800, 2026-12-27):** the hook says so in one line. Input that was cut or can't be read is refused, never taken for nothing.
  The push shapes and each shape's rows are one table in `pre_push/push_shape.rs`.
  **Measurement branches get the quick checks only (decision 939, 2026-12-23).** A branch used only for a measurement, which never lands, is named `measure/<name>`: its push runs only rows that read the tree and leaves no pass record, and `./dev land`, `./dev merge check` and the push hook's guard of main (`git push origin measure/x:main`) refuse it by name (`trailers::measurement_refusal`). A push to main by a bare sha or `HEAD` carries no branch name: it needs the full green run on that commit, as every push to main does. Secrets: this Mac searches such a branch before each push (the row `secrets`, with main's tool); CI doesn't (corrected 27 December 2026, amendment to decision 939).
  **Decided by the user, 28 December 2026 (roadmap 1810), an amendment to decision 939: main's tool checks a `measure/*` push, never the branch's own.** Such a branch often has guards taken out, and its own tool or tests would run
  without them on this Mac. The hook decides that before it starts any tool, and takes main's tool where `./dev hooks install` left it. Only the rows run that read the tree and start nothing of it
  (`reads_only` in `gate_rows.rs`: `secrets`, `fmt`, `lockfile`, `merge-check` and a few more); the others are named as not run. Clippy is among those, because it runs build scripts, and ours
  delete files. A new row is left out here until it is marked. A `measure/*` branch is pushed alone, and from a worktree that has one checked out nothing else is pushed. Without main's tool the push is refused with the next step.
  This protects against guards that were taken out, not against a tree made to attack: `cargo` still reads the branch's own `.cargo/config.toml` and `rust-toolchain.toml`, where an alias for `fmt` or a toolchain `path` can name a program.
  **In CI too (decided by the user, 28 December 2026, roadmap 1778):** `dev` starts no tool of such a branch (or its trial) in a CI job, only main's published one, which `./dev ci run-test` names; `./dev ci dispatch` and `./dev ci rule54` refuse it.
  It never runs on macOS, because that runner is the user's own Mac: push the tests without the change under the item's own branch name for that.
  This stops a mistake, not a person: the branch brings its own workflow file and its own `dev`, and the tests of a run are always its code.
  Deleting a `measure/*` branch needs no tool of main. What nobody can recognise: a red proof in a worktree without a branch, pushed under another name. So give every red proof a `measure/` name, and run its tests on a CI machine (`./dev ci run-test`).
- **Ownership.** [CODEOWNERS](CODEOWNERS) (Go regular expressions, Gitea's syntax) says who owns which paths; a brief
  names the paths its task owns, and nobody edits outside them. Shared integration points (every `lib.rs`, every workspace
  `Cargo.toml`, the wire types and DTOs, the root `package.json`, `.gitea/`, `renovate.json`, `CODEOWNERS`) are changed by the integrating agent
  only, or by adding a single declared line.
- **Shared code (rules 39, 42, 43).** A shared change and its adoption by the apps land in one change; there is no
  publish-and-consume step. A breaking change to a shared crate or package updates every app in the same change, the waiting ones too. Nothing of a waiting
  app is built for it (decision 2060 of 2027-01-01), so search its callers (`git grep -w <name> apps/`), correct them by reading, and say in the
  hand-off: "N callers found in waiting apps, M changed, not compiled". A break that this misses shows in the app's weekly run.
- **Workflows are named after their app** (ADR 0014's last amendment): an app with gates on several OS (Debrief, Dyno,
  Pitcrew, Pitwall, Spotter) has `.gitea/workflows/<app>.yml` or a leg of ci.yml per OS. The workflow is its whole CI, and its
  plan job asks `./dev plan --ci --app <app>`; extra jobs are `<app>-<what>.yml` (Debrief's fuzz, bench,
  corpus, mutants). An app whose gates fit one Linux job is a leg of ci.yml. An app's release workflow is `<app>-release.yml` and comes
  with its GPUI version (roadmap 1706); Dyno has one. Any of these files marks only its app in the plan.
- **A new conformance check** gets its id from `./dev check new-id --reserve <branch>` (the next free id across all branches and `conformance/reserved/`; it takes the id on origin at once by pushing a ref `refs/paddock/check-ids/C<n>`, which a second agent cannot create, so two agents never get one id; commit the reservation file as the record), never a hand-picked number. A Rust check is one file, `tools/paddock-dev/src/check/c<n>.rs`, that declares itself once in its `impl Check`, plus its `tests/it/check_c<n>.rs`: `build.rs` writes the registry and the test `mod` lines, and `./dev check lists` writes `conformance.rust` and the README table (`./dev gen check` flags a stale list; user, 2026-11-28); nothing names the check by hand but its `docs/gates.toml` entry.
  A live or fixture test of a check that compares a list with the merge base (a baseline, an allow list) judges `check::split_base_findings(&report).1` (`tools/paddock-dev/tests/it/check.rs`), never its own filter of the "shrink-only rule is not enforced here" note: a shallow checkout reports that note, typed as `Finding::base` (a note, or the list's growth) (C186 went red on nightlies 9578 and 9661 without it; user decision 225, 2026-12-03).
  No test picks findings by their message text (user decision 236, 2026-12-03, ER-22): a finding carries the fact in a typed field (`Finding::base`, `outcome`, `severity`, `unwaivable`; `ci_job_model::Part`; the gates' `register::ratchet_history_by_commit`), and the test selects on it. `tools/paddock-dev/tests/it/check_test_filters.rs` (a member audit) fails on a `filter`, `find`, `partition`, `position` or `retain` over a `message` in the tests of the checks, the job model and the gates; an assertion on wording is not a selection, and a selection that is about words carries `// message-filter: <why>`.
- **A new `./dev` command (user decision 417).** It is a new file under `tools/paddock-dev/src/cmd/`
  (`<name>.rs`, or `<group>/<name>.rs`, `_` is `-` in the name): its `Args` (a clap `Args` struct whose doc comment is the help) and
  `run(args, io) -> Flow`. `build.rs` writes the enum of each group from the file names (`src/cmd_scan.rs`), so no list is edited and a
  hand-written `Subcommand` enum in `cli.rs` or `src/cmd/` fails `tests/it/cmd_registry.rs`. The logic stays in its own module; the command
  file is its arguments and the call.
- **A new app** gets `apps/<app>/paddock.ci.json` (`workflow` for its own workflow, or its leg: Cargo workspace,
  prepare, checks, UI commands), a CODEOWNERS line and its workflow. `tools/paddock-dev/tests/it/contracts.rs` checks all three.

## Shared code: `crates/`

- The shared web package `ui/` is gone (roadmap 1706; the last commit that holds it is in
  [docs/plans/web-tests-removed.md](docs/plans/web-tests-removed.md)). Colours, sizes and spacing stand in `docs/design-guide.md` until the
  GPUI kit is on main; then its `tokens.toml` is the one source.
- Status is never colour alone. Components never throw on odd
  input (empty series, NaN, null): they render a defined state. Every state is designed (skeleton, empty, error with
  Retry).
- The app brings its own fonts, icons and pictures and never loads code from the internet. Text from outside is shown as text, never as
  markup, and is never run.
- No backward-compatibility shims before Paddock's v1.
- Shared Rust crates have a pure core, and the window's side is an adapter outside it; typed errors, doc comments on public items,
  no `unwrap` on I/O or user data, bounded resources. Coverage: the goal is 99% of the lines per library, and no library below 90% (decided by the user, 28 December 2026, ADR 0050); not built yet: today one figure holds all of `crates/` to 90%, and security code has a report-only target of 99% (llvm-cov and `./dev coverage-gate` run in the nightly, a release's gates and a tag only, never on a branch or a push to main: user 2026-11-26, ADR 0116 D4).
- Anchor every ignore rule (`/crates/target/`, not `target/`); `node_modules` (no trailing slash, so it also matches a symlink) and `*.going/` (the rest of a stopped delete) are the unanchored rules; conformance C57 fails on any tracked symlink.

## Testing and quality gates

- **One way to run long commands (user, 2026-11-25).** Builds, tests and gates go through `./dev run [--name N] [--stall 30m] -- <command>`
  (its earlier name, `throttle`, still works), never wrapped in `timeout` or piped through `| tail`: an outer timeout ends `run` and
  orphans the command it started, and a tail throws away the output you then need. `run` writes the whole output to
  `<dev-targets>/runs/<name>/<start>-<command>.log`, prints that path first and a summary line (exit code, seconds, ran or hung) last;
  read the log instead of re-running. `--stall <time>` ends a command whose whole process tree wrote no output, used no CPU and read or
  wrote no bytes for that long (exit 81); without it the default of the kind of command applies (30 minutes), and it is a hang detector, never a
  speed limit (ER-12; crates/paddock-run/README.md, "The hang detector").
- **Time limits are hang detectors only (user decisions 693, 699, 707, 2026-12-18; ER-12).** A test gets one guard, the same for every
  test: nextest reports it SLOW at 60 s (a note that fails nothing) and stops it at 15 minutes (`[profile.default]` of each
  `.config/nextest.toml`; no profile, class or override sets a number of its own, conformance C114). A step or an outside program (npm,
  git, a compiler) is hung when nothing in its process tree moves: no output, no CPU, no bytes read or written (memory is not progress).
  A step of `./dev run` is ended after 30 such minutes (`step_silence_min` in [docs/runs.toml](docs/runs.toml); the long rows of a push after
  10 or 15), a program that our code starts with `Limits::hang_guarded()` after 5. CPU for 15 minutes with no new output and no I/O is a
  spin: it ends such a program, and of a step it is only reported. One reading and one detector do it: `paddock_proc::tree_progress` and
  `paddock_proc::hang::HangWatch`. The job's own timeout stays as the backstop.
  In `tools/paddock-dev` a program is asked through `ToolCall` or `Limits::hang_guarded()`, a build with `.builds()` or `ci_tool::build_limits()`; a fixed
  time (`.timeout`, `Limits::new`) only where the time itself is the matter, with the reason beside it (`// clock: matter — ...`).
- **A heavy step waits only while the machine is full (decisions 584 of 2026-12-17, 696 and 700 of 2026-12-18; recorded in entry 1775).** `./dev` has no queue, no slots and no limit on how many builds run. Each compile or test step, every heavy row of a push too, looks at the processors, pauses a random 1 to 5 seconds, looks again and starts when both looks found at least 5 % idle. The rows of one push do this one after the other; programs know nothing of each other, and a landing on this machine waits like all others. In CI each heavy step of a job asks in the same way; only those of a landing or rule 54 run start at once. After 10 minutes the step starts with one thread and a warning; memory and disk only warn (`./dev health`) ([crates/paddock-run/README.md](crates/paddock-run/README.md#the-short-wait)). Otherwise a step runs at normal priority with no job or thread number set (decisions 605 to 607, 613, 652: cargo, nextest, Vitest and Playwright use their own defaults, and a variable you set yourself reaches the command as it is). `./dev run --look` says whether a heavy step would start now: ask it before you start another agent. Run every heavy step through `./dev`: the wait, the log and the hang detector come from it. The queue of the trials is a separate thing.
- **A test that starts a compiler or `cargo build` is in the build class.** Its function name starts with `build_`, and a call to
  `paddock_testkit::build_cost::charge` stands before the code that looks for or starts the build (a test of another name fails under
  nextest with the new name). Each workspace's `.config/nextest.toml` gives the class its budget from a measured cold build
  (docs/benchmarks.md, "test build cost class"); `tools/paddock-dev/tests/it/build_cost.rs` checks the places and the overrides.
- **Git fixtures (rule 102).** A test that needs a git repository builds it once per machine with `paddock_testkit::git_fixture::template` and copies it per test with `copy_tree`.
- **A test that cannot look calls `paddock_testkit::not_measured!` (rule 109, build decision 255, 2026-12-04; ER-33).** nextest has no "not measured" state, so a test that
  prints `NOT MEASURED` and returns passes. The macro prints the line and records the test (name, package, reason, next step) in the file named by `PADDOCK_NOT_MEASURED_FILE`
  (`paddock_env::not_measured`, the one format and reader); the push check's `tests <ws>` rows set it, read it after nextest and are
  `not measured: <n> tests (<names>)`, never passed, and `ci test-cache run` stores no pass for the package of a recorded test. Unset, the call only prints. C188 (a gate, first green run ci.yml trial run 10163 on trial/chore/c188-blocking (2026-12-12);
  `./dev conformance --only C188`) flags a bare `NOT MEASURED` print in test code. In CI `./dev ci step --kind test`, every phase of `./dev ci run` and `./dev ci guardian-as-user` read the file and name the tests; `ci step` with `--must-look` (paddock-dev's tests on Linux and Windows) then ends with 6, not measured.
- **C187 reads the owned-records class (rule 105, user decision 194, 2026-12-01; blocking since its first green run, ci.yml trial run 9973, 2026-12-09; the age-only acceptance is user decision 217, 2026-12-02, in chat).** In production Rust, one function
  that calls `remove_dir_all`, `remove_file` or `safe_remove` and also judges a bare pid or a recorded start (`process`, `is_alive`, `start_time`, `look`, `presence`,
  `recorded_presence`, a `process_start` field) with no `Gone` anywhere is a finding at the delete, and `create_new(true)` beside a name ending `.lock` or `.take` is a finding
  at the create (`tools/paddock-dev/src/check/c187.rs`, `./dev conformance --only C187`). It is lexical: a judgement or a lock name made in another function is its documented
  blind spot, so a finding is a place to read. A delete in the `then` branch of an `if` whose condition reads an age (`age_of`, `age`, `elapsed`, `mtime`, `modified`) and no process rests on age alone and is accepted. A site that is right compares with `Gone` in the same function; there are no waivers and no baseline (ER-41).
- **A reader change adds or updates a replay shape (user decision 96, 2026-11-26).** A change to the CI verdict, reuse, green, fix-items or
  trial readers (`tools/paddock-dev/src/ci_runs/`, `run_scope`) records the real run that shows its shape with
  `./dev ci record-fixture <run>... --name <shape>` and adds or updates its row in `ci_runs/replay.rs`: [docs/testing/ci-replay.md](docs/testing/ci-replay.md).
- Every change ships with tests; every bug fix starts with a failing test. No test measures the
  contrast of the colours in `docs/design-guide.md` until the GPUI kit is on main.
- **No VM or container on this Mac (user, 2026-11-26; docs/rules.md rule 101).** `./dev check --pre-push`
  starts no Docker, OrbStack or Fusion: there is no `clippy-linux`, `tests-linux` or `--warm-linux`. Linux Clippy (`-D warnings`),
  the Linux tests and the orphan guardian's acting tests as uid 65534 are CI's Linux jobs on the Linux runner (ci.yml: the crates job's
  "Orphan guardian as a user (Linux)" step, each app's Linux leg); the Windows Clippy runs here through xwin for `crates`, the active apps that
  opt in (`windowsClippy`) and the developer tool `tools/paddock-dev` (user, 2026-11-26: Windows-only dead code found
  only by CI four times in a day), as heavy rows in parallel with the others and through sccache; Windows tests stay CI's.
  CI's Linux jobs run it too, in landings and trials; at night Windows does, and Linux only for an app without a Windows job (roadmap 2062): `./dev ci windows-files <folder>` gives a job Microsoft's files from one folder of that machine. They never go into an
  image, an artifact, a store or a log, and nothing that we ship is built with them.
  No Clippy of a waiting app runs here (decision 2060 of 2027-01-01, in place of 218 and 229; `./dev check --pre-push --all-apps` runs them by hand). The register (`NOT_RUN` in
  `pre_push/gates/not_run.rs`) names them CI-owned.
  A builder may run the affected Linux tests of its own pushed branch with `./dev ci run-test` (never main; playbook ER-9 amendment, user 2026-11-27); locally only the fast static rows run.
- **A developer's push runs the fast rows and no host test; CI runs the host tests, and landing reads only CI (user decision 550, 2026-12-17; plan `suites-once-in-ci`, branch `perf/land-on-ci-verdict`).**
  A push of commits to `refs/heads/*` (not `main`, not `measure/*`) is the `Developer` shape (`pre_push/push_shape.rs`): it runs the fast rows and shows the rows
  `gate_rows.rs` marks `slow` as skipped. A row is slow only where it has a `CiHome` in `gate_rows::CI_HOMES`: the CI job and step that run the same tests
  (`tests crates` is `crate`: "Tests (workspace, every feature)", `tests tools/paddock-dev` is `paddock-dev`: "Tests", an active app's is its `app` job); a row CI does not run is
  never slow and stays required locally: `text-audits` (CI plans nothing of an inactive app), `member-audits` and `goldens` (CI runs them only when it plans paddock-dev or the
  generator). `tests/it/gate_rows_in_ci.rs` reads `ci.yml` through its YAML
  parser and fails when a home names a job or step that is gone, or a slow kind has none. **The push names what it did not test:** one line, `developer push: NOT tested here: <rows>`,
  with the command that runs them (`./dev check --pre-push --set slow --only '<row>'`), so a green push is never read as tested. **A run by hand does the same as a developer's push
  (roadmap 1800, 2026-12-27):** `./dev check --pre-push` runs the fast rows, names what it left out and leaves no pass record; the full gate is `./dev check --pre-push --set all`. A tag and a
  mixed push stay the full gate, except a push that carries main and another ref, which is refused (`main_guard`). Inactive apps are skipped and named. The Clippy and fmt rows read the workspaces whose own code changed, an `AGENTS.md`, a `README.md` and a file under a `docs/` folder aside (a CHANGELOG, a notices file or a `.txt` still plans them: code can read it): one changed line in each app's AGENTS.md cost 20 minutes of Clippy in train bw.
  **A base needs evidence (review P1-4, ER-33):** a developer's push is measured from the nearest commit of the remote it contains only when that commit is on main, has a pass record or has a complete green CI run; else from main (`nearest_base`). bx's pushes were measured from an unproven branch, saw 0 changed files and skipped the host tests.
- **What a landing needs (user decision 550; ER-8).** `./dev ci landing-held --sha <sha>`: **the complete green CI run on that exact commit, plus rule 54 when it is due** (6, not held,
  while CI is unfinished, missing or unreadable). The Linux tests are CI's Linux jobs on d-gtr9. A job the server marks success with neither a log nor a result record is not measured (P2-1). `ci reuse`, `landing-held`
  and the fix items ask "is this job green" through the one function `job_record::finished` (replay shape `job-record-cut-log`, runs 10523 and 10524). A push check prints a
  per-row table (queued s, run s, concurrent); each row is a step of `run` with its own run log (`./dev runs log pre-push-<pid>-<n>`).
- **The base of a landing and of a push to main (decision 884 of 2026-12-22).** `./dev ci dispatch` (the landing base) and the push's plan and reuse search
  main's commits, newest first, for the first one a complete green run **or a green landing run that ran everything its own change needed** (a smoke set for
  a project its diff reached only through shared files) accepts (`green::find_landing_base_in`; the run's role is landing or main, never a rerun, an `os`
  part, a whole-tree plan or a trial); a tag, a release, the nightly and the verdict's hint "last commit of main with a complete green run of its own diff" keep the complete run (`find_base_in`). A base
  that is not main's newest commit prints one `::warning::` with how many landings old it is and why each newer commit was refused: read the first one,
  in the dispatch output, on the console of `./dev land` and in the landing run's plan log. The FLAKY grade of a landing measures from that same base
  (`green::touched_by_landing`, one search, ER-22); an unfinished manual dispatch is passed over while an older run of the commit is green, a finished red run decides, a landing base whose own base commit has a red run since is refused, a `landing_base` typed on a run that
  declares no landing is no base (`choose_base`: everything). "Complete" is what the run's own plan needed, not always the whole tree (`run_scope::Declared::complete`).
- **Mutation-testing of the diff (user decisions 127 and 143, 2026-11-27 and 11-28).** `.gitea/workflows/mutants.yml` (Linux; a push to main
  after a landing and `workflow_dispatch` with a `base`; report-only; **not in ci.yml**: its shards held the Linux runner and made landings queue
  43 to 62 minutes) runs the pinned cargo-mutants (`mutants_gate::PIN`, `./dev mutants pin`, `cargo install --locked`) `--in-diff` over the Rust
  functions the landing changed in `tools/paddock-dev` and `crates/` (tools/paddock-dev/src/mutants_gate.rs), to find a test or a guard that never
  reaches the code it claims to check. Its plan job lists the diff's mutants (`./dev mutants plan --base <rev>`), chooses at most 60 a landing
  (`MAX_PER_LANDING`, round-robin over the changed functions, deterministic; user, 2026-11-28) and splits them in slices of about 10 (at most 14
  a shard); the shards run as the runners' capacity allows (no `max-parallel`, user decision 652; `./dev mutants gate --base <rev> --shard k/n`), each mutant's tests
  stop at the first failure and its build is incremental. The plan and each shard first end at once while a landing is queued or in CI (`./dev ci
  schedule-skip --any-event`: nothing waits on a slot; a shard that starts after a landing was queued ends at once, and a landing's job waits at most for the shards already running).
  The record job (`./dev mutants record`) names every shard that measured nothing or only part (yielded, cancelled, over a cap, cut short) and
  the mutants over the landing cap as NOT MEASURED, with the base to dispatch again. A MISSED mutant is a
  `::warning::` naming the function and the mutation; timeouts, unviable mutants and a shard that ran out of time are counted apart and never a
  pass. Report-only (`MODE`, no deadline, user decision 526). Locally: `./dev mutants gate --base <rev>` (pin installed by hand).
  Measured: docs/benchmarks.md.
- Before committing, the gates of the affected projects, for example:

  ```sh
  npm ci
  ./dev plan origin/main
  (cd crates && cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings)
  ```

## Before hand-back (Paddock commands)

Run these as well as the touched-file checks, on the merged tree when you hand back a merge, and list in the hand-off which you did not run:

- `(cd conformance && npm test)`: the full conformance tests.
- `./dev ci conformance-args` prints the conformance line of `.gitea/workflows/ci.yml`; run that line over the whole tree, not only the touched files.
- `./dev conformance $(./dev ci conformance-args --host rust)` (zsh: `${=...}`) runs the whole-tree Rust checks (C186 among them) that the JavaScript line does not; run it too.
- After a change to Rust code that only Windows builds: `./dev check dropped-errors --windows` (with `--tool` for `tools/paddock-dev`, `--kit` for `kit/`), C202 for the forms that need the types.
  The push check runs it for this system (row `dropped-errors <workspace>`).
- `./dev gates check`: the gate register (an ignored test needs its gates.toml entry).
- After a change to any `Cargo.toml`: `cargo metadata --locked --format-version 1 >/dev/null` in its workspace and in each workspace whose Cargo.lock lists the changed crate (`grep -l 'name = "<crate>"' $(git ls-files '*Cargo.lock')`, run in each lockfile's folder).
- Send no trial: the landing's own full run is the branch's one run (decision 2100 of 2 January 2027). "Before it lands" above names the cases that get one first:
  `./dev ci dispatch ci.yml --trial <branch> --onto origin/main --max 2h`, after the branch is pushed. It must be green for the
  head you hand back (a head whose only differences are merges of main counts). Say in the hand-off why the change needed one, and name the run.
  Switch no waiting app on for it (decision 2060 of 2027-01-01, in place of 306).
- When the change breaks a name or a shape that apps use, the hand-off has the line of "Shared code" above: "N callers found in waiting apps, M changed, not compiled".
- New tests that may not run on the Mac (they delete, end or start things) run once on a Linux CI machine before the review, not after it:
  `./dev ci run-test --os linux --workspace <ws> --filter '<the new tests>' --stress 1 --ref <branch> --max 1h`.
- To spare the Mac, have Clippy look on the Linux CI machine while you work: `git push origin HEAD:refs/heads/measure/<name>`, then
  `./dev ci run-test --clippy --workspace <ws> [--package <name>] --ref measure/<name> --max 1h`. Push the item's own branch once, at the end: that push looks with Clippy on the Mac again.
  The report says first what was looked at and what was left out (the code for macOS, and for Windows until the image has cargo-xwin). It counts for no push and no landing.
  Take one `<name>` for the whole item: the branch stays on the server, and no agent may delete it.
- Nothing by hand before a push: the push's own hook runs `./dev check --pre-push`. By hand the command runs the same fast rows. `--set all` is the full gate with every host test: never start it on a machine that somebody works on.
- The member audits, the repository-wide audits of tools/paddock-dev (a developer's `./dev check --pre-push` runs the source audits too (not the `graph_` and `tree_` classes) and skips them only when every changed file is under `AUDIT_BLIND` in `tools/paddock-dev/src/pre_push/gates/audits.rs`, the design record's prose; user, 2026-11-28, in chat): `cargo nextest run --profile member-audits --locked --no-tests=fail` in `tools/paddock-dev`.
- A review reads a diff with `git show` and builds only in a scratch copy, never in the author's worktree.
- A design document (ADR, plan, research note) records the branch heads it read (ADR 0091), checks claims about shipped code with `git tag --contains <commit>`, and names every check it relies on as built on origin/main, held on a named branch, or a prerequisite (ADR 0096).
- A loop that runs a command, process, query or request once per item needs a `// per-item: <reason>` comment, and a new bulk command needs a budget test (rule 85, ADR 0108).

## Dependencies and releases

- Prefer permissive, well-maintained dependencies; commit `package-lock.json` and each workspace's `Cargo.lock`; CI uses
  `npm ci`. Renovate (the root `renovate.json`) groups the ordinary updates of a week and keeps one lock PR per
  lockfile.
- Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `ci:`, `chore:`). No Co-Authored-By or AI
  attribution.
- Tags: `v*` for the shared packages (publish.yml), `<app>-vX.Y.Z` per app (Dyno's workflow is `dyno-release.yml`; the others get theirs with the GPUI version, roadmap 1706), never from a
  workstation and never pushed by an agent: request a tag with the `tag` workflow (`.gitea/workflows/tag.yml`), whose release bot
  pushes it. It is a guard rail against mistakes, not a security boundary (any repo writer can dispatch from their own ref;
  single-user setup). ADRs: family ones in `docs/adr/`, an app's in `apps/<app>/docs/adr/` (numbered per app).

<!-- The sections below are docs/blocks (the engineering rules common to every app), copied verbatim;
     `tools/paddock-dev/tests/it/contracts.rs` fails when they drift. Change them in docs/blocks first. -->

## Where logic lives

- **The Rust core is the single source of truth** for data and behaviour: parsing, rules, state machines, configuration,
  analysis and exports. Results are computed in Rust and returned through ports.
- **The window is the presentation layer**: layout, interaction state (selection, zoom, open panels, unsaved form edits),
  rendering and formatting of what the engine returns. It must not re-implement domain rules. If the window needs a
  computation (a preview, a validation, a count), add an engine operation for it. Small purely visual transforms are fine.
- **A stand-in for the engine** exists for tests of a window only. It mimics the contract with plausible data; it
  is never the reference for behaviour, and a feature is not "done" until it works against the real engine.
- **Wire types stay apart from the logic** that produces them.
- Validation that matters is done in Rust; the UI may validate early for convenience, but the engine re-validates.

## Working in parallel (agents)

- Don't run `cargo fmt --all` / `cargo clippy --fix` across the workspace while others are editing; format your own
  files (`rustfmt <files>`). Use a private build folder, passed as `--config build.target-dir=...` (never `CARGO_TARGET_DIR`).
- Before committing, check the subject: `./dev conformance commit-lint --subject "<subject>"` (at
  most 100 characters; detail goes in the body). A rejected commit commits nothing and leaves your staged files as they are:
  shorten the subject and commit again, never amend an earlier commit.
- Commit only complete, owned work. Never commit a workspace `Cargo.toml` listing crates whose sources aren't
  committed. After committing, verify the committed tree in isolation (`git archive HEAD`, then build and test) before
  pushing larger changes.
- macOS-only code is checked and tested on the Mac runner in each landing. Windows-only code is read by the Linux runner in each landing and tested on real Windows after it, every night
  and before a release (roadmap 2144); want to know earlier: `./dev ci run-test --os windows`. Code that needs no platform SDK must at
  least type-check for the other targets (`cargo check --target x86_64-pc-windows-msvc`).

## Style

- Comments only where intent isn't obvious. Rust uses `rustfmt.toml` (max_width 140).
- Windows: colours and sizes from the theme (dark and light), sentence-case texts, verb plus object on buttons.
- No icon fonts and no icon URLs fetched at run time.
- Status colours always come with words; keep colours readable (contrast).

## Working practices

- Flaky or platform-dependent failures cite the vendor's documentation in the commit (ER-28; the bug-fix skill has the steps).
- A fix branch starts by reading the FLAKY note a landing left, `<git common dir>/paddock-pre-push/fix-notes/fix-items.md` (run, test, job and log of each fix item; `./dev land` prints its path): fix each with a failing reproduction first, copy the bullets into docs/lessons.md in that branch and remove the file.
- Research official sources before choosing libraries or relying on another program's behaviour, and record what you
  found and when in the ADR or doc comment. Prefer well-maintained, permissively licensed dependencies.
- Navigate code with Serena's symbol tools (find symbol, references, overview) when they are available instead of
  reading whole files; it saves context and cost.
- Record every benchmark you quote (rule 48): first as a results block in the app's `docs/performance.md` (shared code:
  `docs/benchmarks.md`), then link it from the ADR, plan, CHANGELOG, commit or PR that quotes the number.
- A test waits on the condition, never a fixed number of rounds, and leaves nothing changed behind (rule 49).
- Spend CI only on what a change needs (rule 50): one run per branch head, none while review fixes are pending or for a
  branch already merged elsewhere, none for docs-only changes; branches run the affected plan, full gates once on main.
- A change that touches an app's release path builds that app's installers before it lands on main (rule 54); passing tests
  alone is not enough. Today only Dyno has a release workflow (`dyno-release.yml`); the others get theirs with the GPUI version (roadmap 1706).
- One implementation per mechanism: before you change a mechanism, look in `docs/known-copies.toml` and follow rule 55.
- Slow means two questions (rule 13, merged with 14, 15 and 51): can more threads or workers run it (bounded by the kind of work), and can it be made
  cheaper (less work per item, no repeats, a cheaper algorithm or format, caching, batching, skipping)? Measure both;
  thread counts are Settings with an "Auto" default; a long or bulk operation's design has a "Parallelism and cost" section.
- Never act on a reusable OS name read earlier (rule 53): hold it (handle, job, listener) or verify its identity (pid plus
  start time, `paddock_proc::ProcessId`) immediately before acting; kills go through `paddock_proc` (Clippy
  `disallowed-methods` and C53 check it, ADR 0033). A discovery file that names a pid or port (Dyno's `agent.json`) is
  only a hint: act on it after a held lock or a live connection proves the process is there, and remove it only if it is
  still the same file (same pid and start time).
- Work a person waits for never runs at an OS's starvable background level (rule 52: macOS QoS `BACKGROUND`,
  `PRIO_DARWIN_BG`, `taskpolicy -b`/`-c background`/`-c maintenance`/`-d throttle` and `IOPOL_THROTTLE`; Windows
  background modes, idle priorities and EcoQoS; Linux `SCHED_IDLE` and idle I/O; for a service, launchd `ProcessType`
  `Background` (or `Adaptive` without XPC) and `LowPriorityIO`, systemd `CPUSchedulingPolicy=idle` and
  `IOSchedulingClass=idle`): bulk work (long, with progress and Cancel: walks, scans, compaction, exports) uses
  `QOS_CLASS_UTILITY`, nice 10 or `THREAD_PRIORITY_BELOW_NORMAL`; live work (a person waits on it within a deadline or
  for a screen to fill: requests, probes, a sampler, a page refresh) may use the first two but stays at the normal level
  on Windows; a thread holding a lock that live work waits on is live, or must not hold the lock across slow work; a
  starvable level only for work nobody waits on, with a `conformance: background-qos — <why>` comment (C54).
- Wait with `./dev wait`; never `pgrep -f` on a string your own command contains. `./dev wait --pid <pid> | --file <path> --line <regex> | --run <run log> | --ci-run <id> [--to-end] --max <duration>` always ends at `--max` with an `::error::` and the next step; with `--ci-run` it ends with 5 at the first real red, unless you add `--to-end`; **for a command run through `./dev run` wait with `--run <the run log it printed>` (user decision 422)**: it ends only on `run`'s one final record of that log (exit code, seconds, ran or hung), read through `paddock_run::capture::read_end`, so a line that looks like an ending and a nested run's record never end it; `--file --line` stays for other logs (a `pgrep -f` loop matches its own command line and never ends). One wait at a time per worktree (build decision 260, user 2026-12-04; ER-32): a running `./dev wait` holds a kernel lock keyed by the worktree root (`wait_lock::acquire_worktree`, held for the whole wait and freed by the kernel on any exit, a signal included), and a second one never ends it and is never refused (user decision 738, which replaced decision 403's "supersede": it ended three agents' waits on 2026-12-18): for the same target it joins the running wait and ends with its shared result, for another target it waits for the lock first; either says so in one line naming the running waiter (pid, start time, target, `--max`, time left) and is bounded by its own `--max` (`wait_lock::acquire_worktree_waiting`); a holder that is gone is taken over. A wait in another worktree is unaffected; when it waits for the same event, the later one joins the earlier one and both end with it (roadmap 1877), so watching a CI run never stops its landing.
- Spawn every subagent by role: scout (lookups and CI logs), implementer (well-specified changes), integrator (merges and
  landings), designer, reviewer, researcher (unclear causes and ADRs). The role's definition in the engineering playbook
  (`agents/*.md`) sets its model, so do not name models here. A bug whose cause is unclear goes to the researcher
  first; the implementer fixes it once the cause is known. Do not use a general-purpose agent where a role fits.
