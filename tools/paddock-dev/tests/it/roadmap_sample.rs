//! The roadmap on two small repositories that have nothing to do with this one, on every system the tool runs on: a library of tide
//! tables without a server, CI or decision records, which goes through the whole way of one entry; and a project with a server's
//! branches, decision records and dates, which the tool's own reading of a repository is tried on.
//!
//! Each repository is made once by one `git fast-import` and copied (rule 102).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use devkit_roadmap::{Fields, Now, Roadmap, Settings, Sight, State, about_record, warnings};
use paddock_dev::roadmap::Machine;
use paddock_dev::worktree::git::Repo;
use paddock_env::clock::ManualClock;
use paddock_testkit::git_fixture::{copy_tree, template};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// Monday, 2 March 2026, 09:00.
const MONDAY: i64 = 1_772_442_000;
const DAY: i64 = 86_400;

fn git(dir: &Path, args: &[&str], input: &str) -> String {
    let mut child = paddock_dev::git_env::git()
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().into()
}

/// One commit of a `fast-import` stream: `on` is the ref, `from` the mark of its parent.
fn commit(mark: u32, on: &str, from: Option<u32>, at: i64, said: &str, files: &[(&str, &str)]) -> String {
    let mut s = format!(
        "commit {on}\nmark :{mark}\ncommitter Test Writer <writer@example.invalid> {at} +0000\ndata {}\n{said}\n",
        said.len()
    );
    if let Some(from) = from {
        s.push_str(&format!("from :{from}\n"));
    }
    for (path, text) in files {
        s.push_str(&format!("M 100644 inline {path}\ndata {}\n{text}\n", text.len()));
    }
    s.push('\n');
    s
}

fn make(dir: &Path, stream: &str) {
    git(dir, &["init", "-q", "-b", "main"], "");
    let mut config = std::fs::read_to_string(dir.join(".git/config")).unwrap();
    config.push_str(paddock_testkit::git_fixture::REPO_CONFIG);
    config.push_str("[user]\n\tname = Ann Tide\n\temail = ann@example.invalid\n");
    std::fs::write(dir.join(".git/config"), config).unwrap();
    git(dir, &["fast-import", "--quiet"], stream);
    git(dir, &["reset", "-q", "--hard"], "");
}

fn copy(of: &Path) -> (tempfile::TempDir, PathBuf) {
    let dir = paddock_testkit::tempdir();
    let to = dir.path().join("project");
    copy_tree(of, &to);
    (dir, to)
}

/// The library: only commits on `main`.
pub(crate) fn tide_tables() -> (tempfile::TempDir, PathBuf) {
    copy(&template("roadmap-tide-tables", include_str!("roadmap_sample.rs"), |dir, _| {
        let files = [
            ("tides.py", "def high_water(port, day):\n    return TABLES[port][day]\n"),
            (
                "docs/notes.md",
                "# Notes\n\n- 2026-02-28: heights stay in metres everywhere; feet are only for the printed page\n",
            ),
        ];
        make(dir, &commit(1, "refs/heads/main", None, MONDAY, "first tables", &files));
    }))
}

pub(crate) struct Said {
    pub(crate) code: i32,
    pub(crate) out: String,
}

/// The tool in `dir`, as a person types it.
pub(crate) fn dev(dir: &Path, args: &[&str]) -> Said {
    dev_with(dir, args, &[])
}

