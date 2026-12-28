//! `disk adopt`: writes owner records for the folders that already exist and can be identified: the repository's git
//! worktrees (from `git worktree list`) and the build folders whose name matches a worktree. Everything else stays an orphan.

use super::config::{CommonArgs, Settings};
use super::record::{self, Kind, Record};
use super::scan::discover;
use crate::look::written;
use crate::worktree::git::{Repo, key, worktrees};
use crate::worktree::note::Note;
use crate::worktree::owners::OwnerStore;
use clap::Args;
use paddock_cli::{CliError, Report};
use paddock_env::{There, there};
use serde_json::json;
use std::path::{Path, PathBuf};

/// `disk adopt`'s arguments.
#[derive(Args, Debug, Clone)]
pub struct AdoptArgs {
    #[command(flatten)]
    /// The shared settings flags.
    pub common: CommonArgs,
    /// The repository whose worktrees are adopted (default: the current folder's).
    #[arg(long)]
    pub repo: Option<PathBuf>,
    /// Say what would be written and write nothing.
    #[arg(long)]
    pub dry_run: bool,
}

/// One worktree as adoption sees it.
#[derive(Debug, Clone)]
pub struct Wt {
    /// The folder.
    pub path: PathBuf,
    /// Its owner text (`role:task`, an agent id, or `unknown`).
    pub owner: String,
    /// The branch (empty when detached).
    pub branch: String,
    /// HEAD.
    pub head: String,
}

/// The worktree a build folder named `name` serves: the one whose folder name equals it or is followed by `-` in it; the longest
/// such name wins (`ci-in-rust-crates-target` belongs to `ci-in-rust-crates`, not `ci-in-rust`).
pub fn match_worktree<'a>(name: &str, wts: &'a [Wt]) -> Option<&'a Wt> {
    wts.iter()
        .filter(|w| {
            let n = w.path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            !n.is_empty() && (name == n || name.starts_with(&format!("{n}-")))
        })
        .max_by_key(|w| w.path.file_name().map_or(0, |n| n.len()))
}

/// Runs `adopt`.
pub fn run(a: &AdoptArgs, env: &dyn Fn(&str) -> Option<String>) -> Result<Report, CliError> {
    let s = Settings::resolve(
        crate::kept_names::For::NothingKept("it writes owner records into the build folders that are there"),
        &a.common,
        env,
    );
    // Like scan, report and clean: no roots to adopt into is a refusal with the next step, never a quiet empty run.
    s.located_roots()?;
    let from = match &a.repo {
        Some(r) => r.clone(),
        None => std::env::current_dir().map_err(|e| CliError::failure(format!("Cannot read the current folder: {e}.")))?,
    };
    let repo = Repo::discover(&from)
        .map_err(|e| CliError::failure(e.to_string()).with_hint("Run it inside the repository, or pass --repo <folder>."))?;
    let list = worktrees(&repo).map_err(|e| CliError::failure(e.to_string()))?;
    // Without it a claimed worktree would get the owner "unknown" for good: a record that is there is not written again.
    let owners = OwnerStore::open(&repo.common_dir)
        .read()
        .map_err(|e| CliError::refused(format!("Which agent has which worktree is not known, so nothing is recorded: {e}")))?;
    let mut wts = Vec::new();
    let mut recorded = Vec::new();
    let mut text = String::new();
    let common = repo.common_dir.display().to_string();
    for (i, w) in list.iter().enumerate() {
        let path = PathBuf::from(&w.path);
        if i == 0 {
            continue;
        }
        let seen = match there(path.metadata().and_then(|m| Ok((m.is_dir(), written(&m)?)))) {
            There::Yes((true, at)) => Ok(at),
            There::Yes(_) | There::No => continue,
            There::NotKnown(e) => Err(e),
        };
        let note = w.locked.as_deref().and_then(Note::parse);
        let agent = owners.get(&key(&path)).map(|e| e.agent_id.clone());
        let owner = match (&note, agent) {
            (Some(n), _) => format!("{}:{}", n.role, n.task),
            (None, Some(agent)) => agent,
            (None, None) => "unknown".to_string(),
        };
        let wt = Wt {
            path: path.clone(),
            owner: owner.clone(),
            branch: w.branch.clone().unwrap_or_default(),
            head: w.head.clone(),
        };
        let at = match seen {
            Ok(at) => at,
            Err(e) => {
                text.push_str(&format!("not recorded {} (it cannot be looked at: {e})\n", path.display()));
                // Its build folders are matched to it all the same, or they would count as those of a worktree with a shorter name.
                wts.push(wt);
                continue;
            }
        };
        match record::read(&path) {
            Ok(None) => {}
            Ok(Some(_)) => {
                wts.push(wt);
                continue;
            }
            Err(why) => {
                text.push_str(&not_recorded(&path, &why));
                wts.push(wt);
                continue;
            }
        }
        let mut r = Record::new(Kind::Worktree, &owner);
        r.branch = wt.branch.clone();
        r.head = wt.head.clone();
        r.repo = common.clone();
        r.created = note.as_ref().and_then(|n| n.created).unwrap_or(at);
        r.last_used = at.max(r.created);
        write_one(&path, &r, a.dry_run, &mut text, &mut recorded, &repo)?;
        wts.push(wt);
    }
    let worktree_paths: Vec<String> = wts.iter().map(|w| key(&w.path)).collect();
    let found = discover(&s);
    for (path, why) in &found.unread {
        text.push_str(&format!("not looked at {}: {why}\n", path.display()));
    }
    for f in found.folders {
        if f.record.is_some() || worktree_paths.contains(&key(&f.path)) {
            continue;
        }
        if let Some(why) = &f.record_error {
            text.push_str(&not_recorded(&f.path, why));
            continue;
        }
        let name = f.path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let Some(w) = match_worktree(name, &wts) else { continue };
        let kind = if name.contains("tmp") || name.contains("scratch") {
            Kind::Scratch
        } else {
            Kind::Build
        };
        let at = match super::state::mtime(&f.path) {
            Ok(at) => at,
            Err(e) => {
                text.push_str(&format!(
                    "not recorded {} (when it was last written to cannot be read: {e})\n",
                    f.path.display()
                ));
                continue;
            }
        };
        let mut r = Record::new(kind, &w.owner);
        r.branch = w.branch.clone();
        r.head = w.head.clone();
        r.repo = common.clone();
        r.link = w.path.display().to_string();
        r.created = at;
        r.last_used = at;
        write_one(&f.path, &r, a.dry_run, &mut text, &mut recorded, &repo)?;
    }
    text.push_str(&format!(
        "{} {} owner record(s); every other folder stays an orphan in `./dev disk report`.\n",
        if a.dry_run { "Would write" } else { "Wrote" },
        recorded.len()
    ));
    Ok(Report::new(json!({"dry_run": a.dry_run, "written": recorded}), text))
}

