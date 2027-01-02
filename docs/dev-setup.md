# Developer machine setup

One setup for every Paddock app (Debrief, Pitcrew, Pitwall, Spotter, Dyno, and later Sighter and Pacenotes). Each app's
`docs/development.md` adds only what is specific to it (for example Debrief's libduckdb). The binding way of working is in
[rules.md](rules.md); this page is how to get a machine ready for it.

## A new or moved PC: clone, `./dev setup`, paste keys

`./dev setup` makes a development PC ready by configuration alone (ER-62; user decision 2026-11-30, in chat). Clone the repository,
export a Gitea token (`GITEA_TOKEN`) that can read it, and run, in the checkout:

```sh
./dev setup --dev-targets <folder on the data disk>   # asks for the S3 keys without echo; or --keys-from-stdin (id, then secret)
./dev setup --check                                   # only verifies; writes nothing
```

It reads the site settings from the repository's Gitea **variables** through the API (the S3 endpoint and bucket; secrets are not
readable that way and never asked of the API), merges them into `~/.config/paddock/sccache-s3.env` (lines it does not model are kept;
mode 0600; the two S3 keys are asked for once, only when the file holds none, and never reach the repository, a log or its output), sets
`git config --local paddock.worktreeRoot <dev-targets>/wt` after checking the folder exists and is writable, runs `./dev hooks install`,
then prints a checklist: the S3 probe, `./dev disk check`, `./dev load`, the hooks and the worktree root, each `already set`, `set` or
`MISSING` with its next step. A second run changes nothing. The endpoint is the repository variable `PADDOCK_SCCACHE_S3_ENDPOINT`
(Settings, Actions, Variables): set it in Gitea when `setup` says it is missing. `scripts/setup-dev.sh` below checks and installs the
tools; `./dev setup` does the machine's configuration.

Check a machine, and install what is missing on macOS, with:

```sh
scripts/setup-dev.sh            # reports what is present and what is missing; changes nothing
scripts/setup-dev.sh --install  # macOS: installs the missing tools, then reports again
```

## Tools

