// ci-runs-reader: the line to copy behind a command that read one run, over the runs client
//! The last line of a command that waited for or read one CI run: everything that a report has to say about it, ready to copy. Put together by
//! hand, it named short commits, left the system out and said nothing of a branch that had moved on since.

use super::client::Client;
use crate::git::Git;
use crate::http::Http;

/// What a command knows of its run.
#[derive(Debug, Clone, Copy)]
pub struct Ran<'a> {
    /// The run's id.
    pub run: u64,
    /// The commit it tested; empty: the server doesn't say it.
    pub commit: &'a str,
    /// Its branch; empty: it has none, or the server doesn't say it.
    pub branch: &'a str,
    /// What ran: a system or a workflow.
    pub what: &'a str,
    /// How it ended, in the command's own words.
    pub end: &'a str,
}

/// How the branch stands to the commit that was tested.
#[derive(Debug, PartialEq, Eq)]
enum Head {
    Same,
    /// So many commits came after it.
    Ahead(u64),
    /// Its history doesn't hold the commit any more.
    Elsewhere,
    Gone,
    NotKnown(String),
}

/// Asks the server for the branch, and `counts` for the commits that only the first and only the second of two commits has (`<n> <m>`).
fn head(client: &mut Client, counts: &dyn Fn(&str, &str) -> Result<String, String>, ran: &Ran<'_>) -> Head {
    if ran.branch.is_empty() || ran.commit.is_empty() {
        return Head::NotKnown("the server names no branch or no commit of the run".into());
    }
    let now = match client.branch_head(ran.branch) {
        Ok(Some(now)) => now,
        Ok(None) => return Head::Gone,
        Err(why) => return Head::NotKnown(why),
    };
    if now == ran.commit {
        return Head::Same;
    }
    let said = match counts(ran.commit, &now) {
        Ok(said) => said,
        Err(why) => return Head::NotKnown(format!("it is at {now} now, and this checkout can't compare the two: {why}")),
    };
    let numbers: Result<Vec<u64>, _> = said.split_whitespace().map(str::parse).collect();
    match numbers.as_deref() {
        Ok([0, more]) => Head::Ahead(*more),
        Ok([_, _]) => Head::Elsewhere,
        Ok(_) => Head::NotKnown(format!("git gave other counts than two: {said:?}")),
        Err(why) => Head::NotKnown(format!("git's counts can't be read ({why}): {said:?}")),
    }
}

