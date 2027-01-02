# Amendment to ADR 0021 (2027-01-01): Windows' code checks also run on CI's Linux machine

- Status: Accepted (user, 2 January 2027; roadmap 2062).
- Amends: decision 3 of [ADR 0021](../0021-portable-tests.md) ("The Microsoft CRT/SDK licence is accepted for local use") and its risk "A CI job using xwin would need its own decision."
- Enforcing checks, all built in this branch: `scripts/ci-image.test.mjs` and `ci-image/verify.sh` (no file of Microsoft's in an image), `tools/paddock-dev/src/ci_windows_files/tests.rs`
  (one place, fixed versions, never half files), `tools/paddock-dev/tests/it/windows_files_in_ci.rs` (no job of `app-release.yml`, `publish.yml` or `tag.yml` calls it, and no step that packs
  an installer gets the folder), `tools/paddock-dev/tests/it/contracts.rs` (where each check runs).

## What changes

Microsoft's SDK and C library may also lie on CI's Linux machine, in one folder of their own in a fixed version, fetched from Microsoft by CI. They never go into an image, an artifact or a store.

Clippy for Windows and the look for dropped errors by type run on Linux in landings and trials, in the tool, `crates`, the kit (with both sets of features) and the active apps that ask for it.
For an app, each program is also checked alone (the `hostRustChecks` of its contract): in run 14340 Clippy was green, and a crate of Dyno alone did not compile for Windows.
Tried on 1 January 2027 in run 15406: green in the tool, `crates`, the kit and Dyno, and Clippy saw a planted fault in each
([benchmarks](../../benchmarks.md#2027-01-01-clippy-for-windows-on-cis-linux-machine-roadmap-2062)). In the nightly, a release and a tag they run on
Windows, as before, and on Linux only for an app that has no Windows job.

## Why the folder may be shared

ADR 0111 forbids a shared folder that jobs write. This one is made once under a lock, named after its versions, renamed into place, and then read. It holds no build output, so it is not what
roadmap 2004 dropped. The tests themselves always run on Windows.

## When

Landings and trials lose their Windows jobs (roadmap 2144) after three green runs in which both sides ran and gave the same answer, and after a planted fault that each look saw on
both sides.

| Run | Commit | Tool | `crates` | Kit | An app |
|---|---|---|---|---|---|
| 15850, landed | `db6fdd4d8d` | both green; Linux 114 s and 83 s | both green; Linux 61 s and 59 s | both green; Linux 116 s, 20 s and 113 s | Dyno: both green |
| 15873, landed | `623b19d647` | both green; Linux 103 s and 68 s | both green; Linux 46 s and 44 s | both green; Linux 124 s, 17 s and 117 s | Dyno: both green |
| 15992, landed | `4fb5ee3b0e` | both green; Linux 116 s and 92 s | both green; Linux 69 s and 67 s | both green; Linux 169 s, 17 s and 167 s | Dyno: both green |

The seconds are Clippy's and, last, those of the look by type. In these runs the two looks ran side by side; now they run one after the other, with the same commands.

**The planted faults on Linux: 8 of 8 seen** (2 January 2027). Each look was green without the fault and red with it, and named it: Clippy and the look by type at the tool, `crates` and
the kit, Clippy at Dyno, and each program of Dyno alone (run 15864; Clippy at the tool in run 15888).

**The same eight faults on real Windows: 8 of 8 seen** (2 January 2027, run 16109, commit `aad9430e84`). The same commands on the Windows PC: each look was green without the fault
and red with it, and named it. So both systems see the same. The run's times say nothing about Linux against Windows: the PC had just been restarted with other processor settings.

**"Each program alone" is proven by its planted fault and by no landing,** because it came with this change. With that fault in Dyno, Clippy for Windows stayed green and only this look turned red.

## What it gives up

A difference between the two systems' compilers shows up at night, not in the landing. A build script that behaves otherwise on Windows is then seen first by the tests' own build there.

## Way back

Give landings and trials their Windows jobs back: take back the one commit of roadmap 2144 that left them out. The looks on Linux can stay or go, they need nothing from it.
