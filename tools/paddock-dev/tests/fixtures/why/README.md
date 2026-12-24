# Fixtures of `./dev runs why`

Real runs of 2026-12-22, recorded once and cut down to what the reader reads (`src/runs/why.rs`): run 11693 with the failed-only round 11692 and the
red run 11672 of the same branch, and run 11687 with its neighbour 11686, whose test job held one of the three Windows slots.

- `jobs.json`, `runs.json`: the server's answers for these five runs, unused keys left out, runners renamed. Steps only where a log is here.
- `workflow.yml`: names, needs and `continue-on-error` of the jobs of `ci.yml` at 11693's commit.
- `land-*.clef`: the landing tool's event files, only the step and run events, without messages, paths and process ids.
- `log-<job>.txt`: the lines that begin a kind of work, and of each package's passed tests the slowest one, so the shares of the packages are not
  the real ones. Paths are cut out. The other jobs have no log here: the reader says "not measured" for them.
- `jobs-attempts.json`, `runs-attempts.json`: the same of nightly 11736, of which one failed job was started again (the server lists all its jobs twice), and
  of run 11737, which shared the machines with it. Jobs that did not run are left out.
