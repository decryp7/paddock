//! The positive control of the search for secrets (ER-33). CI's job runs it before its search, on the system and with the gitleaks of that
//! job: in a repository of its own a made-up value stands in every place where a search has missed one, and each has to be found.

use super::{ACTION, Files, report};
use paddock_cli::{Exit, Report};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

/// A value that looks like a token, built from parts so that no file of this repository holds one.
pub(super) fn planted_value() -> String {
    ["glpat", "-abcdefghijklmnopqrst"].concat()
}

/// A line that holds it.
pub(super) fn planted() -> String {
    format!("token = \"{}\"\n", planted_value())
}

/// Texts with the value that a program could take for something else than text, by how they begin, by what stands further in or by name.
/// In the order of their names.
pub(super) fn like_other_files() -> Vec<(&'static str, String)> {
    let value = planted();
    let at = |place: usize, mark: &str| format!("{}\n{mark}\n{value}", "-".repeat(place - 1));
    vec![
        ("begins-a.txt", format!("SQLite keeps the page cache.\n{value}")),
        ("begins-b.txt", format!("%PDF is how it begins.\n{value}")),
        ("begins-c.txt", format!("MZ is how it begins.\n{value}")),
        ("further-a.txt", at(128, "DICM")),
        ("further-b.txt", at(257, "ustar")),
        ("further-c.txt", at(32769, "CD001")),
        ("name.gz.txt", value.clone()),
        ("name.zip", value.clone()),
    ]
}

/// The control's repository.
struct Own<'a>(&'a Path);

impl Own<'_> {
    fn git(&self, args: &[&str]) -> Result<String, String> {
        let settings = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "core.hooksPath=no-hooks",
        ];
        let all: Vec<&str> = settings.iter().chain(args).copied().collect();
        crate::worktree::git::git_at(self.0)
            .text(&all)
            .map_err(|e| format!("the control's repository: {e}"))
    }

    /// Writes `files` and makes a commit of them and of what else has changed.
    fn commit(&self, files: &[(&str, &str)]) -> Result<(), String> {
        for (file, text) in files {
            std::fs::write(self.0.join(file), text).map_err(|e| format!("the control's file {file}: {e}"))?;
        }
        self.git(&["add", "-A"])?;
        self.git(&["commit", "-q", "-m", "a step of the control"]).map(drop)
    }

    /// A branch `name` that begins at `from`, with one commit of `files`; `main` is checked out again behind it.
    fn branch(&self, name: &str, files: &[(&str, &str)]) -> Result<(), String> {
        self.git(&["checkout", "-q", "-b", name])?;
        self.commit(files)?;
        self.git(&["checkout", "-q", "main"]).map(drop)
    }

    fn search(&self, files: Files, range: Option<&str>, env: &HashMap<String, String>) -> Result<Report, String> {
        report(self.0, files, range, env).map_err(|e| format!("the control: {}", e.message))
    }
}

