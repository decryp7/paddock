# Sighter — engineering rules for coding agents and contributors

Sighter finds UI elements by sight: a recorder, a labelling and training studio, and a local locator server that tests
query. The stack follows the Paddock family: a Rust core and a window in GPUI. **No product code exists
yet**; the design is `docs/proposal.md` (open questions pending). Read it and `docs/suite-lessons.md` before building.

## Paddock rules and the monorepo

The family's binding rules are [docs/rules.md](../../docs/rules.md), and the rules for all work in this repository are the root
[AGENTS.md](../../AGENTS.md); read both first. This file is Sighter's own part. Where they disagree, the rules win, then the root's file, then this one.

## Sighter-specific rules

- **Vision first.** Locating works from pixels alone. Accessibility trees (UIA, AX, AT-SPI, DOM) are an optional
  `LabelSource` that speeds up labelling; nothing at run time may depend on them.
- **Licences of models.** No AGPL, GPL or non-commercial models or weights: no Ultralytics YOLO (v5/v8/v11/v12), no
  YOLOv9/v10, no YOLO-NAS weights, no OmniParser `icon_detect`. Prefer Apache-2.0/MIT detectors (RT-DETR, D-FINE, DEIM,
  YOLOX, RF-DETR after verifying weights). Record every model's licence (including base weights) in the model card and
  verify it against the official repo before adopting.
- **Never click blindly.** Anything that acts on the UI acts on a located, scored element. Unreviewed elements block
  unattended runs; low confidence returns "needs labelling" rather than a guess.
- **Recordings may contain secrets.** Redaction is applied before anything is written, password fields pause capture,
  typed key text is not stored by default, run folders have retention caps, and recordings are never logged, uploaded or
  committed.
- **Tests never touch TCC-protected folders or real user data** (Desktop, Documents, Downloads, Photos, and similar),
  and never capture the developer's real screen content into fixtures. Use generated or synthetic fixtures; derive data
  folder, port and socket names from a test-specific folder, never the production names.
- **Pitwall is always optional.** Recording, labelling, training and locating work without it; Pitwall-assisted features
  (label suggestions, naming, grounding fallback, step descriptions) show a clear "Needs local AI" state instead of an
  error. Use the shared `paddock-pitwall` client, and send batch labelling at Pitwall's batch priority.

## Security and robustness

- Never trust the window. Validate every argument where it enters, and every API request. The server binds loopback only,
  with bounded request sizes and image dimensions. Open only paths the user chose; canonicalize them.
- The app has only the rights that it needs, no wildcards, and shows no content from the internet. Text from outside is shown as text, never as
  markup, and is never run.
- Local only: no telemetry and no cloud. Crash reporting, if any, is opt-in. Logs contain no screenshots, OCR text or
  secrets by default.
- Parsers and decoders never panic on any input and enforce limits (image size, frame counts, project size). No
  `unwrap()`/`expect()` on user data or I/O outside tests. Library errors are typed; the app edge converts them to
  messages for the UI.
- Capture, inference and training run out of process or off the UI thread, with timeouts; a capture or model fault never
  takes down the studio or the server. Large results are paged.
- Contain failures, degrade with a clear next step, version and migrate persistent state, tolerate missing or corrupt
  files, and bound every unbounded input. Every robustness behaviour has a test that triggers the failure.
- Never wait for another process before the window shows something.

## Testing and quality gates

- Every change ships with tests; every bug fix starts with a failing regression test. Targets: core ≥ 99% lines. Coverage is necessary, not sufficient.
- Before committing, once the code exists, these must pass:

  ```sh
  cargo fmt --all --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  cargo deny --workspace check
  node --test scripts/release/publish.test.mjs
  ```

## Dependencies, commits and releases

- Prefer well-maintained, permissively licensed (MIT/Apache-2.0) dependencies; `deny.toml` lists the allowed licences.
  Commit `Cargo.lock`. Renovate updates dependencies.
- Use Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `ci:`, `chore:`). **Never add a
  Co-Authored-By trailer or any AI attribution** to commits or PRs.
- Releases are `sighter-v*` tags following semver, published with `scripts/release/publish.mjs`. Never tag a `[skip ci]` commit;
  read the release lessons in `docs/suite-lessons.md`.
- Record significant architecture decisions as ADRs in `docs/adr/`.
