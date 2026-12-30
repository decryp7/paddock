# Development

## Layout

Machine setup shared by every Paddock app (tools, build cache, worktrees, test runs): [paddock/docs/dev-setup.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/dev-setup.md). This page adds only what is specific to this app.

```
crates/pitcrew-core      pure logic: rules, state machines, config, protocol (no I/O)
crates/pitcrew-service   the background service: supervision, OS service integration, IPC server
app/src-tauri            the app without its window: feed from the service, tray, repair at start, hand-off (the web window is gone, roadmap 1706)
scripts/                 sidecar.mjs, macos-bootstrap.sh, macos-verify.sh (commit lint, latest.json, publish, bundle verify and check-index are the shared kit in conformance/)
docs/adr/                architecture decisions (0001-0012)
docs/diagrams/           draw.io sources (.drawio) and exported SVGs; see design.md
.gitea/workflows/        CI
```

## Prerequisites

- Rust stable (1.88 or newer; `rustup` with `clippy` and `rustfmt`).
- On Windows the MSVC build tools; on macOS the Xcode command line tools.
- Optional: `cargo-deny` (licences and advisories), `cargo-llvm-cov` (coverage), `lefthook` (git hooks:
  `npx lefthook install`).

Use a private build folder when several checkouts or agents build at once, e.g.
`CARGO_TARGET_DIR=~/.pitcrew-target`.

## Develop

```sh
cargo run -p pitcrew-service -- --help
cargo run -p pitcrew-service -- check-config     # reads pitcrew.toml from the data folder
```

The data folder is `%ProgramData%\Pitcrew` on Windows, `~/Library/Application Support/Pitcrew` on macOS and
`~/.local/share/Pitcrew` on Linux (`$XDG_DATA_HOME/Pitcrew`).

### The Windows service

From an elevated prompt (the app will do this through UAC):

```powershell
cargo build -p pitcrew-service
target\debug\pitcrew-service.exe install     # registers "Pitcrew" (automatic, delayed start, LocalSystem)
sc.exe start Pitcrew
sc.exe query Pitcrew
target\debug\pitcrew-service.exe uninstall
```

Register the binary from a stable location: the SCM keeps the path. `pitcrew-service run` supervises in the
foreground (for development); `status` asks a running service for its state.

## Quality gates

Everything in AGENTS.md "Testing and quality gates" must pass before committing:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny --workspace check
node --test conformance/test/*.test.mjs   # (repo root) the shared scripts
(cd app && npm audit --omit=dev --audit-level=high && npx ng lint && npx ng build && npx ng test --watch=false)
```

Platform code must type-check on the other OS too (no SDK needed for these crates):

```sh
rustup target add x86_64-apple-darwin x86_64-pc-windows-msvc
cargo clippy -p pitcrew-core -p pitcrew-service --all-targets --target x86_64-apple-darwin -- -D warnings
cargo clippy -p pitcrew-core -p pitcrew-service --all-targets --target x86_64-pc-windows-msvc -- -D warnings
```

Coverage of the core: `cargo llvm-cov -p pitcrew-core --summary-only` (target ≥ 99% lines). UI coverage:
`npx ng test --watch=false --coverage`.

## App icon

The icon set is not drawn in this repo. It comes from Paddock's `icons/pitcrew` (the family's isometric icon) and is copied in by
`node icons/tools/install.mjs` (run in the Paddock checkout): `app/src-tauri/icons` (the Tauri set and the tray PNGs the tray code embeds),
the in-app copies under `app/public`, and `docs/images/pitcrew-icon.svg` for the README header. `install.mjs --check` (and the `check-icons`
script) fail when a copy differs from the build. Never run `tauri icon` on a local source and never keep a local icon source: it would
revert the family icon. To change the icon, change it in Paddock (`icons/tools/iso-family.mjs`), rebuild there and install again. Pitcrew ships no mobile or Store packages, so the installed set keeps only the files its bundle uses.

## CI/CD

Pitcrew is a leg of the monorepo's `ci.yml` (`apps/pitcrew/paddock.ci.json`, the shared `app-gates` action): on Linux format,
clippy, nextest, doc tests, `cargo deny`, then the frontend (npm audit, lint, build, unit tests with coverage); on Windows and
macOS the Rust gates (clippy not on Windows) for the code that differs there. Commit messages are checked by the push gate
and by C23 in `ci.yml`'s conformance job. No installers are built until its GPUI version (roadmap 1706). See [releasing.md](releasing.md).

## Architecture documents and diagrams

- Prose: [architecture.md](architecture.md); every diagram on one page: [design.md](design.md); decisions:
  [adr/](adr/0001-architecture.md). Update them with the code: a change to a module, a protocol message, a state or a
  platform changes the matching diagram and paragraph in the same commit.
- Diagrams are draw.io files in `docs/diagrams/*.drawio` (uncompressed XML) following
  [diagrams/STYLE.md](diagrams/STYLE.md). After editing one, export all of them:

  ```sh
  bash ../../diagrams/scripts/export-diagrams.sh "$PWD/docs/diagrams"   # from apps/pitcrew; needs draw.io desktop (DRAWIO overrides the executable) and node
  ```

  It writes `docs/diagrams/svg/<name>.svg` (transparent, follows light or dark; `design.md` and the README embed these)
  and `docs/diagrams/png/<name>.png` (2x, not committed). `pitcrew-overview.svg` is a hand-written SVG with the same tokens
  and is edited directly. The export script is copied unchanged from Paddock's diagram kit (`diagrams/` in the paddock
  repo), which also has the shape library and templates. Open the exported SVGs and check them for overlaps and clipped
  text, in light and dark, before committing.

## Where to add things

- **A protocol message:** `pitcrew_core::protocol` (`Request`/`Response`), the supervisor's `request` handler, the app's
  DTOs (`app/src-tauri/src/dto.rs`) in the same change; bump `PROTOCOL_VERSION` if the
  meaning of an existing message changes. Queries must not mutate (`Request::mutates`).
- **A rule** (stall, restart, update, cleanup, status): a pure function or state machine in `pitcrew-core` with a unit
  test first; the service only feeds it inputs and carries out its actions.
- **A runner kind:** a `RunnerKind` variant with its release description in `distribution.rs` (and a discovery parser if
  needed), then the service adapter; update the diagrams that name the kinds.
- **An OS:** a `platform` adapter (`dispatch`, `install`, `uninstall`), launcher behaviour, `service_paths` and
  `service_spec`; add the target to the type-check commands above and a guide like [linux.md](linux.md).

## Tests

| Layer | Where | Runs |
| --- | --- | --- |
| Core unit tests (rules, state machines, parsing, migration) | `crates/pitcrew-core/src` | `cargo test -p pitcrew-core`; coverage target 99 % lines |
| Service integration tests against a fake runner and a controllable clock | `crates/pitcrew-service/tests`, `examples/fake_runner.rs` | `cargo test -p pitcrew-service` (Windows, Linux, macOS CI) |
| Transport tests (the real pipe or socket) | `crates/pitcrew-service/tests/transport.rs` | same |
| What the app decides, against a fake `ServiceClient` | `app/src-tauri/src` | `cargo test --workspace` |
| Things that need a real desktop | [testing-manual.md](testing-manual.md) | by hand before a release |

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