/// The line for a folder whose record cannot be read: it is not replaced.
fn not_recorded(dir: &Path, why: &str) -> String {
    let whose = crate::kept_folders::not_known_whose(dir, why, crate::kept_folders::Next::Again);
    format!("not recorded {}: {whose}\n", dir.display())
}

fn write_one(
    dir: &Path,
    r: &Record,
    dry: bool,
    text: &mut String,
    written: &mut Vec<serde_json::Value>,
    repo: &Repo,
) -> Result<(), CliError> {
    let line = format!(
        "{} {} (owner {}{})",
        if dry { "would record" } else { "recorded" },
        dir.display(),
        r.owner,
        if r.link.is_empty() {
            String::new()
        } else {
            format!(", serves {}", r.link)
        }
    );
    if !dry {
        if r.kind == Kind::Worktree {
            record::exclude_in_repo(&repo.common_dir).map_err(|why| CliError::failure(format!("{why}, then run this again")))?;
        }
        record::write(dir, r).map_err(CliError::failure)?;
    }
    text.push_str(&line);
    text.push('\n');
    written.push(json!({"path": dir.display().to_string(), "kind": r.kind.word(), "owner": r.owner, "link": r.link}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wt(name: &str) -> Wt {
        Wt {
            path: PathBuf::from(format!("/wt/{name}")),
            owner: format!("implementer:{name}"),
            branch: String::new(),
            head: String::new(),
        }
    }

    #[test]
    fn without_derivable_roots_adopt_refuses_with_the_next_step() {
        let a = AdoptArgs {
            common: CommonArgs::default(),
            repo: Some(PathBuf::from("/nonexistent-repo")),
            dry_run: true,
        };
        // An invalid PADDOCK_DEV_TARGETS is refused before git config is read, so the developer's own config plays no part.
        let env = |k: &str| (k == "PADDOCK_DEV_TARGETS").then(|| "relative/dt".to_string());
        let e = run(&a, &env).unwrap_err();
        let text = format!("{e:?}");
        assert!(
            text.contains("no folder to look in") && text.contains("PADDOCK_DISK_ROOTS"),
            "{text}"
        );
    }

    /// The list of claims can't be read: adopting would name every claimed worktree's owner "unknown" for good, so nothing is written.
    #[test]
    fn without_the_list_of_claims_nothing_is_recorded() {
        let d = tempfile::tempdir().unwrap();
        let repo = d.path().join("repo");
        let root = d.path().join("dev-targets");
        for dir in [&repo, &root] {
            std::fs::create_dir(dir).unwrap();
        }
        let git = crate::worktree::git::git_at(&repo);
        let tree = root.join("tree").display().to_string();
        for args in [
            &["init", "-q"][..],
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "x",
            ],
            &["worktree", "add", "-q", "--detach", &tree],
        ] {
            git.text(args).unwrap();
        }
        let a = AdoptArgs {
            common: CommonArgs {
                roots: vec![root.clone()],
                index: Some(d.path().join("i.sqlite")),
                ..CommonArgs::default()
            },
            repo: Some(repo.clone()),
            dry_run: false,
        };
        let owners = OwnerStore::open(&repo.join(".git")).file();
        std::fs::create_dir(&owners).unwrap();
        assert!(std::fs::read(&owners).is_err(), "the look fails here");
        let e = run(&a, &|_| None).unwrap_err();
        assert!(e.message.contains("nothing is recorded"), "{}", e.message);
        assert_eq!(record::read(&root.join("tree")), Ok(None));
        std::fs::rename(&owners, d.path().join("elsewhere")).unwrap();
        run(&a, &|_| None).unwrap();
        assert_eq!(
            record::read(&root.join("tree")).unwrap().unwrap().owner,
            "unknown",
            "the control: nobody has it"
        );
    }

    #[test]
    fn a_build_folder_belongs_to_the_worktree_with_the_longest_matching_name() {
        let wts = vec![wt("ci-in-rust"), wt("ci-in-rust-crates"), wt("fixes-1")];
        assert_eq!(
            match_worktree("ci-in-rust-crates-target", &wts).unwrap().owner,
            "implementer:ci-in-rust-crates"
        );
        assert_eq!(
            match_worktree("ci-in-rust-target-xwin", &wts).unwrap().owner,
            "implementer:ci-in-rust"
        );
        assert_eq!(match_worktree("fixes-1", &wts).unwrap().owner, "implementer:fixes-1");
        assert!(match_worktree("sccache", &wts).is_none());
        assert!(match_worktree("ci-in-rustic", &wts).is_none(), "a longer word is not a match");
    }
}
