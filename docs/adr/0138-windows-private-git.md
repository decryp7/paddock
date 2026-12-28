# 0138. Windows CI jobs use a private copy of the installed Git

- Status: **Accepted** (user, 28 December 2026). Proposed 2026-12-24. Before its number it was called `NEW-windows-private-git`, and code comments may still say so.
- Related: ADR [0025](0025-ci-job-isolation.md) (job isolation); ER-14, ER-21, ER-51, ER-62.
- Evidence (ADR 0091): `origin/main` = `401337b061`; the measurements are runs 11859 to 11864 on measure branches made from it.

## Problem

Git's bash keeps one mount table per Git install and user. The first bash builds it, and the `usertemp` line of `etc/fstab` sets
`/tmp` to that bash's `TMP`. Our `job-tmpdir` points `TMP` at the job folder, which the runner deletes. Every other job's bash then
prints `could not find /tmp, please create!` (nightly 11848; runs 11070 and 11860).

## Decision

1. The action `.gitea/actions/git-private` is the first step of every Windows job that runs bash. It copies the installed Git once per
   Git version, takes the `usertemp` line out of the copy, and puts the copy first on `PATH`. `/tmp` is then a folder inside the copy.
2. A release, signing or publishing job makes its own copy in its job's temp folder (`scope: job`).
3. Every job start checks that bash and git start from the copy and that `/tmp` lies in it. A copy that fails is one warning and the
   job goes on with the installed Git.
4. The clean-up (`ci_isolation/git_copies.rs`) touches only folders with our owner file, and unfinished copies known by their name
   (`git-<key>.part-*`, `.broken-*`, `.removing-*`). The key is computed by the action only, from the Git version, `msys-2.0.dll`,
   `git.exe`, `etc\gitconfig` and the fstab edit.

5. The action is a `cmd` file and a bash script. `cmd` finds Git, holds the lock and starts each step; the bash of a copy is started by
   `cmd`, never by the installed bash. No PowerShell: the runner's execution policy refuses script files, and nothing of ours goes round it.

## What the kept copy is trusted for

A job of any branch can write into the kept copy, and a later job on `main` runs it: the check at a job's start looks at `/tmp` and the
version, not at the files. This lasts until the installed Git changes or the copy is removed. It is accepted: jobs of one runner already
share kept folders that the same account can write, and no job that uses the kept copy holds a signing or publishing secret. Every job
with such a secret uses `scope: job`. Do not point a release job at the kept copy.

## Known limits

- A kept copy that stops passing its check stays until it is 2 days past its last good use. Until then each job warns and goes on with
  the installed Git, where nightly 11848 can happen again.
- The check of a copy has no time limit of its own: a hung `bash.exe` holds the copy's lock until the job's limit. Other jobs go on after
  5 minutes with the installed Git.

## Measured on the Windows runner (runs 11859 to 11864)

| What | Value |
|---|---|
| Size of the installed Git | 404 MB, 9,574 files |
| Copy (`robocopy /E /MT:16`), once per Git version | 12.5 to 14.2 s |
| Finding an existing copy, without starting its bash and git (each job prints the whole time) | 3 to 4 ms |
| `bash -c true`, installed and copy | 38 to 40 ms |

## Rejected

- An fstab line changed by hand: a person on each machine, a Git update can undo it, and the installed Git stays shared.
- A stable `TMP` for every process of a job: each test gets its own `TMP`, so tests still build a short-lived table.
- A long-lived "anchor" bash that holds the table: not shown to hold (run 11861), and it cannot repair a table that is already bad.
- A runner account or one job per host: set up by hand, or slower for good.

## Enforcing checks

- `conformance/src/util/windows-bash.mjs` and its Rust port: every Windows job uses the action before its first bash step, and no
  workflow names Git's folder.
- `conformance/test/ci-actions.test.mjs`: a release, signing or publishing job uses `scope: job`.
- `removed_names` (paddock-dev): no text of the repository names a way round the execution policy.
- `ci_isolation::git_copies` tests: the fault and the fix on a real Git bash (Windows), the clean-up, the owner file.