/// The files in which `ran` names a finding, when it failed as it should and shows no value. Before a file that had a conflict gitleaks
/// leaves git's `b/`. In a search of commits (`commits`) each finding has to name its commit.
fn found(ran: &Report, commits: bool) -> Result<BTreeSet<String>, String> {
    if ran.exit != Exit::Findings || ran.text.contains(planted_value().as_str()) {
        return Err(format!(
            "the control's planted value did not fail the search, unshown: exit {}",
            ran.exit.code()
        ));
    }
    let rows = ran.data["found"]
        .as_array()
        .ok_or("the control: the answer has no list of findings")?;
    let named = |r: &serde_json::Value| {
        r["commit"]
            .as_str()
            .is_some_and(|c| c.len() >= 7 && c.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    if commits && !rows.iter().all(named) {
        return Err("the control: a finding does not name its commit".into());
    }
    let file = |r: &serde_json::Value| r["file"].as_str().map(|f| f.strip_prefix("b/").unwrap_or(f).to_string());
    Ok(rows.iter().filter_map(file).collect())
}

/// Shows on planted values that the search of the tree and of commits finds one, and that it does not call clean what it cannot read. The
/// answer says what it did, for the log.
pub fn control(root: &Path, env: &HashMap<String, String>) -> Result<String, String> {
    let action = std::fs::read_to_string(root.join(ACTION)).map_err(|e| format!("{ACTION} could not be read: {e}"))?;
    let dir = tempfile::tempdir().map_err(|e| format!("no folder for the control: {e}"))?;
    let own = Own(dir.path());
    own.git(&["init", "-q", "-b", "main"])?;
    std::fs::create_dir_all(own.0.join(ACTION).parent().unwrap_or(own.0)).map_err(|e| e.to_string())?;
    let value = planted();
    let value = value.as_str();
    let others = like_other_files();
    let others: Vec<(&str, &str)> = others.iter().map(|(name, text)| (*name, text.as_str())).collect();
    // The first commit, which has no parent, holds a value too.
    own.commit(&others)?;
    own.commit(&[
        ("plain.txt", value),
        (ACTION, action.as_str()),
        (".gitleaks.toml", "[extend]\nuseDefault = true\n"),
        (".gitattributes", "*.dat binary\n*.conv diff=hide\nnotes.md merge=append\n"),
    ])?;
    // The kept program belongs to this repository; the control's own has no folder for it.
    let mut env = env.clone();
    let get = |k: &str| env.get(k).cloned();
    let kept = crate::places::dev_targets(
        crate::kept_names::For::Reading("tells the search in the control's own repository where this repository's kept gitleaks is"),
        root,
        &get,
    );
    if let Some(kept) = crate::log_text::or_warn(
        kept,
        "where this machine keeps its programs is not known, so the control of the search for secrets looks for gitleaks elsewhere",
    ) {
        env.insert(crate::places::DEV_TARGETS_ENV.into(), kept.display().to_string());
    }
    // To the exit code, on the path of the command: a search that finds and a command that ends well would be a green job with a secret.
    let in_the_tree = found(&own.search(Files::All, None, &env)?, false)?;
    let of_others = || others.iter().map(|(name, _)| name.to_string());
    let in_all: BTreeSet<String> = of_others().chain(["plain.txt".to_string()]).collect();
    if in_the_tree != in_all {
        return Err(format!(
            "the control planted a value in the files {in_all:?}, and the search of the tree found the ones in {in_the_tree:?}"
        ));
    }
    // Settings of a user or a clone that change what git shows, and files that git or gitleaks takes for something else than text.
    for (name, value) in [
        ("color.ui", "always"),
        ("diff.noprefix", "true"),
        ("diff.hide.textconv", "echo hidden #"),
        ("log.showRoot", "false"),
        ("log.date", "relative"),
        ("format.pretty", "format:%B"),
    ] {
        // per-item: six settings of the control's own repository.
        own.git(&["config", name, value])?;
    }
    std::fs::create_dir(own.0.join("folder")).map_err(|e| e.to_string())?;
    let behind_a_zero = format!("a\0b\n{value}");
    own.commit(&[
        ("folder/zero.txt", behind_a_zero.as_str()),
        ("marked.dat", value),
        ("seen.conv", value),
        ("picture.svg", value),
    ])?;
    own.git(&["mv", "picture.svg", "renamed.txt"])?;
    own.commit(&[])?;
    // What a person types while a conflict is solved stands in no commit of either side. `notes.md` has a merge driver.
    own.branch("side", &[("line.txt", "of the side\n"), ("notes.md", "of the side\n")])?;
    own.commit(&[("line.txt", "of main\n"), ("notes.md", "of main\n")])?;
    if own.git(&["merge", "-q", "side"]).is_ok() {
        return Err("the control's two branches did not conflict".into());
    }
    own.commit(&[("line.txt", value), ("notes.md", value)])?;
    let parents = own.git(&["rev-parse", "HEAD^@"])?.lines().count();
    if parents != 2 {
        return Err(format!("the control's merge has {parents} parents"));
    }
    let planted = [
        "folder/zero.txt",
        "line.txt",
        "marked.dat",
        "notes.md",
        "plain.txt",
        "renamed.txt",
        "seen.conv",
    ];
    // `git replace` shows another text in the place of the real one, and the push still sends the real one: here the value's own text, and
    // further below the merge of three.
    let replace = |real: &str, shown: &str| {
        let id = |name: &str| own.git(&["rev-parse", name]).map(|id| id.trim().to_string());
        own.git(&["replace", &id(real)?, &id(shown)?])
    };
    let three = [
        // tool-merge: a made-up commit in the control's own temporary repository; nothing is merged and no branch gets it.
        "commit-tree",
        "HEAD^{tree}",
        "-p",
        "HEAD",
        "-p",
        "HEAD~1",
        "-p",
        "HEAD~2",
        "-m",
        "three",
    ];
    let three = own.git(&three)?.trim().to_string();
    replace("HEAD:plain.txt", "HEAD:.gitattributes")?;
    replace(&three, "HEAD~1")?;
    let in_commits = found(&own.search(Files::No, Some("HEAD"), &env)?, true)?;
    let planted: BTreeSet<String> = of_others().chain(planted.map(str::to_string)).collect();
    if in_commits != planted {
        return Err(format!(
            "the control planted a value in the commits of {planted:?}, and the search found the ones in {in_commits:?}"
        ));
    }
    // What git does not show, and what is not there.
    let of_three = format!("{three}^1..{three}");
    let unread = [of_three.as_str(), "no-such-branch..HEAD"];
    for range in unread {
        // per-item: two ranges that cannot be read whole.
        match report(own.0, Files::No, Some(range), &env) {
            Err(e) if e.exit == Exit::NotMeasured => {}
            _ => return Err(format!("the control's range {range} was not said to be unsearched")),
        }
    }
    let (tree, commits) = (in_the_tree.len(), in_commits.len());
    Ok(format!(
        "gitleaks: the control: the planted value was found in all {} places (the tree {tree}, commits {commits}), and {} ranges that cannot be read were refused",
        tree + commits,
        unread.len()
    ))
}
