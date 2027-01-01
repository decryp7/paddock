# ci-image: the shared CI image (plan X53)

`paddock-ci` is what every Linux CI job of the Paddock family runs in. It builds on the `garage` image (Rust toolchain with clippy,
rustfmt and llvm-tools, cargo-nextest, cargo-llvm-cov, cargo-deny, Node, sccache) and adds what the jobs need beside it.

| Tool | Pin | Source |
|---|---|---|
| sccache | 0.22.0 (same checksums as `.gitea/actions/setup-rust`) | GitHub release, SHA-256 checked |
| cargo-hakari, cargo-machete | 0.9.39, 0.9.2 | GitHub releases, SHA-256 checked |
| cargo-xwin, with clang, llvm and Rust's target for Windows | 0.23.1 | GitHub release, SHA-256 checked; the others from Ubuntu and rustup |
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

v3 (not yet built when `ci-image/VERSION` and the workflows moved to it, 2026-11-13) includes Rust 1.100.0 (the `channel` of the root `rust-toolchain.toml`, checked by `scripts/ci-image.test.mjs` and by `verify.sh`: installed under its own name and made the default, so a rebuild does not track newer releases; `verify.sh` fails if the default is not that version), shellcheck, DuckDB 2.0, `jq` and draw.io (until then the `tools` job unpacks the same pinned package itself) (the live oracle of `paddock-dev`'s hook tests runs the old shell hooks, which need it; the test fails when `jq` is missing). Dispatch `ci-image` before anything that names `paddock-ci:v3` lands.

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
