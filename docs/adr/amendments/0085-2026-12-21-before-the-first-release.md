# Amendment to ADR 0085 (2026-12-21): two more things before the first release

- Status: Accepted (user, 28 December 2026). Proposed 2026-12-21. Adds to the gating list of §8; branch `fix/ci-app-legs-token`.
- Why: `tools/paddock-dev/tests/it/job_credentials.rs` names what it leaves open. A comment in a test reminds nobody when a tag is asked for.

Neither of the two is built yet (note, 28 December 2026). They belong to the roadmap entries 1597 and 1696.

The next tag of an app also needs, in this order:

1. **The signing job** (decision 819 of 2026-12-20; §7 D7): the updater's key only in a job of its own that starts no built file. It closes the two lines
   of `tools/paddock-dev/tests/it/job_credentials_open.txt`. Its own amendment comes with the change.
2. **`fix/kept-tool-not-writable`:** a job with a secret that can publish, sign or write code or releases starts no kept `./dev`. Today every job of a
   host can replace the kept tool (T1), and the launcher believes what the tool says about itself. Such a job gets the tool in a folder of its own,
   from main's package store with its checksum, or builds it before any secret is there.

**What the second one does not close:** on Linux, a job that reaches the Docker socket controls the host, so the socket has to be closed first; on macOS and
Windows a process left behind runs under the same account and can change the job's own folder, the toolchain and `~/.cargo` (D6).
