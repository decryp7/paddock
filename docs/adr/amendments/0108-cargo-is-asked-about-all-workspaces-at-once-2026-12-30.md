# Amendment to ADR 0108 (2026-12-30): cargo is asked about all workspaces at the same time, and no answer is stored

- Status: decision 1919 of 2026-12-30.
- Amends: ADR [0108](../0108-bulk-apis-one-call-for-many-items.md), D-TD2 ("cache the Cargo graph keyed by the manifests' blob ids") and TD-2 in
  WP-11. The stored graph was never built. All other decisions stay.
- Enforcing checks: the tests of `crates/paddock-repo-graph/src/cargo.rs`. In `all_workspaces_are_asked_at_the_same_time_and_answer_in_the_order_asked`
  every call waits for the others, so it is red when they run one by one. `a_cargo_that_hangs_is_ended_and_named_and_the_others_answer` holds what
  its name says.
- Evidence head (ADR 0091), read 2026-12-30: `origin/main` = `45da0157c0e1259a41b7bb2bd0c7ac9dfba99f54`. No claim here is about released code.

## Why

- **The key would be wrong.** Cargo finds the test programs of a crate by looking into its folder. A new file under `tests/` changes cargo's answer
  and no `Cargo.toml`. A graph stored by the manifests would not know the new test, and a push or a landing would leave it out without a word.
- **The other way is nearly as quick.** Reading the 23 workspaces took 0.58 s one after the other and takes about 0.09 s at the same time
  ([benchmarks](../../benchmarks.md), "cargo metadata of all workspaces at once"). About 830 readings a day were counted on the development Mac.

## What changes

- `CargoMetadata::metadata` takes all manifests in one call and gives an answer or an error for each, in the order asked.
- `CargoCli` starts one cargo for each, all at the same time. No number of ours stands between them and the machine (decisions 606 and 652): the
  workspaces bound it, 23 today. With other builds running, all at once took 0.08 to 0.13 s and 8 at a time 0.11 to 0.14 s, measured on one Mac.
  Each start still counts in the budget tests.
- When one cargo fails or hangs, the others end as usual. One that hangs is ended after 30 minutes in which nothing of it moves, as before. The
  error names every workspace without an answer, and there is no graph.

## Rejected

- A key over every file of the crates: it changes with nearly every commit, so it saves little.
- An answer kept for one run only: each step reads the graph once already (ADR 0117 §9).
