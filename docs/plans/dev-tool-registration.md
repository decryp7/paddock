# The dev tool's command registry (design note, user decision 417)

Status: in progress on `refactor/dev-tool-registration`, 2026-12-15. A refactor only (ER-56): no command, flag, text or exit code
changes. Evidence head: `origin/main` at 38de556e2 (git log of its merges since 2026-12-01).

## Why

Every `./dev` command was listed by hand in `tools/paddock-dev/src/cli.rs` (a `Command` enum, ten group enums and one 360-line
`dispatch` match), so two branches that each add a command, or a flag, edit the same lines. Checks already avoid this: each is a file
and `build.rs` writes the registry from the file names (user decision 2026-11-28, ER-40). The same mechanism, for the commands.

## Measurement: which files conflict most

Method (`git log origin/main --merges --since=2026-12-01`, 915 merges, train and sync merges included): for each merge of two parents,
the files changed on both sides since their merge base, and the files `git merge-tree --write-tree` reports as conflicted when the two
parents are merged again (64 of the 915 merges conflicted; the merge drivers of `docs/lessons.md`, `CHANGELOG.md` and the check lists
are the repository's, so their files do not show as conflicts there). Only one `train/*` ref is on origin now, the other trains are in
main's history through their merges.

Conflicted merges, top of the list (count = merges in which the file conflicted):

| n | file | what makes it hot |
|---|------|-------------------|
| 20 | docs/rules.md | numbered rules appended by every branch (not a dev-tool file; `NEW-<slug>` numbering exists for it) |
| 7 | conformance/README.md | the generated check table (`./dev check lists` regenerates it) |
| 6 | tools/paddock-dev/src/cli.rs | the command and flag lists |
| 6 | docs/gates.toml | one entry per check and gate |
| 4 | docs/known-copies.toml | register entries |
| 4 | tools/paddock-dev/src/pre_push/gates.rs | the gate rows |
| 3 | tools/paddock-dev/src/merge_check/ready_check/mod.rs | one command's implementation, edited by 3 branches |
| 3 | conformance/paddock.ci.json, conformance/src/checks/index.mjs | generated check lists |
| 2 | ci_runs/mod.rs, pre_push/mod.rs, ready_check/tests.rs, AGENTS.md, conformance/tooling-files.json, docs/kept-folders.toml | |

Changed by both parents (any change, merge or not), dev-tool files only:

| n | file |
|---|------|
| 26 | tools/paddock-dev/src/cli.rs |
| 17 | tools/paddock-dev/src/pre_push/tests.rs (5490 lines, every gate row's tests) |
| 16 | tools/paddock-dev/src/ci_runs/mod.rs (1993 lines: 25 commands' `Args` and functions) |
| 14 | tools/paddock-dev/src/lib.rs (the `pub mod` list) |
| 13 | tools/paddock-dev/layers.toml (a module added to a layer) |
| 13 | tools/paddock-dev/src/pre_push/gates.rs |
| 12 | tools/paddock-dev/tests/it/main.rs (the `mod` list) |
| 12 | tools/paddock-dev/src/pre_push/mod.rs |
| 9 | tools/paddock-dev/src/pre_push/exec.rs, ci_runs/rule54/tests.rs |
| 7 | tools/paddock-dev/src/merge_check/mod.rs, merge_check/ready_check/tests.rs |
| 5 | ci_runs/replay.rs, ready_check/mod.rs, merge_check/sync_member.rs, ci_runs/rule54/real.rs |
| 3 | tests/golden/ci-run/commands.tsv (generated), merge_check.rs (tests/it) |

Outside the dev tool, `docs/lessons.md` (121), `docs/rules.md` (48), `AGENTS.md` (45), `CHANGELOG.md` (34), `docs/gates.toml` (28) and
`docs/benchmarks.md` (28) are the most edited by both sides; the lessons and changelog files have merge drivers already. They are
prose registers, not code, and not part of this branch.

## The mechanism

- `tools/paddock-dev/src/cmd/` holds one module per command. A leaf is `<name>.rs` with `Args` (a clap `Args` struct whose doc comment is
  the help text) and `run(args, io) -> Flow`. A group is a folder `<name>/mod.rs` (`ci`, `ci/slot`, `merge`, `check`, `gates`, ...) whose
  commands are the modules in it. `flatten_<name>.rs` is a command enum flattened into its group (`ci_host::HostStep`).
- `build.rs` (`src/cmd_scan.rs`, file names only, ER-42) writes `Command` (the top group) and each group's `Sub` enum and its `run`, one
  variant per module in command-name order, into `OUT_DIR`; each group's `mod.rs` includes its own. Adding a command is adding a file.
- `cli.rs` keeps `Cli` (`--json`), the parse-error wording, `--print-binary`, `dev_command_paths` and the exit-tools test; its `run`
  is `cli.command.run(&mut io)`, a `Flow::Report` printed as text or JSON by `paddock_cli::finish`, a `Flow::Exit(code)` for the commands
  whose output is a contract of their own (CI steps, the hook, conformance).
- The logic stays where it was (`ci_runs`, `merge_check`, `pre_push`, ...): a command module is its arguments and the call.

Why a build script and not `inventory` or `linkme` (ER-37): those gather by linker sections (a known gap on some targets and under LTO)
and still need a `mod` line per file; `build.rs` is cargo's own mechanism, is already here for the checks, adds nothing to the lockfile
and works the same everywhere. It costs about one more small generated file per group; the common-practice option (one big derive
enum, as before) is what produced the conflicts.

Guards: `tests/it/cmd_registry.rs` fails on a hand-written `Subcommand` enum in `cli.rs` or `src/cmd/` (with a positive control that
the check sees one), and checks the scan on temporary folders. `command_tree_snapshot` in `cli.rs` records every command, alias, flag,
help text and default of `./dev` (`tests/golden/cli/command-tree.txt`, in name order). It was recorded from the new tree after a walk of
every `--help` (163 commands) of a binary built from origin/main (38de556e2) and of the new one showed no difference but the order of the
command lists.

The order of commands in `./dev --help` is kept: each command module declares `pub const ORDER: u32`, its position in origin/main's
`--help`, and the scan sorts by (ORDER, name), so a new command (no ORDER) comes after those with one, by name. The help golden
(`tests/golden/cli/help.txt`) is the walk of every command's `--help`, and the real binary's walk equals origin/main's byte for byte.

Not changed on purpose: the group
enums that live in implementation modules (`disk::DiskCommand`, `worktree::WorktreeCommand`, `pr`, `queue`, `audit`, `deps`,
`packages`) are still hand-written there, behind one leaf each; none of those files is in the conflict list.

## Steps

1. The command registry (done): `cli.rs` to `cmd/`, `build.rs`, the tests, `layers.toml`, and the `mod` lists of `lib.rs` and
   `tests/it/main.rs` written from the file names. Then the `docs/rules.md` append driver and the `layers.toml` union merge (two small commits).
2. Move each command's code out of `ci_runs/mod.rs` into its command module, so adding or changing a `ci` command edits one file.
3. (merged into 1.)
4. `pre_push/gates.rs` rows and `pre_push/tests.rs`, `merge_check/mod.rs` and the `ready_check` files: split by what they hold.

Each step passes the member gate before it is pushed.
