//! How Clippy looks at a workspace of ours: the one source of its arguments. The push check's rows (`pre_push::gates`) and a run of Clippy on
//! the Linux CI machine (`ci clippy-args`, for `ci run-test --clippy`) both read them here, so the two say the same of one commit.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

/// What `cargo xwin` builds for.
pub const WINDOWS: &str = "x86_64-pc-windows-msvc";

/// One look at a workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Form {
    /// Its name, as the push check's row begins with it.
    pub name: &'static str,
    /// With every feature, else with the default ones.
    pub every_feature: bool,
}

/// Whether the first look at `ws` takes every feature.
pub fn takes_every_feature(ws: &str) -> bool {
    matches!(ws, "crates" | "kit")
}

/// The workspaces that are also looked at with their default features, each with all of them in the first look. A program of ours is built
/// without the kit's `test-support`, so a test module that needs it and isn't marked for it compiles in the first look and not in the second
/// (run 15321).
const ALSO_WITH_DEFAULTS: [&str; 1] = ["kit"];

/// The looks at `ws`, in their order.
pub fn of(ws: &str) -> Vec<Form> {
    let first = Form {
        name: "clippy",
        every_feature: takes_every_feature(ws),
    };
    let second = Form {
        name: "clippy-default",
        every_feature: false,
    };
    let also = ALSO_WITH_DEFAULTS.contains(&ws);
    [Some(first), also.then_some(second)].into_iter().flatten().collect()
}

/// The workspaces without a contract key for it whose Clippy also runs for Windows, like `crates` (user, 2026-11-26): four Windows-only
/// CI failures in `tools/paddock-dev` in one day, the latest an import used only by `cfg(unix)` tests (dead code on Windows), found
/// only by CI's Windows leg.
pub const WINDOWS_LINTED_TOOLS: &[&str] = &["kit", "tools/paddock-dev"];

/// Whether the code of `ws` is also read as Windows builds it. An app opts in with `windowsClippy` in its `paddock.ci.json`.
pub fn for_windows(ws: &str, opted_in: bool) -> bool {
    takes_every_feature(ws) || WINDOWS_LINTED_TOOLS.contains(&ws) || opted_in
}

/// Why a workspace gets no Windows lint here. An app opts in with `windowsClippy` in its `paddock.ci.json`; a workspace with no
/// such contract (a tool other than [`WINDOWS_LINTED_TOOLS`]) is linted by CI's own job on every OS leg, so on Windows natively.
pub fn windows_skip_reason(ws: &str) -> String {
    if ws.starts_with("apps/") {
        "CI lints this workspace on the host OSes only (no windowsClippy in its paddock.ci.json)".into()
    } else {
        format!("{ws} has no paddock.ci.json contract: CI's own job runs cargo clippy on its Windows leg natively, so no xwin lint here")
    }
}

/// What is looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Packages {
    /// The whole workspace.
    All,
    /// These packages of it, one at least.
    Named(Vec<String>),
}

impl Packages {
    /// How the whole workspace is written in one word.
    const EVERY: &str = "*";

    /// The packages in `text`, as [`Packages`]' `Display` writes them.
    ///
    /// # Errors
    /// It names none, or a word is no name of a package.
    pub fn parse(text: &str) -> Result<Packages, String> {
        if text.trim() == Self::EVERY {
            return Ok(Packages::All);
        }
        let names: Vec<String> = text.split_whitespace().map(str::to_string).collect();
        if names.is_empty() {
            return Err("no package is named. Next step: name one or more, or `*` for the whole workspace".into());
        }
        let plain = |n: &String| {
            n.starts_with(|c: char| c.is_ascii_alphanumeric()) && n.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c))
        };
        match names.iter().find(|n| !plain(n)) {
            Some(odd) => Err(format!(
                "{odd:?} is no name of a package. Next step: give the `name` of its Cargo.toml (letters, digits, _ and -)"
            )),
            None => Ok(Packages::Named(names)),
        }
    }
}

impl std::fmt::Display for Packages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Packages::All => f.write_str(Self::EVERY),
            Packages::Named(names) => f.write_str(&names.join(" ")),
        }
    }
}

/// For which system a look reads the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    /// The one that cargo runs on.
    Here,
    /// Windows, from another system.
    Windows,
}

/// Cargo's arguments for a look at `packages` with every feature or the default ones.
pub fn arguments(every_feature: bool, packages: &Packages, system: System) -> Vec<String> {
    let mut args: Vec<String> = match system {
        System::Here => vec!["clippy".into()],
        System::Windows => ["xwin", "clippy", "--target", WINDOWS].map(String::from).into(),
    };
    match packages {
        Packages::All => args.push("--workspace".into()),
        Packages::Named(names) => args.extend(names.iter().flat_map(|n| ["-p".to_string(), n.clone()])),
    }
    args.push("--all-targets".into());
    if every_feature {
        args.push("--all-features".into());
    }
    args.extend(["--locked", "--", "-D", "warnings"].map(String::from));
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_at_named_packages_differs_from_the_whole_one_only_in_them() {
        let line = |every, packages: &str, system| arguments(every, &Packages::parse(packages).unwrap(), system).join(" ");
        assert_eq!(
            line(true, "*", System::Here),
            "clippy --workspace --all-targets --all-features --locked -- -D warnings"
        );
        assert_eq!(
            line(false, " a  b-c ", System::Here),
            "clippy -p a -p b-c --all-targets --locked -- -D warnings"
        );
        assert_eq!(
            line(false, "a", System::Windows),
            "xwin clippy --target x86_64-pc-windows-msvc -p a --all-targets --locked -- -D warnings"
        );
    }

    #[test]
    fn the_kit_is_looked_at_with_and_without_its_test_support() {
        let names = |ws| of(ws).iter().map(|f| (f.name, f.every_feature)).collect::<Vec<_>>();
        assert_eq!(names("kit"), [("clippy", true), ("clippy-default", false)]);
        assert_eq!(names("crates"), [("clippy", true)]);
        assert_eq!(names("apps/dyno"), [("clippy", false)]);
    }

    #[test]
    fn no_name_and_an_odd_name_each_have_their_own_answer() {
        assert!(Packages::parse(" ").unwrap_err().contains("no package is named"));
        for odd in ["-p", "a;b", "$(x)", "a/b", "a *"] {
            assert!(Packages::parse(odd).unwrap_err().contains("is no name of a package"), "{odd}");
        }
        let named = Packages::parse("a b").unwrap();
        assert_eq!(Packages::parse(&named.to_string()), Ok(named));
        assert_eq!(Packages::parse(&Packages::All.to_string()), Ok(Packages::All));
    }
}
