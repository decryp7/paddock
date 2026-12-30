// ci-runs-reader: tests who the board is sent to, and judges no run
use super::*;
use crate::ci_runs::testutil::Fake;
use crate::roadmap::Machine;
use crate::worktree::git::Repo;
use devkit_roadmap::{Fields, Sight, State};
use paddock_testkit::git_fixture::{REPO_CONFIG, copy_tree, template};
use serde_json::{Value, json};
use std::path::PathBuf;

/// How the page says that three files had conflicts.
const CONFLICTS: &str = "<dt>Files with conflicts</dt><dd>3</dd>";

/// A value in the shape of a token, built from parts so that no file of this repository holds one.
fn planted() -> String {
    ["glpat", "-abcdefghijklmnopqrst"].concat()
}

/// A roadmap in a repository of its own, where everything a person writes holds the planted value once.
fn lamps() -> (tempfile::TempDir, PathBuf) {
    let of = template("roadmap-board-lamps", include_str!("board_tests.rs"), |dir, _| {
        let git = git_at(dir);
        git.text(&["init", "-q", "-b", "main"]).unwrap();
        let config = dir.join(".git/config");
        let own = "[user]\n\tname = Ann Lamp\n\temail = ann@example.invalid\n";
        let all = [&std::fs::read_to_string(&config).unwrap(), REPO_CONFIG, own].concat();
        std::fs::write(config, all).unwrap();
        let value = planted();
        std::fs::create_dir(dir.join("notes")).unwrap();
        std::fs::write(dir.join("settings.toml"), "format = 1\nme = \"ann\"\nnotes = [\".\"]\n").unwrap();
        std::fs::write(dir.join("notes/1.md"), format!("# Why\n\nlong {value}\n")).unwrap();
        std::fs::write(dir.join("review.md"), format!("before\n\n# Review {value}\n\nbelow the title\n")).unwrap();
        git.text(&["add", "-A"]).unwrap();
        git.text(&["commit", "-q", "-m", &format!("notes {value}")]).unwrap();
        let store = own::store(dir).unwrap();
        store.init().unwrap();
        let now = own::now().unwrap();
        let said = |what: &str| Some(format!("{what} {value}"));
        store
            .write("two lamps", &now, &mut |_: &str| {}, |map, _| {
                let fields = Fields {
                    title: said("Lamp"),
                    note: said("note"),
                    source: said("source"),
                    owner: said("owner"),
                    ..Fields::default()
                };
                map.add(fields, State::Next, &now).map(|_| Vec::new())
            })
            .unwrap();
    });
    let dir = paddock_testkit::tempdir();
    let to = dir.path().join("lamps");
    copy_tree(&of, &to);
    (dir, to)
}

fn texts(at: &Path) -> Texts {
    Texts::read(&own::store(at).unwrap()).unwrap()
}

fn sight(at: &Path) -> CiSight {
    CiSight::new(Machine::new(Repo::discover(at).unwrap(), crate::land::real::merges_cleared))
}

fn made(at: &Path, secrets: &Secrets) -> Board {
    let links = Links {
        runs: Ok("https://gitea.invalid/example/tides/actions/runs/".into()),
        roadmap: shelf("https://gitea.invalid/", "example/lamps", at),
        project: Err("not asked".into()),
    };
    let cleared = texts(at).after(|_| Ok(Vec::new())).unwrap();
    cleared.board(&sight(at), &own::now().unwrap(), secrets, links, Vec::new())
}

#[test]
fn no_text_brings_a_secret_onto_the_page() {
    let (_dir, at) = lamps();
    let board = made(&at, &Secrets::default());
    let page = board.to_send().unwrap();
    assert!(!page.contains(&planted()), "a token that no variable holds");
    for shown in ["Lamp ***", "note ***", "source ***", "owner ***", "long ***", "Review ***"] {
        assert!(page.contains(shown), "{shown}");
    }
    // A value of this process, in no known shape.
    std::fs::write(at.join("notes/1.md"), "the evening-lighthouse-word\n").unwrap();
    let known = Secrets::of([("LAMP_TOKEN", "evening-lighthouse-word")]);
    assert!(
        made(&at, &Secrets::default())
            .to_send()
            .unwrap()
            .contains("evening-lighthouse-word")
    );
    assert!(!made(&at, &known).to_send().unwrap().contains("evening-lighthouse-word"));
}

fn found(file: &str, line: u64) -> Found {
    Found {
        file: file.into(),
        line,
        rule: "a-rule".into(),
        commit: String::new(),
    }
}

