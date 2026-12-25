//! The rows of `aside_told.rs` on the code before the fix (e523c5f0fc), with a helper that asks no command. A measurement: it never lands.

use super::Fixture;
use std::path::{Path, PathBuf};

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn all_args(fx: &Fixture, args: &[&str]) -> Vec<String> {
    std::fs::create_dir_all(fx.root.join("os-tmp")).unwrap();
    let index = fx.root.join("i.sqlite");
    let common = ["--root", s(&fx.root), "--index", s(&index), "--live-hours", "0"];
    [&["disk"], args, &common].concat().iter().map(|a| (*a).to_string()).collect()
}

fn said(fx: &Fixture, args: &[&str]) -> String {
    let all = all_args(fx, args);
    let words: Vec<&str> = all.iter().map(String::as_str).collect();
    let out = fx
        .cmd_text(&fx.primary, &words)
        .env("TMPDIR", fx.root.join("os-tmp"))
        .output()
        .unwrap();
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

fn pushed(fx: &Fixture) -> PathBuf {
    std::fs::write(fx.primary.join(".git/info/exclude"), "node_modules/\n*.local\n").unwrap();
    let w = fx.add("w");
    fx.commit_in(&w, "mine.txt");
    fx.git(&w, &["push", "-q", "origin", "HEAD:refs/heads/w"]);
    fx.git(&fx.primary, &["fetch", "-q", "origin"]);
    assert_eq!(fx.dev(&["worktree", "release", s(&w)]).code, 0);
    std::fs::write(w.join("notes.local"), "only here\n").unwrap();
    w
}

fn begun(note: &Path) -> bool {
    std::fs::read_to_string(note).unwrap().lines().any(|l| l.starts_with("named = "))
}

/// Drops a worktree and finds its note on the disk: no command is asked, because one that began the week would hide what the next one does.
fn waiting(fx: &Fixture) -> PathBuf {
    let w = pushed(fx);
    let got = fx.dev(&["worktree", "drop", s(&w)]);
    assert!(got.code == 0 && !w.exists(), "{} {}", got.json, got.err);
    let slots = std::fs::read_dir(fx.wt.join(".paddock-set-aside")).unwrap().flatten();
    let notes: Vec<PathBuf> = slots.map(|e| e.path().join("note.toml")).filter(|n| n.is_file()).collect();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(!begun(&notes[0]), "a drop begins no week");
    notes[0].clone()
}

/// Runs the tool with a terminal as its output (`script`), for the one case in which somebody reads it.
fn in_a_terminal(fx: &Fixture, args: &[&str], env: &[(&str, &str)]) -> String {
    let tool = env!("CARGO_BIN_EXE_paddock-dev").to_string();
    let words: Vec<String> = std::iter::once(tool).chain(all_args(fx, args)).collect();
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
        .envs(env.iter().copied())
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// How the output of a row is read.
#[derive(Clone, Copy)]
enum Read {
    Piped,
    Terminal(&'static [(&'static str, &'static str)]),
}

/// One row for each command that could start it, and for each reader that is no person.
#[test]
fn the_week_starts_only_when_a_person_saw_the_name() {
    const PERSON: Read = Read::Terminal(&[]);
    const CI: Read = Read::Terminal(&[("CI", "true")]);
    const AGENT: Read = Read::Terminal(&[("PADDOCK_AGENT_ID", "agent-1")]);
    let clean: &[&str] = &["clean", "--apply"];
    let rows: [(&str, &[&str], Read, bool); 12] = [
        ("aside, piped", &["aside"], Read::Piped, false),
        ("aside --json", &["aside", "--json"], Read::Piped, false),
        ("aside --json in a terminal", &["aside", "--json"], PERSON, false),
        ("aside in a terminal", &["aside"], PERSON, true),
        ("aside in a terminal of a CI job", &["aside"], CI, false),
        ("aside in a terminal of an agent", &["aside"], AGENT, false),
        ("a clean, piped", clean, Read::Piped, false),
        ("a clean with --json", &["clean", "--apply", "--json"], Read::Piped, false),
        (
            "the clean that starts by itself",
            &["clean", "--apply", "--scheduled"],
            PERSON,
            false,
        ),
        ("a clean by hand in a terminal", clean, PERSON, true),
        ("a clean in a terminal of a CI job", clean, CI, false),
        ("a clean in a terminal of an agent", clean, AGENT, false),
    ];
    let mut wrong = Vec::new();
    for (what, args, read, starts) in rows {
        let fx = Fixture::new();
        let note = waiting(&fx);
        let got = match read {
            Read::Piped => said(&fx, args),
            Read::Terminal(env) => in_a_terminal(&fx, args, env),
        };
        if begun(&note) != starts {
            wrong.push(format!("{what}: {got}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `disk temp` has no reader on a runner: what it sets aside there waits, and it says who starts the week.
#[test]
fn the_temp_sweep_of_a_runner_starts_no_week() {
    let fx = Fixture::new();
    let note = waiting(&fx);
    let got = fx.dev(&["disk", "temp", "--apply", "--root", s(&fx.wt)]);
    assert!(got.code == 0 && !begun(&note), "{} {}", got.json, got.err);
}
