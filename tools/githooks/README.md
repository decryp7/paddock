# tools/githooks

Git's pre-push hook, which `./dev hooks install` puts in place, and the check of a commit message, which lefthook starts.

| File | What it is |
|---|---|
| `pre-push` | The hook as `./dev hooks install` copies it to `<git-common-dir>/hooks/pre-push`, one for every worktree. It runs `./dev check --pre-push --refs-from-stdin --remote "$1"` from the top of the checkout with git's lines, and refuses the push when `./dev` is missing. A push that sends nothing starts no tool. A red proof (`measure/*`) is checked by main's tool, never by the checkout's own. It is not a lefthook command: lefthook skips pre-push when its own file list is empty. |
| `commit-msg` | The check of a commit message ([lefthook.yml](../../lefthook.yml), `commit-msg`). The tool that `./dev hooks install` left looks first, so that code which doesn't compile yet can be committed; when it gives no answer, `./dev` of the checkout looks. A message that neither has read is refused. |
| `README.md` | This file. |

What a coding agent's command may not do is not decided here: [.agent-commands.toml](../../.agent-commands.toml) holds the rules, and
`run` judges each command ([crates/paddock-run](../../crates/paddock-run/README.md)).

## Installing

`./dev hooks install` (from any worktree) also copies the running `paddock-dev` to `<git-common-dir>/paddock/hooks/` and writes a stamp
beside it: the pre-push hook asks this copy where main's tool is. It refuses a binary that was not built from `origin/main` unless
`--local` is given. It sets the merge drivers and rerere in the clone's git configuration, and does **not** set `core.hooksPath`: that
would silently switch off `.git/hooks/commit-msg` (the ER-5 trailer and subject-length guard). Setting it belongs to the tracked-hooks
change of ADR 0038.

A **bare** repository has no checkout to run `./dev` in. Run `./dev hooks install` (or `--local` for a branch build) from one of its
worktrees: the binary lands in the bare repository's folder, which is the common folder of all its worktrees. A Windows install names
the binary `paddock-dev.exe`.
