# Brief template

Copy this file, fill every field and delete nothing before sending the brief. The shared rules every agent gets are in the engineering-playbook `templates/BRIEF.md`; this template adds what a
Paddock brief has to say each time.

## Task

Role: <implementer | designer | reviewer | researcher | integrator | scout>
Agent id: <role>:<task>, for example implementer:dev-load. Run `export PADDOCK_AGENT_ID=<this id>` before the first `./dev worktree` command.
Goal: <the outcome and why, or the problem as observed. For a reviewer: facts only, no author opinion.>
Owned files: <paths. Nothing else.>

## Where to work

Worktree: <a folder under the dev-targets folder's wt/ (docs/dev-setup.md, "Where things live"), or "none: read-only, use git show">
Branch: <name, or "none">
Base: <origin/branch at a pinned head, for example origin/train/2026-11-11-5 at 607bb7928>
Scratch: <the agent's own subfolder, never a root: a subfolder of the dev-targets folder or of the session scratchpad, for example dev-targets/scratch/agent-id>
Worktree order: `./dev worktree add <name> --base <base> -b <branch> --owner <role>:<task>` (it locks), then `./dev worktree claim <path>`, work, push, and at the end hand back. A builder's branch is a train member, so the landing step drops its worktree and its build folder (`./dev worktree clean --landed`); get build folders from `./dev worktree build-dir <workspace>`, never your own path. A worktree that no train will land: `./dev worktree drop <path>` (drop, never release, and never chain a drop after a commit that can fail).
Main checkout: no git writes there, ever. Check `git rev-parse --show-toplevel` before each git command, and write `cd <dir> && git ...`, never `cd <dir>; git ...`.

## Already settled

Plan line: quote the line this task implements, with its source as path:line, and say where you read it (origin/main or a pinned head). Do not write it from memory.
> <the quoted line, word for word>
> Source: docs/adr/NNNN-name.md:NN at <sha>
Decisions: <what the user or an accepted ADR already decided, and what was ruled out>

## Checks

Check ids: <a brief that adds a conformance check says: take the id with `./dev check new-id --reserve <branch>` and commit the reservation file; otherwise write "none">
Gates: <the exact commands, in order: fmt, clippy on the host and through xwin, the touched tests, `./dev gates check`, commit-lint, and the conformance line if conformance is touched>
Release reach: <run `./dev plan origin/main <head>`; when it reaches an app with a release workflow through a shared crate or an inactive app, the brief says so and asks for the apps-on trial after the push (`./dev ci dispatch ci.yml --trial <branch> --onto origin/main --activate <apps> --max 2h`), because `./dev check --pre-push` and `./dev merge ready-check` report `rule54: needed (<apps>)` until it is green (user decision 340); otherwise write "none: tools only">
Heavy steps: `./dev run <agent> -- <command>` (it starts at once; docs/dev-setup.md says how many builds may run on this Mac), with no job or thread number set by you or the tool (each tool uses its own default) and the build folder that `./dev worktree build-dir <workspace>` prints, given to cargo as `--config build.target-dir='<dir>'` (never as a variable).

## Rules every brief repeats

- Commit subjects are 100 characters or fewer (the commit-msg hook rejects longer ones); put the detail in the body. After a rejected commit run `git diff --cached --stat` so staged files do not ride along with the next one.
- No attribution anywhere: no Co-Authored-By, no "Generated with", no session trailers, in commits, PRs, code or docs.
- Run the gates (including `./dev gates check`) and pre-push on the FINAL commit, not on an earlier one.
- Never filter `git commit` or `git push` output (no grep, head or tail): a hook rejection hidden by a filter went unseen 3 times on 2026-11-13.
- Base shared-tooling branches on the newest train head, not main, and name the in-flight mechanisms (branches that touch the same tool) in the brief.
- Check IDs come from `./dev check new-id`, never picked by hand.
- Scratch files only under <dev-targets>/ (the parent of `git config paddock.worktreeRoot`; docs/dev-setup.md says where it is). Never /tmp, /var/folders or the internal disk.
- Never `git stash`. Push your branch once; do not dispatch CI unless this brief says so.

## Report

Report: tip SHA; red output of each failing-first test; gates run and not run, with why; what is unverified; `Wiki notes:` (facts that changed, each with its source, or "none"). Filtered output only, no whole logs. End with a `Recurring:` line: `none`, or the class name with its earlier instances and their sources.

The reasons for each line are in docs/lessons.md.
