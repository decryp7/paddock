# Development

## Layout

Machine setup shared by every Paddock app (tools, build cache, worktrees, test runs): [paddock/docs/dev-setup.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/dev-setup.md). This page adds only what is specific to this app.

```
crates/dyno-core         pure core: model, grouping, diagnosis, health, alarms, protocol, ports
crates/dyno-platform     OS adapters (windows/, macos/, linux/) and test fakes
crates/dyno-agent        the agent: sampler, server, handlers, store, rollup, service, cli
crates/dyno-helper       the optional privileged helper (ADR 0027): closed request list, per-OS install through paddock-service
crates/dyno-plugin-api   what a plugin depends on; crates/dyno-plugin-host guards plugins
plugins/                 example plugin
app/src-tauri            the app without its window, crate dyno-app (start, link to the agent, tray, start at login, quit, commands, AI access)
diagrams/                draw.io sources and SVGs
docs/                    this documentation, ADRs, screenshots
scripts/                 checks of what ships and what the texts promise, wire fixtures, the pin of the disk-health tool
```

## Prerequisites

Rust stable (1.89+, `rust-version` in the workspace `Cargo.toml`), the Xcode command line tools on macOS, the MSVC build tools on
Windows. Optional: `cargo-deny`, `git-cliff`, `lefthook` (`npx lefthook install` for the pre-commit hooks). The checks in `scripts/` still need Node 24.

## Develop

```sh
cargo run -p dyno-agent -- run     # an agent in the foreground (the command line finds it through agent.json)
cargo run -p dyno-cli -- status    # what that agent measures
cargo run -p dyno-agent -- once    # one measurement
```

Use a private `CARGO_TARGET_DIR` for heavy builds and `DYNO_DATA_DIR=/tmp/dyno-dev` to keep a development agent out of your
real data folder. An agent on such a folder never uses this computer's administrator helper (its status says "not included"),
so it reads only what your account can. Do not run `cargo fmt --all` or `cargo clippy --fix` across the workspace while others are editing; format
your own files with `rustfmt --edition 2021 <files>`.

### On a Mac

`docs/macos.md`. Real macOS platform tests spawn their own dummy processes and act only on those.

### On Linux

The Linux adapters are built and tested by CI's Linux job on the Linux runner. *Note 2026-11-26:* `scripts/linux-verify.sh` and
`scripts/linux-container.sh` (a local OrbStack or Docker container) are removed; no container or VM runs on this Mac. See [linux.md](linux.md).

### Windows

Windows-only code must type-check from other hosts: `cargo clippy -p dyno-platform -p dyno-agent --all-targets --target
x86_64-pc-windows-msvc` (and `x86_64-apple-darwin` for macOS code). Real behaviour is verified on the Windows CI runner.

## Quality gates

Before committing:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
cargo deny --workspace check
node --test scripts/check-wording.test.mjs scripts/check-shipped.test.mjs
```

Coverage: `dyno-core` at least 99 % lines (`cargo llvm-cov -p dyno-core --summary-only`, with a private `CARGO_TARGET_DIR`).
Tests never leave processes behind, never touch real user folders and are timezone-independent (CI runs the unit tests once
with another `TZ`).

## App icon

The icon set is not drawn here. It comes from Paddock's `icons/dyno`, the family's isometric icon: `app/src-tauri/icons` (the app's icons and the
pictures that the tray code embeds) and `docs/images/dyno-icon.svg` for the README. Never keep a local icon source: it would
revert the family icon. To change the icon, change it in Paddock (`icons/tools/iso-family.mjs`), rebuild there and run `node icons/tools/install.mjs`
in the Paddock checkout; `install.mjs --check` fails when a copy differs from the build.

## CI/CD

Dyno is on Paddock's shared CI kit (WP-C4): its gates are legs of `.gitea/workflows/ci.yml` (`apps/dyno/paddock.ci.json`, run by
`.gitea/actions/app-gates`), and it builds no installers until its GPUI version (roadmap 1706).

| Leg | Runner | What it checks |
| --- | --- | --- |
| `app dyno (ubuntu-latest)` | Linux container | what ships and what the texts promise; `cargo fmt --check`, clippy `-D warnings`, nextest (the Linux adapters and parsers against the container's real `/proc` included), doc tests, `cargo deny`; until the web folders are deleted also the build and the kept unit tests of the pages |
| `app dyno (windows-latest)`, `(macos-latest)` | host runners | clippy (also on Windows: `windowsClippy`), nextest, doc tests for the OS adapters; tests act only on dummies they spawn; a kept build folder, host clean-up of this job's test programs |

Host runners keep a persistent build folder outside the workspace (the job slot's kept folder `target-dyno-app-s<n>` in the
CI home, Paddock ADR 0025), and `./dev health` at the start of each job clears the oldest build output when the disk fills up. CI could not be run when the workflow was written; see roadmap G15.

## Architecture documents and diagrams

The diagrams are generated, not hand-drawn: `docs/diagrams/src/*.mjs` build `diagrams/*.drawio` from the Paddock diagram kit
(`diagrams/tools` at the monorepo root) and `docs/diagrams/src/build.sh [name…]` regenerates everything and exports it
to `diagrams/svg/` (theme-aware SVG) with the draw.io desktop CLI; `dyno-overview.svg` is a hand-written SVG from
`overview.mjs`. Change the script, not the picture. Follow [`diagrams/STYLE.md`](../diagrams/STYLE.md), look at the exported
picture in both themes before committing and update the date in `common.mjs` when a diagram changes.

## Where to add things

| I want to … | Start in |
| --- | --- |
| Add a measurement | a `Reading` field in `dyno_core::metrics`, the adapter's probe per OS |
| Support a new OS or sensor | a new adapter behind `dyno_core::ports` in `dyno-platform` |
| Add a request | `dyno_core::protocol` (`Request`, `Reply`, `PROTOCOL_VERSION`), a handler in `dyno-agent`; `scripts/regen-wire-fixtures.sh` records its JSON |
| Add a setting | `dyno_core::settings` (optional with a default; bump `SCHEMA_VERSION` for a breaking change and add a migration with a test) |
| Add something the app does by itself | `app/src-tauri/src`: a decision with its test, a function in `commands.rs`; what a window has to do goes through `front.rs` |
| Write a plugin | [plugins.md](plugins.md) |
| Record a decision | a new ADR in `docs/adr/` and a line in its README |

## Tests

Rust: unit tests beside the code, adapter tests against temporary trees and scripted tools (Linux `HostPaths` and `Tools`),
real-OS tests that spawn and kill their own dummies, and end-to-end agent tests against a private data folder. The app
is tested over the fakes of its ports (`front.rs`, `testrig.rs`): no window opens. Every bug fix starts with a failing regression test.

## CI image and compile cache

Linux CI jobs run in the [garage](https://dev.decryptology.net/decryp7/garage) image (Rust, Tauri libraries, Node,
Playwright browsers, sccache), so the jobs no longer install system packages. The Rust test and bundle jobs compile with
`sccache`; its cache directory `/sccache` is saved and restored with `actions/cache`, keyed on `Cargo.lock`. The
step `sccache statistics` in each job shows the hit rate.

Optional upgrade (faster, needs a change to each runner's `config.yaml`): keep the cache on the runner host so no
restore or save is needed, then drop the two `actions/cache` steps named after sccache:

```yaml
container:
  options: "-v /var/cache/sccache:/sccache"
  valid_volumes:
    - /var/cache/sccache
```

See the [garage README](https://dev.decryptology.net/decryp7/garage) for the measurements.
