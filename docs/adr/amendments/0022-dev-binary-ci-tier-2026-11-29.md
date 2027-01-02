# Amendment to ADR 0022 section 3.3 (2026-11-29): three tiers of `./dev` binaries, and the Windows one built early

- Status: Accepted (user, 28 December 2026). It follows the ADR [0126](../0126-a-trains-windows-dev-is-built-once-early-and-published-to-a-ci-tier-the-launcher-reads-after-mains-store.md) (proposed 2026-11-29; the user decided the full
  design, work packages 1 to 4, in chat on 2026-11-29). Numbered 0126 when train al landed.
- Taken out again: a proposed amendment of 2 January 2027 to ADR 0126 (roadmap 2144).
- Amends: section 3.3, "How CI gets the binary: content-addressed, written only by `main`", and its amendment of 2026-11-09 (the
  `paddock-dev` generic package of the private organisation `paddock-build-inputs`).

## What stays

The main store, `paddock-build-inputs/generic/paddock-dev/<hash>/`, is **written only by `main`** (`dev-tool.yml`, from source, in a
fresh folder, with `DEV_TOOL_PUBLISH_TOKEN`, a token no other workflow holds). No landing or branch job can write it. A binary never
moves from another tier into it, and `dev-tool.yml` builds `main`'s binary from source even when the CI tier holds the same hash.

## What is added

| Tier | Written by | Read by |
|---|---|---|
| Source build (`bin-source/<hash>`) | the job itself | release and tag jobs only |
| Main store (`paddock-build-inputs`) | `main` only | every job that may download |
| CI tier (`paddock-build-ci/generic/paddock-dev/<hash>/`, same layout) | the `dev-tool-prebuild` job of a landing run, with `DEV_TOOL_CI_PUBLISH_TOKEN` (a bot that is a member of that organisation only) | the launcher on a non-`main` ref, after the main store (`PADDOCK_DEV_CI_PACKAGES`) |

The CI tier holds the same trust as the host runners' shared tool folder and the Linux runner store, which already hold binaries built
from landing and branch runs. Entries are write once; the reader keeps the checks it has (the `.sha256` matches, the binary reports
`embedded <hash>`). A job on `main`, `dev-tool.yml` and every job with `PADDOCK_DEV_DOWNLOAD=0` never reads it. The package's cleanup
rule keeps the 25 most recent versions and removes versions older than 7 days (set by the user, 2026-11-29).

The Windows binary is built once, early: the job `dev-tool-prebuild (windows-latest)` of ci.yml has no `needs`, so it builds under the
host build lock while the plan job runs, and the Windows legs find the binary. The job is optional (`continue-on-error: true`, read by
the job model as "optional": no scope line expects it, no job needs it). Details, measurements and the rejected options are in the ADR.
