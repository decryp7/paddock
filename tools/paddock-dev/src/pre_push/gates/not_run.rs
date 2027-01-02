// Extracted from gates.rs (user decision 417): one file per gate row, so a row changes in one place.

/// What CI runs on a branch that the push gate does not, with the reason; printed with every run (ADR 0038 §3: the gate prints
/// the difference). Each line is a gap to close by a work package or a decision, not a promise that CI will not find it.
pub const NOT_RUN: &[(&str, &str)] = &[
    (
        "cargo hakari verify (workspace hack)",
        "needs the CI image's pinned cargo-hakari; WP-3 moves it into the contract. The `locks-guard` row runs `cargo hakari generate --diff` when a manifest changed (report-only)",
    ),
    (
        "cargo machete (unused dependencies)",
        "needs the CI image's pinned cargo-machete; WP-3",
    ),
    (
        "every shared crate built from its package (./dev ci run crates packaged)",
        "358 s for 61 crates on this Mac (2026-12-20), so a packaging fault is first seen in the nightly or at a tag",
    ),
    (
        "cargo deny outside Pitwall",
        "each workspace's deny.toml is checked by CI only; WP-3",
    ),
    (
        "lint and type-check of touched TypeScript (eslint, tsc)",
        "per-project commands live in YAML until WP-3's contracts",
    ),
    (
        "Linux Clippy and Linux tests, the guardian's acting tests as uid 65534",
        "CI-owned: the Linux jobs on the Linux runner; no VM or container starts on this Mac (user, 2026-11-26)",
    ),
    (
        "the real-browser tests of crates/ when no test browser is given (CHROMIUM_TEST_PATH)",
        "CI-owned: ci.yml's crate jobs run them on Linux, macOS and Windows and fail without the browser; a local run installs none (ER-14). The `tests crates` row names the ones it left",
    ),
    (
        "Clippy and the Windows lint of workspaces reached only through dependencies",
        "CI covers them, the Windows lint on Linux too (ER-9 overlap, roadmap 2062); only workspaces with a changed file of their own are linted here",
    ),
    (
        "vitest and Playwright in a developer's push; Windows tests anywhere locally",
        "slower local checks run beside CI after dispatch (ER-9); the nextest `ci` profile of every touched Cargo workspace runs on this host (`tests <ws>`, narrowed to the reached packages, through the test cache; a developer's push too since user decision 164, 2026-11-29) with the repository-wide audits (`member-audits`); Windows stays CI's. Doctests run nowhere (the `doctests` row)",
    ),
];
