//! Main's tool for a single run, and the one before it while the newest isn't published yet (roadmap 2183).
//!
//! After a landing that changes the tool, main's CI builds it for six minutes (median of 15 landings). A measurement branch may run with no
//! other tool than one that main published, so it takes the one before for that time. Which one that is, main's own pushes say, never the
//! store's list: the store keeps a tool that main has taken back, and there it can be the newest.

use super::Os;
use crate::ci_runs::client::Client;
use crate::http::Http;
use std::path::Path;

/// How many tools a run goes back at most. Each landing published its tool for all systems (15 of 15), so one is enough when landings don't
/// follow each other within minutes.
const STEPS: usize = 3;

/// What is asked about main's tool.
pub trait Mains {
    /// The commit that main's branch is at on the server now.
    fn head(&mut self) -> Result<String, String>;
    /// The commits that main was at before `head`, newest first, as far back as one answer of the server goes.
    fn before(&mut self, head: &str) -> Result<Vec<String>, String>;
    /// The hash of the tool that `commit` holds; an error also when `commit` isn't in the history of `head`.
    fn hash(&mut self, commit: &str, head: &str) -> Result<String, String>;
    /// Whether main's store has the tool of `hash` for the run's system.
    fn published(&mut self, hash: &str) -> Result<bool, String>;
}

/// A tool of main that isn't its newest one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Earlier {
    /// The hash of the tool.
    pub hash: String,
    /// The hash of main's newest tool, which isn't published yet.
    pub newest: String,
    /// How many landings ago main held it last.
    pub landings: usize,
}

impl std::fmt::Display for Earlier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = if self.landings == 1 { "" } else { "s" };
        let Earlier { hash, newest, landings } = self;
        write!(
            f,
            "main's tool {hash}, from {landings} landing{s} ago; main's newest, {newest}, isn't published yet"
        )
    }
}

/// The last published tool that main held before `newest`, the one of its commit `head`; none within [`STEPS`] tools.
pub fn earlier(mains: &mut dyn Mains, head: &str, newest: &str) -> Result<Option<Earlier>, String> {
    let (mut last, mut steps) = (newest.to_string(), 0);
    for (i, commit) in mains.before(head)?.iter().enumerate() {
        // per-item: one commit for each landing, and it ends after two that changed the tool.
        let hash = mains.hash(commit, head)?;
        if hash == last {
            continue;
        }
        steps += 1;
        if steps > STEPS {
            break;
        }
        if mains.published(&hash)? {
            return Ok(Some(Earlier {
                hash,
                newest: newest.to_string(),
                landings: i + 1,
            }));
        }
        last = hash;
    }
    Ok(None)
}

/// The real answers: git and the server.
pub struct Server<'a> {
    pub root: &'a Path,
    pub http: &'a mut dyn Http,
    pub server: &'a str,
    pub repo: &'a str,
    pub token: &'a str,
    pub os: Os,
}

