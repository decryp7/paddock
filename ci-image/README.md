# ci-image: the shared CI image (plan X53)

`paddock-ci` is what every Linux CI job of the Paddock family runs in. It builds on the `garage` image (Rust toolchain with clippy,
rustfmt and llvm-tools, cargo-nextest, cargo-llvm-cov, cargo-deny, Node, sccache) and adds what the jobs need beside it.

| Tool | Pin | Source |
|---|---|---|
| sccache | 0.22.0 (same checksums as `.gitea/actions/setup-rust`) | GitHub release, SHA-256 checked |
| cargo-hakari, cargo-machete | 0.9.39, 0.9.2 | GitHub releases, SHA-256 checked |
| cargo-xwin, with Rust's target for Windows | 0.23.1 | GitHub release, SHA-256 checked; the target from rustup |
| clang, lld and llvm, also as `clang-cl`, `lld-link` and `llvm-rc` | 20.1.2; Microsoft's C++ library refuses one that is too old (STL1000: 14.44 wants 19) | Ubuntu |
| shellcheck | 0.11.0 (same pin and checksum as engineering-playbook's `ci.yml`) | GitHub release, SHA-256 checked |
| Chrome for Testing | 156.0.8078.47 (the build the apps download: `paddock-chromium`'s `chromium.toml`), `CHROMIUM_TEST_PATH` set | Google storage, SHA-256 checked (amd64 only) |
| draw.io desktop | 32.6.10 (GitHub release jgraph/drawio-desktop, the `.deb`, 2026-11-04; `./dev svg-drift` re-exports every `.drawio` with it), amd64 only | GitHub release, SHA-256 checked |
| Node | the major in `/.nvmrc` (checked, not installed) | garage |
| Libraries for GPUI and Chrome, Mesa's software Vulkan driver, fonts | Ubuntu's, each by its name in the `Dockerfile` | Ubuntu |

**No file of Microsoft's may be in the image.** It can be fetched without a login, and the licence doesn't allow to hand the Windows SDK and the
C library on. `verify.sh` looks for them and fails. A job that checks code for Windows gets them from `./dev ci windows-files` (roadmap 2062).
DuckDB isn't in it either: Debrief fetches the version that it pins.

The last Dockerfile step runs `verify.sh` (`paddock-ci-verify`): the build fails when a tool is missing or off its pin, and
`/etc/paddock-ci-release` lists every version. Jobs test `[ -f /etc/paddock-ci-release ]`; the `setup-rust` action then skips its
toolchain install.

Rust has the version of the root `rust-toolchain.toml`, installed under its own name and made the default, so a rebuild doesn't take a newer one. `verify.sh` and
`scripts/ci-image.test.mjs` hold both. `jq` is for the hook tests of `paddock-dev`, which run the old shell hooks. Build a new version before a job names it.

## Building

Manual dispatch of `.gitea/workflows/ci-image.yml` (linux/amd64, pushed to `dev.decryptology.net/decryp7/paddock-ci` as
`v<VERSION>` and a dated run tag). The workflow refuses a version that the store already has. Never push from a workstation. Bump `ci-image/VERSION` with any change to what the
CI image contains or does, and point `ci.yml` at it; `scripts/ci-image.test.mjs` checks the two agree and that the pins agree with
the repo. Local smoke test: `docker build --platform linux/amd64 -t paddock-ci-smoke ci-image`, then remove it.

## No local image

*Note 2026-11-26:* the local linux/arm64 stand-in for garage (`garage-arm64.Dockerfile`, with `garage-release.txt` and the
`tools/linux-container.sh` that built it) is deleted: no container or VM runs on the Mac (user decision, docs/rules.md rule 101). The Linux
jobs run in this image on the Linux runner only. The smoke test above is for the person who owns the image build, on the build host.

## Bumping a pin

Change the version ARG, download each asset, `shasum -a 256` it (machete publishes `.sha256` files to compare), put the sums in the
matching `*_SHA256_*` ARGs. A mismatch makes the build fail rather than trust an unverified file.

**A new Rust starts in garage.** First build garage's slim image with that Rust, then put its tag and digest into `GARAGE_IMAGE` and into every
workflow line that names garage (`scripts/ci-image.test.mjs` holds these equal). Otherwise the nine jobs that run in garage itself
download the new Rust on every run, and no test says so.
