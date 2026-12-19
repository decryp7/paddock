# Run a repository script from the latest origin/main (build decision 800)

`scripts/run-latest.sh <repo-relative-path> [args...]` runs the script as it is on `origin/main`, whatever the checkout it is
started from looks like. A checkout that is not updated (the main checkout was 1,957 commits behind) otherwise runs old hooks for
ever, and landed fixes never take effect. It knows nothing about any agent tool, git hook system or CI: stdin, arguments,
environment, exit code and output reach the script unchanged (it `exec`s it).

- The script's whole folder is exported (`git archive` of `origin/main:<folder>`), so siblings and `lib/` beside it work. It is kept
  under `<git common dir>/paddock/run-latest/<folder>/<tree id>` (entry `run-latest` of [kept-folders.toml](kept-folders.toml)); the
  last 3 are kept. A script that reads files outside its folder finds them itself.
- `origin/main` is fetched at most every N minutes (`git config paddock.runLatestFetchMinutes`, default 10; `0` fetches every
  call) and for at most 5 s. A failed fetch uses what is cached, with one warning line on stderr.
- Nothing cached and no export possible: it runs the working checkout's own copy, with a warning, so a safety rule never disappears.
- One structured event per call: `<git common dir>/paddock/run-latest/run-latest.log` (`tree`, `source` = `fresh`, `cached`,
  `stale-cache` or `in-checkout`, `fetch`).
- Repository: `RUN_LATEST_REPO`, else the git top level of the current folder, else `$CLAUDE_PROJECT_DIR`, else the script's own
  folder. The ref is `RUN_LATEST_REF` (default `origin/main`).
- The launcher itself is a file of the checkout it is called from, so the checkout needs it once (fast-forward the main checkout
  after this lands). It is small and meant to change rarely.

## Claude Code: the lines to paste (agents never edit settings files)

In `.claude/settings.json`, replace each hook `command`. `$CLAUDE_PROJECT_DIR` is the main checkout; the launcher takes the
repository from it when the hook's folder is not inside one.

| hook | new `command` |
| --- | --- |
| no-pgrep-wait | `"$CLAUDE_PROJECT_DIR"/scripts/run-latest.sh .claude/hooks/no-pgrep-wait.sh` |
| no-force-push | `"$CLAUDE_PROJECT_DIR"/scripts/run-latest.sh .claude/hooks/no-force-push.sh` |
| worktree-guard | `"$CLAUDE_PROJECT_DIR"/scripts/run-latest.sh .claude/hooks/worktree-guard.sh` |
| scratch-root-guard | `"$CLAUDE_PROJECT_DIR"/scripts/run-latest.sh .claude/hooks/scratch-root-guard.sh` |
| docker-guard | `"$CLAUDE_PROJECT_DIR"/scripts/run-latest.sh .claude/hooks/docker-guard.sh` |
| kill-guard | `"$CLAUDE_PROJECT_DIR"/scripts/run-latest.sh .claude/hooks/kill-guard.sh` |
| no-local-installs | `f="$CLAUDE_PROJECT_DIR"/scripts/run-latest.sh; [ -x "$f" ] \|\| exit 0; exec "$f" .claude/hooks/no-local-installs.sh` |
| recurring-guard (Stop) | `"$CLAUDE_PROJECT_DIR"/scripts/run-latest.sh .claude/hooks/recurring-guard.sh` |

(In the JSON, the inner double quotes are escaped as `\"`, as in the current file.) Keep `"timeout": 10`.

## Other callers

A git hook: `exec scripts/run-latest.sh tools/githooks/pre-push "$@"`. Another agent tool or CI step: the same, with the
script's repository-relative path as the first argument.
