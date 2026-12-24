//! When the week of a thing starts: only when a person saw its name in a terminal. And what the commands say about what waits.

use super::Fixture;
use super::aside::{all_args, as_if, command, disk, dropped, folder, id, only, pushed, s, said};
use serde_json::Value;
use std::path::Path;

fn named(item: &Value) -> bool {
    let note = Path::new(item["at"].as_str().unwrap()).with_file_name("note.toml");
    std::fs::read_to_string(note).unwrap().lines().any(|l| l.starts_with("named = "))
}

/// Runs the tool with a terminal as its output (`script`), for the one case in which somebody reads it.
fn in_a_terminal(fx: &Fixture, args: &[&str]) -> String {
    let tool = env!("CARGO_BIN_EXE_paddock-dev").to_string();
    let words: Vec<String> = std::iter::once(tool).chain(all_args(fx, args, "0")).collect();
    let mut c = paddock_testkit::TestCommand::new("script");
    if cfg!(target_os = "macos") {
        c.args(["-q", "/dev/null"]).args(&words);
    } else {
        let line: Vec<String> = words.iter().map(|w| format!("'{w}'")).collect();
        c.args(["-q", "-e", "-c", &line.join(" "), "/dev/null"]);
    }
    let out = c
        .current_dir(&fx.primary)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("PADDOCK_WORKTREE_ROOT", &fx.wt)
        .env("PADDOCK_SESSION_PID", "none")
        .env("TMPDIR", fx.root.join("os-tmp"))
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// One row for each command that could start it.
#[test]
fn the_week_starts_only_when_a_person_saw_the_name() {
    let rows: [(&str, &[&str], bool, bool); 7] = [
        ("aside, piped", &["aside"], false, false),
        ("aside --json", &["aside", "--json"], false, false),
        ("aside --json in a terminal", &["aside", "--json"], true, false),
        ("a clean, piped", &["clean", "--apply"], false, false),
        ("a clean with --json", &["clean", "--apply", "--json"], false, false),
        ("the clean that starts by itself", &["clean", "--apply", "--scheduled"], true, false),
        ("aside in a terminal", &["aside"], true, true),
    ];
    for (what, args, terminal, starts) in rows {
        let fx = Fixture::new();
        let w = pushed(&fx);
        let item = dropped(&fx, &w);
        assert!(!named(&item), "{what}: a drop names nothing");
        let got = if terminal { in_a_terminal(&fx, args) } else { said(&fx, args) };
        assert_eq!(named(&item), starts, "{what}: {got}");
    }
}

/// The first heavy step of a command says how much waits that nobody was shown, from the notes alone; nothing once it was shown.
#[test]
fn a_heavy_step_names_what_nobody_was_shown_yet() {
    let fx = Fixture::new();
    let homes = [fx.wt.join(".paddock-set-aside")];
    assert_eq!(paddock_dev::disk::aside::unseen(&homes), None, "nothing is set aside");
    let w = pushed(&fx);
    let item = dropped(&fx, &w);
    let line = paddock_dev::disk::aside::unseen(&homes).unwrap_or_default();
    assert!(
        line.contains("1 thing(s)") && line.contains("1 of them not shown") && line.contains("./dev disk aside"),
        "{line}"
    );
    assert!(!line.contains("not measured"), "the drop wrote its size down: {line}");
    in_a_terminal(&fx, &["aside"]);
    assert!(named(&item));
    assert_eq!(paddock_dev::disk::aside::unseen(&homes), None);
}

/// `disk temp` has no reader on a runner: what it sets aside there waits, and it says who starts the week.
#[test]
fn the_temp_sweep_of_a_runner_starts_no_week() {
    let fx = Fixture::new();
    let w = pushed(&fx);
    let item = dropped(&fx, &w);
    let got = fx.dev(&["disk", "temp", "--apply", "--root", s(&fx.wt)]);
    assert!(got.code == 0 && !named(&item), "{} {}", got.json, got.err);
}

/// Its week is over and it stays: the clean says why, and no list shows a last day that has passed.
#[test]
fn what_stays_after_its_week_says_why() {
    let fx = Fixture::new();
    folder(&fx, "mixed", false);
    disk(&fx, &["clean", "--apply"]);
    let item = only(&fx);
    let at = Path::new(item["at"].as_str().unwrap());
    as_if(&item, 8);
    std::fs::write(at.join("debug/new"), "x").unwrap();
    let list = said(&fx, &["aside"]);
    assert!(list.contains("its week is over") && !list.contains("until"), "{list}");
    let line = |text: &str| text.lines().find(|l| l.contains(id(&item))).unwrap_or_default().to_string();
    let clean = said(&fx, &["clean"]);
    assert!(line(&clean).contains("written in the last 7 days"), "{clean}");
    std::fs::write(at.with_file_name("note.toml"), "no note").unwrap();
    let clean = said(&fx, &["clean"]);
    assert!(line(&clean).contains("its note cannot be read"), "{clean}");
}

/// A full disk: the check names how much waits, and the biggest. It never shortens anybody's week.
#[test]
fn health_names_how_much_waits_and_the_biggest() {
    let fx = Fixture::new();
    let mixed = folder(&fx, "mixed", false);
    std::fs::write(mixed.join("big.bin"), vec![1u8; 3 << 20]).unwrap();
    super::removal_rules::age_tree(&mixed, super::removal_rules::long_ago());
    folder(&fx, "small", false);
    disk(&fx, &["clean", "--apply"]);
    let df = paddock_testkit::StandIn::new(&fx.root, "df-full")
        .answers(
            paddock_testkit::Actions::new()
                .stdout("Filesystem 1024-blocks Used Available Capacity Mounted on")
                .stdout("/dev/x 3906000000 3000000000 900000000 77% /"),
        )
        .install()
        .unwrap();
    let out = fx
        .cmd_text(&fx.primary, &["health", "check", "--no-prune"])
        .env("PADDOCK_DEV_TARGETS", &fx.root)
        .env("PADDOCK_DF", df.program())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find(|l| l.contains("disk aside")).unwrap_or_default();
    assert!(line.contains("2 set aside") && line.contains("the biggest is mixed-"), "{text}");
}

/// The numbers at the end count what they add up, and the list says where a thing lies.
#[test]
fn the_numbers_and_the_places_of_the_report_are_those_of_the_disk() {
    let fx = Fixture::new();
    folder(&fx, "mixed", false);
    disk(&fx, &["clean", "--apply"]);
    let item = only(&fx);
    let list = said(&fx, &["aside"]);
    assert!(list.contains(s(&fx.root.join(".paddock-set-aside"))), "{list}");
    as_if(&item, 8);
    let clean = said(&fx, &["clean", "--apply"]);
    assert!(clean.contains("Removed 1 folder(s)"), "{clean}");
}

/// A dropped worktree comes back without what npm and cargo make: the message says how to get it again.
#[test]
fn the_way_back_says_what_has_to_be_made_again() {
    let fx = Fixture::new();
    let w = pushed(&fx);
    let item = dropped(&fx, &w);
    let out = command(&fx, &["back", id(&item)], "0").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("node_modules") && text.contains("./dev worktree ready"), "{text}");
}
