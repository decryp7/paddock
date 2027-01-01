# Amendment to ADR 0022 (2027-01-01): a release takes the finished `./dev` of main's store

- Status: Proposed. Decision of 1 January 2027, roadmap 2066: a release uses the finished tool, the job before the signing included.
- Amends: ADR [0022](../0022-rust-developer-and-ci-tool.md) §3.3 and "Decisions taken" item 2 ("release and tag jobs always build fresh"), the risk table ("releases build from source
  without shared caches"), and the amendment of 2026-12-24 ("A release builds `./dev` from source"); rule 78 (d).
- Enforcing checks: `tools/paddock-dev/tests/it/wrapper_download.rs` (the four tests `a_release_*`), `conformance/test/dev-tool-cache.test.mjs`, and
  `conformance/test/ci-actions.test.mjs` (no workflow decides where `./dev` comes from). `./dev ci run-test --rehearsal` goes red when the tool comes from a folder of other jobs.
- Evidence head (ADR 0091), read 2027-01-01: `feat/release-finished-tool` on `f53d923f8b`, not on main. No claim here is about released code.

## What holds

A run for a tag, and the jobs `bundle` and `check` of a rehearsal `as_tag`, ask **main's store and nothing else** for the tool of their own commit, named by the hash of its inputs. When it has none, or the file doesn't fit its
checksum or the hash, the job builds the tool as before and says so. It lies in `bin-release`, on Windows and the Mac in new folders of the job.

Four other places are never used, because other runs fill them: the finished tools on the same computer, the runner's store beside the compile cache, the Actions cache, and the CI tier
that landing runs write (ADR 0126). So no release takes the tool of a trial, a landing run or a branch `measure/*`. `dev` alone decides this, from the tag or the rehearsal; before, 48 places in
the workflows did.

The jobs that publish crates or make a tag (`publish.yml`, `tag.yml`) go on building their own: they hold a right to write while the tool runs.

## What is accepted

**A wrong tool in main's store could make the packages that are then signed.** The job `sign` doesn't use `./dev`, so the tool never meets the key for updates. But the jobs before it do use it:
it runs while the packages are built, on the Mac with our identity at hand, and it makes the last check of the signed files. The signature would then say that a wrong package is ours.

How a wrong tool could get there:

- **Only our workflow keeps other runs away from the store, not the server.** `dev-tool.yml` uploads on `main` only (`tests/it/dev_tool_workflow.rs`). The key is a secret of the repository, so
  a branch that changes a workflow for that purpose could use it.
- A Linux job that controls Docker could read the key while `publish` runs ([amendment of 2026-12-20](0022-dev-tool-publish-token-2026-12-20.md)).
- The jobs of `dev-tool.yml` that build the tool start a finished `./dev` themselves, as every job on `main` does: on Linux it can come from the runner's store or the Actions cache, on a
  host from the tools folder that its jobs share. A wrong one there could write a wrong tool for main's store.
- The tool is compiled from the shared compile cache, which every CI run can write, and on Linux beside other jobs that could reach into its build. Decision of 1 January 2027, 21:09, with this
  risk named: that build gets no shield of its own (the plan of roadmap 1933 is dropped).

So main's store can be written by: `dev-tool.yml` on `main` as it is meant; whoever changes a workflow on a branch to use the key; and a Linux job that controls Docker while `publish` runs.
What goes into it can be changed by whoever can write one of the places that its build reads: the compile cache, the runner's store, the Actions cache and the shared tools folder.

The checksum doesn't help against that: it lies in the same store, so it finds a broken download, not an exchanged file. Accepted because the repository, its server and its runners
are used by one person, and nobody gets a wrong tool by accident: its name is the hash of its inputs.

## What it saves

Building the tool takes a host about 137 to 225 s in each job, by ADR 0022's own numbers; a download takes seconds. Not measured in a release yet: the first rehearsal `as_tag` after the landing
shows it. A release whose commit changed the tool waits for nothing: until `dev-tool.yml` has published, its jobs build.

## Alternatives

- **Go on building** (as before): no new risk, and some minutes in every job of a release.
- **Only the jobs that build and test take it, and the last check builds its own.** The check would then not rest on the tool that made the packages. Not chosen on 1 January 2027.
- **A key for the store that the server gives to runs on main only.** It would close the first way above. Whether our Gitea can do that is not known; nobody looked into it for this.
