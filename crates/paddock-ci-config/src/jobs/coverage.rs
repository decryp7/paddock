//! The crate-coverage query (ADR 0123 §6, decision 81a): which workspace members no gated clippy or nextest command with
//! `--all-features` covers. It replaces `crateCommands`, `readCiModel` and `crateStepsMissing` of `scripts/publish.mjs`, and C37's
//! member-tested half reads it through `./dev gates crate-coverage --json`.
//!
//! Pure: the CI model's lines are passed in as [`CoverageLine`]s (the adapter in paddock-dev maps its `RunLine`s), so this crate never
//! reads a workflow itself. A command is read as words (ER-42), never matched as text.

use std::collections::BTreeMap;

/// The folder of the crate workspace, from the repository root.
pub const CRATES_DIR: &str = "crates";

/// One command of the CI model, with what the query needs of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverageLine {
    /// The job id that runs it (`crate`).
    pub job: String,
    /// The `matrix.os` of its leg, if any (`ubuntu-latest`).
    pub os: Option<String>,
    /// The folder it runs in (`""` is the root); `None` when unknown.
    pub cwd: Option<String>,
    /// The app of its matrix leg, if any: an app leg is not the shared workspace.
    pub app: Option<String>,
    /// It is gated at the branch level (a conditional or report-only line proves nothing).
    pub branch_gated: bool,
    /// The command text, one or more lines.
    pub text: String,
}

/// What a member lacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gap {
    /// The member's package name.
    pub member: String,
    /// No gated `cargo clippy ... --all-features` covers it.
    pub no_clippy: bool,
    /// No gated `cargo nextest ... --all-features` (or `llvm-cov nextest`) covers it.
    pub no_nextest: bool,
}

/// The answer: the members with a gap over every leg together (what `publish` refuses), and the same per OS leg.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Coverage {
    /// Gaps over all legs together.
    pub gaps: Vec<Gap>,
    /// Gaps of the legs of each OS (`ubuntu-latest`); lines without an OS are not in any entry.
    pub by_os: BTreeMap<String, Vec<Gap>>,
}

/// The `crate` job's Linux nextest line tests a runtime selection (`"${sel[@]}"`). The plan splits that leg into partitions of whole
/// packages (`plan_ci::partition_linux_legs`, test `every_package_is_in_exactly_one_linux_partition_so_no_pass_is_ever_split`), so
/// together they test every package: the query reads it as `--workspace`. A host leg's selection stays unproven.
const SELECTION: &str = "\"${sel[@]}\"";

fn is_linux_selection(l: &CoverageLine) -> bool {
    l.job == "crate"
        && l.os.as_deref() == Some("ubuntu-latest")
        && l.text
            .split_whitespace()
            .take(3)
            .eq(["cargo", "nextest", "run"])
        && l.text.split_whitespace().any(|w| w == SELECTION)
}

/// The commands the crate workspace's gates run on a branch: in `crates/`, outside an app leg, gated at the branch level.
fn commands(lines: &[CoverageLine]) -> Vec<(Option<&str>, String)> {
    lines
        .iter()
        .filter(|l| l.cwd.as_deref() == Some(CRATES_DIR) && l.app.is_none() && l.branch_gated)
        .map(|l| {
            let text = if is_linux_selection(l) {
                l.text.replacen(SELECTION, "--workspace", 1)
            } else {
                l.text.clone()
            };
            (l.os.as_deref(), text)
        })
        .collect()
}

/// Which tool a command line runs with `--all-features`.
fn tool_of(line: &str) -> Option<Tool> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let at = words.iter().position(|w| *w == "cargo")?;
    let (tool, rest) = match words.get(at + 1..)? {
        ["clippy", rest @ ..] => (Tool::Clippy, rest),
        ["nextest", "run", rest @ ..]
        | ["nextest", rest @ ..]
        | ["llvm-cov", "nextest", "run", rest @ ..]
        | ["llvm-cov", "nextest", rest @ ..] => (Tool::Nextest, rest),
        _ => return None,
    };
    rest.iter()
        .any(|w| w.starts_with("--all-features"))
        .then_some(tool)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Clippy,
    Nextest,
}

/// Whether `line` covers `member`: `-p <member>`, or `--workspace` without `--exclude <member>`.
fn covers(line: &str, member: &str) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    if words.windows(2).any(|w| w[0] == "-p" && w[1] == member) {
        return true;
    }
    let excluded = words.iter().enumerate().any(|(i, w)| {
        (*w == "--exclude" && words.get(i + 1) == Some(&member))
            || w.strip_prefix("--exclude=") == Some(member)
    });
    words.contains(&"--workspace") && !excluded
}

fn gaps(commands: &[&String], members: &[String]) -> Vec<Gap> {
    let rows = |t: Tool| -> Vec<&str> {
        commands
            .iter()
            .flat_map(|c| c.lines())
            .filter(|l| tool_of(l) == Some(t))
            .collect()
    };
    let (clippy, nextest) = (rows(Tool::Clippy), rows(Tool::Nextest));
    members
        .iter()
        .filter_map(|m| {
            let no_clippy = !clippy.iter().any(|l| covers(l, m));
            let no_nextest = !nextest.iter().any(|l| covers(l, m));
            (no_clippy || no_nextest).then(|| Gap {
                member: m.clone(),
                no_clippy,
                no_nextest,
            })
        })
        .collect()
}