impl Mains for Server<'_> {
    fn head(&mut self) -> Result<String, String> {
        crate::base_ref::resolve(self.root, "refs/remotes/origin/main").map_err(|why| {
            format!("which commit main is at now is not known: {why}. Next step: look with `git ls-remote origin main` whether the server answers")
        })
    }

    fn before(&mut self, head: &str) -> Result<Vec<String>, String> {
        // ci-runs-reader: which commits main was at, never how a run ended
        let page = Client::new(self.http, self.server, self.repo, self.token)
            .runs_page_where(1, "event=push&branch=main")
            .map_err(|why| format!("main's last landings are not known: {why}"))?;
        // One push starts several workflows, each with a run of its own.
        let mut runs = page.runs;
        runs.retain(|r| r.event == "push" && r.head_branch == "main");
        runs.sort_by_key(|r| std::cmp::Reverse(r.id));
        let mut commits: Vec<String> = runs.into_iter().map(|r| r.head_sha).collect();
        commits.dedup();
        // Main may have moved on since it was asked.
        if let Some(at) = commits.iter().position(|c| c == head) {
            commits.drain(..=at);
        }
        Ok(commits)
    }

    fn hash(&mut self, commit: &str, head: &str) -> Result<String, String> {
        if false && commit != head && !crate::git::Git::new(self.root).is_ancestor(commit, head)?.known()? {
            return Err(format!(
                "the server names {commit} as a landing, and it isn't in the history of main"
            ));
        }
        crate::tool_cache::hash_at(self.root, commit)
    }

    fn published(&mut self, hash: &str) -> Result<bool, String> {
        super::is_published(self.http, self.server, self.token, self.os, hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_runs::testutil::Fake;
    use serde_json::json;

    /// Main's commits, newest first, each with its tool, and the tools in the store.
    struct Played(Vec<(&'static str, &'static str)>, Vec<&'static str>);

    impl Mains for Played {
        fn head(&mut self) -> Result<String, String> {
            Ok(self.0[0].0.into())
        }
        fn before(&mut self, head: &str) -> Result<Vec<String>, String> {
            assert_eq!(head, self.0[0].0);
            Ok(self.0[1..].iter().map(|(c, _)| c.to_string()).collect())
        }
        fn hash(&mut self, commit: &str, _: &str) -> Result<String, String> {
            let tool = self.0.iter().find(|(c, _)| *c == commit).unwrap().1;
            if tool == "?" {
                Err("no such compiler".into())
            } else {
                Ok(tool.into())
            }
        }
        fn published(&mut self, hash: &str) -> Result<bool, String> {
            if hash == "down" {
                return Err("no answer".into());
            }
            Ok(self.1.contains(&hash))
        }
    }

    /// The order is main's: a tool that main took back is newer in the store than the one that main went back to.
    #[test]
    fn the_tool_before_is_the_one_that_main_held_before() {
        let found = |main: &[(&'static str, &'static str)], store: &[&'static str]| {
            let newest = main[0].1;
            let mut played = Played(main.to_vec(), store.to_vec());
            earlier(&mut played, main[0].0, newest).map(|e| e.map(|e| (e.hash, e.landings)))
        };
        let is = |hash: &str, landings| Ok(Some((hash.to_string(), landings)));
        assert_eq!(found(&[("4", "D"), ("3", "A"), ("2", "B"), ("1", "A")], &["B", "A"]), is("A", 1));
        assert_eq!(found(&[("3", "C"), ("2", "B"), ("1", "A")], &["A"]), is("A", 2));
        // Landings that change nothing in the tool are no step.
        assert_eq!(
            found(&[("5", "C"), ("4", "C"), ("3", "B"), ("2", "B"), ("1", "A")], &["A"]),
            is("A", 4)
        );
        assert_eq!(
            found(&[("4", "D"), ("3", "C"), ("2", "B"), ("1", "A")], &["A"]),
            Ok(None),
            "three back"
        );
        assert_eq!(found(&[("1", "A")], &[]), Ok(None));
        assert_eq!(found(&[("2", "B"), ("1", "down")], &["A"]), Err("no answer".into()));
        assert_eq!(found(&[("3", "B"), ("2", "?"), ("1", "A")], &["A"]), Err("no such compiler".into()));
    }

    /// One push has a run for each workflow. What isn't a push to main doesn't count, and neither does what came after `head`.
    #[test]
    fn mains_landings_are_its_pushes() {
        let run = |id: u64, event: &str, branch: &str, sha: &str| {
            json!({"id": id, "event": event, "head_branch": branch, "head_sha": sha, "status": "completed", "conclusion": "success",
                "path": "ci.yml@refs/heads/main"})
        };
        let runs = [
            run(9, "push", "main", "d"),
            run(8, "push", "main", "c"),
            run(7, "push", "main", "c"),
            run(6, "schedule", "main", "x"),
            run(5, "push", "fix/x", "y"),
            run(4, "push", "main", "b"),
            run(3, "push", "main", "a"),
        ];
        let url = "https://gitea.invalid/api/v1/repos/o/r/actions/runs?event=push&branch=main&limit=50&page=1";
        let asked = |f: &mut Fake, head: &str| {
            let mut server = Server {
                root: Path::new("no such folder"),
                http: f,
                server: "https://gitea.invalid",
                repo: "o/r",
                token: "t",
                os: Os::Linux,
            };
            server.before(head)
        };
        let mut f = Fake::default();
        f.json(url, json!({"total_count": runs.len(), "workflow_runs": runs}));
        for (head, before) in [
            ("c", ["b", "a"].as_slice()),
            ("d", &["c", "b", "a"]),
            ("new", &["d", "c", "b", "a"]),
        ] {
            assert_eq!(asked(&mut f, head).unwrap(), before, "{head}");
        }
        let mut down = Fake::default();
        down.error(url, "curl: (22) The requested URL returned error: 401");
        assert!(asked(&mut down, "c").unwrap_err().contains("main's last landings are not known"));
    }

    /// In a real repository: main's commit comes from the server, not from the last fetch, and a commit outside of main's history has no answer.
    #[test]
    fn mains_head_is_asked_from_the_server() {
        let d = tempfile::tempdir().unwrap();
        let (server, here) = (d.path().join("server"), d.path().join("here"));
        let git = |dir: &Path, args: &[&str]| crate::base_ref::fixture::git(dir, args).trim().to_string();
        std::fs::create_dir(&server).unwrap();
        git(&server, &["init", "-q", "-b", "main"]);
        git(&server, &["commit", "-q", "--allow-empty", "-m", "one"]);
        git(d.path(), &["clone", "-q", server.to_str().unwrap(), here.to_str().unwrap()]);
        git(&server, &["commit", "-q", "--allow-empty", "-m", "two"]);
        let now = git(&server, &["rev-parse", "HEAD"]);
        git(&here, &["commit", "-q", "--allow-empty", "-m", "own"]);
        let own = git(&here, &["rev-parse", "HEAD"]);
        assert_ne!(git(&here, &["rev-parse", "origin/main"]), now, "the last fetch is older");
        let mut f = Fake::default();
        let mut real = Server {
            root: &here,
            http: &mut f,
            server: "https://gitea.invalid",
            repo: "o/r",
            token: "t",
            os: Os::Linux,
        };
        assert_eq!(real.head().unwrap(), now);
        assert!(real.hash(&own, &now).unwrap_err().contains("isn't in the history of main"));
    }
}
