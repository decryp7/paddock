//! How a build folder is handed to cargo: the one accessor (ER-42).
//!
//! The folder goes in as cargo configuration (`--config build.target-dir='<dir>'`), never as `CARGO_TARGET_DIR` or
//! `CARGO_BUILD_TARGET_DIR`: sccache 0.19 puts every `CARGO_*` variable into its cache key, so a per-worktree folder in the
//! environment gives 0% hits across worktrees, while the same folder as configuration gives 82% (docs/research/sccache-basedirs-2026-11-16.md,
//! docs/lessons.md "Test and build speed"). The folder is the same one as before; only how it is passed changes (ADR 0014 §1).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use std::path::Path;

/// The one fixed name the build folder is remapped to (`ci.toml`'s `--remap-path-prefix=<build folder>=REMAP_TARGET`). The readers that
/// accept a `ci.toml` as "only the build folder" (`input_hash::only_names_build_folder`, the release probe) match this name, and the
/// `dev` wrapper's `only_build_folder` spells it as a literal.
pub const REMAP_TARGET: &str = "/paddock-target";

/// The cargo table that holds the remap (see the module comment for why not `[build]`).
pub const REMAP_TABLE: &str = "[target.'cfg(all())']";

/// The value of `--config`: `build.target-dir='<dir>'` (a TOML literal string, so Windows backslashes need no escape; a folder
/// name with a quote in it becomes a basic string with the escapes TOML needs).
pub fn config_value(dir: &str) -> String {
    if dir.contains('\'') || dir.contains(['\n', '\r']) {
        let escaped: String = dir
            .chars()
            .flat_map(|c| match c {
                '\\' => vec!['\\', '\\'],
                '"' => vec!['\\', '"'],
                '\n' => vec!['\\', 'n'],
                '\r' => vec!['\\', 'r'],
                c => vec![c],
            })
            .collect();
        format!("build.target-dir=\"{escaped}\"")
    } else {
        format!("build.target-dir='{dir}'")
    }
}

/// Whether `program` is cargo itself (a path or a bare name), not a script that may start cargo.
pub fn is_cargo(program: &str) -> bool {
    let name = Path::new(program).file_name().and_then(|n| n.to_str()).unwrap_or(program);
    name == "cargo" || name == "cargo.exe"
}

/// The cargo subcommands that take `--config` themselves and so get the build folder; `nextest run` passes it on too. Any other external
/// subcommand (`hakari`, `about`, an alias) is not in the list: cargo would consume a `--config` placed before it, and a program that runs cargo inside
/// (cargo-xwin runs `cargo clippy`) would never see it, so the folder would silently go nowhere.
const BUILTIN: [&str; 21] = [
    "build", "b", "check", "c", "clippy", "test", "t", "doc", "d", "run", "r", "rustc", "rustdoc", "bench", "metadata", "tree", "fetch",
    "update", "vendor", "fix", "install",
];

/// Where the cargo subcommand's own words end, or `None` when the subcommand is not one that takes `--config` (see [`BUILTIN`]):
/// after an optional `+toolchain`, the subcommand, for `cargo xwin` the cargo command it wraps, and for `cargo nextest` its `run`.
/// `--config` goes right there, before any `--`.
fn subcommand_end(args: &[String]) -> Option<usize> {
    let mut i = usize::from(args.first().is_some_and(|a| a.starts_with('+')));
    let word = args.get(i).filter(|a| !a.starts_with('-'))?;
    i += 1;
    let takes = match word.as_str() {
        "nextest" => args.get(i).is_some_and(|a| a == "run"),
        "xwin" => args.get(i).is_some_and(|a| BUILTIN.contains(&a.as_str())),
        word => return BUILTIN.contains(&word).then_some(i),
    };
    takes.then_some(i + 1)
}

/// Whether [`with_target_dir`] can pass the build folder to this cargo call (`args` without the program). A caller that cannot
/// keeps the folder out of cargo's configuration and says so (the generators fall back to the variable, without the wrapper).
pub fn takes_config(args: &[String]) -> bool {
    names_target_dir(args) || subcommand_end(args).is_some()
}

