//! The files whose content changes C100's answer (ADR 0060 §4). A real-tree test (`tree::graph_every_c100_input_glob_marks_conformance_on_the_real_tree_*`) holds the planner to this
//! list, so the list has one source.

/// Globs, from the repository root. Rust and TypeScript test files whose diff adds or removes an ignore attribute or an
/// environment guard are a content rule of the model's `guards` extractor, not a glob here.
pub const GLOBS: &[&str] = &[
    ".gitea/**",
    "docs/gates.toml",
    "apps/*/paddock.ci.json",
    "**/package.json",
    "lefthook.yml",
    "AGENTS.md",
    "docs/integration.md",
    "apps/*/AGENTS.md",
    "docs/rules.md",
    "docs/design-guide.md",
    "docs/benchmarks.md",
    "apps/*/docs/performance.md",
    "**/README.md",
    "docs/wiki/**/*.md",
    "conformance/src/checks/**",
    "conformance/src/cli.mjs",
    "tools/paddock-dev/src/gates/**",
    "scripts/**/check-*.mjs",
    "scripts/**/check-*.sh",
    "scripts/**/check-*.ps1",
    "scripts/**/*.test.mjs",
    "conformance/**/check-*.mjs",
    "conformance/**/check-*.sh",
    "conformance/**/*.test.mjs",
    "tools/**/check-*.mjs",
    "tools/**/*.test.mjs",
    "apps/*/scripts/**/check-*.mjs",
    "apps/*/scripts/**/check-*.sh",
    "apps/*/scripts/**/*.test.mjs",
];
