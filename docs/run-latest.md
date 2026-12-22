# Run a repository script from the latest origin/main (build decision 800)

`scripts/run-latest.sh <repo-relative-path> [args...]` runs the script as it is on `origin/main`, whatever the checkout it is
started from looks like. A checkout that is not updated (the main checkout was 1,957 commits behind) otherwise runs old hooks for
ever, and landed fixes never take effect. It knows nothing about any agent tool, git hook system or CI: stdin, arguments,
environment, exit code and output reach the script unchanged (it `exec`s it).

- The script's whole folder is exported (`git archive` of `origin/main:<folder>`), so siblings and `lib/` beside it work. It is kept
  under `<git common dir>/paddock/run-latest/<folder>/<tree id>` (entry `run-latest` of [kept-folders.toml](kept-folders.toml)); the
  last 3 are kept. A script that reads files outside its folder finds them itself.
- The lock is the shared kernel lock `scripts/shell-lock.sh` (`flock` through `perl`; `./dev`'s toolchain lock is the same helper) on `<folder>.flock` beside the exports, taken only
  to fetch or to fill; a call with nothing due and its export cached takes none. It dies with its holder, so a killed call never
  leaves one behind. A busy lock is waited for at most `RUN_LATEST_LOCK_SECS` (2 s, well inside the hooks' 10 s timeout), then the
  newest cached export runs, else the checkout's copy. Launchers before 2026-12-22 used a folder `<folder>.lock`; an empty one older
  than a minute is removed (one that was left empty blocked every hook).
- `origin/main` is fetched at most every N minutes (`git config paddock.runLatestFetchMinutes`, default 10; `0` fetches every
  call) and for at most 5 s. A failed fetch uses what is cached, with one warning line on stderr.
- Nothing cached and no export possible: it runs the working checkout's own copy, with a warning, so a safety rule never disappears.
- One structured event per call: `<git common dir>/paddock/run-latest/run-latest.log` (`tree`, `source` = `fresh`, `cached`,
  `stale-cache` or `in-checkout`, `fetch`, and `reason`: the warning, empty when there is none).
- Repository: `RUN_LATEST_REPO`, else the git top level of the current folder, else `$CLAUDE_PROJECT_DIR`. It never looks beside
  itself, so it works from the installed copy outside the repository. The ref is `RUN_LATEST_REF` (default `origin/main`).

## Install it once per machine

`./dev hooks install-launcher` (run it from any worktree, after `git fetch origin`) copies `scripts/run-latest.sh` and the lock helper
`scripts/shell-lock.sh` as they are on `origin/main` to `<PADDOCK_DEV_HOME or ~/.paddock-dev>/bin/`, each by an atomic rename (the helper first,
the launcher executable), with a stamp `run-latest.stamp.json` beside them (base, commit, git object ids of both files). The installed launcher
sources `shell-lock.sh` from its own folder; installed without it (an older `./dev`), it runs without the lock and says so on stderr. Run it again to update it; `--local` installs the working
tree's file (the stamp says so). The file and its stamp are the kept file `run-latest-launcher` of
[kept-folders.toml](kept-folders.toml). The settings lines below call that fixed path, so a main checkout that is not updated no
longer decides anything. Until it is installed, the lines fall back to the checkout's own `scripts/run-latest.sh`, then to the
checkout's own hook, so a guard never disappears.

## Claude Code: the lines to paste (agents never edit settings files)

In `.claude/settings.json`, replace each hook `command` with the line in the table (each is one line):

- no-pgrep-wait:
  `f="${PADDOCK_DEV_HOME:-$HOME/.paddock-dev}"/bin/run-latest.sh; [ -x "$f" ] || f="$CLAUDE_PROJECT_DIR"/scripts/run-latest.sh; [ -x "$f" ] || exec "$CLAUDE_PROJECT_DIR"/.claude/hooks/no-pgrep-wait.sh; exec "$f" .claude/hooks/no-pgrep-wait.sh`
- no-force-push:
  `f="${PADDOCK_DEV_HOME:-$HOME/.paddock-dev}"/bin/run-latest.sh; [ -x "$f" ] || f="$CLAUDE_PROJECT_DIR"/scripts/run-latest.sh; [ -x "$f" ] || exec "$CLAUDE_PROJECT_DIR"/.claude/hooks/no-force-push.sh; exec "$f" .claude/hooks/no-force-push.sh`
- worktree-guard:
  `f="${PADDOCK_DEV_HOME:-$HOME/.paddock-dev}"/bin/run-latest.sh; [ -x "$f" ] || f="$CLAUDE_PROJECT_DIR"/scripts/run-latest.sh; [ -x "$f" ] || exec "$CLAUDE_PROJECT_DIR"/.claude/hooks/worktree-guard.sh; exec "$f" .claude/hooks/worktree-guard.sh`
- scratch-root-guard:
  `f="${PADDOCK_DEV_HOME:-$HOME/.paddock-dev}"/bin/run-latest.sh; [ -x "$f" ] || f="$CLAUDE_PROJECT_DIR"/scripts/run-latest.sh; [ -x "$f" ] || exec "$CLAUDE_PROJECT_DIR"/.claude/hooks/scratch-root-guard.sh; exec "$f" .claude/hooks/scratch-root-guard.sh`
- docker-guard:
  `f="${PADDOCK_DEV_HOME:-$HOME/.paddock-dev}"/bin/run-latest.sh; [ -x "$f" ] || f="$CLAUDE_PROJECT_DIR"/scripts/run-latest.sh; [ -x "$f" ] || exec "$CLAUDE_PROJECT_DIR"/.claude/hooks/docker-guard.sh; exec "$f" .claude/hooks/docker-guard.sh`
- kill-guard:
  `f="${PADDOCK_DEV_HOME:-$HOME/.paddock-dev}"/bin/run-latest.sh; [ -x "$f" ] || f="$CLAUDE_PROJECT_DIR"/scripts/run-latest.sh; [ -x "$f" ] || exec "$CLAUDE_PROJECT_DIR"/.claude/hooks/kill-guard.sh; exec "$f" .claude/hooks/kill-guard.sh`
- no-local-installs:
  `f="${PADDOCK_DEV_HOME:-$HOME/.paddock-dev}"/bin/run-latest.sh; [ -x "$f" ] || f="$CLAUDE_PROJECT_DIR"/scripts/run-latest.sh; [ -x "$f" ] || exec "$CLAUDE_PROJECT_DIR"/.claude/hooks/no-local-installs.sh; exec "$f" .claude/hooks/no-local-installs.sh`
- recurring-guard (Stop):
  `f="${PADDOCK_DEV_HOME:-$HOME/.paddock-dev}"/bin/run-latest.sh; [ -x "$f" ] || f="$CLAUDE_PROJECT_DIR"/scripts/run-latest.sh; [ -x "$f" ] || exec "$CLAUDE_PROJECT_DIR"/.claude/hooks/recurring-guard.sh; exec "$f" .claude/hooks/recurring-guard.sh`

(In the JSON, the inner double quotes are escaped as `\"`, as in the current file.) Keep `"timeout": 10`.

## Other callers

A git hook: `exec "${PADDOCK_DEV_HOME:-$HOME/.paddock-dev}"/bin/run-latest.sh tools/githooks/pre-push "$@"`. Another agent tool or CI step: the same, with the
script's repository-relative path as the first argument.
