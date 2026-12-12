# Paddock: rules for coding agents and contributors

The Paddock app family in one repository (ADR [0014](docs/adr/0014-monorepo-under-paddock.md)): the shared Rust crates
(`crates/`), the shared UI packages `@decryp7/paddock-ui` and `@decryp7/paddock-e2e` (`ui/`), the conformance, ESLint and
TypeScript presets, the family docs (`docs/`) and the apps under `apps/<app>/`. See README.md.

Read this file and the nearest `apps/<app>/AGENTS.md` (an app's own part: its architecture, where its logic lives, its
own checks). Where they disagree, the rules win, then this file, then the app's.

## Paddock rules (binding)

The family's binding rules are [docs/rules.md](docs/rules.md), the one source (ADR 0014 §9: included here by link, not
copied). Read them before any change; their reasons are in [docs/lessons.md](docs/lessons.md).

## Working in the monorepo

- **Worktrees (rule 2).** Every agent works in its own worktree of `paddock`; make it with
  `./dev worktree add`: a full checkout (`--profile gates`, the default), because conformance, `./dev plan` and
  `./dev gates check` and `./dev plan` read most folders, and a sparse cone makes them stop with an `::error::` line naming the
  missing folders (measurements: [benchmarks](docs/benchmarks.md#2026-11-12-full-against-sparse-worktree-checkout-fixworktree-gates-profile));
  `--sparse` is only for a `--detach` review copy, and `-b <branch>` attaches to a branch that already exists.
  `add` also prints a WARNING (never a refusal) naming another locked worktree, its owner and the shared files when it changes files the new base
  carries or its branch has the same topic (`tools/paddock-dev/src/worktree/overlap.rs`).
  Never work in the main checkout; never `git stash`.
- **A worktree is made ready from one register (user decision 263, 2026-12-04; ADR NEW-worktree-ready).** [docs/prerequisites.toml](docs/prerequisites.toml)
  declares what a fresh worktree lacks (`node_modules`, the sccache wrapper, `ui/dist`, libduckdb, the Debrief test binaries, cargo-about): what each
  provides, how to tell it is there, its setup command and its lock and owner. `./dev worktree add` makes the eager ones (`node-modules`, `sccache-config`),
  `./dev merge sync-member` makes those and what the generators its change makes due `need` before its rows, and
  `./dev worktree ready [--needs <id>,...]` makes any of them by hand, once each under one lock of the worktree. A generator's `needs` names the
  ids; its NOT MEASURED line says `./dev worktree ready --needs <ids>`. **A check never prepares anything (ER-45):** no install, download or build runs
  inside `gen check` or a push row. npm and `ui/dist` go through `./dev deps install` and `./dev deps ui`, never a bare `npm ci`; a machine tool
  (cargo-about) is checked and named, never installed. A new prerequisite is one entry there, not a `setup` string in a check.
  **The entry prepares, before its rows (user decision 356):** every entry that runs gate rows (`./dev check --pre-push`, which the member gate,
  `merge check --gates` and `merge member` start, and `merge sync-member` and `merge ready-check` on their trees) makes the eager prerequisites and
  the `needs` of the generators its change makes due ready through the one function `prerequisites::before_rows::prepare`. A prerequisite it
  cannot make is named by its id with `./dev worktree ready --needs <ids>`, and no row runs (each NOT MEASURED, never "the code does not compile").
- **New rules take their number at landing (user, 2026-11-25).** A branch writes a new rule in docs/rules.md as `NEW-<slug>.` and
  cites it as `rule NEW-<slug>`; the train integrator assigns the next free number when the train lands with `./dev rules number` (user decision 332:
  it numbers the placeholders, replaces every `rule NEW-<slug>` citation, sets the rule field of each check that names one, runs rustfmt on
  the Rust files it changed, then `check lists` and `gen check`; a step of the land-train skill, which lives on `chore/playbook-skills` until
  train f lands). C31 refuses a repeated number and a `rule NEW-<slug>` citation whose placeholder is gone (a hand-numbered rule), and
  warns on a `NEW-` placeholder.
- **Build folders.** One build folder per app per worktree, kept between tasks for the same app (reusing it is what makes
  rebuilds fast). **Get the folder from `./dev worktree build-dir <workspace>`** (it prints `<dev-targets>/<worktree>-<hash>-<workspace>`
  and records it with an owner record linked to your worktree, so `./dev worktree drop`, `clean` and `disk clean` remove it with the
  worktree; a folder you name yourself has no record and nothing removes it, which is how about 520 GiB piled up, user decision 235):
  `cargo ... --config build.target-dir="$(./dev worktree build-dir crates)"`. Pass it to cargo as `--config build.target-dir='<dir>'`,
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
  new kept folder's root without an entry there fails the test in `tools/paddock-dev/src/kept_folders/tests.rs`.
- **The disk cleans itself (user, 2026-11-29; ER-62).** There is no CI job for it: the first heavy `./dev` step of a process starts
  `./dev disk clean --apply --scheduled` detached (nice 10, one lock, never waited for) when the last clean is 7+ days old or the dev disk
  is above 70% used; never in CI or under a test run. Its places come from `git config paddock.worktreeRoot`
  ([docs/dev-setup.md](docs/dev-setup.md#the-disk-cleans-itself-user-decision-2026-11-29-er-62), `tools/paddock-dev/src/disk/self_clean.rs`).
- **Cargo.** There is no root Cargo workspace: `crates/` and each app are their own workspaces, so each app builds with
  its own features and lockfile. Shared crates are path dependencies (`../../../../crates/<crate>` from
  `apps/<app>/app/src-tauri`). Run cargo inside the repo: it reads the root `.cargo/config.toml` (the `decryp7` registry,
  the Windows linker) from the current folder upwards.
- **Rust version.** The root `rust-toolchain.toml` pins the exact version of the CI image (rustup reads it in every workspace;
  `setup-rust` reads it in CI). Upgrading Rust is one change: bump that file, rebuild the CI image, re-capture the
  Rust-tool rows (ADR 0090) and reformat with the new rustfmt. The pinned toolchain starts without extra targets: for the
  Windows lint (`cargo xwin`) run `rustup target add x86_64-pc-windows-msvc --toolchain <the channel in the file>` once.
- **npm.** One workspace and one `package-lock.json` at the root: `./dev deps install` (a clone of the shared, content-keyed cache, or `npm ci` once; `./dev deps ui` does the same for `ui/dist`, [docs/dev-setup.md](docs/dev-setup.md#shared-npm-cache-dev-deps)) or `npm ci` there, never in a package folder; add a
  dependency with `npm install <pkg> -w <workspace>`. Apps use `@decryp7/paddock-ui` from `ui/dist` (built with
  `npm run build -w ui`). Name styles and assets in `angular.json` by package path, never `node_modules/...`.
- **Affected tests (rule 3).** `./dev plan origin/main --explain` lists the projects a change reaches (the
  Cargo and npm graphs, Tauri `frontendDist`, `tsconfig`/`angular.json`/ESLint config paths, declared doc inputs). Run
  those, plus the touched specs. CI runs the same plan; nightly.yml runs everything.
  Only `rust-toolchain`, the root `package.json`, `.npmrc`, `.nvmrc`, `.gitattributes` and `tsconfig/` still mark
  everything; the `[[input]]` entries of `docs/repo-graph.toml` (read through `tools/paddock-dev/src/repo_inputs.rs`) say what every other former global reaches:
  `tools/paddock-dev/src/plan*.rs` mark paddock-dev (the planner's tests are its own; the recorded answers in
  `tools/paddock-dev/tests/golden` are its reference), `.cargo/` and `lint/` the Rust builds (`lint/` also conformance), a `ci.yml` change only
  the jobs whose text changed (everything if the file cannot be split into jobs, uses YAML anchors, its header changed or
  the `plan` job changed), a shared action or a script of `conformance/ci` or `conformance/release` only the jobs and
  workflows that use it, following scripts that import or name it (imports built at run time are not seen), reusable
  workflows to their callers, and ignoring mentions in comments and README prose; an action nobody uses marks everything. A changed script the model owns only as a script (`.sh`, `.mjs`, `.cjs`, `.js`, `.ts`) whose two revisions differ only in comments and blank lines reaches nothing, and `--explain` names it as `comment-only change: <path>` (`commentOnly`; user decision 257, 2026-12-04; `tools/paddock-dev/src/repo_model/comment_only.rs`: tree-sitter-bash for shell, oxc for JavaScript, a string, template or here-document is data, never a comment). A language without a reader (PowerShell, Python), text that does not parse, a script some other node reads as data and one an `adds` input names (a declared reader of its text, e.g. `conformance/src/util`) stay changed.
  `--files` means working tree against HEAD and takes uncommitted files only: a committed workflow, action or traced script cannot be read that way, so it is refused (`<path> is committed; plan it with a base`), never planned as everything; plan committed changes with a base (`./dev plan <base>`), as `./dev check --pre-push` does for a pushed commit or a clean tree. Users that run only
  nightly, on a tag or manually are named as such in `--explain`; the reference apps' browser jobs (`e2e`, `e2e-webkit`) and the
  apps' WebKit legs run only in the nightly, on a `v*` tag and on a manual run with `webkit` (user, 2026-11-24). `./dev plan`
  (`tools/paddock-dev`) is the one planner, the repository graph's (`plan::planned`, user decision 178, 2026-11-30): CI, the gates and the FLAKY grade read its answer, and the rule tables of `plan.rs` and their `--compare` and `--replay` are deleted. Its recorded answers are `tools/paddock-dev/tests/golden`.
- **Integration (integrators).** The train mechanics live in [docs/integration.md](docs/integration.md): dropping a landed train's
  worktrees, the expiry of a gone owner's lock, text audits of an inactive app, the parked merge queue and `merge sync-member`,
  `merge ready-check`, train merges, the old-base block, the hold on a push to main, dispatching, rule 54, the red-nightly hold and the
  push hook's skips. Whatever your role, these stay binding:
  - Never write a train merge by hand: `./dev merge member` makes it.
  - Never dispatch a workflow by a bare API call: `./dev ci dispatch <workflow>.yml --ref <ref> --max <duration>`.
  - Never push to `main` unless `./dev ci landing-held --sha <sha>` says it may land (the pre-push hook refuses it otherwise).
  - Cleanup never removes a locked worktree; the one exception is `./dev worktree clean --landed`, run by the train's integrator (or the
    coordinator) for that train's branches only. Do not add a second liveness test for a lock (ER-22).
  - Never push or delete a rule-54 throwaway ref by hand (the user removes it), and an agent never adds an accepted red to
    [docs/ci-rule54.toml](docs/ci-rule54.toml).
- **Ownership.** [CODEOWNERS](CODEOWNERS) (Go regular expressions, Gitea's syntax) says who owns which paths; a brief
  names the paths its task owns. Shared integration points (`crates/*/src/lib.rs`, `crates/Cargo.toml`, `public-api.ts`,
  `_tokens.scss`, the root `package.json`, `.gitea/`, `renovate.json`, `CODEOWNERS`) are changed by the integrating agent
  only, or by adding a single declared line.
- **Shared code (rules 39, 42, 43).** A shared change and its adoption by the apps land in one change; there is no
  publish-and-consume step. A breaking change to a shared crate or package updates every app in the same change.
- **Workflows are named after their app** (ADR 0014's last amendment): an app with gates on several OS (Debrief, Dyno,
  Pitcrew, Pitwall, Spotter) has `.gitea/workflows/<app>.yml`, its whole CI and its release from an `<app>-v*` tag, whose
  plan job asks `./dev plan --ci --app <app>`; extra jobs are `<app>-<what>.yml` (Debrief's fuzz, bench,
  corpus, mutants). An app whose gates fit one Linux job (the demos) is a leg of ci.yml and releases through
  `<app>-release.yml`. Any of these files marks only its app in the plan.
- **A new conformance check** gets its id from `./dev check new-id --reserve <branch>` (the next free id across all branches and `conformance/reserved/`; it takes the id on origin at once by pushing a ref `refs/paddock/check-ids/C<n>`, which a second agent cannot create, so two agents never get one id; commit the reservation file as the record), never a hand-picked number. A Rust check is one file, `tools/paddock-dev/src/check/c<n>.rs`, that declares itself once in its `impl Check`, plus its `tests/it/check_c<n>.rs`: `build.rs` writes the registry and the test `mod` lines, and `./dev check lists` writes `conformance.rust` and the README table (`./dev gen check` flags a stale list; user, 2026-11-28); nothing names the check by hand but its `docs/gates.toml` entry.
  A live or fixture test of a check that compares a list with the merge base (a baseline, an allow list) judges `check::split_base_findings(&report).1` (`tools/paddock-dev/tests/it/check.rs`), never its own filter of the "shrink-only rule is not enforced here" note: a shallow checkout reports that note, typed as `Finding::base` (a note, or the list's growth) (C186 went red on nightlies 9578 and 9661 without it; user decision 225, 2026-12-03).
  No test picks findings by their message text (user decision 236, 2026-12-03, ER-42): a finding carries the fact in a typed field (`Finding::base`, `outcome`, `severity`, `unwaivable`; `ci_job_model::Part`; the gates' `Finding::sunset` and `register::date_history_by_commit`), and the test selects on it. `tools/paddock-dev/tests/it/check_test_filters.rs` (a member audit) fails on a `filter`, `find`, `partition`, `position` or `retain` over a `message` in the tests of the checks, the job model and the gates; an assertion on wording is not a selection, and a selection that is about words carries `// message-filter: <why>`.
- **A new app** gets `apps/<app>/paddock.ci.json` (`workflow` for its own workflow, or its leg: Cargo workspace,
  prepare, checks, UI commands), a CODEOWNERS line and its workflow. `tools/paddock-dev/tests/it/contracts.rs` checks all three.

## Shared code: `crates/` and `ui/`

- Tokens in `ui/projects/paddock-ui/scss/_tokens.scss` are the single source of truth; components use `var(--pd-...)`
  only. The design guide documents them and the token test measures them; read `docs/design-guide.md` before touching
  either.
- Statuses, accents and densities are string-literal unions; status is never colour alone. Components never throw on odd
  input (empty series, NaN, null): they render a defined state. Every state is designed (skeleton, empty, error with
  Retry). Reduced motion is respected.
- Nothing remote: no web fonts, no CDN, no icon URLs. The CSP forbids `unsafe-eval` and inline style attributes: bind
  styles with Angular style bindings only. Never bind untrusted text with `[innerHTML]`.
- The public API is `ui/projects/paddock-ui/src/public-api.ts` and the CSS custom properties `--pd-*`, `data-theme`,
  `data-accent`, `data-density`. Any change is a CHANGELOG entry; no backward-compatibility shims before Paddock's v1.
- Shared Rust crates have a pure core and a `tauri` feature for the adapter; typed errors, doc comments on public items,
  no `unwrap` on I/O or user data, bounded resources. Coverage: crates >= 90% lines, security code 99% target, report-only for now (llvm-cov and scripts/coverage-gate.mjs run in the nightly, a release's gates and a tag only, never on a train, a branch or a push to main: user 2026-11-26, ADR 0116 D4), components 100%.
- Anchor every ignore rule (`/ui/dist/`, not `dist/`); `node_modules` (no trailing slash, so it also matches a symlink) is the one unanchored rule; conformance C57 fails on any tracked symlink.

## Testing and quality gates

- **One way to run long commands (user, 2026-11-25).** Builds, tests and gates go through `./dev throttle [--stall S] -- <command>` or
  `throttle run [--stall S] <agent> -- <command>` (the old `heavy` names still work for now and print a deprecation line), never wrapped in `timeout` or piped through `| tail`: an outer timeout ends throttle and
  orphans the command it started, and a tail throws away the output you then need. throttle writes the whole output to
  `<dev-targets>/runs/<agent>/<start>-<name>.log`, prints that path first and a summary line (exit code, seconds, ran or hung) last;
  read the log instead of re-running. `--stall S` ends a command that wrote nothing and used no CPU for `S` seconds (exit 81); it is
  off by default, and a value is a hang detector set from a measured quiet gap with a wide margin, never a speed limit (ER-12;
  tools/throttle/README.md, "The run log and the hang detector").
- **The queue orders the work; you do not pause for load (user decision 91, 2026-11-26).** Run every heavy step through `./dev`
  (it goes through throttle) and let it wait: throttle admits by load and memory, queues first come first served, and lets train and
  integrator work go first. Do not hold a step back by hand because the load looks high, and do not poll `uptime` before a build; a step
  that waits says why (`waiting behind train work: <who>`) and ends at its `--queue-max`. Only the coordinator's `./dev load` decides
  whether to *start another agent*. Integrators mark train steps with `--priority train` (`./dev check --pre-push --member-gate
  --priority train [--set slow]`, `./dev gen check --priority train`; `./dev merge check --gates` passes it itself): the step goes before
  normal waiters (tools/throttle/README.md, "Train priority"). A gate row whose `./dev` child takes a slot of its own (`goldens`: `gen check`) passes the priority on and
  gets a status file (`THROTTLE_STATUS_FILE`, `paddock_throttle::status`): the child's queue is waiting, never stuck, and is told from run time in `row-timings.tsv`.
- **E2E and screenshots run on fresh code (guidance; a binding rule is proposed).** A running dev server is reused only with `PW_REUSE_SERVER=1`; default ports derive from the worktree path (`e2ePort` in `@decryp7/paddock-e2e`); a config that consumes `ui/dist` or the css fails at load with "rebuild ui: npm run build -w ui" when they were built from older sources (`build-guard.ts`, content stamps; lessons.md). New Playwright configs use these.
- **A test that starts a compiler or `cargo build` is in the build class.** Its function name starts with `build_`, and a call to
  `paddock_testkit::build_cost::charge` stands before the code that looks for or starts the build (a test of another name fails under
  nextest with the new name). Each workspace's `.config/nextest.toml` gives the class its budget from a measured cold build
  (docs/benchmarks.md, "test build cost class"); `tools/paddock-dev/tests/it/build_cost.rs` checks the places and the overrides.
- **Git fixtures (rule 102).** A test that needs a git repository builds it once per machine with `paddock_testkit::git_fixture::template` and copies it per test with `copy_tree`; a fixture builder with six or more `git` starts per test is a C174 finding (report-only).
- **A test that cannot look calls `paddock_testkit::not_measured!` (rule 109, build decision 255, 2026-12-04; ER-33).** nextest has no "not measured" state, so a test that
  prints `NOT MEASURED` and returns passes. The macro prints the line and records the test (name, package, reason, next step) in the file named by `PADDOCK_NOT_MEASURED_FILE`
  (`paddock_env::not_measured`, the one format and reader); the push gate's and member gate's `tests <ws>` and `overlap-tests <ws>` rows set it, read it after nextest and are
  `not measured: <n> tests (<names>)`, never passed, and `ci test-cache run` stores no pass for the package of a recorded test. Unset, the call only prints. C188 (a gate, first green run ci.yml trial run 10163 on trial/chore/c188-blocking (2026-12-12);
  `./dev conformance --only C188`) flags a bare `NOT MEASURED` print in test code. CI's own nextest steps do not read the file yet.
- **C187 reads the owned-records class (rule 105, user decision 194, 2026-12-01; blocking since its first green run, ci.yml trial run 9973, 2026-12-09; the age-only acceptance is user decision 217, 2026-12-02, in chat).** In production Rust, one function
  that calls `remove_dir_all`, `remove_file` or `safe_remove` and also judges a bare pid or a recorded start (`process`, `is_alive`, `start_time`, `look`, `presence`,
  `recorded_presence`, a `process_start` field) with no `Gone` anywhere is a finding at the delete, and `create_new(true)` beside a name ending `.lock` or `.take` is a finding
  at the create (`tools/paddock-dev/src/check/c187.rs`, `./dev conformance --only C187`). It is lexical: a judgement or a lock name made in another function is its documented
  blind spot, so a finding is a place to read. A delete in the `then` branch of an `if` whose condition reads an age (`age_of`, `age`, `elapsed`, `mtime`, `modified`) and no process rests on age alone and is accepted. A site that is right compares with `Gone` in the same function; there are no waivers and no baseline (ER-46).
- **A reader change adds or updates a replay shape (user decision 96, 2026-11-26).** A change to the CI verdict, reuse, green, fix-items or
  trial readers (`tools/paddock-dev/src/ci_runs/`, `run_scope`) records the real run that shows its shape with
  `./dev ci record-fixture <run>... --name <shape>` and adds or updates its row in `ci_runs/replay.rs`: [docs/testing/ci-replay.md](docs/testing/ci-replay.md).
- Every change ships with tests; every bug fix starts with a failing test. A colour change keeps `npm run test:tokens`
  green (WCAG AA/AAA pairs, CVD separation); change the tokens, not the test.
- **No VM or container on this Mac (user, 2026-11-26; docs/rules.md rule 101).** `./dev check --pre-push` and the member gate
  start no Docker, OrbStack or Fusion: there is no `clippy-linux`, `tests-linux` or `--warm-linux`. Linux Clippy (`-D warnings`),
  the Linux tests and the orphan guardian's acting tests as uid 65534 are CI's Linux jobs on the Linux runner (ci.yml: the crates job's
  "Orphan guardian as a user (Linux)" step, each app's Linux leg); the Windows Clippy runs here through xwin for `crates`, the apps that
  opt in (`windowsClippy`, inactive apps too when the push reaches them: user decision 218, 2026-12-02, and the same for their host-target Clippy, decision 229, 2026-12-03; the rest of an inactive app's rows stay left out) and the developer tools `tools/paddock-dev` and `tools/throttle` (user, 2026-11-26: Windows-only dead code found
  only by CI four times in a day), as heavy rows in parallel with the others and through sccache; Windows tests stay CI's. The register (`NOT_RUN` in
  `pre_push/gates.rs`) names them CI-owned.
  A builder may run its affected Linux tests as ONE CI trial of its own pushed branch (`./dev ci dispatch ci.yml --trial <branch> --onto origin/main`, never main or `train/*`; playbook ER-9 amendment, user 2026-11-27); locally only the fast static rows run.
- **A developer's push runs the fast rows, and the touched host tests detached after it (user decisions 164, 2026-11-29, and 323, 2026-12-08).**
  `./dev check --pre-push` used to run the nextest `ci` profile of every touched Cargo workspace (`tests <ws>`, and `text-audits <ws>`) inside the
  push; they waited 30 to 60 minutes behind train work in throttle's queue and were the main cost of every review round. Now a push of commits to
  `refs/heads/*` (not `main`, not `sync/*`) is the `Developer` shape (`pre_push/push_shape.rs`): it runs the fast rows and shows the rows `gate_rows.rs`
  marks `slow` (`tests`, `text-audits`) as skipped with the reason. When the fast rows are green the hook starts `check --pre-push --refs-from-stdin --set slow`
  **detached** (`pre_push/detached_slow.rs`; its own process group, the normal throttle lane) on the exact pushed commit, in a throw-away worktree of that
  commit, never on what the worktree holds later; the push prints one line with the run's pid and start time and its log path. The run writes the
  slow-row record of that commit (`pre_push/train_split.rs`, `<state>/slow-rows/<sha>.json`, the record `./dev ci landing-held` reads); its last log line is
  the result. **Hold, watch, end (ER-51):** the starter keeps the handle in `<state>/slow-runs/<ref>.json`, one per remote ref; the run removes its own entry
  however it ends (an `EntryGuard`, only if the entry is still its own). A later push of another branch never touches it; the same commit while it lives
  starts nothing; **a newer commit of the same branch cancels the unfinished older run through its handle** (SIGTERM, only while the pid still belongs to
  it: it stops its rows, writes its record as not finished and removes its worktree) and starts a new one; a commit with a green or red record starts
  nothing (ER-49). **The member gate and `merge sync-member` read that record** (`merge_check/member_slow.rs`, the head or a commit it differs from only by
  merges of main or of the train): green leaves out exactly the rows it says passed (`--slow-held-by <sha>`, read again by the gate itself; `overlap-tests`
  and every other row still run on the combined tree), red refuses the member naming the rows, missing or unfinished is not held and the gate runs the rows
  itself, never a pass (ER-33). A person's run with no stdin, a tag, a mixed push and `main` stay the full gate. The 2026-11-29 reason stands (four times a
  branch passed its author's push and failed the member gate on a host test): the test still runs on the pushed commit, only not inside the push. Inactive
  apps are skipped and named. Measured: docs/benchmarks.md, "Host tests in a developer's push" and "Slow rows detached after a developer's push".
- **The train's ER-53 split (user, 2026-11-26).** `./dev check --pre-push --member-gate --set fast` runs every row `gate_rows.rs` does not mark `slow`
  (the host tests) before CI is dispatched; then
  `./dev ci dispatch` prints `run <id>`; `--set slow --cancel-ci-run <id>` runs the host tests beside CI and, on a failure, cancels that
  run (`./dev ci cancel <id>`: the run's own cancel URL only, never the newest run). A slow run records its result for the commit it
  checked; landing (ER-49) is `./dev ci landing-held --sha <sha>`: the complete green CI run AND the green slow rows on the same commit
  (6, not held, while a slow row is unfinished or missing). A run with `--set fast` or `--set slow` leaves no whole-run pass record. The
  Linux tests are CI's Linux jobs on d-gtr9. A push or member gate prints a per-row table (queued s, run s, concurrent) and writes
  `row-timings.tsv` in its log folder.
- **Mutation-testing of the diff (user decisions 127 and 143, 2026-11-27 and 11-28).** `.gitea/workflows/mutants.yml` (Linux; a push to main
  after a landing and `workflow_dispatch` with a `base`; report-only; **not in ci.yml**: its shards held the Linux runner and made trains queue
  43 to 62 minutes) runs the pinned cargo-mutants (`mutants_gate::PIN`, `./dev mutants pin`, `cargo install --locked`) `--in-diff` over the Rust
  functions the landing changed in `tools/paddock-dev` and `crates/` (tools/paddock-dev/src/mutants_gate.rs), to find a test or a guard that never
  reaches the code it claims to check. Its plan job lists the diff's mutants (`./dev mutants plan --base <rev>`), chooses at most 60 a landing
  (`MAX_PER_LANDING`, round-robin over the changed functions, deterministic; user, 2026-11-28) and splits them in slices of about 10 (at most 14
  a shard); the shards run two at a time (`max-parallel: 2`, user 2026-11-28; `./dev mutants gate --base <rev> --shard k/n`), each mutant's tests
  stop at the first failure and its build is incremental. The plan and each shard first end at once while a train is queued or in CI (`./dev ci
  schedule-skip --any-event`: nothing waits on a slot, so a train queued meanwhile finds a slot free and waits at most one shard for a second).
  The record job (`./dev mutants record`) names every shard that measured nothing or only part (yielded, cancelled, over a cap, cut short) and
  the mutants over the landing cap as NOT MEASURED, with the base to dispatch again. A MISSED mutant is a
  `::warning::` naming the function and the mutation; timeouts, unviable mutants and a shard that ran out of time are counted apart and never a
  pass. Report-only until its first green run (`MODE`, review 2026-12-11). Locally: `./dev mutants gate --base <rev>` (pin installed by hand).
  Measured: docs/benchmarks.md.
- Before committing, the gates of the affected projects, for example:

  ```sh
  npm ci
  ./dev plan origin/main
  (cd ui && npm run test:tokens && npm run lint && npm test && npm run build && npx playwright test --project=gallery)
  (cd crates && cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings)
  ```

## Before hand-back (Paddock commands)

Run these as well as the touched-file checks, on the merged tree when you hand back a merge, and list in the hand-off which you did not run:

- `(cd conformance && npm test)`: the full conformance tests.
- `./dev ci conformance-args` prints the conformance line of `.gitea/workflows/ci.yml`; run that line over the whole tree, not only the touched files.
- `./dev gates check`: the gate register (an ignored test needs its gates.toml entry).
- After a change to any `Cargo.toml`: `cargo metadata --locked --format-version 1 >/dev/null` in its workspace and in each workspace whose Cargo.lock lists the changed crate (`grep -l 'name = "<crate>"' $(git ls-files '*Cargo.lock')`, run in each lockfile's folder).
- When your branch touches a shared crate or changes what an inactive app builds (the planner's reach names a release app through a shared crate or an
  inactive app: `./dev plan origin/main <head>`), user decision 306: after the branch is pushed, `./dev merge sync-member <train>` dispatches its ONE
  `ci.yml` trial with those apps switched on (their app legs run on every OS), and `./dev merge check --gates` refuses the member until that trial
  is green for its head (a head whose only differences are merges of main or of the train counts for the plan; the trial is read per sync tip).
  The paddock-proc start-time fix was pulled from trains az and ba because it broke the release gate of an inactive app (Pitwall run 9765, Pitcrew
  run 9811) that its own trial never ran. `--no-rule54 "<reason>"` is the logged escape. List the apps and the trial run in the hand-off.
  **Early notice (user decision 340, 2026-12-09; ER-21, third instance: the paddock-proc fix, `fix/ci-nextest-not-measured` and `feat/setup-tests-seam-accounts` reached the train with no apps-on trial):** a developer's `./dev check --pre-push` has a `rule54` row and `./dev merge ready-check` asks the same of each branch that passes its rows. Both read the planner's reach (`ci_runs::rule54::member::required_apps`, the function the member gate uses) and the trial of the branch's own head, `trial/<branch>`, through the one trial reader (`ci trial-verdict --needs-apps`); a branch that reaches a release app with no green apps-on trial is `rule54: needed (<apps>)`, NOT MEASURED, never a pass, with the next step `./dev ci dispatch ci.yml --trial <branch> --onto origin/main --activate <apps> --max 2h`. In ready-check it is `not measured` for the branch (exit 6). In the push gate the row is **advisory** (`gate_rows.rs`, `advisory_at_push`): a push cannot hold the trial of its own pushed head, so a blocking not-measured row would deadlock: the trial needs the pushed branch and the push would need the trial (the first push of every such branch would stop); the table shows it as `ACCEPTED` by the gate itself (named in the JSON, never logged as a person's override, never a pass), and the exit is unchanged. Only a developer's push and a person's run read it; a landing, a scratch ref, the member gate and `sync-member` skip it with the reason (they read it as decision 306 says). A branch that reaches no such app skips the row.
- `./dev check --pre-push` before every push.
- Last, on a branch for a train: merge `origin/main` into the branch, then run `./dev check --pre-push --member-gate --base origin/main`
  on that head (user, 2026-11-25). The train's member gate reuses its green rows for every workspace only this branch touched; a
  branch behind main has another tree there, so the train runs them again (`.claude/skills/land-train`, step 3).
- The member audits, the repository-wide audits of tools/paddock-dev (a developer's `./dev check --pre-push` runs the source audits too (not the `graph_` and `tree_` classes) and skips them only when every changed file is under `AUDIT_BLIND` in `tools/paddock-dev/src/pre_push/gates.rs`, the design record's prose; user, 2026-11-28, in chat): `cargo nextest run --profile member-audits --locked --no-tests=fail` in `tools/paddock-dev`.
- A review reads a diff with `git show` and builds only in a scratch copy, never in the author's worktree.
- A design document (ADR, plan, research note) records the branch heads it read (ADR 0091), checks claims about shipped code with `git tag --contains <commit>`, and names every check it relies on as built on origin/main, held on a named branch, or a prerequisite (ADR 0096).
- A loop that runs a command, process, query or request once per item needs a `// per-item: <reason>` comment, and a new bulk command needs a budget test (rule 85, ADR 0108).

## Dependencies and releases

- Prefer permissive, well-maintained dependencies; commit `package-lock.json` and each workspace's `Cargo.lock`; CI uses
  `npm ci`. Renovate (the root `renovate.json`) groups Angular and Tauri across workspaces and keeps one lock PR per
  lockfile.
- Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `ci:`, `chore:`). No Co-Authored-By or AI
  attribution.
- Tags: `v*` for the shared packages (publish.yml), `<app>-vX.Y.Z` per app (its `<app>-release.yml`), never from a
  workstation and never pushed by an agent: request a tag with the `tag` workflow (`.gitea/workflows/tag.yml`), whose release bot
  pushes it. It is a guard rail against mistakes, not a security boundary (any repo writer can dispatch from their own ref;
  single-user setup). ADRs: family ones in `docs/adr/`, an app's in `apps/<app>/docs/adr/` (numbered per app).

<!-- The sections below are docs/blocks (the engineering rules common to every app), copied verbatim;
     `tools/paddock-dev/tests/it/contracts.rs` fails when they drift. Change them in docs/blocks first. -->

## Where logic lives

- **The Rust core is the single source of truth** for data and behaviour: parsing, rules, state machines, configuration,
  analysis and exports. Results are computed in Rust and returned through ports and Tauri commands.
- **Angular is the presentation layer**: layout, interaction state (selection, zoom, open panels, unsaved form edits),
  rendering and formatting of what the engine returns. It must not re-implement domain rules. If the UI needs a
  computation (a preview, a validation, a count), add an engine operation and a command for it instead of writing it in
  TypeScript. Small purely visual transforms are fine.
- **The mock backend** exists for browser development and UI tests only. It mimics the contract with plausible data; it
  is never the reference for behaviour, and a feature is not "done" until it works against the real engine.
- Validation that matters is done in Rust; the UI may validate early for convenience, but the engine re-validates.

## Working in parallel (agents)

- Each task owns an explicit set of files; don't edit outside it. Shared integration points (`lib.rs` files, the
  workspace `Cargo.toml`, the wire types and DTOs) are changed by the integrating agent only, or by adding a single
  declared line.
- Don't run `cargo fmt --all` / `cargo clippy --fix` across the workspace while others are editing; format your own
  files (`rustfmt <files>`). Use a private build folder, passed as `--config build.target-dir=...` (never `CARGO_TARGET_DIR`).
- Before committing, check the subject: `node conformance/bin/paddock-conformance.mjs commit-lint --subject "<subject>"` (at
  most 100 characters; detail goes in the body). A rejected commit commits nothing and leaves your staged files as they are:
  shorten the subject and commit again, never amend an earlier commit.
- Commit only complete, owned work. Never commit a workspace `Cargo.toml` listing crates whose sources aren't
  committed. After committing, verify the committed tree in isolation (`git archive HEAD`, then build and test) before
  pushing larger changes.
- Windows-only and macOS-only code is checked and tested on its own CI runner; code that needs no platform SDK must at
  least type-check for the other targets (`cargo check --target x86_64-pc-windows-msvc`).

## Style

- Match the surrounding code: naming, comment density (doc comments on public items, comments only where intent isn't
  obvious), idioms. Rust uses `rustfmt.toml` (max_width 140). Never run `prettier --write` on TypeScript.
- UI: standalone components, signals, OnPush, CSS custom properties for theme tokens (dark and light), accessible markup
  (real buttons, labels, aria-labels on icon buttons), sentence-case copy, verb plus object on buttons.
- UI building blocks: use **Angular CDK** for behaviour and accessibility (menus, overlays, dialogs, listbox, scrolling)
  instead of hand-rolling them, and **Angular Material first** (rule 47: use a Material component wherever one fits), themed through the
  `--pd-*` tokens. Icons are inline SVG registered with `MatIconRegistry`; no icon fonts and no icon URLs fetched at run time (the
  CSP forbids it).
- Status colours always come with words; validate colours for contrast and colour-vision deficiency.

## Working practices

- Flaky or platform-dependent failures cite the vendor's documentation in the commit (ER-28; the bug-fix skill has the steps).
- Research official sources before choosing libraries or relying on another program's behaviour, and record what you
  found and when in the ADR or doc comment. Prefer well-maintained, permissively licensed dependencies.
- Navigate code with Serena's symbol tools (find symbol, references, overview) when they are available instead of
  reading whole files; it saves context and cost.
- Delegate mechanical or well-specified work (refactors with a precise spec, test scaffolding, docs) to cheaper models.
  Keep architecture and review on the main model.
- Share first (rule 42): check Paddock's crates and packages before writing anything an app copy would duplicate.
- Record every benchmark you quote (rule 48): first as a results block in the app's `docs/performance.md` (shared code:
  `docs/benchmarks.md`), then link it from the ADR, plan, CHANGELOG, commit or PR that quotes the number.
- Specs never wait a fixed number of event-loop turns and never leave a patch behind (rule 49): wait on the condition
  (Debrief's `openDialog()` in `testing/helpers.ts`), never let an optional chain perform a test's
  action, and patch a prototype only with `vi.spyOn` (restored after each test).
- Spend CI only on what a change needs (rule 50): one run per branch head, none while review fixes are pending or for a
  branch already merged elsewhere, none for docs-only changes; branches run the affected plan, full gates once on main.
- A change that touches an app's release path builds that app's installers before it lands on main (rule 54): the batch
  dispatches `<app>-release.yml` with gates on and the bundle built, once per train or batch that touches the release path;
  passing tests alone is not enough.
- One implementation per mechanism (rule 55): a mechanism listed in `docs/known-copies.toml` is fixed in its canonical
  implementation and every copy in the same change, each with a failing test first, or names the copy it skipped, and why, in the commit body; a freeze does not stop such a fix; a new copy needs its entry and a delete-by tag, an entry leaves
  with its files, and a date moves to a later release line only with the user's approval; a reached delete-by tag is a warning, not a tag block (user, 2026-11-11); no check enforces it, the reviewer and the steward check the register by hand (the `reland-rule` pair, merge_check::reland and commit-lint, and the register's shape are the only things tests read from it).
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
- Wait with `./dev wait`; never `pgrep -f` on a string your own command contains. `./dev wait --plock <name> | --pid <pid> | --file <path> --line <regex> | --ci-run <id> --max <duration>` always ends at `--max` with an `::error::` and the next step (a `pgrep -f` loop matches its own command line and never ends). One wait at a time per worktree (build decision 260, user 2026-12-04; ER-32): a running `./dev wait` holds a kernel lock keyed by the worktree root (`wait_lock::acquire_worktree`, held for the whole wait and freed by the kernel on any exit, a signal included), and a second one from the same worktree is refused at once with one `::error::` line naming the running waiter (pid, start time, target, `--max`, time left); a wait in another worktree is unaffected, and a holder that is gone is taken over.
- Spawn subagents by role: implementer (Sonnet, mechanical), designer, reviewer, researcher (Opus).