/// Everything that a person wrote and that the page shows is given to the search, and nothing of a text that the page does not show.
#[test]
fn the_search_gets_what_the_page_shows() {
    let (_dir, at) = lamps();
    let landed = format!(
        "format = 1\n\n[[merge]]\nbranch = \"lamp-{}\"\ncommit = \"0123456789\"\nconflicts = [\"wick.md\"]\n",
        planted()
    );
    std::fs::write(at.join(MERGES_FILE), landed).unwrap();
    let texts = texts(&at);
    assert_eq!(texts.merges.as_ref().unwrap()[0].conflicts, Ok(vec!["wick.md".to_string()]));
    let mut given = Vec::new();
    texts
        .after(|all| {
            given = all.to_vec();
            Ok(Vec::new())
        })
        .unwrap();
    let holds = |(name, text): &(String, String)| text.contains(&planted()).then(|| name.clone());
    let names: Vec<String> = given.iter().filter_map(holds).collect();
    assert_eq!(names, ["roadmap.toml", MERGES_FILE, "notes/1.md", "review.md", SUBJECTS]);
    let review = &given.iter().find(|(name, _)| name == "review.md").unwrap().1;
    assert_eq!(*review, format!("\n\n# Review {}", planted()), "the title, in its own line");
    assert!(given.iter().any(|(name, _)| name == "settings.toml"));
}

/// What a landing wrote down about its conflicts stands at its entry.
#[test]
fn the_conflicts_of_a_landing_are_on_the_page() {
    let (_dir, at) = lamps();
    let store = own::store(&at).unwrap();
    let now = own::now().unwrap();
    store
        .write("one lamp landed", &now, &mut |_: &str| {}, |map, _| {
            map.done(1, "wick landed as 0123456789", &now).map(|_| Vec::new())
        })
        .unwrap();
    let of = |commit: &str| {
        let text = format!("format = 1\n\n[[merge]]\nbranch = \"wick\"\ncommit = \"{commit}\"\nconflicts = [\"a\", \"b\", \"c\"]\n");
        std::fs::write(at.join(MERGES_FILE), text).unwrap();
        made(&at, &Secrets::default()).to_send().unwrap().contains(CONFLICTS)
    };
    assert!(of("0123456789"));
    assert!(!of("9876543210"), "the control: another landing");
}

#[test]
fn a_find_stops_the_page_and_says_where_without_the_value() {
    let (_dir, at) = lamps();
    let two = Ok(vec![found("roadmap.toml", 7), found("notes/1.md", 3), found("notes/1.md", 3)]);
    let no = texts(&at).after(|_| two).err().unwrap();
    assert_eq!(no.exit, Exit::Findings);
    let said = no.text();
    assert!(
        said.contains(":\nnotes/1.md, line 3: rule a-rule\nroadmap.toml, line 7: rule a-rule."),
        "{said}"
    );
    assert!(said.contains("reword the line") && !said.contains(&planted()), "{said}");

    let no = texts(&at).after(|_| Err("no gitleaks 1.2.3".into())).err().unwrap();
    assert_eq!(no.exit, Exit::NotMeasured);
    assert!(no.text().contains("is not known: no gitleaks 1.2.3"), "{}", no.text());
}

/// Nobody can reword a commit, so it stops no page: its line goes.
#[test]
fn a_find_in_a_commit_takes_its_line_off_the_page() {
    let (_dir, at) = lamps();
    let cleared = texts(&at).after(|_| Ok(vec![found(SUBJECTS, 1)])).unwrap();
    let changes = cleared.0.changes.unwrap();
    assert_eq!(changes[0].subject, "(not shown: it looks like a secret, rule a-rule)");
    assert!(changes.len() == 3 && changes[2].subject.contains("two lamps"), "{changes:?}");
    // A line that no commit has.
    assert!(texts(&at).after(|_| Ok(vec![found(SUBJECTS, 9)])).is_err());
}

/// The real search, on the whole way.
#[test]
fn the_pinned_gitleaks_stops_a_board_with_a_token_in_it() {
    let (_dir, at) = lamps();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let env = paddock_env::vars().collect();
    let Err(no) = texts(&at).cleared(&root, &env) else {
        panic!("the token was not found");
    };
    if no.exit == Exit::NotMeasured {
        paddock_testkit::not_measured!(&no.text());
    }
    let said = no.text();
    assert!(
        said.contains("\nnotes/1.md, line 3: rule ") && said.contains("\nroadmap.toml, line "),
        "{said}"
    );
    assert!(!said.contains(&planted()), "{said}");
}