fn dev_with(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Said {
    let out = crate::dev_bin::command()
        .args(args)
        .current_dir(dir)
        .env("PADDOCK_PREPUSH_STATE", dir.parent().unwrap().join("state"))
        .env("DEVKIT_RUN_DIR", dir.parent().unwrap().join("run"))
        .envs(env.iter().copied())
        .output()
        .unwrap();
    Said {
        code: out.status.code().unwrap_or(-1),
        out: format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
    }
}

pub(crate) fn ok(dir: &Path, args: &[&str]) -> String {
    let said = dev(dir, args);
    assert_eq!(said.code, 0, "{args:?}: {}", said.out);
    said.out
}

#[test]
fn a_library_without_a_server_goes_the_whole_way() {
    let (_dir, at) = tide_tables();
    ok(&at, &["roadmap", "init"]);
    ok(&at, &["roadmap", "add", "Tables for 2027", "--next", "--hours", "3"]);
    ok(&at, &["roadmap", "add", "Neap tides are an hour late", "--next"]);
    // A due date is a day; words never reach the file, from neither command.
    for command in [["add", "New tide"], ["edit", "1"]] {
        for due in ["after the spring tide", "2026-02-31"] {
            let no = dev(&at, &["roadmap", command[0], command[1], "--due", due]);
            assert!(no.code == 2 && no.out.contains("not a day: write it like"), "{}", no.out);
        }
    }
    ok(&at, &["roadmap", "start", "1", "--branch", "tables-2027"]);
    let no = dev(&at, &["roadmap", "start", "2", "--branch", "neap"]);
    assert_eq!(no.code, 4, "{}", no.out);
    assert!(no.out.contains("1 of 1 (1 Tables for 2027)"), "{}", no.out);
    ok(&at, &["roadmap", "hand-back", "1"]);
    let head = git(&at, &["rev-parse", "HEAD"], "");
    git(&at, &["branch", "tables-2027"], "");
    std::fs::write(at.join("roadmap/review.md"), "good\n").unwrap();
    ok(&at, &["roadmap", "cleared", "1", "--head", &head, "--review", "review.md"]);
    ok(&at, &["roadmap", "start", "2", "--branch", "neap"]);
    ok(&at, &["roadmap", "done", "1", "--evidence", "printed"]);
    // The board reads in the commit whether work was set aside.
    let subject = || git(&at, &["log", "-1", "--format=%s"], "");
    ok(&at, &["roadmap", "edit", "2", "--hours", "2"]);
    assert_eq!(subject().trim(), "chore(roadmap): edit 2, state kept");
    ok(&at, &["roadmap", "edit", "2", "--state", "parked"]);
    assert_eq!(subject().trim(), "chore(roadmap): edit 2 to parked");
    ok(&at, &["roadmap", "start", "2"]);
    let page = ok(&at, &["roadmap"]);
    for words in [
        "building 1 of 1, review 0 of 1, landing 0",
        "2  Neap tides are an hour late  [neap]",
        "finished 1, added 2",
        "decision records (there is nothing in docs/adr on the main branch)",
        "CI",
    ] {
        assert!(page.contains(words), "`{words}` is not on the page:\n{page}");
    }
    // The board of the same moment: into the git folder, over the older one, and never over another file.
    let said = ok(&at, &["roadmap", "--board"]);
    assert!(said.contains("roadmap-board.html"), "{said}");
    ok(&at, &["roadmap", "--board"]);
    let html = std::fs::read_to_string(at.join(".git/roadmap-board.html")).unwrap();
    let finished = html.split_once("id=\"finished\"").unwrap().1;
    let finished = finished.split_once("</section>").unwrap().0;
    assert!(html.contains("Neap tides are an hour late") && !finished.contains("Neap tides are an hour late</span>"));
    assert!(
        finished.contains("Tables for 2027</span>") && finished.contains("<dd>printed</dd>"),
        "{finished}"
    );
    assert!(
        html.contains("`./dev roadmap ") && !html.contains("`roadmap"),
        "a command can be copied"
    );
    ok(&at, &["roadmap", "--board", "board.html", "--tag", "none"]);
    // The head still names what is in building, whatever its tag: the place is taken. No list has it.
    let html = std::fs::read_to_string(at.join("board.html")).unwrap();
    let lists = html.split_once("<main").unwrap().1.split_once("</main>").unwrap().0;
    assert!(!lists.contains("Neap tides") && !lists.contains("Tables for 2027"), "{lists}");
    assert_eq!(dev(&at, &["roadmap", "--board", "tides.py"]).code, 4);
    assert!(std::fs::read_to_string(at.join("tides.py")).unwrap().contains("def high_water"));
    // What a landing wrote down about its conflicts stands at its entry.
    ok(&at, &["roadmap", "done", "2", "--evidence", "neap landed as 0123456789"]);
    let merges = "format = 1\n\n[[merge]]\nbranch = \"neap\"\ncommit = \"0123456789\"\nconflicts = [\"a\", \"b\", \"c\"]\n";
    std::fs::write(at.join("roadmap/roadmap-landings.toml"), merges).unwrap();
    ok(&at, &["roadmap", "--board", "board.html"]);
    let html = std::fs::read_to_string(at.join("board.html")).unwrap();
    assert!(html.contains("<dt>Files with conflicts</dt><dd>3</dd>"));
    // Nobody has checked the branch out, and that is all there is to say.
    assert!(
        page.contains("WARNINGS (1)  worktree  2 is in building") && page.contains("neap"),
        "{page}"
    );
}

/// A question goes to a person only when nothing about it is written down, or with the reason why that does not answer it.
#[test]
fn a_question_is_looked_up_before_it_is_asked() {
    let (_dir, at) = tide_tables();
    ok(&at, &["roadmap", "init"]);
    std::fs::write(
        at.join("roadmap/settings.toml"),
        "format = 1\nadr = {}\nnotes = [\"../docs\", \"../gone\"]\n",
    )
    .unwrap();
    let about = "Should the heights be printed in feet or in metres?";
    let found = dev(&at, &["roadmap", "ask", about]);
    assert_eq!(found.code, 5, "a folder was not read: {}", found.out);
    assert!(
        found.out.contains("notes.md:3") && found.out.contains("2026-02-28") && found.out.contains("--new"),
        "{}",
        found.out
    );
    assert!(
        found.out.contains("not measured: notes in") && found.out.contains("gone"),
        "{}",
        found.out
    );
    assert_eq!(dev(&at, &["roadmap", "show", "1"]).code, 2, "nothing was written");
    ok(&at, &["roadmap", "add", "Printed page", "--next"]);
    ok(
        &at,
        &[
            "roadmap",
            "ask",
            about,
            "--new",
            "the note says nothing of the poster",
            "--for",
            "1",
        ],
    );
    let page = ok(&at, &["roadmap"]);
    assert!(
        page.contains(&format!(
            "question 2: {about}  with the answer: `./dev roadmap answered 2 --by <decision>`"
        )),
        "{page}"
    );
    assert!(page.contains("1 Printed page  (after 2)"), "{page}");
    assert_eq!(dev(&at, &["roadmap", "answered", "2", "--by", "9"]).code, 4);
    ok(
        &at,
        &[
            "roadmap",
            "add",
            "Metres on the poster too",
            "--kind",
            "decision",
            "--source",
            "Ann, 2 March",
        ],
    );
    ok(&at, &["roadmap", "answered", "2", "--by", "3"]);
    assert!(ok(&at, &["roadmap", "show", "2"]).contains("answered by 3"));
    assert!(ok(&at, &["roadmap", "find", "poster", "metres"]).contains("3 (inbox)"));
    // The control: words that stand nowhere are a new question at once, and `find` never calls that undecided.
    std::fs::write(at.join("roadmap/settings.toml"), "format = 1\nadr = {}\nnotes = [\"../docs\"]\n").unwrap();
    assert!(ok(&at, &["roadmap", "find", "lighthouse"]).contains("nothing found with these words: lighthouse"));
    assert!(ok(&at, &["roadmap", "ask", "Which lighthouse comes onto the cover?"]).contains("4 is a question for Ann Tide"));
}

/// Only an entry can have answered it: a note is shown, and the question is written. One folder that is not there hides no other.
#[test]
fn a_note_does_not_stop_a_question_and_a_missing_folder_does() {
    let (_dir, at) = tide_tables();
    ok(&at, &["roadmap", "init"]);
    let settings = |text: &str| std::fs::write(at.join("roadmap/settings.toml"), format!("format = 1\n{text}")).unwrap();
    let about = "Should the heights be printed in feet or in metres?";
    settings("adr = { gone = \"decisions\", kept = \"docs\" }\n");
    let found = dev(&at, &["roadmap", "ask", about]);
    assert_eq!(found.code, 5, "{}", found.out);
    assert!(
        found.out.contains("docs/notes.md:3") && found.out.contains("not measured: decision records (there is nothing in decisions"),
        "{}",
        found.out
    );
    assert_eq!(dev(&at, &["roadmap", "show", "1"]).code, 2, "nothing was written");
    settings("adr = {}\ntexts = [\"docs/notes.md\"]\n");
    let asked = ok(&at, &["roadmap", "ask", about]);
    assert!(asked.contains("docs/notes.md:3") && asked.contains("1 is a question"), "{asked}");
    // The control: now an entry says it, so the same question is not written again.
    let again = dev(&at, &["roadmap", "ask", about]);
    assert!(again.code == 5 && again.out.contains("1 ("), "{}", again.out);
}

/// The project: its server's main branch with records and dates, and branches of each kind.
fn harbour() -> (tempfile::TempDir, Machine) {
    let (dir, at) = copy(&template("roadmap-harbour", include_str!("roadmap_sample.rs"), |dir, _| {
        let main = "refs/remotes/origin/main";
        let files = [
            ("docs/adr/0012-lamps.md", "# Lamps\n\n- **Status:** Accepted\n"),
            ("docs/adr/amendments/0012-red-lamps.md", "Red ones too.\n"),
            ("docs/adr/0121-other.md", "# Other\n\nStatus: proposed\n"),
            ("docs/adr/lamp.svg", "<svg/>\n"),
            ("rules.md", "Doors stay open (decision 12, 2026-02-28; a five-day trial).\n"),
            ("tests/dates.txt", "Review date: 2026-03-05\n"),
            ("roadmap/roadmap.toml", "# delete by 2026-03-05\n"),
            ("pier.txt", "one\n"),
        ];
        let s = [
            commit(1, main, None, MONDAY - 9 * DAY, "first", &files),
            commit(
                2,
                "refs/heads/feat/copied",
                Some(1),
                MONDAY - 5 * DAY,
                "pier",
                &[("pier.txt", "two\n")],
            ),
            commit(
                3,
                main,
                Some(1),
                MONDAY - 4 * DAY,
                "the same by another way",
                &[("pier.txt", "two\n")],
            ),
            commit(
                4,
                "refs/remotes/origin/docs/lamps",
                Some(3),
                MONDAY - 6 * DAY,
                "blue lamps",
                &[("docs/adr/0012-lamps.md", "blue\n")],
            ),
            commit(
                5,
                "refs/heads/docs/lamps",
                Some(4),
                MONDAY - 3 * DAY,
                "green lamps",
                &[("docs/adr/amendments/0012-red-lamps.md", "green\n")],
            ),
            commit(
                6,
                "refs/remotes/origin/sync/x/1",
                Some(3),
                MONDAY - 5 * DAY,
                "a tool's",
                &[("docs/adr/0012-lamps.md", "x\n")],
            ),
            commit(
                7,
                "refs/remotes/origin/feat/other",
                Some(3),
                MONDAY - DAY,
                "other",
                &[("docs/adr/0121-other.md", "x\n")],
            ),
            commit(8, "refs/heads/main", Some(3), MONDAY - 8 * DAY, "not pushed", &[("x.txt", "x\n")]),
        ];
        make(dir, &s.concat());
    }));
    let machine = Machine::new(Repo::discover(&at).unwrap(), |_, _| Ok(false));
    (dir, machine)
}

fn sorted(mut l: Vec<String>) -> Vec<String> {
    l.sort();
    l
}

#[test]
fn the_machine_reads_branches_dates_and_records_from_the_server_s_main_branch() {
    let (_dir, m) = harbour();
    let branches: Vec<(String, i64, bool)> = m
        .branches()
        .unwrap()
        .into_iter()
        .map(|b| (b.name, (MONDAY - b.last) / DAY, b.pushed))
        .collect();
    // No branch of a tool, not main itself, and of the one that is here and on the server the newer, which counts as pushed.
    assert_eq!(
        branches,
        [
            ("docs/lamps".to_string(), 3, true),
            ("feat/copied".into(), 5, false),
            ("feat/other".into(), 1, true)
        ]
    );
    let names: Vec<String> = branches.into_iter().map(|(n, ..)| n).collect();
    assert_eq!(
        m.unmerged(&names).unwrap(),
        ["docs/lamps", "feat/other"],
        "what is on main under another number is there"
    );
    let lines = m
        .lines_with(
            &["DAY TRIAL".into(), "review date".into(), "delete by".into()],
            &["tests/**".into()],
        )
        .unwrap();
    let places: Vec<(&str, usize)> = lines.iter().map(|l| (l.file.as_str(), l.line)).collect();
    assert_eq!(
        places,
        [("rules.md", 1)],
        "the roadmap's own files and what is left out say nothing"
    );
    assert!(lines[0].text.ends_with("a five-day trial)."));
    assert_eq!(
        m.lines_with(&["review date".into()], &["test".into()]).unwrap().len(),
        1,
        "the control: no part of a name"
    );
    let (records, unread) = m.records(&["docs/decisions".into(), "docs/adr".into(), "rules.md".into()]);
    assert_eq!(
        sorted(records.into_iter().map(|r| r.file).collect()),
        [
            "docs/adr/0012-lamps.md",
            "docs/adr/0121-other.md",
            "docs/adr/amendments/0012-red-lamps.md",
            "rules.md"
        ]
    );
    assert_eq!(
        unread,
        ["there is nothing in docs/decisions on the main branch"],
        "and it hides no other"
    );
}

#[test]
fn a_record_shows_the_branch_that_changes_it_and_is_warned_of_until_an_entry_names_it() {
    let (_dir, m) = harbour();
    let mut settings = Settings::default();
    settings.from = Some("2026-02-26".parse().unwrap());
    settings.dates.not_in = vec!["tests".into()];
    let now = Now::in_zone(&ManualClock::at_unix(MONDAY.unsigned_abs()), jiff::tz::TimeZone::UTC).unwrap();
    let mut map = Roadmap::default();
    let rules = |map: &Roadmap| {
        let mut rules: Vec<(String, String)> = warnings(map, &settings, &m, &now)
            .0
            .into_iter()
            .map(|w| (w.rule.to_string(), w.text.split_whitespace().next().unwrap().to_string()))
            .collect();
        rules.sort();
        rules
    };
    let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
    // The older branch is from before the start; the younger one had a commit yesterday.
    assert_eq!(
        rules(&map),
        [pair("branch", "docs/lamps"), pair("date", "rules.md:1"), pair("record", "adr/0012")]
    );
    let add = |map: &mut Roadmap, f: Fields| map.add(f, State::Next, &now).unwrap();
    add(
        &mut map,
        Fields {
            title: Some("Lamps".into()),
            branch: Some(vec!["docs/lamps".into()]),
            adr: Some(vec!["adr/0012".into()]),
            ..Fields::default()
        },
    );
    add(
        &mut map,
        Fields {
            title: Some("rules.md ends 2026-03-05".into()),
            due: Some("2026-03-05".parse().unwrap()),
            ..Fields::default()
        },
    );
    assert_eq!(rules(&map), [], "each warning's command settles it");
    let about = about_record(&map, &settings, &m, "0012").unwrap();
    assert_eq!(about.len(), 5, "{about:?}");
    assert!(about[1].contains("Lamps") && about[2].ends_with("0012-lamps.md") && about[3].ends_with("0012-red-lamps.md"));
    // Only the branch that changes this record, once, with its newest commit; not the tool's copy.
    assert!(
        about[4].starts_with("  branch  docs/lamps: ") && about[4].ends_with("green lamps"),
        "{about:?}"
    );
}

/// The cost does not grow with the branches: one listing, one search, one log. Only the comparison by content costs a start for each of
/// the few branches it is asked about (rule 85).
#[test]
fn many_branches_cost_no_more_git_starts() {
    let starts = |more: usize| {
        let (_dir, m) = harbour();
        let head = git(&m.repo.primary, &["rev-parse", "refs/remotes/origin/feat/other"], "");
        let refs: String = (0..more).map(|n| format!("create refs/remotes/origin/more/{n} {head}\n")).collect();
        git(&m.repo.primary, &["update-ref", "--stdin"], &refs);
        assert_eq!(m.branches().unwrap().len(), 3 + more, "the branches are there");
        m.lines_with(&["trial".into()], &[]).unwrap();
        assert!(m.records(&["docs/adr".into()]).1.is_empty());
        m.record("docs/adr", "0012").unwrap();
        let without = m.starts();
        m.unmerged(&["docs/lamps".into(), "feat/other".into()]).unwrap();
        (without, m.starts() - without)
    };
    let few = starts(0);
    assert_eq!(few.1, 2);
    assert!(few.0 <= 5, "{few:?}");
    assert_eq!(starts(200), few);
}

/// What could not be read is counted with the rest of it, each with its reason; among the facts nobody would look for it.
#[test]
fn what_the_machine_cannot_read_of_the_server_is_not_among_its_facts() {
    let (_dir, m) = harbour();
    let ci = "CI (this command does not ask the server for its runs)";
    let never = "when the server was last read (no fetch of all branches is noted in this repository)";
    assert_eq!(m.unread(), [ci, never]);
    assert!(
        matches!(m.facts().as_slice(), [main] if main.starts_with("main ")),
        "{:?}",
        m.facts()
    );

    let (_dir, m) = harbour();
    let git = m.repo.primary.join(".git");
    std::fs::write(git.join("FETCH_HEAD"), "0123\tnot-for-merge\tbranch 'main' of example\n").unwrap();
    std::fs::create_dir_all(git.join("refs/remotes/origin")).unwrap();
    std::fs::write(git.join("refs/remotes/origin/main"), "no commit\n").unwrap();
    assert!(
        matches!(m.unread().as_slice(), [_, main] if main.starts_with("the main branch (") && main.len() > 20),
        "{:?}",
        m.unread()
    );
    assert_eq!(m.facts(), ["server last read 0 min ago"]);
}

/// The message about a file that cannot be read names what stands there. A job writes it into its log, which everybody reads whose repository
/// is public: so no entry is read before the server was asked, and a value never stands in a message.
#[test]
fn the_board_of_a_job_says_no_word_of_an_entry_to_somebody_who_may_not_read_it() {
    let (_dir, dir) = tide_tables();
    let folder = dir.join("lamps");
    std::fs::create_dir(&folder).unwrap();
    let token = ["glpat", "-abcdefghijklmnopqrst"].concat();
    let entry = format!("format = 1\n\n[[entry]]\nid = 1\ntitle = \"a lamp\"\nstate = \"{token}\"\n");
    std::fs::write(folder.join("roadmap.toml"), entry).unwrap();
    // Only a committed file is read, and only then the answer holds the wrong value.
    git(&dir, &["add", "lamps"], "");
    let who = [
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@example.invalid",
        "-c",
        "core.hooksPath=no-hooks",
    ];
    git(&dir, &[&who[..], &["commit", "-q", "-m", "lamps"]].concat(), "");
    // A server of the test's own, which calls the repository of every run public.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut asked in listener.incoming().flatten() {
            let mut read = [0; 4096];
            let _ = asked.read(&mut read);
            let body = r#"{"id": 9, "repository": {"full_name": "example/lamps", "private": false}}"#;
            let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close";
            let _ = write!(asked, "{head}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        }
    });
    let board = |more: &[&str]| {
        let args = ["ci", "board", "--roadmap", "lamps", "--repo", "example/lamps", "--server", &server];
        dev_with(&dir, &[&args, more].concat(), &[("GITEA_TOKEN", "t"), ("GITHUB_RUN_ID", "9")])
    };
    let said = board(&["--to", "page.html"]);
    let hidden = "roadmap.toml:6: unknown variant `***`";
    assert!(said.code == 1 && said.out.contains(hidden), "{} {}", said.code, said.out);
    assert!(!said.out.contains(&token), "{}", said.out);
    let said = board(&[]);
    assert!(said.code == 4 && said.out.contains("is public"), "{} {}", said.code, said.out);
    assert!(!said.out.contains("roadmap.toml"), "{}", said.out);
}
