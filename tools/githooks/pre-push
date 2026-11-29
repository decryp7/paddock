#!/bin/sh
# Paddock's git pre-push hook (user, 2026-11-29): installed by `./dev hooks install` into <git-common-dir>/hooks/pre-push, one copy for
# every worktree. It is not run through lefthook: lefthook 2.2.2 skips a whole pre-push hook ("no matching push files") whenever its own
# list of files, a diff of HEAD against the upstream, is empty, which is true for a push of a sha from a checkout that sits at its
# upstream; that skipped the main guard on a landing. git's stdin (one `<local ref> <local sha> <remote ref> <remote sha>` line per ref,
# githooks(5)) goes straight to the gate, which reads it and checks the commit being pushed. No bypass variable (ER-39); a gate that
# cannot start refuses the push (ER-33).
# git runs a hook from the top of the working tree; the explicit cd keeps that true for any caller.
top=$(git rev-parse --show-toplevel 2>/dev/null) || top=$(pwd)
if ! cd "$top" 2>/dev/null; then
    echo "::error::pre-push: the top folder $top of this checkout cannot be entered. Next step: run git push from inside a worktree of the Paddock repository." >&2
    exit 1
fi
if [ ! -x ./dev ]; then
    echo "::error::pre-push: $top/dev is missing or not executable, so the push gate cannot run. Next step: check out the full tree (not a sparse cone), then push again." >&2
    exit 1
fi
exec ./dev check --pre-push --refs-from-stdin --remote "$1"