/// The members no gated clippy or nextest command with `--all-features` covers, over all legs and per OS.
pub fn crate_coverage(lines: &[CoverageLine], members: &[String]) -> Coverage {
    let all = commands(lines);
    let every: Vec<&String> = all.iter().map(|(_, t)| t).collect();
    let mut by_os = BTreeMap::new();
    for os in all
        .iter()
        .filter_map(|(o, _)| *o)
        .collect::<std::collections::BTreeSet<_>>()
    {
        let of_os: Vec<&String> = all
            .iter()
            .filter(|(o, _)| *o == Some(os))
            .map(|(_, t)| t)
            .collect();
        by_os.insert(os.to_string(), gaps(&of_os, members));
    }
    Coverage {
        gaps: gaps(&every, members),
        by_os,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(os: &str, text: &str) -> CoverageLine {
        CoverageLine {
            job: "crate".into(),
            os: Some(os.into()),
            cwd: Some("crates".into()),
            app: None,
            branch_gated: true,
            text: text.into(),
        }
    }
    fn names(g: &[Gap]) -> Vec<&str> {
        g.iter().map(|g| g.member.as_str()).collect()
    }
    fn members() -> Vec<String> {
        ["a", "b"].iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_workspace_command_covers_everyone_but_the_excluded() {
        let lines = [line(
            "ubuntu-latest",
            "cargo clippy --workspace --all-features --exclude b -- -D warnings\ncargo nextest run --workspace --all-features",
        )];
        let c = crate_coverage(&lines, &members());
        assert_eq!(
            c.gaps,
            vec![Gap {
                member: "b".into(),
                no_clippy: true,
                no_nextest: false
            }]
        );
        assert_eq!(names(&c.by_os["ubuntu-latest"]), ["b"]);
    }

    #[test]
    fn dash_p_commands_cover_what_they_name() {
        let lines = [line(
            "macos-latest",
            "cargo clippy -p a --all-features\ncargo nextest run -p a -p b --all-features\ncargo clippy -p b --all-features",
        )];
        assert!(crate_coverage(&lines, &members()).gaps.is_empty());
    }

    #[test]
    fn llvm_cov_nextest_counts_and_a_missing_all_features_does_not() {
        let lines = [line(
            "ubuntu-latest",
            "cargo llvm-cov nextest --workspace --all-features\ncargo clippy --workspace",
        )];
        let c = crate_coverage(&lines, &members());
        assert_eq!(names(&c.gaps), ["a", "b"]);
        assert!(c.gaps.iter().all(|g| g.no_clippy && !g.no_nextest));
    }

    #[test]
    fn the_linux_selection_reads_as_the_workspace_and_a_host_selection_does_not() {
        let sel = "cargo nextest run \"${sel[@]}\" --all-features";
        let clippy = line("ubuntu-latest", "cargo clippy --workspace --all-features");
        let linux = crate_coverage(&[clippy.clone(), line("ubuntu-latest", sel)], &members());
        assert!(linux.gaps.is_empty());
        let host = crate_coverage(&[clippy, line("macos-latest", sel)], &members());
        assert_eq!(
            names(&host.gaps),
            ["a", "b"],
            "positive control: only the Linux crate leg's selection is the workspace"
        );
    }

    #[test]
    fn a_flag_in_front_of_the_linux_selection_changes_nothing_and_another_command_is_no_selection()
    {
        let clippy = line("ubuntu-latest", "cargo clippy --workspace --all-features");
        let with =
            |text: &str| crate_coverage(&[clippy.clone(), line("ubuntu-latest", text)], &members());
        let flag = with("cargo nextest run --locked \"${sel[@]}\" --all-features");
        assert!(flag.gaps.is_empty(), "{:?}", flag.gaps);
        let list = with("cargo nextest list --locked \"${sel[@]}\" --all-features");
        assert_eq!(names(&list.gaps), ["a", "b"]);
    }

    #[test]
    fn only_gated_workspace_lines_count() {
        let mut app = line(
            "ubuntu-latest",
            "cargo clippy --workspace --all-features\ncargo nextest run --workspace --all-features",
        );
        app.app = Some("dyno".into());
        let mut cond = app.clone();
        cond.app = None;
        cond.branch_gated = false;
        let mut elsewhere = cond.clone();
        elsewhere.branch_gated = true;
        elsewhere.cwd = Some("apps/dyno".into());
        assert_eq!(
            names(&crate_coverage(&[app, cond, elsewhere], &members()).gaps),
            ["a", "b"]
        );
    }

    #[test]
    fn a_member_one_os_leg_misses_is_reported_for_that_leg() {
        let lines = [
            line(
                "ubuntu-latest",
                "cargo clippy --workspace --all-features\ncargo nextest run --workspace --all-features",
            ),
            line(
                "windows-latest",
                "cargo clippy -p a --all-features\ncargo nextest run -p a --all-features",
            ),
        ];
        let c = crate_coverage(&lines, &members());
        assert!(c.gaps.is_empty());
        assert!(c.by_os["ubuntu-latest"].is_empty());
        assert_eq!(names(&c.by_os["windows-latest"]), ["b"]);
    }
}