fn line(ran: &Ran<'_>, head: &Head) -> String {
    let known = |text: &str| {
        if text.is_empty() {
            "not known".to_string()
        } else {
            text.to_string()
        }
    };
    let Ran { run, what, end, .. } = ran;
    let branch = match head {
        Head::Same => "the branch is still there".to_string(),
        Head::Ahead(1) => "the branch has 1 newer commit, not tested here".to_string(),
        Head::Ahead(n) => format!("the branch has {n} newer commits, not tested here"),
        Head::Elsewhere => "the branch doesn't hold this commit any more".to_string(),
        Head::Gone => "the branch is gone".to_string(),
        Head::NotKnown(why) => format!("where the branch stands now is not known ({why})"),
    };
    let line = format!(
        "to copy: run {run}, commit {}, branch {}, {what}: {end}; {branch}",
        known(ran.commit),
        known(ran.branch)
    );
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The line for `ran`; `git` is the checkout that counts the branch's newer commits.
pub fn of(client: &mut Client, git: Option<&Git<'_>>, ran: &Ran<'_>) -> String {
    let counts = |from: &str, to: &str| match git {
        Some(git) => git
            .text(&["rev-list", "--left-right", "--count", &format!("{from}...{to}")])
            .map_err(|e| e.to_string()),
        None => Err("this is no checkout".to_string()),
    };
    let head = head(client, &counts, ran);
    line(ran, &head)
}

/// [`of`] for the run `id`, whose commit, branch and workflow the server says.
pub fn of_run(http: &mut dyn Http, (server, repo, token): (&str, &str, &str), git: Option<&Git<'_>>, id: u64) -> String {
    let mut client = Client::new(http, server, repo, token);
    let info = match client.run(id) {
        Ok(Some(info)) => info,
        Ok(None) => return format!("to copy: run {id}: the server has no such run"),
        Err(why) => return format!("to copy: run {id}: how it stands is not known ({why})"),
    };
    let end = if info.finished() {
        format!(
            "ended {}",
            if info.conclusion.is_empty() {
                &info.status
            } else {
                &info.conclusion
            }
        )
    } else {
        "still goes on".to_string()
    };
    let ran = Ran {
        run: id,
        commit: &info.head_sha,
        branch: &info.head_branch,
        what: info.workflow(),
        end: &end,
    };
    of(&mut client, git, &ran)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_runs::testutil::Fake;
    use serde_json::json;

    const API: &str = "https://gitea.invalid/api/v1/repos/example/paddock";
    const SERVER: (&str, &str, &str) = ("https://gitea.invalid", "example/paddock", "t");

    fn sha(c: char) -> String {
        c.to_string().repeat(40)
    }

    fn told(now: Option<char>, counts: Result<&str, &str>) -> Head {
        let mut f = Fake::default();
        if let Some(now) = now {
            f.json(&format!("{API}/branches/fix/a"), json!({"commit": {"id": sha(now)}}));
        }
        let commit = sha('a');
        let ran = Ran {
            run: 7,
            commit: &commit,
            branch: "fix/a",
            what: "linux",
            end: "green",
        };
        let mut client = Client::new(&mut f, SERVER.0, SERVER.1, SERVER.2);
        head(&mut client, &|_, _| counts.map(str::to_string).map_err(str::to_string), &ran)
    }

    #[test]
    fn the_branch_is_compared_with_the_commit_that_was_tested() {
        let never = Err("nobody asks");
        assert_eq!(told(Some('a'), never), Head::Same);
        assert_eq!(told(None, never), Head::Gone);
        assert_eq!(told(Some('b'), Ok("0\t3\n")), Head::Ahead(3));
        assert_eq!(told(Some('b'), Ok("1\t3\n")), Head::Elsewhere, "pushed again with another history");
        assert!(matches!(told(Some('b'), Ok("words")), Head::NotKnown(why) if why.contains("words")));
        assert!(matches!(told(Some('b'), Ok("3")), Head::NotKnown(why) if why.contains("other counts")));
        assert!(matches!(told(Some('b'), Err("bad object")), Head::NotKnown(why) if why.contains("bad object") && why.contains(&sha('b'))));
    }

    #[test]
    fn the_line_has_all_that_a_report_names() {
        let commit = sha('a');
        let ran = Ran {
            run: 7,
            commit: &commit,
            branch: "fix/a",
            what: "linux",
            end: "not measured: the log\nis gone",
        };
        assert_eq!(
            line(&ran, &Head::Ahead(2)),
            format!(
                "to copy: run 7, commit {commit}, branch fix/a, linux: not measured: the log is gone; the branch has 2 newer commits, not tested here"
            )
        );
        let bare = Ran {
            commit: "",
            branch: "",
            ..ran
        };
        let text = line(
            &bare,
            &head(
                &mut Client::new(&mut Fake::default(), SERVER.0, SERVER.1, SERVER.2),
                &|_, _| Ok(String::new()),
                &bare,
            ),
        );
        assert!(text.contains("commit not known, branch not known"), "{text}");
        assert!(text.contains("where the branch stands now is not known"), "{text}");
    }

    #[test]
    fn a_run_says_how_it_ended_in_the_servers_word() {
        let say = |status: &str, conclusion: &str| {
            let mut f = Fake::default();
            f.json(
                &format!("{API}/actions/runs/7"),
                json!({"id": 7, "path": "ci.yml@refs/heads/fix/a", "event": "push", "status": status, "conclusion": conclusion,
                       "head_sha": sha('a'), "head_branch": "fix/a", "created_at": "2027-01-03T02:00:00Z"}),
            );
            f.json(&format!("{API}/branches/fix/a"), json!({"commit": {"id": sha('a')}}));
            of_run(&mut f, SERVER, None, 7)
        };
        let all = |end: &str| {
            format!(
                "to copy: run 7, commit {}, branch fix/a, ci.yml: {end}; the branch is still there",
                sha('a')
            )
        };
        for end in ["success", "failure", "cancelled"] {
            assert_eq!(say("completed", end), all(&format!("ended {end}")));
        }
        assert_eq!(say("in_progress", ""), all("still goes on"));
        assert_eq!(
            of_run(&mut Fake::default(), SERVER, None, 7),
            "to copy: run 7: the server has no such run"
        );
    }
}
