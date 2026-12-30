//! What this machine sees of a repository. One answer is the landing's own ([`Merges`]): whoever makes a [`Machine`] hands it in, because this
//! module stands below the landing (`layers.toml`).
//!
//! **Cost (rule 85).** One `for-each-ref` for all branches, one `git grep` for all files, one `git log` for a decision record; texts come
//! from the shared object reader. Only the comparison by content costs one `git cherry` for a branch, and the roadmap asks it for the few
//! it is about to warn of.

use crate::git::Git;
use crate::land_hold::{self, Landing as Hold};
use crate::worktree::REMOTE_MAIN;
use crate::worktree::branches::{self, Listed};
use crate::worktree::git::{Repo, worktrees};
use devkit_roadmap::{Branch, Line, Record, Seen, Sight, Text};
use std::cell::OnceCell;
use std::collections::BTreeMap;

/// Whether the branch is only at a pure merge of main into its cleared commit: `land::real::merges_cleared`.
pub type Merges = fn(&Repo, Cleared<'_>) -> Seen<bool>;

/// What [`Merges`] is asked.
#[derive(Debug, Clone, Copy)]
pub struct Cleared<'a> {
    /// The branch.
    pub branch: &'a str,
    /// The commit that a review cleared.
    pub cleared: &'a str,
    /// The commit the branch is at now.
    pub at: &'a str,
    /// The commit of the main branch.
    pub main: &'a str,
}

/// What this machine last saw of the server.
struct Server {
    /// The commit of its main branch; `None`: it has none here.
    main: Seen<Option<String>>,
    /// How many minutes ago it was read.
    read: Seen<u64>,
}

/// The eyes of the roadmap on this machine.
pub struct Machine {
    /// The repository.
    pub repo: Repo,
    git: Git<'static>,
    merges: Merges,
    main: OnceCell<Seen<String>>,
    server: OnceCell<Server>,
    lost: OnceCell<Seen<BTreeMap<String, (Listed, bool)>>>,
}

impl Machine {
    /// The eyes on `repo`; nothing is read yet.
    pub fn new(repo: Repo, merges: Merges) -> Machine {
        Machine {
            git: repo.git(),
            repo,
            merges,
            main: OnceCell::new(),
            server: OnceCell::new(),
            lost: OnceCell::new(),
        }
    }

    /// How many git processes the questions below started (the budget test reads it).
    pub fn starts(&self) -> usize {
        self.git.starts()
    }

    /// The commit of the main branch: the server's, or without a server the one the main checkout is on.
    fn main(&self) -> Seen<&str> {
        self.main
            .get_or_init(|| match self.git.commit_id(REMOTE_MAIN)? {
                Some(main) => Ok(main),
                None => self.git.commit_id("HEAD")?.ok_or_else(|| "there is no commit yet".to_string()),
            })
            .as_deref()
            .map_err(Clone::clone)
    }

    fn server(&self) -> &Server {
        self.server.get_or_init(|| Server {
            main: self.git.commit_id(REMOTE_MAIN),
            read: self.repo.last_read().map(|at| {
                let now = paddock_env::clock::SystemClock.system_time();
                // A clock that was set back shows a moment that is still to come: that is just now.
                now.duration_since(at).unwrap_or_default().as_secs() / 60
            }),
        })
    }