| Tool | Why | macOS | Linux (Debian/Ubuntu) | Windows |
| --- | --- | --- | --- | --- |
| Rust stable + `rustfmt`, `clippy` | every app | [rustup](https://rustup.rs) | rustup | rustup |
| `x86_64-pc-windows-msvc` target | type-check Windows code from a Mac or Linux | `rustup target add x86_64-pc-windows-msvc` | same | n/a |
| Node.js (each app's `app/.nvmrc`) + npm | the JavaScript conformance checks, scripts | nvm | nvm | nvm-windows |
| the system's C toolchain | Rust links with it | Xcode Command Line Tools | `build-essential pkg-config` | MSVC Build Tools |
| `sccache` | one Rust build cache shared by every checkout and worktree | `brew install sccache` | `cargo install sccache --locked` | same |
| `cargo-nextest` | faster, isolated Rust test runs; flaky-test report | `brew install cargo-nextest` | `cargo install cargo-nextest --locked` | same |
| `cargo-deny`, `cargo-llvm-cov` | licence and advisory gate, coverage | `cargo install --locked cargo-deny cargo-llvm-cov` | same | same |
| `cargo-hakari`, `cargo-machete` | one feature set per dependency, unused dependencies | `cargo install --locked cargo-hakari cargo-machete` (or the prebuilt release binaries) | same | same |
| gitleaks, the version of `.gitea/actions/gitleaks` | the push check searches the commits and the files that they changed for secrets (`./dev check secrets`); without it the push is not measured | the release archive, its SHA-256 checked, unpacked by hand into `<dev-targets>/tools-local/gitleaks-<version>/`, or on `PATH` | same | same |
| Docker (or OrbStack) | run the Linux CI image locally before pushing | Docker Desktop or OrbStack | docker | Docker Desktop |
| Chrome for Testing (pinned) | tests that drive a real browser; never the installed Google Chrome (rule 7) | `conformance/ci/install-test-browser.mjs` sets `CHROMIUM_TEST_PATH` | same | same |

## Git hooks

Run `./dev hooks install` once per clone (from any worktree; it is shared) and again after the tool's hook changes. It puts the tracked
`tools/githooks/pre-push` in the shared hooks folder: git's own pre-push hook, which runs `./dev check --pre-push --refs-from-stdin` on
every push that sends or deletes something, and so the guard that refuses a push to `main` unless `./dev ci landing-held` says it may land (ER-49). It does not set
`core.hooksPath` and leaves `commit-msg` and the other lefthook hooks (`npx lefthook install`) alone; a pre-push file that is not ours
(lefthook's old stub, or any other) is kept as `pre-push.old`. pre-push is not in `lefthook.yml` on purpose: lefthook skips a pre-push
hook whose own list of pushed files is empty, which is the case for a sha pushed from a checkout at its upstream. `scripts/setup-dev.sh`
reports a missing or different hook, and a person's `./dev check --pre-push` prints a `::warning::` for one.

The command also puts a copy of the tool beside the hook (`<git common dir>/paddock/hooks/`). lefthook's `commit-msg` asks it about each commit message, so that
a commit needs neither Node nor code that compiles; without it `./dev` of the worktree is asked ([tools/githooks](../tools/githooks/README.md)). The pre-push hook asks it for main's tool when a red proof (`measure/*`)
is pushed, so run it from a checkout of `origin/main`, without `--local`. Nothing runs it by itself. Until it has run, the older hook starts the worktree's own
tool. That tool refuses a red proof only when its branch already holds this change (roadmap 1810); an older branch is still checked by its own tool.

## Tab completion in your own shell

`./dev completion zsh` prints what zsh needs to complete `./dev`: commands, options, the numbers of the roadmap with their titles, branches
and the newest CI runs (those need `GITEA_TOKEN`). It changes no file of yours. Try it in one terminal, from the repository:

```sh
eval "$(./dev completion zsh)"
```

To keep it, write it into a file of your own and read that file in your `.zshrc`, behind the line with `compinit`. Tab asks the copy of the
tool that `./dev hooks install` put into the repository, so it never starts a build; after new commands have landed, run that again.
To take it back, close the terminal, or delete your file and its line in `.zshrc`.

## Where things live

Code, scripts and docs never name a disk (rule 40): a disk gets renamed or replaced, and a hard-coded path then goes
stale without a sound (on 2026-11-14 the dev data moved disks, and the guards, the VM scripts and the dev tool's defaults all
pointed at disks that were gone). Tools derive every folder from one setting per machine, `git config paddock.worktreeRoot`
in the main checkout (repo-local, so every worktree sees it), and fail with an `::error::` and this next step when it is not
set. This section is the one place that names this machine's layout; everything else writes `<dev-targets>` or `<dev disk>`
and links here.

| Name | What is there | How the tools find it |
| --- | --- | --- |
| `<dev-targets>` | worktrees (`wt/`), build folders, agent scratch (`scratch/<agent id>`), `sccache`, `paddock-dev-home`, the disk index `.paddock-disk.sqlite`, the run logs of `./dev run` (`runs/<name>/`) and its state (`run/`), the shared npm cache `cache/npm` | `PADDOCK_DEV_TARGETS`, else the parent of `paddock.worktreeRoot`, else of `PADDOCK_WORKTREE_ROOT` |
| `<dev disk>` | the folder that holds `<dev-targets>` | the parent of `<dev-targets>` |
| `<trial folder>` | the tool's own clone and askpass program for `trial/*` refs and rule 54's throwaway refs (`ci dispatch --trial`, `ci trial-prune`, `ci rule54`) | `--trial-dir`, else git config `paddock.trialDir`, else `PADDOCK_TRIAL_DIR`, else `<dev-targets>/trials` |
| `<dev disk>/vm-data` | the Tart images `tart-from-home` of the service smoke | `PADDOCK_VM_DATA`, else derived |
| `<dev disk>/ci/locks/test-machines` | a lock folder of the test machines, which are gone; the queue of the trials (`ci-dispatch-queue`) stands beside it | `PADDOCK_VM_LOCK_ROOT`, else derived |
| the main checkout | `paddock`, with `engineering-playbook` next to it | the folder that holds the git common directory |

The derivation is `tools/paddock-dev/src/places.rs`; scripts ask `./dev places` (`--get <name>` for one folder, `--pinned` to
ignore every environment variable).

**Probes read this machine for real, tests never do (ER-14).** `./dev probe list` names the diagnostics that read the developer's own machine (its
mounts, Full Disk Access, login items, sockets, the credential store) and those that need a test machine or an administrator (`elevated-vm`, printed as
"elevated, not measured"); `./dev probe run <name>` runs one by hand, never in CI. The table is `tools/paddock-dev/src/probe.rs`; the code of a probe is
an `#[ignore]`d test that only this command runs. A probe needs no register entry (user decision 476): `./dev gates check` (C100) reads the
probe table `PROBES` as the proof that the test is run, so its test carries no `[[ignored]]` entry and no date; an entry that still names it is a finding, and so is
a `PROBES` row whose test does not exist or is not `#[ignore]`d (a test that returns at once without the probe's own variable, `model-replay`, counts as its gate). A
probe takes its variables from the caller's environment, which the child inherits (ER-47): `./dev probe list` names each one (`required` or `optional`), and a
required one that is unset stops `probe run` before it starts (`MODEL_REPLAY='<path>' ./dev probe run model-replay`).

The Mac mini's layout since 2026-11-14 (one SSD for all dev data; media and backups are on another disk, which no tool reads):

| Name | Folder |
| --- | --- |
| `<dev disk>` | `/Volumes/vault-dev` |
| `<dev-targets>` | `/Volumes/vault-dev/dev-targets` (`paddock.worktreeRoot` = `/Volumes/vault-dev/dev-targets/wt`) |
| the main checkout | `/Volumes/vault-dev/dev.decryptology.net/paddock` |

After a disk move: move the folders, run `git config paddock.worktreeRoot <new dev-targets>/wt` in the main checkout,
update the shell profile's `SCCACHE_DIR` and `PADDOCK_DEV_HOME`, and change the table above. Nothing else names the disk.

### The disk cleans itself (user decision 2026-11-29, ER-62)

No CI job and no CI variable cleans a developer's disk: the machine does it, once a day and however full the disk is (roadmap 1116 and 1734).

**What goes.** Folders with nothing written in them for 7 days that nobody uses:

- the build folders of our tools, with an owner record, and folders directly below `<dev-targets>` that hold nothing but cargo's output;
- `target` and `node_modules` inside a worktree in which nothing at all was written for 7 days. The next build there starts cold;
- the folders of temp folders that tests ran in (`<dev-targets>/tt`), and the declared leftovers in the system's temp folder.

**What never goes.** A worktree, a branch, a source or a commit. The clean lists the worktrees that are 7 days old with their size; remove
one that nobody needs with `./dev worktree drop <path>` (a locked one first needs `./dev worktree release <path>`).

**What it asks,** right before each delete and in the function that deletes (`tools/paddock-dev/src/safe_remove/leftover.rs` has the table):
is it ours, is it old, does a process, a build, a lock, an agent's claim or a landing use it or its worktree, and is there a repository in it.
An answer that cannot be had keeps the folder. In `tt` only a repository that leads outside (a server, a path, a worktree) keeps it, so files
without a repository and a repository that never got a remote go 7 days after the last write: keep nothing there that you need.

**How it goes.** A folder that is not old is passed over without being locked. In an old one the clean takes cargo's locks and the lock of the
landing slot, asks everything again, moves the parts to `<dev-targets>/tt/removing-...` and asks once more whether somebody uses them: if so,
everything is moved back, else the locks are given back and the parts are deleted there. A clean that is stopped leaves a folder in `tt` that a
later clean removes after 7 days. An entry that cannot be deleted keeps only itself: the message names it, says whether a later clean can help and
prints the command that deletes it. The prune at 85 % goes the same way (`tools/paddock-dev/src/safe_remove/away.rs`).

**What starts in the folder at that moment** never works with half of the files. A cargo build waits for the clean's second look at the times
and the move, not for the delete, and then builds from the start: under a second in a folder of 156,000 files on the CI machines, a few seconds
more on a busy machine ([measured](benchmarks.md#what-a-build-waits-for-while-the-clean-removes-its-folder-2026-12-25-disk-daily-clean)). A
landing asks for half a second and then takes the next slot; when no other is free it ends and says so. The clean holds a slot only while it
looks at a build folder of it in which nothing was written for 7 days. The slot itself may be in daily use: a build folder of Debrief there
gets old when no landing reaches Debrief. The lock files stay in the folder, so that two builds never write into it at once,
and so do cargo's marks and the owner record: a few bytes. npm and test runs have no such lock: one that started just before is seen, and its
folder is moved back; one that starts later makes a new folder. One started in that moment can fail and is then run again.

**What it says.** One line for each folder: what went, what is left and why it stays. A folder without an owner record that holds anything but
build output is somebody's; it stays, and the report names it. When only the lock files of a folder without a record are left, nothing removes
them: delete the folder by hand when nobody builds there. How much of a `node_modules` comes free is not known: it may share its space with the
npm cache, so its line says "at most".

**What it leaves to you.** A folder recorded as scratch, whose maker was killed, stays and is named. `<dev-targets>/mutants` (runs of
`./dev mutants`) is not looked at, as before: delete what a killed run left there by hand.

**When it runs.** The first heavy `./dev` step of a process (every gate row, build and test run goes through
`run_step::run`) reads two stamps from the disk index (`<dev-targets>/.paddock-disk.sqlite`, table `meta`). When the last
clean finished a day ago or more, it starts `./dev disk clean --apply --scheduled` detached, at nice 10, and goes on: it never waits for the
clean and never fails the step. Only main's tool starts it; the tool of a branch says that one is due. It never runs in a CI job (`CI`,
`GITHUB_ACTIONS` or `GITEA_ACTIONS` set) and never under a test run (`PADDOCK_TEST_RUN`, nextest, `cargo test`); a test run that starts one by
hand is refused for every folder outside the temp folder, in the function that deletes. One lock
(`<dev-targets>/disk-clean-lock`) is held by every clean and by the prune at 85 % that starts by itself; `./dev health check` by hand takes
none, and each folder's own locks keep the two apart. A clean that started in the last 6 hours
is not started again whatever its outcome. A stamp more than an hour ahead of the clock counts as none. Its log is `<dev-targets>/disk-clean-last.log`, and `./dev health` says when the last one finished.
`./dev disk clean` shows what would go and `./dev disk clean --apply` does it now. On Windows it only shows: there it is not known what other
processes have open. Everything is derived from `git config paddock.worktreeRoot`; a new or moved machine needs only that.

Others do much the same: Cargo clears its own download cache once a day, Gradle its caches once a day with 7 days for a project's, and
systemd clears `/tmp` daily after 10 days without use and skips what is locked (read on 25 December 2026). Cargo does not clean `target`
(cargo issue 13136), and `cargo-sweep` and `cargo-clean-all` do not say that they protect a build that is running, so this one is our own.

## Shared npm cache (`./dev deps`)

`npm ci` is done once per content key, not once per worktree. `./dev deps install` gives the worktree its
`node_modules` (the root's and each workspace's): a copy-on-write
clone (APFS `clonefile` through `cp -c`, a reflink where the file system has one, else a plain copy) of an entry in
`<dev-targets>/cache/npm/`, or the one `npm ci` that makes the entry. A clone is a real folder of its own, never a link into the cache,
so programs resolve ordinary paths and no worktree can change another's. `./dev worktree add` makes `node_modules`
through `./dev deps install` (the `node-modules` prerequisite of docs/prerequisites.toml: a clone on a warm cache, the one `npm ci` that fills the
cache on a cold one, waited for under the cache's own per-key lock). A generator's NOT MEASURED line names `./dev worktree ready --needs <ids>`,
never `npm ci`.

- **Keys.** `package-lock.json`, the Node version and the platform. A changed lockfile is a new key (a miss), never an edit of an old entry.
- **Owner, lock, size, eviction (ER-51).** Owner: `./dev deps` (`owner.json` in the folder). One kernel file lock per key
  (`<name>.lock`), exclusive while an entry is built and stored, shared while one is only cloned out, so two builders of one key
  build once and an entry is never read half made. An entry is made in a staging folder and renamed into place; `entry.json` records
  its folders and file count, and an entry that fails the check is removed and rebuilt. Cap 10 GiB (`PADDOCK_DEPS_CACHE_MAX_GIB`);
  over it, the least recently used entry (folder modification time, set on every hit) goes first, never the one just used or one
  whose lock is held. Every deletion goes through `safe_remove`.
- **Measurements:** [docs/benchmarks.md](benchmarks.md#2026-11-26-shared-npm-and-uidist-cache-featnpm-ui-cache).

## Environment

Put these in the shell profile (`~/.zshenv` on macOS):

```sh
export SCCACHE_DIR=<dev-targets>/sccache   # on the dev disk ("Where things live" below), not the system disk
export SCCACHE_CACHE_SIZE=60G       # the default 10G is too small for several apps
```

Do not export `RUSTC_WRAPPER` in the profile: `eval "$(./dev sccache env)"` sets it per shell (a shim, below), and a profile value of `sccache` makes `./dev` decline its own. The shared compile cache's hit rate is `sccache --show-stats`.

**sccache.** One server per user serves every checkout and worktree; the cache lives on the big volume
(`SCCACHE_DIR`: `<dev-targets>/sccache`, next to the per-worktree target folders; see "Where things live"). It caches
the dependencies (registry crates, build scripts' C code), which is most of a cold build of a new worktree. It cannot
cache the workspace's own crates in a debug build (incremental) or any link, so an edit-and-test cycle gains nothing
from it. When `sccache --show-adv-stats` stays at 0 requests while builds run, or its line `Effective cache mode` is missing (then no server answered,
and the zeros are made up), the server is broken: `sccache --stop-server`
(the next build starts it again with the current environment) and check that `RUSTC_WRAPPER` and `SCCACHE_DIR` are set
in the shell that builds. A server started from a shell without `SCCACHE_DIR` writes to `~/Library/Caches/Mozilla.sccache`
on the system disk.

sccache hashes every `CARGO_*` variable into its cache key, `CARGO_TARGET_DIR` included, so worktrees with different target
folders share no entries when the folder comes from the environment (the registry crates then miss in every one). Set the
folder with `--config build.target-dir=...` or `build.target-dir` in a `.cargo/config.toml` above the worktree instead; CI
passes `--config` on every cargo step. Never put a script between cargo and sccache: on Windows a `.cmd` runs through cmd.exe,
whose 8191-character command line limit rustc's arguments for a large crate (windows-sys) exceed. The workspace's own path crates still
key on their checkout path (`CARGO_MANIFEST_DIR`); a symlink does not help, cargo uses the physical path.

CI's build-folder action also remaps the build folder to one fixed name (user decision 142, 2026-11-28): its `.cargo/ci.toml` holds
`[target.'cfg(all())'] rustflags = ['--remap-path-prefix=<build folder>=/paddock-target']`. A build script's `OUT_DIR` is inside the
build folder and serde_core embeds the path of the generated file it includes, so a rlib built in slot s3 differed from the same one
built in s1, and so did the sccache key of every crate that depends on it (docs/benchmarks.md, "sccache build-folder remap"). Only the
build folder is remapped, never the sources, so panics and backtraces keep their source paths. It is rustc's stable flag; cargo's
`trim-paths` is still unstable (`-Z trim-paths`) and would remap the sources too. The `target.<cfg>` table is deliberate: cargo uses
one source of rustflags and a matching `target.<cfg>` entry (the root config's Windows `+crt-static`) beats `build.rustflags`, while
all matching `target.<cfg>` entries are joined. Developers' worktrees write no `ci.toml` and are not remapped.

### Local sccache

Agents' builds use one local sccache 0.22.0 (the CI pin and checksums, `tools/paddock-dev/src/ci_setup_rust.rs`), set by Paddock's
tools and never by your shell profile (user decision 2026-11-16; docs/research/sccache-basedirs-2026-11-16.md):

- **The switch from 0.20.1 to 0.22.0 (decision 826 of 2026-12-20).** The running server keeps its release until `./dev sccache restart`.
  The restart first puts this release's shim, its launcher copy (`<tools>/sccache/<version>/<key>/launch`, a copy of the tool that pins the
  release), the file `launcher` and the shared configuration (`<worktree root>/.cargo/config.toml`) on the pinned release, so a compile
  that arrives while the server is down starts the pinned release and not the one the main checkout pins. It asks and stops the running
  server with the program it runs (a 0.22.0 client cannot read a 0.20.1 server's `--show-adv-stats`: exit 2), waits for compiles in flight,
  starts the pinned one and then checks what holds: the program on the port, the launcher file and the configuration. A server of another
  release on the port after the start is a failure with its next step, never a success. Unreadable statistics stop nothing and are never
  reported as "busy". **Right after the switch, merge main into every active worktree.** A tool that still pins 0.20.1 loses its own wrapper beside a 0.22.0
  server: once that server has compiled something, the 0.20.1 client exits 2 on `--show-adv-stats` ("Mismatch of client/server
  versions?") and its `sccache env` turns the cache off ("building without the compile cache") and exports no wrapper. Compiles that
  still reach the server through a shim can still hit (the 0.20.1 client and the 0.22.0 server share entries), but such a worktree is not
  set up for the cache until main is merged into it. A 0.20.1 shim that still runs reads the launcher file, which an old tool rewrites to
  the main checkout's old `./dev` when it prepares; the 0.22.0 tools write it back.
- `eval "$(./dev sccache env)"` installs the pinned release into `<PADDOCK_DEV_HOME or ~/.paddock-dev>/tools/sccache/0.22.0/` (never
  `~/.cargo`), starts the one server on the default port 4226, and prints `export RUSTC_WRAPPER=...` lines for that shell. Run it
  once per machine to install; the push gates and `./dev gen check` then use the installed copy by themselves and never download.
- **A branch never changes what the others use.** Each text of the shim has a folder of its own, `<tools>/sccache/<version>/<key>/`, named
  after the hash of that text. The gates of a worktree use the shim of their own tool. What all worktrees share (the configuration below and
  the file `launcher`) stays as long as the shim or program it names is there, whoever runs `./dev sccache env`; only `./dev sccache
  restart` in the main checkout moves it. In another worktree the same command restarts the server and leaves these files as they are.
  So run it once from the main checkout after a change of the shim has landed, and also after a change of the code that starts the
  server: the program `launch` beside the shim is a copy of the tool, and only this command replaces it.
- **Always on, in any shell.** Agents' Bash tool starts a fresh shell for every command, so an `eval` per shell never held (2026-11-26:
  the live server had 0 compile requests in three hours of builds). `./dev sccache env` therefore also writes, when there is none that works,
  `<worktree root>/.cargo/config.toml` (first line marks it as this tool's; a file of somebody else's is never touched) with
  `[build] rustc-wrapper = "<shim>"`. Cargo reads the `.cargo/config.toml` of every folder above where it runs, so every cargo in every
  worktree, `./dev`'s own build included, compiles through the shim in any shell; the environment's `RUSTC_WRAPPER` still wins (cargo's
  rule: CI's own, whose checkouts are not below this root, and a developer's). It is a machine file, not a line in the repository, because
  Windows cannot start an extensionless script as `rustc-wrapper` (and a `.cmd` file is CRLF, which a shell script cannot be, ER-61). The
  shim sends a rustc compile to sccache only when our server listens on the port; with none, the launcher recorded in
  `<tool cache>/sccache-run/launcher` (the primary checkout's `./dev`, which stays; never a run's own held binary, which is removed when the
  run ends) starts ours (one start at a time, `start.lock`), and when it is still down the compile runs plain
  rustc, so a build never fails because of the cache. To switch it off, delete the file.
- The server starts with `SCCACHE_BASEDIRS` (sccache 0.20: the longest matching base is stripped from every path in a Rust compile's
  key) naming exactly this repository's worktrees, the main checkout included (`git worktree list`, wherever they live; never a
  sibling folder that is another repository), and `SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS=CARGO_MANIFEST_DIR,CARGO_MANIFEST_PATH`
  (crates that bake those into their output stay per checkout). One server serves every worktree and reads the list only when it
  starts, so `./dev sccache env` records what the server started with (`<tool cache>/sccache-run/start-stamp`: the bases and the key
  prefix) and, when the worktree list or the prefix changed, stops our server through its own client (`sccache --stop-server` on our
  port, never a kill) and starts it again once; a server that is not ours is never touched, and builds keep going during the restart
  (`SCCACHE_IGNORE_SERVER_IO_ERROR`). Only `./dev sccache env` restarts; the push gates never do. `./dev worktree add` runs it for the new worktree
  (the `sccache-config` prerequisite of docs/prerequisites.toml, user decision 263, 2026-12-04), which is what puts the worktree into the
  list; `eval "$(./dev sccache env)"` is only for exporting the variables into one shell.
- **A server that accepts but answers nothing (decision 815 of 2026-12-20).** Before a build the tool sends one tiny real compile through
  the server, in the server's own environment (20 s limit, `local_sccache/probe.rs`; a server that answered less than 30 s ago is not asked
  again, and the answer counts only when the listener is still the same process). No answer: this build runs without the cache with one
  warning that names `./dev sccache restart` (run it from the main checkout), the shim honours `PADDOCK_SCCACHE=off` and a
  `bypass-<port>` file (10 minutes; one stderr line per window; a file dated in the future counts as none) in `<tool cache>/sccache-run`,
  and the next tool start goes straight to uncached while the file is fresh. A restart or a fresh start clears it. Every probe failure and
  bypass is a line of `<tool cache>/sccache-run/events.jsonl`. A test compile that waits behind a queue is not a failure: when it gets no answer, two statistics answers are compared, and finished work that moved (`probe-busy`) sends only that one build uncached, with no file written. Nothing here stops or restarts a server; restarting a server proven stuck
  follows in its own change.
- sccache hashes every `CARGO_*` variable of a compile into its key, and CI's setup-rust exports `CARGO_INCREMENTAL=0` and `CARGO_TERM_COLOR=always`
  to every job with the cache. The wrapper shim exports the same two for a rustc compile (`CI_KEY_ENV` in `local_sccache.rs`), so a local key equals CI's and a build here
  reuses what CI stored (docs/benchmarks.md, "Local keys against CI's"); your shell and cargo's output are unchanged.
- It is off, with one `::warning::` line and a build without the cache, when sccache is not installed, the server does not
  start, or a server on the port uses another cache. The server runs in its own short folder (`<tool cache>/sccache-run`, also its `TMPDIR`, working folder and error log
  `sccache.log`; short because macOS caps socket paths at 104 bytes), never in a job's or an agent's scratch folder, which a job deletes. It
  never exits on its own (`SCCACHE_IDLE_TIMEOUT=0`; stop it with `sccache --stop-server`), so a build that finds none cannot replace it
  with one that has the build's environment. It is started before a step (the gates, `./dev run`, in CI setup-rust) and carries no mark of
  who started it, so the end of a step does not reach it, and nothing keeps a list of programs to spare. In CI a job has a server of its
  own, which ends with the job: it carries the runner's mark (`RUNNER_TRACKING_ID`), and 3.5 hours after its last request it ends by itself. The shim asks for it before
  every compile, a C compile too, also in a build script and in a gate's row, where `RUSTC_WRAPPER` names the shim already. With none up it
  starts one, and when that fails it says once why and runs the compiler itself. When it comes up read-only (sccache 0.19.0 keeps a failed startup write check for the
  server's whole life: no compile is stored) the tool stops it, starts it once more, and if it is still read-only turns the wrapper off
  and names the log in the warning. It is off without a warning in CI (`CI`, `GITHUB_ACTIONS`), with
  `PADDOCK_SCCACHE=off`, or when `RUSTC_WRAPPER` names a wrapper that is not ours.
- The build folder goes in as `--config build.target-dir=...` in every tool (see AGENTS.md, "Build folders").
- **One setting picks the backend, `PADDOCK_SCCACHE_BACKEND`:** `auto` (the default, user decision 2026-11-21: the local disk first
  with the shared RustFS store behind it, as CI's `s3` backend, when `~/.config/paddock/sccache-s3.env` (below) is there and the store
  answers its HTTP health check, `/minio/health/live`, within 5 s; otherwise the local disk alone, with one `::notice::` (no file: the
  shared cache is not set up on this machine) or `::warning::` (an unreadable file, a store that does not answer) naming the cause),
  `local` (the disk only; `SCCACHE_DIR` and `SCCACHE_CACHE_SIZE` from the profile above) or `s3` (the store alone, through sccache's
  own S3 support; needs `PADDOCK_SCCACHE_S3_BUCKET` and `PADDOCK_SCCACHE_S3_ENDPOINT`). The store is `PADDOCK_SCCACHE_S3_ENDPOINT`
  (`host:port` or `http://host:port`; **no default** since ER-62, no machine's address is in code: this machine's value is `172.16.1.220:15000`,
  one line `PADDOCK_SCCACHE_S3_ENDPOINT=http://172.16.1.220:15000` in the key file below) and `PADDOCK_SCCACHE_S3_BUCKET` (default `sccache-paddock`), each taken from the environment,
  else from an optional line of that name in the key file below, else the bucket's default (declared once in `crates/paddock-ci-config/src/settings/declared.rs`, ADR 0123; `local_sccache.rs` reads `DEFAULT_S3_BUCKET` from it). With no endpoint an `auto` run is the local disk with a `::warning::` that names the variable; optionally
  `PADDOCK_SCCACHE_S3_PREFIX` (default CI's for this OS and arch, `paddock-ci/<OS>-<arch>`, `paddock_ci_config::settings::sccache::ci_prefix`; a server still on the older `paddock` prefix is restarted once) and, for `s3`, `PADDOCK_SCCACHE_S3_REGION` (default `auto`) and
  `PADDOCK_SCCACHE_S3_SSL` (`true`; default `false`). With `auto` the first level is the sibling folder `<SCCACHE_DIR>-s3` (what S3
  backfills never reaches the plain folder, as in CI, ADR 0111): the first build after the switch starts from the store, not from
  the old folder, and the two folders together use up to twice `SCCACHE_CACHE_SIZE` on the Mac's disk (each is capped at that size; lower
  the size, or delete the plain folder once the shared cache is in use). The store's health check is CI's own (`curl` with a 3 s connect
  limit, DNS included, and a 5 s total limit). If the store was down at the first `sccache env`, the plain-disk server that call started
  is stopped and started again with the store behind the disk at the next call that finds the store up (one `::notice::`); a server on
  another folder or setup is never touched. The keys go to the server's environment only; builds see the disk setting alone.
- **S3 credentials are never in the repository, a log or a message.** They are read from the key file
  `~/.config/paddock/sccache-s3.env` (`$XDG_CONFIG_HOME/paddock/sccache-s3.env`, or the file `PADDOCK_SCCACHE_ENV_FILE` names): the two key
  `NAME=value` lines (and the endpoint line, below), mode 600 (a file others can read is refused), and only when it holds none from `AWS_ACCESS_KEY_ID` and
  `AWS_SECRET_ACCESS_KEY` in the environment. A stray `AWS_*` in your shell (another project's login) never outranks the file: it is
  ignored for sccache, with one `::notice::`. The tools
  print only `credentials configured` or `credentials missing`. The macOS keychain is not read by the tools (it would raise a
  dialog); export the key from it into the file yourself.
- One server takes one cache at a time. To switch the backend, run `sccache --stop-server` once, then the next build starts the
  server with the new setting. A server on the port that uses another cache is never stopped by the tools.

The shared RustFS cache (S3 API `http://172.16.1.220:15000`, bucket `sccache-paddock`, 200 GiB quota with a 30-day expiry (user, 2026-11-28, in chat), policy `sccache-paddock-rw`) is
used once the key file above exists and names the endpoint (ER-62: the address is not in code, so the file carries it as its third line, below); a server already running with the old local-only setting is
left alone with a warning: run `sccache --stop-server` once. Create the access key bound to that policy in the RustFS console (port 15001), then run `./dev setup` (above): it asks for the two keys
once and writes the key file, with the endpoint and bucket it reads from the repository's Gitea variables, in mode 0600. By hand, the file
is these lines (`PADDOCK_SCCACHE_S3_ENDPOINT` is the third; mode 600):

```
AWS_ACCESS_KEY_ID=<access key>
AWS_SECRET_ACCESS_KEY=<secret key>
PADDOCK_SCCACHE_S3_ENDPOINT=http://<host>:<port>
```

**CI keeps its own caches.** The Mac, Windows and Linux CI jobs run `setup-rust`'s per-slot sccache folders and ports exactly as
before; they do not share the agents' server (user decision 2026-11-17, after a review: the agents' cache and CI's differ in
`CARGO_INCREMENTAL=0`, which sccache hashes, so a shared folder would hit about 4%, and one server for two kinds of user is one more
thing that can stop a runner). The agents share one server and one cache folder among themselves.

**CI's Actions cache.** The CI runners use their built-in `cache.s3` against RustFS (the same server as above): bucket `ci-actions-cache`
with a 7-day expiry for `actions/cache` (the `./dev` binary, npm, the nightly marker), and bucket `sccache-paddock` with a 30-day
expiry for sccache. The Windows runner has no zstd, so its cache entries are not shared across operating systems (a Windows key never
hits a Linux or macOS entry). No folder is shared between concurrent lanes (ADR 0111): each Linux lane has its own
`<mount>/sccache-<lane>`, and everything kept between jobs goes through a keyed cache.
The one exception is the `./dev` binary: the plan job keeps the verified tool by its input hash in `<mount>/paddock-dev-tools/<hash>/`
(`./dev ci dev-tool-store publish`: locked, atomic, at most 6 entries and 1 GiB, least recently used evicted), and every Linux job
copies it into its own tool folder before it asks the Actions cache (user decision 109; `actions/cache` stays the fallback). Each Linux
job also asks the Actions cache service once, with a 5 s limit (`dev-tool-cache.sh probe`); when it does not answer, the job skips its
`actions/cache` steps with one `::warning::` and goes on cold.
The second exception is the compile cache of `./dev`'s own cold build: a Linux CI job whose image has sccache and whose runner has the
volume builds the tool through a local-disk sccache in `<mount>/paddock-dev-build-cache/` (owner: the `dev` launcher's `selfbuild_cached`;
at most 5 GB, sccache's least-recently-used eviction; one build at a time under `<mount>/paddock-dev-build-cache.lock`, held for the server's
whole life, server port 4229). Only the tool's own crate then compiles
([benchmarks](benchmarks.md#2026-11-27-the-tools-own-build-through-sccache-ci-dev-selfbuild-sccache)). It stays off when `RUSTC_WRAPPER`
is set, outside CI, on a release, rule 54 or tag run, and with `PADDOCK_DEV_SELFBUILD_CACHE=off`; none of these is part of the tool's hash.

**Linker on Linux.** On a Linux development machine use mold (`sudo apt install mold`), in `~/.cargo/config.toml`:

```toml
[target.x86_64-unknown-linux-gnu]
rustflags = ["-C", "link-arg=-fuse-ld=mold"]
[target.aarch64-unknown-linux-gnu]
rustflags = ["-C", "link-arg=-fuse-ld=mold"]
```

The gain is largest on aarch64 Linux, which still links with GNU ld; x86_64 Linux already links with rust-lld (the default
since Rust 1.90), where mold saves a little more per link. macOS keeps the default linker (Apple's ld is already fast).

## Shared build cache

CI Rust jobs use sccache's **local disk first, the shared RustFS store behind it** on every OS (user decision 2026-11-21): the
job slot's kept folder on a host runner, `/sccache` in a container, then the store. The `setup-rust` input `sccache-backend` and
`./dev ci setup-rust` (`ci_setup_rust.rs`) default to `s3`; no repository variable switches it, and ci.yml's dispatch input
`sccache_backend` (`local` or `s3`) overrides one run for a measurement. A release uses it like every other run
(below). The shared Dragonfly (Redis-compatible) server at `172.16.1.188:6379` was CI's backend until 2026-10-25: it
filled up, the Mac job's sccache server failed to start and every rustc call failed (commit 1383e9898); the user decided against a
shared backend on 2026-10-28 and again on 2026-11-17 (CI keeps its per-slot caches). The Redis path is kept for a deliberate trial:

- Gitea Actions variables (set by the user, org or repo level): `SCCACHE_REDIS_ENDPOINT=redis://172.16.1.188:6379` and
  `SCCACHE_REDIS_DB=5`. The `setup-rust` action reads them as its input defaults; they are used only with `auto` or `redis`.
  sccache uses **database 5 only**; never use another database number.
- The database goes in `SCCACHE_REDIS_DB`, never in the URL: sccache 0.18 ignores a `/5` path and writes to database 0.
- `sccache-backend: s3 | local | auto | redis` (default `s3`; `auto` is Redis when an endpoint is set, else local; `redis` fails the job when no endpoint is set).
- **`s3`: the local disk first, the shared RustFS store behind it** (docs/research/2026-11-19-sccache.md section 8, user decision
  2026-11-19; trial numbers in docs/benchmarks.md, "CI's sccache on RustFS"). Settings, all in Gitea (Settings, Actions): the
  variables `PADDOCK_SCCACHE_S3_ENDPOINT` (`http://172.16.1.220:15000`) and `PADDOCK_SCCACHE_S3_BUCKET` (`sccache-paddock`), the
  secrets `PADDOCK_SCCACHE_S3_ACCESS_KEY_ID` and `PADDOCK_SCCACHE_S3_SECRET_ACCESS_KEY` (one key for every runner class, scoped to
  `sccache-paddock/paddock-ci/*`). The key reaches only the `setup-rust` step (each use passes it; conformance C141
  checks that); the sccache server gets the chain and the key, every
  later step only the local disk. **A release compiles from it too**, reading
  and writing (roadmap 2064, [amendment to ADR 0085](adr/amendments/0085-a-release-compiles-from-the-shared-cache-2027-01-01.md); test:
  `a_release_uses_the_shared_compile_cache_as_every_run_does`). Its build folder is a new, empty one of the job (`./dev ci build-folder`, rule 78; test:
  `a_release_does_not_build_in_a_folder_that_holds_something`), so cargo asks the cache for every crate. On Linux it finds what any run stored. On macOS and Windows it
  finds only what an earlier release, a rehearsal with `as_tag` or a local build with the same flags stored: CI's jobs with a kept build folder compile with `CARGO_INCREMENTAL=1`, a new folder has 0, and sccache
  makes that variable part of the key. What counts as a release is asked in one place, `release_run()` in `crates/paddock-ci-config/src/settings/sccache.rs`: a tag ref, a tag
  rehearsal, or the `PADDOCK_DEV_DOWNLOAD=0` of the jobs that publish or make a tag. A rule-54 run is a branch run (decision 383), and so is a job without a read token. A job with no secret passed gets one `::notice::` naming that, and its local disk. A job falls back to its local disk, with a `::warning::`, when the store's HTTP health check
  (`/minio/health/live`, 5 s at most) fails, and a failed S3 write never fails a build. A store that hangs in the middle of a job
  is cut by the **timeout guard** (`paddock_net::stall_guard`, a localhost proxy `setup-rust` starts in front of the store: a request with no
  byte for 10 s fails, then new connections are refused for 60 s, so sccache uses its local disk; the job log shows what it cut).
  The store must be an `http://` endpoint for that. The store's size is the store's job: before a release check
  `rc bucket lifecycle rule list <alias>/sccache-paddock` shows the 30-day expiry rule, as sccache never evicts from S3.
- `setup-rust` uses the sccache already on the runner, else installs a pinned release (checksum-verified, in the runner's tool
  cache) for Linux x86_64/aarch64, macOS aarch64 and Windows x86_64. Bump the version and the four SHA-256 values together.
- It also sets `CARGO_INCREMENTAL=0` and `SCCACHE_IGNORE_SERVER_IO_ERROR=1`, so an unreachable cache slows a build and
  never fails it.
- Hit rates: the `sccache-stats` step at the end of each job prints `sccache --show-adv-stats`; look at "Cache hits rate". A
  cold first run is all misses; later runs of the same crates should mostly hit.

## The `./dev` binary: three tiers and the early Windows build (ADR 0126)

Built on origin/main by the first work package: the prebuild job. The CI tier's writer and the launcher's read of it are the second and
third (branches `ci/dev-ci-tier-writer` and `feat/dev-launcher-ci-tier`); until they land, `PADDOCK_DEV_CI_PACKAGES` is not read.

`./dev` finds its tool in this order: the per-user cache (on a host runner the CI home's shared tools folder), the prebuilt download,
then a build under the host build lock. The download tries the main store (`PADDOCK_DEV_PACKAGES`, default
`paddock-build-inputs/generic`, written only by `main`) and then, when `PADDOCK_DEV_CI_PACKAGES` is set, the CI tier
(`paddock-build-ci/generic`, written only by landing runs). ci.yml sets `PADDOCK_DEV_CI_PACKAGES` on every ref but `main` and tags; a
job with `PADDOCK_DEV_DOWNLOAD=0` (the jobs that publish crates or make a tag) never downloads at all; a release (a tag, a rehearsal of one) asks the main store only, keeps the tool in `bin-release` in folders
of its own job, and builds it there when the store has none (roadmap 2066); a rule-54 run downloads like any branch run (decision 383). The read token is `BUILD_INPUTS_TOKEN` (its bot can read both
organisations).

| Variable | Meaning |
|---|---|
| `PADDOCK_DEV_PACKAGES` | the main store's base URL |
| `PADDOCK_DEV_CI_PACKAGES` | the CI tier's base URL; unset: never read |
| `PADDOCK_DEV_EXACT_HASH` | the hash of the one tool this job may run: from the main store, kept in `bin-main`, never built, else the run ends. `./dev ci run-test` sets it to main's tool in its job; a branch that needs its own there says `--own-tool` |
| `DEV_TOOL_PUBLISH_TOKEN` (secret) | write token of the main store: only the upload step of `dev-tool.yml`'s `publish` job, which compiles and installs nothing |
| `DEV_TOOL_CI_PUBLISH_TOKEN` (secret) | write token of the CI tier (a bot in `paddock-build-ci` only), the one publish step of the prebuild job |

User decisions of 2026-11-29 (in chat, relayed by the coordinator): the `[ci.jobs]` entry `dev-tool-prebuild = ["paddock-dev"]` in docs/repo-graph.toml and the optional-job exemptions in conformance/test/ci-actions.test.mjs, ci-reuse-wiring.test.mjs and tests/it/tree.rs are approved growth (ER-46); the prebuild job starting without waiting for `runner-wait` (so it may overlap an older run's Windows jobs) is accepted.

The ci.yml job `dev-tool-prebuild (windows-latest)` has no `needs` and nothing needs it: it starts with the plan job and builds `./dev`
for the hash the Windows legs will ask for (the legs' own first steps, held equal by `tests/it/dev_prebuild_job.rs`). It is optional
(`continue-on-error: true`; the job model reads that as "no scope line expects it") and never fails: its last step ends 0 with a
`::warning::` naming the cause. Cleanup rule of the CI tier's package, set in Gitea (organisation `paddock-build-ci`, Packages,
cleanup rules): type generic, keep the 25 most recent versions, remove versions older than 7 days.

## Builds

- **One feature set per dependency (cargo-hakari).** With resolver 2, `cargo build -p <crate>` resolves features for that
  crate alone, so a dependency can be compiled again with another feature set than `cargo test --workspace` used (in Debrief, one
  `cargo build -p` inside a test recompiled 18 crates). A workspace-hack crate (`crates/paddock-workspace-hack`, settings in
  `crates/.config/hakari.toml`) depends on every such dependency with the union of its features, and every member depends
  on it, so all builds share one compiled copy. After adding or changing a dependency: `cargo hakari generate && cargo hakari manage-deps`; CI runs
  `cargo hakari generate --diff`, `cargo hakari manage-deps --dry-run` and `cargo hakari verify`. The crate is never
  published: `./dev packages publish` publishes with `cargo hakari publish`, which drops the dependency for the upload.
- **One package raised in every lock file (`./dev locks raise <package> --to <version>`).** For a security fix, for example. `cargo update -p`
  also lets other packages go back to older versions of what they use, and doesn't say so: four times errno, rustix and tempfile took an older
  windows-sys. This command changes the package and what has to move with it, in each Cargo.lock that has it; a file in which more would change
  stays as it was, and the change is named. Where a file has two versions, name the old one: `zbus@5.19.2`.
- **A dependency added to a shared crate (`./dev locks guard`).** Twice (`toml`, then `oxc` and `syn` in `paddock-repo-graph`) a new
  dependency of a shared crate changed the workspace hack and the features Cargo resolves for `serde_json` (oxc_resolver forces
  `preserve_order`), so every app's `Cargo.lock` changed and Clippy broke in paddock-mcp under `--all-features`. `./dev locks guard`
  fails (report-only for now: warnings, exit 0) when the workspace hack is not what cargo-hakari generates, when the features of a
  watched crate differ from `docs/shared-crate-features.toml`, or when a `Cargo.lock` would change. The watch list is that file's
  `watch` array; the pins are generated: `./dev locks guard --write` after `./dev locks sync`, and the diff of the file is reviewed
  with the change. The push gate runs it as the `locks-guard` row when a manifest, a lockfile, `hakari.toml` or the pins file changed,
  and CI runs it in the `crates` job.
- **Unused dependencies (cargo-machete).** CI runs `cargo machete` on every crate. A false report (a dependency used only
  by a macro, or for its features) goes into `ignored` of `[workspace.metadata.cargo-machete]` in `crates/Cargo.toml`, or
  of the crate's own `[package.metadata.cargo-machete]`, with a comment saying why.
- **Build profiles.** `[profile.dev]` (tests inherit it) keeps line tables only (`debug = "line-tables-only"`: backtraces
  still name file and line) and dependencies get no debug info, which shrinks the objects and speeds up linking. For a
  debugger session with variables: `CARGO_PROFILE_DEV_DEBUG=full cargo build`. `split-debuginfo` stays at the platform
  default (macOS already keeps debug info out of the binaries; Windows supports only `packed`).
- **Linkers.** On Windows every workspace of the repo links with the toolchain's `rust-lld.exe` (lld-link) instead of
  MSVC's `link.exe` (`.cargo/config.toml` at the repo root: `[target.x86_64-pc-windows-msvc] linker = "rust-lld.exe"`),
  locally, in CI and in the release builds alike; it still needs Visual Studio's build tools for the MSVC and Windows SDK
  libraries. On x86_64 Linux rustc links with its bundled lld by default (Rust 1.90 and later); macOS uses Apple's `ld`.
- **Static C runtime on Windows.** The same file sets `-C target-feature=+crt-static` for every `*-pc-windows-msvc`
  target (ADR 0032), so no binary needs the VC++ redistributable (`VCRUNTIME140.dll`). Setting `RUSTFLAGS` or
  `CARGO_ENCODED_RUSTFLAGS` replaces every configured flag, this one included: add `-C target-feature=+crt-static` to
  it when you set it for a Windows build. cargo-xwin cross-builds pick the setting up as well. Nothing checks a finished
  program for it until the bundler of the GPUI apps does (roadmap 1597).
- **The sccache shim (ER-47).** cc-rs puts `RUSTC_WRAPPER` in front of the C compiler when its file name is `sccache`, cargo hands that
  variable to every build script, and sccache 0.19 cannot probe `clang-cl` (it reads `/Users/...` as `/U` options), so every
  `cargo xwin` lint that compiles C (ring) failed. cc-rs 1.8 to 1.14 has no switch for one target, so `./dev sccache env` (and the
  gates, `./dev gen check`) set `RUSTC_WRAPPER` to `<tool cache>/tools/sccache/<version>/<key>/shim/sccache`, a shell
  program named `sccache` that runs `clang-cl`/`cl` (or a compiler with `--target=...-windows-msvc`) directly and everything else
  through the real sccache. Native C stays cached on macOS and Linux; only the cross C compiles are not. Written by `./dev sccache env`
  only (a gate with no shim turns the wrapper off and says so). Policy: `local_sccache::shim_text`; measured: docs/benchmarks.md.

- **Clippy for Windows on CI's Linux machine (roadmap 2062).** Here `cargo xwin` fetches Microsoft's SDK and C library into your own cache. In CI a job calls `./dev ci windows-files <folder>`
  first and gives the folder to `cargo xwin` as `XWIN_CACHE_DIR`, one folder for each that runs at the same time. The files lie once on the machine, in `/sccache/xwin/<versions>/`, and the first
  job that needs a version fetches it. A new version is one number in `tools/paddock-dev/src/ci_windows_files.rs`, and for cargo-xwin also the one in `ci-image/Dockerfile`. When
  Microsoft's server gave nothing, the step is red: rerun the job.

## Folders tools make (owner records)

A folder a tool creates for an agent (a cargo or cargo-xwin target folder, a test scratch folder, a VM run folder) gets an
owner record, `./dev disk record <dir> --kind <build|scratch|...> --link <worktree>` (on branch `feat/dev-disk` until it
lands), so a cleanup knows whose it is. Callers: engineering-playbook `scripts/heavy.sh` records `CARGO_TARGET_DIR` (so every
`cargo`, `cargo xwin` and `llvm-cov` run through it is covered; the xwin target folder is whatever `CARGO_TARGET_DIR` names,
no script here makes one). The scratch folder an agent's brief names is made by the brief's
author: that call belongs there.

### `./dev run` (part of `./dev` since 2026-12-23)

Every build and test step goes through `./dev run -- <command...>`; nothing is installed for it. Its state (`<dev-targets>/run`: the history of
how long steps took, the marks of running steps, a troubleshooting log) and its run logs (`<dev-targets>/runs`) follow `paddock.worktreeRoot`;
`./dev run dir` prints the state folder. A machine that wants another one says so with `dir` in its `config.toml`
([where it is on each system](../crates/paddock-run/README.md#where-things-are)). The history of `<dev-targets>/throttle` goes on by itself; that
folder and a `throttle` settings folder are read by older worktrees only and can go once none is left.

**How many at a time.** As many as the machine has room for. Each compile or test step waits while every processor is
in use, 10 minutes at most ([the short wait](../crates/paddock-run/README.md#the-short-wait)). `./dev run --look`
says whether such a step would start now (exit code 0 yes, 1 no, 2 not measured; `--max-wait 15m` waits for a yes): ask it before starting
another agent. This Mac's own numbers go into `config.toml`; a CI runner's are variables in its settings.

### The watcher that wakes a session

`./dev next` says what stands still. A small watcher can look for you: it wakes your open window of Claude Code when something stands still, and for a check-in
every 30 minutes, at night too. It only wakes. What is done then, the agent decides under the rules that always hold (AGENTS.md, "When the devkit wakes you").
It is off until you switch it on, once for this project, in a terminal of your own in the main checkout:

```sh
(umask 077; rm -f .claude/new.json; ./dev next settings > .claude/new.json) && mv .claude/new.json .claude/settings.local.json
```

The first half prints your settings of Claude Code with three more entries, and the second half puts them into place. All else in the file stays. A damaged file stops
it, and nothing changes; one with a number too long to come back as it stands does too.

**Then say which window is watched:** let the agent in it run `./dev next --here`. The next normal end of a turn there starts the watcher; `./dev next` shows it in the
lines after WATCHER. The agent's own half-hourly prompt and a check-in can both come within one half hour. **To switch it off,** type the same line
with `settings --without`. Don't delete the file: Claude Code also keeps your "don't ask again" answers there.

**One window is watched.** It is the one in which an agent ran `./dev next --here`, or the first one in the main checkout that ran `./dev next` or had a helper at work.
Esc is silence until the next turn ends normally. An open question or permission holds a wake-up back. Closing the window ends the watcher.

| Setting | Without it | What it can be |
|---|---|---|
| `devkit.checkin` | `30m` | the time between two check-ins, from `15m` to `12h`, or `off` |
| `devkit.silence` | `30m` | how long an entry may show no sign of work, from `15m` to `12h`; twice that in review |
| `devkit.quiet` | no quiet hours | hours without a wake-up, such as `23:00-07:00`; only the renewal of the watch, once in 23 hours, still comes |
| `devkit.hasno` | the project has all three | `server`, `nightly`, `landing`: what this project doesn't have; only for one project |

`git config --global devkit.checkin 45m` sets it for all projects, and without `--global` for this one, which wins. A change holds within five minutes, without a restart.

**When it doesn't wake:** `./dev next` says since when and why. The watcher's log `log.txt` and what the hook said last, `hook.err`, are in the folder
`paddock-pre-push/next` of the common git folder. Only a hook that finds no project writes to `~/.paddock-dev/next-hook.err`.

## Tests

- **Rust:** `cargo nextest run` (each app's `.config/nextest.toml`: one test per core but one, slow-test warnings after
  30 s, and a `ci` profile without retries that stops a test after its 60 s budget, waivers in the file with a reason, because a flaky test is fixed rather than retried, with a JUnit report).
  Doctests are off everywhere (`[lib] doctest = false`; crates/README.md, "Doctests"): doc examples are text, behaviour is in unit tests.
- **Debrief's host tests: `./dev debrief test-setup` (user decision 245, 2026-12-03).** Before `cargo nextest` passes in `apps/debrief`
  the worktree needs the pinned libduckdb, the plugins binary (`DEBRIEF_PLUGINS`) and the store worker. Run the command once in your
  worktree and again after a pin or a dependency change; it is idempotent, and everything below is what CI's `rust tests` job does:
  - libduckdb: the version `crates/debrief-store-duck/scripts/fetch-libduckdb.sh` pins (the script CI runs, with its pinned SHA-256 per
    platform), into `<build folder>/libduckdb/<version>/<asset>/`; a verified copy whose header says the pinned version is used as it
    is (no network), another version or an unfinished fetch is fetched again;
  - `cargo build -p debrief-store-worker -p debrief-plugins` in `apps/debrief`, through `run`, into the
    worktree's recorded build folder (`./dev worktree build-dir debrief`, so `worktree drop` removes it with the worktree; no new kept
    folder). A build that cannot have anything to do is not started: a
    stamp in the build folder, dated just before the last good build started, lets it be skipped only while both binaries exist, the
    stamp names the same library and packages, and no file of `apps/debrief`, `crates/`, `Cargo.lock` or `rust-toolchain.toml` is newer
    (cargo's own mtime test); no stamp, an unreadable input or any doubt builds;
  - `apps/debrief/.cargo/dev-test.toml` (git-ignored, included last by the committed `.cargo/config.toml`): `build.target-dir`,
    `DUCKDB_LIB_DIR`, `DUCKDB_INCLUDE_DIR` and `DEBRIEF_PLUGINS`, so a plain `cargo nextest run` in `apps/debrief` works in any shell. A
    variable already set in the environment wins over the file. `--print` prints the three variables as `KEY=value` lines and writes no
    file. Nothing outside the worktree and its build folder is written (HOME and the primary checkout are never touched).

  Without it the real store worker test (`health::commands::tests::build_a_real_store_worker_...`) reports `NOT MEASURED` on stderr
  with this command as the next step and passes; with `DEBRIEF_REQUIRE_STORE_WORKER=1` (set by Debrief's legs of ci.yml and by debrief.yml) a missing
  libduckdb fails it and a missing worker is built by the test, as before (ER-33).
- **One integration-test binary per crate:** `tests/it/main.rs` declares one module per test file (`mod pool;` for
  `tests/it/pool.rs`), shared helpers in `tests/it/common/` or `tests/it/support/`. Linking one binary per file cost more
  than running the tests (Debrief went from 239 test binaries to 99). A new test file is a new `mod` line, never a new
  `tests/<name>.rs`; run one file's tests with `cargo nextest run -p <crate> -E 'test(/^pool::/)'` or
  `cargo test -p <crate> --test it pool::`. A test that changes something process-wide (environment variables, the panic
  hook, the global allocator, a measured resident size) either serialises that change with a lock or runs in a child
  process of its own (re-running its own test binary with `--exact`), because `cargo test` runs all modules in one process.
- **Golden files (`paddock_testkit::golden`):** a golden is captured on one machine and checked on all of them (the Mac, the
  Linux CI image, which runs as root, and Windows). A value of the capturing machine (a uid, a home folder, a temp path) makes it
  fail elsewhere; normalise it in the test before the comparison (for example `norm()` in
  `tools/paddock-dev/tests/it/host_steps.rs`), so the file says `<uid>`. Conformance C131 (blocking since ci.yml 8869, ER-41) reads the golden
  folders (and `*.golden` and `*.snap` files) for uid and gid numbers, `/Users`, `/home` and `C:\Users` paths and temp paths, by
  fixed patterns, so it gives the same result on every machine; it walks the working folder today (reading git's tracked list is
  the approved train-14 item). A value that is fine (an invented user) gets an entry with a reason in `conformance/c131-allow.json`.
  **Rewriting:** `PADDOCK_UPDATE_GOLDEN=1` rewrites a differing golden and says that CI's Linux job confirms it as root on the Linux runner
  (push the branch). No container or VM runs on this Mac (user, 2026-11-26; docs/rules.md rule 101), so nothing here
  confirms a golden locally.
- **Checked (conformance C37):** a `tests/<name>.rs` outside `tests/it/` fails unless `ownTestBinaries` of
  `paddock.conformance.json` names it with the reason it needs its own binary, and every workspace member needs a CI test
  step and the workspace-hack dependency.

## Parallel work (people and agents)

- One git worktree per task (`git worktree add -b <branch> ~/.<app>-wt-<task> origin/<base>`); the main checkout stays on
  `main`. Never `git stash` (it is shared by all worktrees).
- Own build folder per worktree (`./dev worktree build-dir <workspace>` names it). Seed a new one as a copy-on-write clone of a recent one
  to skip the first build: `cp -c -R <old folder> <new folder>` (APFS; no extra disk until it changes).
- Branches: only the affected tests. The combined branch: the full gate once. Everything green locally before pushing to `main` or tagging; CI confirms, it does not find failures.
- Linux-only failures: run the CI image locally, for example
  `docker run --rm -v "$PWD:/src" -w /src <ci-image> cargo nextest run --workspace` (only containers you created).
- Before starting another agent, ask `./dev load` (the coordinator's speed check, ER-24). It prints one line that starts with
  `start`, `hold` or `stop`, and why. The 1- and 5-minute load, the free space of the disk holding `<dev-targets>` (derived, see "Where things live"), and the
  CI queue (queued plus running runs among the newest 200, read-only through `GITEA_TOKEN`) decide it: `start` while the 5-minute load is under 12
  (on 14 cores, scaled to the core count), nothing is low on space and fewer than 4 runs are queued or running; `hold` between
  12 and 20, on a 1-minute spike over 20, with a long CI queue, or when something could not be measured (never `start` on a
  number that is missing); `stop` at a 5-minute load of 20 or more, or under 50 GiB free on a root. `--json` gives the numbers
  for scripts. The limits are flags (`--start-below`, `--hold-above`, `--min-free-gib`, `--ci-hold`, `--disk <path>`, `--no-ci`).
  It decides nothing by itself: it does not start or stop agents, and `heavy.sh` still caps the heavy steps.

## Mac CI runner (ADR 0120)

The Mac keeps one runner, `d7-mac-mini`, with capacity 4, as a LaunchDaemon: it leaves the user's GUI login session, runs as
the same account (`UserName`, so its toolchains, folders and Full Disk Access grants stay) and has no window server. There is
no GUI lane: jobs that need a window run elsewhere (ADR 0120, D1 and D8 as changed on 2026-11-25). `d7-mac-mini-2` and `-3`
are removed: stopped, their plists parked in `~/gitea-runner-parked-2026-11-25/`, and to be deleted from Gitea's runner list.

The user runs these; an agent never does (rule 7, ER-14). Run them from the repository root. A running job is waited for, visibly
and bounded, before anything changes: `install` and `rollback` tell the runner to take no new job (`launchctl kill SIGTERM`), print
which job runs and how long they have waited, and stop, swap and start only when every job has ended. After `--wait-max SECONDS`
(default 3600) they fail with the old runner still loaded and nothing changed; they never end a job or its helpers, whose own cleanup
does (ER-51). The new daemon must be `state = running` in `launchctl print` and log "declare successfully", or the lane fails.

1. **Restart.** A planned restart is `sudo fdesetup authrestart` (D5, amended 2026-11-25).
2. **Look first:** `bash tools/mac-runner-move.sh install --user decryp7 --daemon d7-mac-mini --retire d7-mac-mini-2 --retire d7-mac-mini-3 --dry-run`
   (no sudo, changes nothing: it renders and shows the plist and prints every step).
3. **Install:** the same line with `sudo` and without `--dry-run`. It ends with one `ok` or `fail` line: `ok` means launchd
   runs the runner in the system domain, as your account, and its log says `declare successfully` within 90 s
   (`--verify-max`). The original agent is kept as `~/Library/LaunchAgents/net.decryptology.gitea-runner.d7-mac-mini.plist.before-adr0120`.
4. **Check later:** `bash tools/mac-runner-move.sh status --user decryp7 --daemon d7-mac-mini --retire d7-mac-mini-2 --retire d7-mac-mini-3`,
   the log `/Library/Logs/gitea-runner/d7-mac-mini.log`, `sudo launchctl print system/net.decryptology.gitea-runner.d7-mac-mini`,
   and Gitea's runner list (`d7-mac-mini` online, with capacity 4 from `~/gitea-runner/config.yaml`).
5. **Roll back:** `sudo bash tools/mac-runner-move.sh rollback --user decryp7 --daemon d7-mac-mini --retire d7-mac-mini-2 --retire d7-mac-mini-3`
   removes the daemon, puts the parked agent back and starts it in your session. The `-2` and `-3` plists parked by hand stay
   where they are. `--dry-run` shows the steps first.

After a restart: once the disk is unlocked (by `authrestart`, or by your password at the FileVault screen) the runner starts
at boot, before anyone logs in. The external disk mounts without a login because `AutomountDisksWithoutUserLogin` is 1 (the
install checks it). A crash restart waits at the FileVault screen for the password, and the runner does not run until then.

### Full Disk Access by a stable identity (user decision 2026-11-25, option A+B)

The runner's work folder is on `/Volumes/vault-dev`, which macOS privacy (TCC) treats as a removable volume. A LaunchDaemon has
no window, so a missing grant is a silent deny, never a prompt (the daemon's checks go to the system `tccd`: the log says
`user tccd unavailable, forwarding ... to system tccd`). TCC checks the stored *designated requirement* (DR) of a program
([TN3127](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements), "Designated
requirement"); an ad-hoc signature's DR is its cdhash, so every runner update and every new test browser is a stranger
([Apple DTS](https://developer.apple.com/forums/thread/795739): ad hoc signed code "does not include a stable DR"). Full Disk
Access is checked before the Removable Volumes service ([Eclectic Light](https://eclecticlight.co/2026/04/20/privacy-how-locations-are-protected/)).

So the runner and the programs that are their own responsible process carry one self-signed identity, `Paddock CI code signing`
(`tools/mac-ci-signing.sh`), and its DR, `identifier "<id>" and certificate leaf = H"<sha1>"`, is the same for every update
signed with it. The runner's children (git, cargo, rustc, test binaries, sccache) inherit the runner's grant and are not
signed. The release of an app is sealed with the same identity (roadmap 1659): macOS then knows the next version again, and it keeps the
rights that you gave the last one. `mac-ci-signing.sh unlock` allows that, only in a CI job, and `lock` ends it when the job's packages are made. No other CI build is sealed with it. If the
identity is lost, make a new one with `create` and grant the rights once more; updates go on, because they depend on another key.

| Program | Identifier (TCC entry) | Signed by |
| --- | --- | --- |
| `~/gitea-runner/gitea-runner` | `net.decryptology.gitea-runner` (by its path) | `tools/mac-runner-move.sh install` (as you, after the old runner stopped) |
| Chrome for Testing (`install-test-browser`, every copy and pin) | `com.google.chrome.for.testing` (by bundle id) | `conformance/ci/install-test-browser.mjs` after each install |

The keychain is a file of its own, `~/Library/Keychains/paddock-ci-signing.keychain-db`, unlocked with the random password in
`~/.config/paddock/ci-signing.pass` (0600), because the daemon has no unlocked login keychain and no window for a dialog. The CI
hooks find it at that default path (`PADDOCK_CI_SIGNING_KEYCHAIN` only overrides it), so the runner needs no configuration; without
it they print a notice and sign nothing. They sign only in a CI job (`GITEA_ACTIONS` or `GITHUB_ACTIONS`, which the runner sets in every job; the one rule is `mac-ci-signing.sh --ci-hook`), so a
developer's Mac and the tests never sign, even with the identity in place.

**Your one-time steps** (an agent never runs these; rule 7, ER-14). From the repository root, as yourself:

1. **Create the identity** (once; idempotent, `--dry-run` shows the steps): `bash tools/mac-ci-signing.sh create`, then
   `bash tools/mac-ci-signing.sh identity` prints its SHA-1.
2. **Sign the runner and restart it:** `sudo bash tools/mac-runner-move.sh install --user <you> --daemon d7-mac-mini --retire d7-mac-mini-2 --retire d7-mac-mini-3`
   (it stops the runner after its running job, signs it, starts it and checks it declared itself). `status` then says
   `signature the Mac CI identity`.
3. **Full Disk Access** (System Settings, Privacy & Security, Full Disk Access). Remove the old entries first, since they hold the
   ad-hoc cdhash and no longer match: `gitea-runner` (all three: `~/gitea-runner/`, `~/gitea-runners/d7-mac-mini-2/`,
   `~/gitea-runners/d7-mac-mini-3/`). Then add with `+` (Cmd-Shift-G types a path; Cmd-Shift-. shows hidden folders), each
   switched on:
   - `~/gitea-runner/gitea-runner`
   - one signed copy of `Google Chrome for Testing.app`, for example
     `/Volumes/vault-dev/ci/home/test-browser-paddock-s1/chrome-mac-arm64/Google Chrome for Testing.app` (after a Mac CI run
     has installed and signed it; check with `bash tools/mac-ci-signing.sh check "<that .app>"`). The entry is by bundle id, so
     it covers every copy and every later pin.
4. **Check:** `bash tools/mac-ci-signing.sh check --identifier net.decryptology.gitea-runner ~/gitea-runner/gitea-runner`, and
   after the next Mac run `log show --last 1h --predicate 'subsystem == "com.apple.TCC" AND eventMessage CONTAINS "Removable"'`.

**After a runner update:** replace the binary, then run step 2 again. The Full Disk Access entry stays (same path, same DR).
**A new browser pin** is signed by CI and needs nothing. **Not needed:** an entry for `pitcrew-service` (CI runs it only as a child of the runner).
**Rotating the certificate** (it is valid for 10 years) means: move the keychain away, `create`, then steps 2 and 3 again.

### The volume access check (user decision 419)

On 2026-12-14 the runner lost its access to `/Volumes/vault-dev` in the middle of a job: `Operation not permitted`, even in the
runner's own teardown (rule 54 run 10353). The cause is macOS privacy control (Removable Volumes), not code. The first step of every
macOS job, the `acquire` of the `job-isolation` action, first reads and writes the work folder, the job temp folder and the CI
home (`ci_isolation/volume.rs`), and when it cannot it fails at once with one line, `::error::job-isolation: Removable Volumes access lost
for the runner: <what> (<the system's words>); re-grant it in System Settings > Privacy & Security ..., then rerun`. After you re-grant
it (Removable Volumes, and Full Disk Access for the runner), rerun the job.

## Things that cost time when forgotten

- Don't run macOS tests under `nice`: it is SIP-protected and strips `DYLD_*` variables, so libraries are not found.
- Don't run `cargo fmt --all` or `npx prettier --write` across a repository others are editing; format your own files.
- Check `uptime` before starting another heavy job.
- Tests clean up after themselves: no temp folders, processes, windows or browser profiles left behind (rule 7).
