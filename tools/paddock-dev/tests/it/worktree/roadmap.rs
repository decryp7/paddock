//! The roadmap as the tool uses it: `worktree add` and `drop` write into it, the commands change it, and `check` warns. The roadmap is
//! in a throw-away repository of its own that the fixture's `git config` names.
use super::{Fixture, Run};
use std::path::PathBuf;

struct Plan {
    fx: Fixture,
    folder: PathBuf,
    /// The tool's state folder: the landing lock and the landing records.
    state: PathBuf,
}

impl Plan {
    fn new() -> Plan {
        let fx = Fixture::new();
        let folder = fx.root.join("plan");
        fx.git(&fx.root, &["init", "-q", "plan"]);
        fx.git(&fx.primary, &["config", "devkit.roadmap", folder.to_str().unwrap()]);
        let state = fx.root.join("state");
        std::fs::create_dir(&state).unwrap();
        let plan = Plan { fx, folder, state };
        plan.ok(&["roadmap", "init"]);
        // The fixture's project has no decision records.
        std::fs::write(plan.folder.join("settings.toml"), "format = 1\nadr = {}\n").unwrap();
        plan
    }

    fn dev(&self, args: &[&str]) -> Run {
        super::run_of(
            self.fx
                .cmd(&self.fx.primary, args)
                .env("PADDOCK_PREPUSH_STATE", &self.state)
                .output()
                .unwrap(),
        )
    }

    fn ok(&self, args: &[&str]) -> Run {
        let r = self.dev(args);
        assert_eq!(r.code, 0, "{args:?}: {} {}", r.json, r.err);
        r
    }

    fn add(&self, name: &str, more: &[&str]) -> Run {
        let mut args = vec!["worktree", "add", name, "--base", "origin/main", "--owner", "builder:x"];
        args.extend(more);
        self.dev(&args)
    }

    /// Commits in the worktree `name`, pushes its branch and drops the worktree.
    fn hand_in(&self, name: &str) -> Run {
        let path = self.fx.path(name);
        self.fx.commit_in(&path, "work.txt");
        self.fx.git(&path, &["push", "-q", "origin", name]);
        self.fx.git(&self.fx.primary, &["fetch", "-q", "origin"]);
        self.ok(&["worktree", "release", path.to_str().unwrap()]);
        self.ok(&["worktree", "drop", path.to_str().unwrap()])
    }

    fn entry(&self, id: &str) -> serde_json::Value {
        self.ok(&["roadmap", "show", id]).json
    }

    fn state_of(&self, id: &str) -> String {
        self.entry(id)["state"].as_str().unwrap().to_string()
    }

    fn head(&self, branch: &str) -> String {
        self.fx.git(&self.fx.primary, &["rev-parse", &format!("origin/{branch}")])
    }

    fn clear(&self, id: &str, branch: &str) {
        std::fs::write(self.folder.join("review.md"), "LAND").unwrap();
        self.ok(&["roadmap", "cleared", id, "--head", &self.head(branch), "--review", "review.md"]);
    }
}