/// The entries are private. Nothing but the server's own word lets the page out.
#[test]
fn a_page_goes_only_to_a_run_that_the_server_calls_private() {
    const RUN: &str = "https://gitea.invalid/api/v1/repos/example/lamps/actions/runs/9";
    let (_dir, at) = lamps();
    let board = made(&at, &Secrets::default());
    let sent = |board: &Board, answer: Option<Value>| {
        let mut server = Fake::default();
        match answer {
            Some(Value::String(error)) => server.error(RUN, &error),
            Some(answer) => server.json(RUN, answer),
            None => {}
        }
        let mut client = Client::new(&mut server, "https://gitea.invalid", "example/lamps", "t");
        let mut pages = Vec::new();
        let ended = send(board, &mut client, 9, &mut |page| {
            pages.push(String::from_utf8(page.to_vec()).unwrap());
            Ok(())
        });
        (ended.map_err(|e| (e.exit, e.text())), pages)
    };
    let says = |private: Value| Some(json!({"id": 9, "repository": {"full_name": "example/lamps", "private": private}}));
    let (ended, pages) = sent(&board, says(json!(true)));
    assert_eq!(ended, Ok(()));
    assert!(pages.len() == 1 && pages[0].contains("Lamp ***"), "the control: the page goes out");

    let (ended, pages) = sent(&board, says(json!(false)));
    assert!(ended.is_err_and(|(exit, said)| exit == Exit::Refused && said.contains("is public")));
    assert!(pages.is_empty());
    for (answer, why) in [
        (None, "shows no run 9"),
        (Some("curl exited with 22: The requested URL returned error: 401".into()), "401"),
        (
            Some(json!({"id": 9, "repository": {"full_name": "example/lamps"}})),
            "does not say whether",
        ),
        (says(Value::Null), "does not say whether"),
        (
            Some(json!({"id": 9, "repository": {"full_name": "example/tides", "private": true}})),
            "is of example/tides",
        ),
    ] {
        let (ended, pages) = sent(&board, answer);
        let (exit, said) = ended.unwrap_err();
        assert!(
            exit == Exit::NotMeasured && said.contains(why) && said.contains("Nothing was sent"),
            "{said}"
        );
        assert!(pages.is_empty(), "{why}");
    }

    // A board that nobody masked, to a private run.
    let t = texts(&at);
    let beside = Beside::new(Mask::OnThisMachine, &[], None, "not asked");
    let bare = devkit_roadmap::board(&t.map, &t.settings, &sight(&at), &own::now().unwrap(), &Filter::default(), &beside);
    let (ended, pages) = sent(&bare, says(json!(true)));
    assert!(ended.is_err() && pages.is_empty());
}

/// A job sees the files of the project, and says of everything else that it is not known here: "none" would be wrong.
#[test]
fn a_job_does_not_say_none_of_what_only_the_working_machine_knows() {
    let (_dir, at) = lamps();
    let sight = sight(&at);
    let why = "only known on the machine where the work is done";
    assert_eq!(sight.worktrees().unwrap_err(), why);
    assert_eq!(sight.landing().unwrap_err(), why);
    assert_eq!(sight.holds("a", "b").unwrap_err(), why);
    assert_eq!(sight.branches().unwrap_err(), why);
    assert_eq!(sight.unmerged(&["a".into()]).unwrap_err(), why);
    assert_eq!(sight.lines_with(&["a".into()], &[]).unwrap_err(), why);
    assert_eq!(sight.record("notes", "1").unwrap_err(), why);
    let (records, unread) = sight.records(&["notes".into(), "gone".into()]);
    assert_eq!((records.len(), records[0].file.as_str()), (1, "notes/1.md"));
    assert_eq!(
        unread,
        ["a decision record could not be read; the log of the job that made this page says why"]
    );
    let board = made(&at, &Secrets::default());
    let page = board.to_send().unwrap();
    assert!(page.contains(&format!("what landed since the entries were last written ({why})")));
}

#[test]
fn a_part_of_the_commits_and_a_broken_file_are_said() {
    let (_dir, at) = lamps();
    let head = git_at(&at).known_commit("HEAD").unwrap();
    let place = shelf("https://gitea.invalid/", "example/lamps", &at.join("notes")).unwrap();
    assert_eq!(
        place.address,
        format!("https://gitea.invalid/example/lamps/src/commit/{head}/notes/")
    );
    assert_eq!(place.there, ["1.md".to_string()].into());

    std::fs::write(at.join(".git/shallow"), format!("{head}\n")).unwrap();
    assert_eq!(changes(&at).unwrap_err(), "this checkout holds only a part of the commits");
    std::fs::remove_file(at.join(".git/shallow")).unwrap();

    std::fs::write(at.join(OPEN_FILE), "format = 1\n\n[[entry]]\nid = ").unwrap();
    let no = Texts::read(&own::store(&at).unwrap()).err().unwrap();
    assert!(no.text().contains("no board: roadmap.toml"), "{}", no.text());
}