/// `args` (of a cargo call, without the program) with the build folder passed as configuration, once: arguments that already
/// name `build.target-dir` are left as they are, and so is a call [`takes_config`] refuses. It picks no
/// folder: whoever calls it has asked for one ([`crate::kept_names::For`]).
pub fn with_target_dir(args: &[String], dir: &str) -> Vec<String> {
    let Some(at) = subcommand_end(args).filter(|_| !names_target_dir(args)) else {
        return args.to_vec();
    };
    let mut out: Vec<String> = args[..at].to_vec();
    out.push("--config".into());
    out.push(config_value(dir));
    out.extend(args[at..].iter().cloned());
    out
}

/// Whether the arguments already pass `build.target-dir` (or `--target-dir`).
pub fn names_target_dir(args: &[String]) -> bool {
    args.iter()
        .any(|a| a.starts_with("build.target-dir") || a == "--target-dir" || a.starts_with("--target-dir="))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_folder_is_passed_as_a_config_argument_after_the_subcommand_and_never_as_a_variable() {
        let got = with_target_dir(&v(&["clippy", "--workspace", "--", "-D", "warnings"]), "/t/crates");
        assert_eq!(
            got,
            v(&[
                "clippy",
                "--config",
                "build.target-dir='/t/crates'",
                "--workspace",
                "--",
                "-D",
                "warnings"
            ])
        );
        assert!(
            got.iter()
                .all(|a| !a.contains("CARGO_TARGET_DIR") && !a.contains("CARGO_BUILD_TARGET_DIR"))
        );
    }

    #[test]
    fn cargo_xwin_nextest_and_a_toolchain_prefix_keep_their_words_before_the_config() {
        let got = with_target_dir(&v(&["xwin", "clippy", "--target", "x", "--", "-D", "warnings"]), "/t/x");
        assert_eq!(&got[..4], &v(&["xwin", "clippy", "--config", "build.target-dir='/t/x'"])[..]);
        let got = with_target_dir(&v(&["nextest", "run", "--lib", "a_test"]), "/t/x");
        assert_eq!(
            got,
            v(&["nextest", "run", "--config", "build.target-dir='/t/x'", "--lib", "a_test"])
        );
        let got = with_target_dir(&v(&["+nightly", "build"]), "/t/x");
        assert_eq!(got, v(&["+nightly", "build", "--config", "build.target-dir='/t/x'"]));
    }

    #[test]
    fn an_external_subcommand_is_refused_not_given_a_config_that_would_go_nowhere() {
        for a in [
            &["nextest", "--version"][..],
            &["nextest"],
            &["hakari", "verify"],
            &["xwin", "nextest"],
            &["about"],
            &["xtask", "gen-samples"],
            &[],
        ] {
            let a = v(a);
            assert!(!takes_config(&a), "{a:?}");
            assert_eq!(with_target_dir(&a, "/t"), a, "unchanged: {a:?}");
        }
        for a in [
            &["build"][..],
            &["+nightly", "test", "--lib"],
            &["xwin", "clippy"],
            &["nextest", "run"],
            &["metadata", "--locked"],
        ] {
            assert!(takes_config(&v(a)), "{a:?}");
        }
    }

    #[test]
    fn a_call_that_already_names_its_folder_is_left_alone() {
        let a = v(&["build", "--target-dir", "/mine"]);
        assert_eq!(with_target_dir(&a, "/t"), a);
    }

    #[test]
    fn a_quote_or_backslash_in_the_folder_is_escaped_not_spliced() {
        assert_eq!(config_value(r"C:\work\t"), r"build.target-dir='C:\work\t'");
        assert_eq!(config_value("/a'b"), "build.target-dir=\"/a'b\"");
        assert_eq!(config_value("/a\"b'"), "build.target-dir=\"/a\\\"b'\"");
    }

    #[test]
    fn only_cargo_itself_takes_the_config() {
        assert!(is_cargo("cargo") && is_cargo("/x/bin/cargo") && is_cargo("cargo.exe"));
        assert!(!is_cargo("sh") && !is_cargo("npm") && !is_cargo("cargo-xwin"));
    }
}
