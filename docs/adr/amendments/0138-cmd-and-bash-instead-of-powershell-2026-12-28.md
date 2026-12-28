# Amendment to ADR 0138 (2026-12-28): the private Git is made by cmd and bash, not by PowerShell

- Status: Decided by the user, 28 December 2026: shell scripts (cmd and bash), no PowerShell (roadmap 1863).
- Amends: ADR [0138](../0138-windows-private-git.md), which does not say how the action is written. Its decisions 1 to 4 stay.
- Enforcing checks: the tests of `tools/paddock-dev/src/ci_isolation/git_copies.rs` run the action itself on Windows. `removed_names`
  (`tools/paddock-dev/tests/it/removed_names.rs`) fails when a text of the repository names a way round the execution policy,
  short spellings included. The apps' own code (`apps/*/app`, `apps/*/crates`) isn't read.
- Evidence head (ADR 0091), read 2026-12-28: `origin/main` = `d3b17f4c967df9c0e2ae9f154d7b93fa1b8bf576`. No claim here is about released code.

## Why

The execution policy of the runner refuses PowerShell script files. The action went round it: it read its script as text and ran that text
(`Invoke-Expression`). A policy of the machine's owner is not ours to go round.

## What changes

The action is a `cmd` file, `git-private.cmd`, and a bash script, `git-private.sh`.

- `cmd` finds the installed Git, holds the lock and starts each step. Windows lets one program at a time open the lock file for writing, and
  frees it when that program ends, also when the job is killed.
- Bash does what `cmd` can't do well: the key, the copy, the check. The bash of a copy is started by `cmd`, never by the installed bash,
  because programs of two copies of `msys-2.0.dll` should not start each other.
- The first steps run in the installed bash, whose `/tmp` may be gone (nightly 11848). They use no `/tmp`.
- A step names the files of its own Git by `/`, and first asks whether its bash is the one of the Git it was told.

## Cost

| What | Value |
|---|---|
| Added | 1 `cmd` file and 1 bash script |
| Removed | 1 PowerShell script |
| Growth of a list | C173: one entry in, one out; `removed_names`: three scripts that nobody runs in CI |

## Rejected

- Signing the script: a certificate on each machine, and the policy may refuse it all the same.
- Changing the policy for the job: that is the going round which this change ends.
- `./dev`: it does not exist yet when this step runs. It is started by bash.