#[test]
fn a_worktree_starts_its_entry_and_a_second_one_is_refused_before_anything_is_made() {
    let plan = Plan::new();
    plan.ok(&["roadmap", "add", "wanted", "--next"]);
    let r = plan.add("w1", &["--entry", "1"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    let e = plan.entry("1");
    assert_eq!(
        (e["state"].as_str(), e["branch"][0].as_str(), e["owner"].as_str()),
        (Some("building"), Some("w1"), Some("builder:x"))
    );
    let r = plan.add("w2", &[]);
    assert_eq!(r.code, 4, "{} {}", r.json, r.err);
    assert!(r.json.to_string().contains("1 of 1 (1 wanted)"), "{}", r.json);
    assert!(!plan.fx.path("w2").try_exists().unwrap() && !plan.fx.git_ok(&plan.fx.primary, &["rev-parse", "--verify", "-q", "w2"]));
    assert_eq!(plan.dev(&["roadmap", "show", "2"]).code, 2, "no entry was made either");
    // The controls: a review copy takes no place, an urgent one passes, and a free place lets the next one in under its branch's name.
    assert_eq!(plan.add("copy", &["--detach"]).code, 0);
    assert_eq!(plan.add("hot", &["--urgent", "main is red"]).code, 0);
    assert_eq!(plan.entry("2")["title"], "hot");
    plan.hand_in("w1");
    assert_eq!(plan.state_of("1"), "review");
    assert_eq!(plan.add("w2", &[]).code, 0);
}

/// Roadmap 1827: a branch that never lands takes no place. The same start under another name is refused, before and after it.
#[test]
fn a_measurement_takes_no_place_and_no_entry_while_an_item_is_building() {
    let plan = Plan::new();
    assert_eq!(plan.add("w1", &[]).code, 0);
    for (name, branch) in [("m1", "measure/m1"), ("m2", "measure/deep/m2")] {
        let r = plan.add(name, &["-b", branch]);
        assert_eq!(r.code, 0, "{branch}: {} {}", r.json, r.err);
        assert_eq!(plan.fx.git(&plan.fx.path(name), &["rev-parse", "--abbrev-ref", "HEAD"]), branch);
    }
    for branch in ["measured/x", "feat/measure/x", "measure"] {
        let r = plan.add("w2", &["-b", branch]);
        assert_eq!(r.code, 4, "{branch}: {} {}", r.json, r.err);
    }
    // An entry or a reason that would not be written is refused, not dropped.
    for more in [["--entry", "1"], ["--urgent", "main is red"]] {
        let r = plan.add("m3", &["-b", "measure/m3", more[0], more[1]]);
        assert_eq!(r.code, 2, "{more:?}: {} {}", r.json, r.err);
        assert!(!plan.fx.path("m3").try_exists().unwrap());
    }
    assert_eq!(plan.dev(&["roadmap", "show", "2"]).code, 2, "no entry was made");
    assert_eq!(plan.state_of("1"), "building");
    // Its drop hands nothing back.
    plan.fx.commit_in(&plan.fx.path("m1"), "work.txt");
    plan.fx.git(&plan.fx.path("m1"), &["push", "-q", "origin", "measure/m1"]);
    plan.fx.git(&plan.fx.primary, &["fetch", "-q", "origin"]);
    let path = plan.fx.path("m1");
    plan.ok(&["worktree", "release", path.to_str().unwrap()]);
    plan.ok(&["worktree", "drop", path.to_str().unwrap()]);
    assert_eq!(plan.state_of("1"), "building");
}

#[test]
fn a_hand_back_waits_while_review_is_taken_and_a_return_is_never_refused() {
    let plan = Plan::new();
    for name in ["w1", "w2"] {
        assert_eq!(plan.add(name, &[]).code, 0);
        plan.hand_in(name);
    }
    let two = plan.entry("2");
    assert_eq!((two["state"].as_str(), two["ready"].as_bool()), (Some("building"), Some(true)));
    // The place in building is held by the one that is ready, and the return comes all the same.
    let r = plan.add("w1", &[]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert_eq!(plan.state_of("1"), "building");
    assert_eq!(plan.state_of("2"), "review", "the place in review was free then");
}

#[test]
fn a_worktree_that_cannot_be_made_puts_the_entry_back() {
    let plan = Plan::new();
    plan.ok(&["roadmap", "add", "wanted", "--next"]);
    std::fs::create_dir_all(plan.fx.path("w1").join("something")).unwrap();
    assert_ne!(plan.add("w1", &["--entry", "1"]).code, 0);
    let e = plan.entry("1");
    assert!(e["state"] == "next" && e["branch"].is_null() && e["started"].is_null(), "{e}");
}

/// A mistyped command: the entry it made by itself is not left among the wanted ones.
#[test]
fn an_entry_that_a_failed_start_made_is_dropped() {
    let plan = Plan::new();
    let r = plan.dev(&["worktree", "add", "w1", "--base", "origin/main", "--owner", "nocolon"]);
    assert_ne!(r.code, 0);
    let e = plan.entry("1");
    assert!(e["state"] == "dropped" && e["started"].is_null(), "{e}");
    assert_eq!(plan.ok(&["roadmap"]).json["open"], serde_json::json!([]));
    // The control: the right command starts an entry of its own.
    assert_eq!(plan.add("w1", &[]).code, 0);
    assert_eq!(plan.state_of("2"), "building");
}

#[test]
fn a_drop_without_new_work_or_of_unpushed_work_hands_nothing_back() {
    let plan = Plan::new();
    assert_eq!(plan.add("w1", &[]).code, 0);
    let path = plan.fx.path("w1");
    plan.ok(&["worktree", "release", path.to_str().unwrap()]);
    let r = plan.ok(&["worktree", "drop", path.to_str().unwrap()]);
    let dropped = r.json["roadmap"][0].as_str().unwrap().to_string();
    assert!(dropped.contains("nothing that is not on main"), "{dropped}");
    assert_eq!(plan.state_of("1"), "building");
    let r = plan.dev(&["roadmap", "check"]);
    assert_eq!(r.code, 5, "building without a worktree is named: {}", r.json);
    assert!(r.json["warnings"][0].as_str().unwrap().starts_with("worktree: 1 "), "{}", r.json);
    // The place is still taken, and the line of the drop and the refusal both name the command that frees it.
    let free = "`./dev roadmap edit 1 --state next`";
    assert!(dropped.contains(free), "{dropped}");
    let r = plan.add("w2", &[]);
    assert!(
        r.code == 4 && r.json.to_string().contains("`./dev roadmap edit 1 --state next`"),
        "{}",
        r.json
    );
    plan.ok(&["roadmap", "edit", "1", "--state", "next"]);
    assert_eq!(plan.add("w2", &[]).code, 0);
    // The same for work that is on no server.
    let path = plan.fx.path("w2");
    plan.fx.commit_in(&path, "work.txt");
    plan.ok(&["worktree", "release", path.to_str().unwrap()]);
    let bundle = plan.fx.root.join("w2.bundle");
    plan.fx.git(&path, &["bundle", "create", "-q", bundle.to_str().unwrap(), "w2"]);
    let r = plan.ok(&["worktree", "drop", path.to_str().unwrap(), "--kept-in", bundle.to_str().unwrap()]);
    let line = r.json["roadmap"][0].as_str().unwrap();
    assert!(
        line.contains("not on the server") && line.contains("edit 2 --state next`"),
        "{line}"
    );
}

#[test]
fn a_broken_roadmap_stops_no_worktree_and_the_limit_holds_by_the_last_good_one() {
    let plan = Plan::new();
    let file = plan.folder.join("roadmap.toml");
    let good = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{good}x = ")).unwrap();
    let r = plan.add("w1", &[]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert!(
        r.err.contains("::warning::roadmap: the worktree goes on") && r.err.contains("roadmap.toml:"),
        "{}",
        r.err
    );
    let r = plan.dev(&["roadmap"]);
    assert!(r.code == 0 && r.json["warnings"][0]["rule"] == "file", "{}", r.json);
    std::fs::write(&file, &good).unwrap();
    assert_eq!(plan.add("w2", &[]).code, 0);
    let good = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{good}x = ")).unwrap();
    assert_eq!(plan.add("w3", &[]).code, 4, "the limit");
    // Only the limit: an entry of the broken edit is unknown to the last good version, and an urgent one passes.
    assert_eq!(plan.add("w4", &["--entry", "950", "--urgent", "main is red"]).code, 0);
    std::fs::write(&file, &good).unwrap();
    plan.ok(&["roadmap", "edit", "1", "--state", "next"]);
    let good = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{good}x = ")).unwrap();
    let r = plan.add("w5", &["--entry", "950"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
}

#[test]
fn a_repository_without_a_roadmap_works_as_before() {
    let fx = Fixture::new();
    let p = fx.add("w1");
    assert!(!fx.primary.join("roadmap").try_exists().unwrap() && p.try_exists().unwrap());
    assert_eq!(
        fx.dev(&["worktree", "add", "w2", "--base", "origin/main", "--owner", "x:y", "--entry", "1"])
            .code,
        2
    );
    let r = fx.dev(&["roadmap"]);
    assert!(r.code != 0 && r.json.to_string().contains("roadmap init"), "{}", r.json);
}

/// Cleared work that lies still, a push after the clearance, and the landing that closes the entry.
#[test]
fn check_names_cleared_work_until_a_landing_runs_and_a_record_closes_it() {
    let plan = Plan::new();
    assert_eq!(plan.add("w1", &[]).code, 0);
    plan.hand_in("w1");
    assert_eq!(
        plan.ok(&["roadmap", "check"]).json["warnings"],
        serde_json::json!([]),
        "the control: nothing is wrong yet"
    );
    plan.clear("1", "w1");
    let r = plan.dev(&["roadmap", "check"]);
    assert_eq!(r.code, 5);
    assert_eq!(r.json["warnings"][0], "cleared: 1 is cleared and no landing runs: ./dev land w1");
    let hold = paddock_dev::land_hold::take_at(&plan.state.join("land.lock"), &["w1".to_string()], false);
    assert!(matches!(hold, paddock_dev::land_hold::Taken::Held(_)));
    assert_eq!(plan.dev(&["roadmap", "check"]).code, 0, "a landing runs");
    // Someone pushes after the review: said whether a landing runs or not.
    let other = plan.fx.root.join("other");
    plan.fx.git(&plan.fx.root, &["clone", "-q", "-b", "w1", "origin.git", "other"]);
    plan.fx.commit_in(&other, "later.txt");
    plan.fx.git(&other, &["push", "-q", "origin", "w1"]);
    plan.fx.git(&plan.fx.primary, &["fetch", "-q", "origin"]);
    let r = plan.dev(&["roadmap", "check"]);
    assert!(
        r.code == 5 && r.json["warnings"][0].as_str().unwrap().contains("review again"),
        "{}",
        r.json
    );
    drop(hold);
    let r = plan.dev(&["land", "w1", "--dry-run"]);
    assert_eq!(r.code, 5, "the landing refuses the old commit: {} {}", r.json, r.err);
    let ended = "2099-01-01T00:00:00Z";
    let record = serde_json::json!({"branch": "w1", "head": "0123456789abcdef", "outcome": "landed", "run": 7, "ended_at": ended});
    std::fs::write(plan.state.join("land-records.jsonl"), format!("{record}\n")).unwrap();
    let e = plan.entry("1");
    assert_eq!(
        (e["state"].as_str(), e["evidence"].as_str()),
        (Some("done"), Some("w1 landed as 0123456789, run 7"))
    );
}

/// The end of `./dev land` itself, against the fixture's own server: a branch that was on main already (it lay under another one, or a
/// landing stopped before its record) closes its entry, and one that was pushed again says why it did not land.
#[test]
fn the_end_of_a_landing_is_written_into_the_entries() {
    let plan = Plan::new();
    for (id, name) in [("1", "w1"), ("2", "w2")] {
        assert_eq!(plan.add(name, &[]).code, 0);
        plan.hand_in(name);
        plan.clear(id, name);
    }
    plan.fx
        .git(&plan.fx.primary, &["push", "-q", "origin", "origin/w1:refs/heads/main"]);
    let other = plan.fx.root.join("other");
    plan.fx.git(&plan.fx.root, &["clone", "-q", "-b", "w2", "origin.git", "other"]);
    plan.fx.commit_in(&other, "later.txt");
    plan.fx.git(&other, &["push", "-q", "origin", "w2"]);
    // No token of a real server and an address nobody answers: neither branch gets as far as CI.
    let r = super::run_of(
        plan.fx
            .cmd(
                &plan.fx.primary,
                &["land", "w1", "w2", "--server", "http://127.0.0.1:9", "--max", "60s"],
            )
            .env("PADDOCK_PREPUSH_STATE", &plan.state)
            .env("GITEA_TOKEN", "no-real-token")
            .output()
            .unwrap(),
    );
    assert!(r.json["branches"][0]["alreadyLanded"].is_string(), "{} {}", r.json, r.err);
    let one = plan.entry("1");
    assert!(
        one["state"] == "done" && one["evidence"].as_str().unwrap().starts_with("w1 landed as "),
        "{one}"
    );
    let two = plan.entry("2");
    assert!(
        two["state"] == "landing" && two["note"].as_str().unwrap().contains("w2 did not land: stopped at"),
        "{two}"
    );
}

#[test]
fn the_commands_change_entries_and_refuse_with_the_next_step() {
    let plan = Plan::new();
    std::fs::write(
        plan.folder.join("settings.toml"),
        "format = 1\nme = \"maintainer\"\ntags = [\"docs\"]\n",
    )
    .unwrap();
    plan.ok(&[
        "roadmap",
        "add",
        "first",
        "--next",
        "--tags",
        "docs",
        "--hours",
        "2",
        "--due",
        "2026-03-02",
    ]);
    let file = plan.fx.root.join("scan.toml");
    std::fs::write(
        &file,
        "format = 1\n[[entry]]\ntitle = \"second\"\n[[entry]]\ntitle = \"third\"\nowner = \"maintainer\"\n",
    )
    .unwrap();
    plan.ok(&["roadmap", "add", "--from", file.to_str().unwrap()]);
    plan.ok(&["roadmap", "move", "3", "--before", "1"]);
    plan.ok(&["roadmap", "edit", "2", "--state", "next", "--needs", "1", "--note", "ask first"]);
    let page = plan.ok(&["roadmap"]).json;
    let order: Vec<u64> = page["open"].as_array().unwrap().iter().map(|e| e["id"].as_u64().unwrap()).collect();
    assert_eq!(order, [3, 1, 2]);
    assert_eq!(plan.ok(&["roadmap", "--tag", "docs"]).json["open"].as_array().unwrap().len(), 1);
    for (args, code) in [
        (vec!["roadmap", "start", "2"], 4),
        (vec!["roadmap", "edit", "1", "--state", "done"], 4),
        (vec!["roadmap", "edit", "1", "--state", "soon"], 2),
        (vec!["roadmap", "edit", "1", "--needs", "2"], 4),
        (vec!["roadmap", "add", "x", "--kind", "decision"], 4),
        (vec!["roadmap", "add", "x", "--due", "soon"], 2),
        (vec!["roadmap", "move", "1"], 2),
        (vec!["roadmap", "cleared", "1", "--head", "1234567", "--review", "none.md"], 2),
        (vec!["roadmap", "init"], 4),
    ] {
        let r = plan.dev(&args);
        assert_eq!(r.code, code, "{args:?}: {} {}", r.json, r.err);
    }
    plan.ok(&["roadmap", "start", "1", "--branch", "work/1"]);
    plan.ok(&["roadmap", "hand-back", "1"]);
    plan.ok(&["roadmap", "back", "1"]);
    plan.ok(&["roadmap", "done", "1", "--evidence", "run 3"]);
    assert_eq!(plan.state_of("1"), "done");
    plan.ok(&["roadmap", "edit", "2", "--needs", ""]);
    assert!(plan.entry("2")["needs"].is_null());
}

/// The refusal of `land` for work that is not cleared prints a command that can be copied: here it is, run by the tool itself, from each
/// state such an entry can be in.
#[test]
fn the_command_that_a_refused_landing_prints_is_accepted() {
    let plan = Plan::new();
    std::fs::write(plan.folder.join("review.md"), "LAND").unwrap();
    for (n, state) in ["next", "building", "review"].into_iter().enumerate() {
        let (id, branch) = ((n + 1).to_string(), format!("work/{state}"));
        plan.ok(&["roadmap", "add", state, "--next", "--branch", &branch]);
        if state != "next" {
            plan.ok(&["roadmap", "start", &id]);
        }
        if state == "review" {
            plan.ok(&["roadmap", "hand-back", &id]);
        }
        let r = plan.dev(&["land", &branch, "--dry-run"]);
        assert_eq!(r.code, 4, "{state}: {} {}", r.json, r.err);
        let hint = r.json["hint"].as_str().unwrap();
        let commands = hint.split('`').nth(1).unwrap();
        for command in commands.split(" && ") {
            let args: Vec<&str> = command
                .strip_prefix("./dev ")
                .unwrap()
                .split(' ')
                .map(|a| match a {
                    "<commit>" => "1234567",
                    "<file>" => "review.md",
                    other => other,
                })
                .collect();
            plan.ok(&args);
        }
        assert_eq!(plan.state_of(&id), "landing", "{commands}");
    }
}

/// A roadmap that cannot be read stops no landing: not a broken file, whose last good version calls the work uncleared, and not a folder
/// that is gone. The dry run gets as far as the branch itself.
#[test]
fn a_roadmap_that_cannot_be_read_stops_no_landing() {
    let plan = Plan::new();
    plan.ok(&["roadmap", "add", "wanted", "--next", "--branch", "w1"]);
    let refused = plan.dev(&["land", "w1", "--dry-run"]);
    assert_eq!(refused.code, 4, "the control: {} {}", refused.json, refused.err);
    let file = plan.folder.join("roadmap.toml");
    let good = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{good}x = ")).unwrap();
    let r = plan.dev(&["land", "w1", "--dry-run"]);
    assert!(
        r.code != 4 && r.err.contains("The landing goes on"),
        "{} {} {}",
        r.code,
        r.json,
        r.err
    );
    std::fs::rename(&plan.folder, plan.fx.root.join("gone")).unwrap();
    let r = plan.dev(&["land", "w1", "--dry-run"]);
    assert!(
        r.code != 4 && r.err.contains("goes on without it"),
        "{} {} {}",
        r.code,
        r.json,
        r.err
    );
}

/// What `worktree add` says of a cleared branch: nothing to do while it stands at the cleared commit or at a merge of main into it.
#[test]
fn a_worktree_add_knows_whether_a_cleared_branch_still_is() {
    let plan = Plan::new();
    let fx = &plan.fx;
    assert_eq!(plan.add("w1", &[]).code, 0);
    plan.hand_in("w1");
    plan.clear("1", "w1");
    let said = |name: &str| {
        let r = plan.add(name, &[]);
        assert_eq!(r.code, 0, "{} {}", r.json, r.err);
        // The one place in building is free again for the next.
        plan.ok(&["roadmap", "edit", &name[1..], "--state", "next"]);
        format!("{} {}", r.json, r.err)
    };
    let still_cleared = |text: &str, when: &str| {
        assert!(text.contains("1 is cleared and no landing runs"), "{when}: {text}");
        assert!(!text.contains("not measured") && !text.contains("review again"), "{when}: {text}");
    };
    still_cleared(&said("w2"), "at the cleared commit");

    // What `./dev land` has pushed when it stops after its merge.
    let other = fx.root.join("other");
    fx.git(&fx.root, &["clone", "-q", "-b", "main", "origin.git", "other"]);
    fx.commit_in(&other, "main.txt");
    fx.git(&other, &["push", "-q", "origin", "main"]);
    let main = fx.git(&other, &["rev-parse", "HEAD"]);
    fx.git(&other, &["checkout", "-q", "w1"]);
    let message = format!(
        "Merge origin/main ({}) into w1\n\nPaddock-Member: main\nPaddock-Sync-Sha: {main}",
        &main[..9]
    );
    fx.git(&other, &["merge", "-q", "--no-ff", "-m", &message, "main"]);
    let push = || {
        fx.git(&other, &["push", "-q", "origin", "w1"]);
        fx.git(&fx.primary, &["fetch", "-q", "origin"]);
    };
    push();
    still_cleared(&said("w3"), "a merge of main");

    fx.commit_in(&other, "later.txt");
    push();
    let text = said("w4");
    assert!(
        text.contains("review again") && !text.contains("not measured"),
        "a commit on top: {text}"
    );

    fx.git(&fx.primary, &["update-ref", "-d", "refs/remotes/origin/w1"]);
    let text = said("w5");
    let not_known = "not measured: w1 against its cleared commit (refs/remotes/origin/w1 is not known here)";
    assert!(text.contains(not_known), "no such branch: {text}");
}
