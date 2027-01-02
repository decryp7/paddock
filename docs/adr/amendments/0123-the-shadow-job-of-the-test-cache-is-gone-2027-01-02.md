# Amendment to ADR 0123 (2027-01-02): the job `test-cache-shadow` is gone

- Status: Proposed (roadmap 2042).
- Amends: [ADR 0123](../0123-the-ci-job-model-lives-in-one-pure-crate-and-every-reader-asks-it.md), where it names `test-cache-shadow` as a job of `ci.yml` that runs for `crates`, and as one
  of the declared jobs.
- Enforcing check: the job model of `ci.yml` (`./dev plan` and `tools/paddock-dev/tests/it/job_model.rs`): a job that `docs/repo-graph.toml` declares and `ci.yml` doesn't have is an error.

The job only reported what the test cache would have reused. It is out of `ci.yml`, of `[ci.jobs]` in `docs/repo-graph.toml` and of the planner. Nothing else in the record changes.