    /// The branches with commits that are not on main, by name; of one that is here and on the server the newer, with whether the
    /// server has it.
    fn lost(&self) -> Seen<&BTreeMap<String, (Listed, bool)>> {
        self.lost
            .get_or_init(|| {
                let all = branches::not_in(&self.git, &[branches::LOCAL, branches::SERVER], self.main()?).map_err(|e| e.to_string())?;
                let main = REMOTE_MAIN.rsplit('/').next();
                let mut by_name: BTreeMap<String, (Listed, bool)> = BTreeMap::new();
                for b in all.into_iter().filter(|b| !b.never_lands() && Some(b.name.as_str()) != main) {
                    // The listing names the local branches first, so the server's copy meets the local one here.
                    let pushed = b.full.starts_with(branches::SERVER);
                    match by_name.get_mut(&b.name) {
                        Some(known) if known.0.date > b.date => known.1 = pushed,
                        _ => {
                            by_name.insert(b.name.clone(), (b, pushed));
                        }
                    }
                }
                Ok(by_name)
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    /// The files below `folder` on main, or the one file of that name.
    fn files(&self, folder: &str) -> Seen<Vec<String>> {
        let main = self.main()?;
        let below = format!("{}/", folder.trim_end_matches('/'));
        let there = |f: &String| f == folder || f.starts_with(&below);
        let mut files: Vec<String> = self.git.blob_ids(main)?.into_keys().filter(there).collect();
        files.sort();
        if files.is_empty() {
            return Err(format!("there is nothing in {folder} on the main branch"));
        }
        Ok(files)
    }
}

impl Sight for Machine {
    fn worktrees(&self) -> Seen<Vec<String>> {
        let all = worktrees(&self.repo).map_err(|e| e.to_string())?;
        Ok(all
            .into_iter()
            .filter(|w| w.folder.may_be_a_checkout())
            .filter_map(|w| w.branch)
            .collect())
    }

    fn landing(&self) -> Seen<Option<String>> {
        match land_hold::probe(&self.repo.primary) {
            Hold::None => Ok(None),
            Hold::Running(who) => Ok(Some(who)),
            Hold::Unreadable(why) => Err(why),
        }
    }

    /// The same answer `./dev land` gives: the branch is at the cleared commit, or at a pure merge of main into it.
    fn holds(&self, branch: &str, head: &str) -> Seen<bool> {
        let git = &self.git;
        let read = |what: &str| git.commit_id(what)?.ok_or_else(|| format!("{what} is not known here"));
        let at = read(&format!("refs/remotes/origin/{branch}"))?;
        if at.starts_with(head) {
            return Ok(true);
        }
        let main = read(REMOTE_MAIN)?;
        (self.merges)(
            &self.repo,
            Cleared {
                branch,
                cleared: head,
                at: &at,
                main: &main,
            },
        )
    }

    fn branches(&self) -> Seen<Vec<Branch>> {
        let of = |(b, pushed): &(Listed, bool)| Branch {
            name: b.name.clone(),
            last: i64::try_from(b.date).unwrap_or(i64::MAX),
            pushed: *pushed,
        };
        Ok(self.lost()?.values().map(of).collect())
    }

    fn unmerged(&self, names: &[String]) -> Seen<Vec<String>> {
        let (main, lost) = (self.main()?, self.lost()?);
        let mut open = Vec::new();
        for name in names {
            let Some((b, _)) = lost.get(name) else { continue };
            // per-item: git compares the content of one branch at a time; the roadmap asks for at most 50
            let changes = self.git.text(&["cherry", main, &b.head]).map_err(|e| e.to_string())?;
            if changes.lines().any(|l| l.starts_with('+')) {
                open.push(name.clone());
            }
        }
        Ok(open)
    }

    fn lines_with(&self, words: &[String], not_in: &[String]) -> Seen<Vec<Line>> {
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let main = self.main()?;
        let mut args = vec!["grep", "-nIiFz"];
        args.extend(words.iter().flat_map(|w| ["-e", w.as_str()]));
        args.extend([main, "--", "."]);
        // The entries have their own dates; the roadmap reads them itself.
        let own = super::place(&self.repo).map_err(|e| e.text())?.0;
        let own = own
            .strip_prefix(&self.repo.primary)
            .ok()
            .map(|p| p.to_string_lossy().replace('\\', "/"));
        let left_out: Vec<String> = not_in
            .iter()
            .chain(&own)
            .filter(|p| !p.is_empty())
            .map(|p| format!(":(exclude,glob){}", p.trim_end_matches('/')))
            .collect();
        args.extend(left_out.iter().map(String::as_str));
        // Exit 1 is git's "no such line".
        let found = self.git.bytes_or_none(&args).map_err(|e| e.to_string())?;
        lines_in(&String::from_utf8_lossy(&found), main)
    }

    fn records(&self, places: &[String]) -> (Vec<Text>, Vec<String>) {
        let main = match self.main() {
            Ok(main) => main,
            Err(why) => return (Vec::new(), vec![why]),
        };
        let (mut texts, mut unread) = (Vec::new(), Vec::new());
        for place in places {
            let files = self.files(place).unwrap_or_else(|why| {
                unread.push(why);
                Vec::new()
            });
            for file in files.into_iter().filter(|f| f.ends_with(".md")) {
                match self.git.text_at(main, &file) {
                    Ok(text) => texts.extend(text.map(|text| Text { file, text })),
                    Err(why) => unread.push(format!("{file}: {why}")),
                }
            }
        }
        (texts, unread)
    }

    fn record(&self, folder: &str, key: &str) -> Seen<Record> {
        let main = self.main()?;
        let about = |file: &String| {
            let name = file.rsplit('/').next().unwrap_or(file);
            let rest = name.strip_prefix(key);
            rest.is_some_and(|r| r.starts_with(['-', '.']))
        };
        let folder = folder.trim_end_matches('/');
        let files = self.files(folder)?.into_iter().filter(about).collect();
        let mut args: Vec<String> = ["log", "--source", "--no-merges", "--format=%S%x09%h %s"]
            .map(String::from)
            .to_vec();
        for refs in [branches::SERVER, branches::LOCAL] {
            args.extend(branches::NEVER_LAND.iter().map(|p| format!("--exclude={refs}/{p}*")));
            args.push(format!("--glob={refs}"));
        }
        args.extend(["--not".into(), main.into(), "--".into()]);
        args.extend(["-", "."].map(|then| format!(":(glob){folder}/**/{key}{then}*")));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let log = self.git.text(&args).map_err(|e| e.to_string())?;
        let mut branches: Vec<(String, String)> = Vec::new();
        for (full, commit) in log.lines().filter_map(|l| l.split_once('\t')) {
            let name = [branches::SERVER, branches::LOCAL]
                .iter()
                .find_map(|f| full.strip_prefix(f)?.strip_prefix('/'))
                .unwrap_or(full);
            // The newest commit comes first.
            if !branches.iter().any(|(b, _)| b == name) {
                branches.push((name.into(), commit.into()));
            }
        }
        Ok(Record { files, branches })
    }

    fn land_command(&self, branch: &str) -> String {
        format!("./dev land {branch}")
    }

    fn branches_command(&self) -> String {
        "./dev branches open".into()
    }

    fn facts(&self) -> Vec<String> {
        let server = self.server();
        // What failed stands in `unread`.
        let main = server
            .main
            .iter()
            .flatten()
            .map(|main| format!("main {}", main.get(..10).unwrap_or(main)));
        let read = server.read.iter().map(|minutes| match minutes {
            0..=119 => format!("server last read {minutes} min ago"),
            _ => format!("server last read {} h ago", minutes / 60),
        });
        main.chain(read).collect()
    }

    fn unread(&self) -> Vec<String> {
        let server = self.server();
        let mut unread = vec!["CI (this command does not ask the server for its runs)".to_string()];
        unread.extend(server.main.as_ref().err().map(|why| format!("the main branch ({why})")));
        unread.extend(
            server
                .read
                .as_ref()
                .err()
                .map(|why| format!("when the server was last read ({why})")),
        );
        unread
    }
}

/// The lines of a `git grep`. One that cannot be read is no line less: the search would say "not written anywhere".
fn lines_in(answer: &str, rev: &str) -> Seen<Vec<Line>> {
    answer
        .lines()
        .map(|l| read_line(l, rev).ok_or_else(|| format!("git grep answered {l:?}, which is not a file, a number and a line")))
        .collect()
}

/// One line of `git grep -nIiFz <rev>`: `<rev>:<file>`, the number and the text, with a zero byte between them.
fn read_line(line: &str, rev: &str) -> Option<Line> {
    let mut parts = line.splitn(3, '\0');
    let file = parts.next()?.strip_prefix(rev)?.strip_prefix(':')?;
    Some(Line {
        file: file.into(),
        line: parts.next()?.parse().ok()?,
        text: parts.next()?.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::lines_in;

    #[test]
    fn a_line_of_git_that_cannot_be_read_ends_the_search() {
        let good = "abc:docs/a.md\u{0}3\u{0}the text\u{0}more\n";
        let read = lines_in(good, "abc").unwrap();
        assert_eq!(
            (read[0].file.as_str(), read[0].line, read[0].text.as_str()),
            ("docs/a.md", 3, "the text\u{0}more")
        );
        assert!(lines_in("", "abc").unwrap().is_empty());
        // With `grep.column`, with colours, and without the number.
        for bad in ["abc:a.md\u{0}3:7\u{0}x", "\u{1b}[35mabc:a.md\u{1b}[m\u{0}3\u{0}x", "abc:a.md\u{0}x"] {
            let told = lines_in(&format!("{good}{bad}\n"), "abc").err().unwrap();
            assert!(told.contains("which is not a file, a number and a line"), "{told}");
        }
    }
}
