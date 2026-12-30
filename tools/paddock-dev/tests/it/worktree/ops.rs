//! add, claim, reassign, release and drop: ADR 0083 §1 and R8's worktree cases.
use super::Fixture;
use paddock_testkit::{Actions, Case};
use std::path::Path;

fn p(path: &std::path::Path) -> &str {
    path.to_str().unwrap()
}

#[test]
fn add_makes_a_locked_worktree_with_an_owner_note_on_a_new_branch() {
    let fx = Fixture::new();
    let path = fx.path("w1");
    let r = fx.dev(&[
        "worktree",
        "add",
        "w1",
        "-b",
        "feat/w1",
        "--base",
        "origin/main",
        "--owner",
        "implementer:RT-3",
    ]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert_eq!(r.json["path"], p(&path));
    assert_eq!(r.json["branch"], "feat/w1");
    assert_eq!(r.json["locked"], true);
    assert_eq!(fx.git(&path, &["rev-parse", "--abbrev-ref", "HEAD"]), "feat/w1");
    assert_eq!(
        fx.git(&path, &["rev-parse", "HEAD"]),
        fx.git(&fx.primary, &["rev-parse", "origin/main"])
    );
    let reason = fx.lock_reason(&path).expect("locked");
    for part in ["owner=implementer:RT-3", "branch=feat/w1", "created=", "by=coordinator", "base="] {
        assert!(reason.contains(part), "{part} in {reason}");
    }
    // The coordinator made it: nobody has claimed it yet.
    assert_eq!(fx.owner_of(&path), None);
}

#[test]
fn add_by_an_agent_claims_the_new_worktree() {
    let fx = Fixture::new();
    let path = fx.path("w1");
    let r = fx.dev(&[
        "worktree",
        "add",
        "w1",
        "-b",
        "w1",
        "--base",
        "origin/main",
        "--owner",
        "reviewer:x",
        "--agent",
        "agent-A",
        "--agent-type",
        "reviewer",
    ]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert_eq!(fx.owner_of(&path).as_deref(), Some("agent-A"));
    assert_eq!(fx.owners()["owners"][p(&path)]["agent_type"], "reviewer");
    assert!(fx.lock_reason(&path).unwrap().contains("by=agent:agent-A"));
}

#[test]
fn add_detach_makes_a_review_copy_with_no_branch() {
    let fx = Fixture::new();
    let path = fx.path("copy");
    let r = fx.dev(&[
        "worktree",
        "add",
        "copy",
        "--base",
        "origin/main",
        "--detach",
        "--owner",
        "reviewer:RT-3",
        "--agent",
        "agent-R",
    ]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert_eq!(r.json["branch"], serde_json::Value::Null);
    assert!(!fx.git_ok(&path, &["symbolic-ref", "-q", "HEAD"]), "HEAD must be detached");
    assert_eq!(
        fx.git(&path, &["rev-parse", "HEAD"]),
        fx.git(&fx.primary, &["rev-parse", "origin/main"])
    );
    assert!(fx.lock_reason(&path).unwrap().contains("branch=detached"));
}

#[test]
fn add_names_the_branch_after_the_folder_by_default_and_refuses_branch_with_detach() {
    let fx = Fixture::new();
    let path = fx.path("w");
    let neither = fx.dev(&["worktree", "add", "w", "--base", "origin/main", "--owner", "a:b"]);
    assert_eq!(neither.code, 0, "{}", neither.err);
    assert_eq!(fx.git(&path, &["rev-parse", "--abbrev-ref", "HEAD"]), "w");
    let both = fx.dev(&[
        "worktree",
        "add",
        "x",
        "-b",
        "x",
        "--base",
        "origin/main",
        "--detach",
        "--owner",
        "a:b",
    ]);
    assert_eq!(both.code, 2, "{}", both.err);
    assert!(!fx.path("x").try_exists().unwrap());
}

#[test]
fn add_refuses_a_bad_owner_and_an_unknown_base_and_makes_nothing() {
    let fx = Fixture::new();
    let path = fx.path("w");
    for owner in ["implementer", "a b:c", "a:b;c"] {
        let r = fx.dev(&["worktree", "add", "w", "-b", "w", "--base", "origin/main", "--owner", owner]);
        assert_eq!(r.code, 2, "{owner}: {}", r.err);
    }
    let r = fx.dev(&["worktree", "add", "w", "-b", "w", "origin/nope", "--owner", "a:b"]);
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(r.err.contains("origin/nope"), "{}", r.err);
    assert!(!path.try_exists().unwrap());
    assert!(!fx.git_ok(&fx.primary, &["rev-parse", "--verify", "-q", "refs/heads/w"]));
}

#[test]
fn add_refuses_an_existing_path_and_never_rebinds_it() {
    // R8: agent-B's `add` of a name that exists, while the owner map says agent-A, changes nothing.
    let fx = Fixture::new();
    let path = fx.add("w1");
    assert_eq!(fx.claim(&path, "agent-A").code, 0);
    let before = fx.owners();
    let r = fx.dev(&[
        "worktree",
        "add",
        "w1",
        "-b",
        "other",
        "--base",
        "origin/main",
        "--owner",
        "x:y",
        "--agent",
        "agent-B",
    ]);
    assert_eq!(r.code, 4, "{} {}", r.json, r.err);
    assert!(r.err.contains("already"), "{}", r.err);
    assert_eq!(fx.owners(), before);
    assert_eq!(fx.owner_of(&path).as_deref(), Some("agent-A"));
    assert!(!fx.git_ok(&fx.primary, &["rev-parse", "--verify", "-q", "refs/heads/other"]));
}

#[test]
fn add_refuses_an_existing_plain_folder_and_a_dangling_link() {
    let fx = Fixture::new();
    let folder = fx.path("folder");
    std::fs::create_dir_all(&folder).unwrap();
    let r = fx.dev(&["worktree", "add", "folder", "-b", "f", "--base", "origin/main", "--owner", "a:b"]);
    assert_eq!(r.code, 4, "{}", r.err);
    #[cfg(unix)]
    {
        let link = fx.path("link");
        std::os::unix::fs::symlink(fx.root.join("missing"), &link).unwrap();
        let r = fx.dev(&["worktree", "add", "link", "-b", "l", "--base", "origin/main", "--owner", "a:b"]);
        assert_eq!(r.code, 4, "{}", r.err);
    }
}

#[test]
fn add_refuses_a_path_the_owner_map_already_has_even_when_the_folder_is_gone() {
    let fx = Fixture::new();
    let path = fx.path("w1");
    let r = fx.dev(&[
        "worktree",
        "add",
        "w1",
        "-b",
        "w1",
        "--base",
        "origin/main",
        "--owner",
        "a:b",
        "--agent",
        "agent-A",
    ]);
    assert_eq!(r.code, 0, "{}", r.err);
    // Someone removed the worktree behind the tool's back: the entry stays.
    assert!(fx.git_ok(&fx.primary, &["worktree", "unlock", p(&path)]));
    assert!(fx.git_ok(&fx.primary, &["worktree", "remove", p(&path)]));
    let r = fx.dev(&[
        "worktree",
        "add",
        "w1",
        "-b",
        "w2",
        "--base",
        "origin/main",
        "--owner",
        "a:b",
        "--agent",
        "agent-B",
    ]);
    assert_eq!(r.code, 4, "{}", r.err);
    assert!(r.err.contains("owner map"), "{}", r.err);
    assert_eq!(fx.owner_of(&path).as_deref(), Some("agent-A"));
    // The coordinator frees the entry, then the path can be used again.
    assert_eq!(fx.dev(&["worktree", "reassign", p(&path)]).code, 0);
    let r = fx.dev(&[
        "worktree",
        "add",
        "w1",
        "-b",
        "w2",
        "--base",
        "origin/main",
        "--owner",
        "a:b",
        "--agent",
        "agent-B",
    ]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(fx.owner_of(&path).as_deref(), Some("agent-B"));
}

fn add_branch(fx: &Fixture, name: &str, branch: &str, extra: &[&str]) -> super::Run {
    let mut a = vec![
        "worktree",
        "add",
        name,
        "-b",
        branch,
        "--base",
        "origin/main",
        "--owner",
        "a:b",
        "--agent",
        "agent-A",
    ];
    a.extend_from_slice(extra);
    fx.dev(&a)
}

#[test]
fn add_attaches_to_an_existing_local_branch() {
    // Agents ask for a branch that already exists (a review fix round, a pushed branch): attach, never refuse.
    let fx = Fixture::new();
    fx.git(&fx.primary, &["branch", "taken", "origin/main"]);
    fx.git(&fx.primary, &["commit", "-q", "--allow-empty", "-m", "ahead"]);
    fx.git(&fx.primary, &["branch", "-f", "taken", "HEAD"]);
    fx.git(&fx.primary, &["reset", "-q", "--hard", "origin/main"]);
    let path = fx.path("w");
    let r = add_branch(&fx, "w", "taken", &[]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert_eq!(r.json["attached"], "local branch");
    assert_eq!(r.json["drift"]["ahead_of_base"], 1);
    assert_eq!(r.json["drift"]["behind_base"], 0);
    assert!(r.json["drift"]["remote"].is_null(), "no remote branch of that name");
    assert_eq!(fx.git(&path, &["rev-parse", "--abbrev-ref", "HEAD"]), "taken");
    assert_eq!(
        fx.git(&path, &["rev-parse", "HEAD"]),
        fx.git(&fx.primary, &["rev-parse", "taken"]),
        "the branch keeps its own commits; the base is not applied"
    );
    assert!(fx.lock_reason(&path).unwrap().contains("branch=taken"));
}

#[test]
fn add_attaches_to_a_branch_that_exists_only_on_the_remote() {
    let fx = Fixture::new();
    fx.git(&fx.primary, &["push", "-q", "origin", "origin/main:refs/heads/pushed"]);
    fx.git(&fx.primary, &["fetch", "-q", "origin"]);
    assert!(!fx.git_ok(&fx.primary, &["rev-parse", "--verify", "--quiet", "refs/heads/pushed"]));
    let path = fx.path("w");
    let r = add_branch(&fx, "w", "pushed", &[]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert_eq!(r.json["attached"], "remote branch origin/pushed");
    assert_eq!(fx.git(&path, &["rev-parse", "--abbrev-ref", "HEAD"]), "pushed");
    assert_eq!(fx.git(&path, &["rev-parse", "--abbrev-ref", "pushed@{upstream}"]), "origin/pushed");
}

/// Advances origin's main by one commit and fetches it, so `origin/main` is ahead of an older branch.
fn advance_main(fx: &Fixture) {
    fx.git(&fx.primary, &["commit", "-q", "--allow-empty", "-m", "second"]);
    fx.git(&fx.primary, &["push", "-q", "origin", "main"]);
    fx.git(&fx.primary, &["fetch", "-q", "origin"]);
}

#[test]
fn add_refuses_a_branch_that_is_already_merged_into_the_base_and_says_how_far_behind() {
    let fx = Fixture::new();
    fx.git(&fx.primary, &["branch", "old", "origin/main"]);
    advance_main(&fx);
    let path = fx.path("w");
    let r = add_branch(&fx, "w", "old", &[]);
    assert_eq!(r.code, 4, "{}", r.err);
    assert!(
        r.err.contains("already merged into origin/main") && r.err.contains("1 commit(s) behind"),
        "{}",
        r.err
    );
    assert!(r.err.contains("new branch name"), "{}", r.err);
    assert!(!path.try_exists().unwrap());
    assert_eq!(fx.owner_of(&path), None);
}

#[test]
fn add_refuses_a_local_branch_that_is_behind_its_remote_and_gives_the_fast_forward() {
    let fx = Fixture::new();
    fx.git(&fx.primary, &["branch", "work", "origin/main"]);
    fx.git(&fx.primary, &["commit", "-q", "--allow-empty", "-m", "remote only"]);
    fx.git(&fx.primary, &["push", "-q", "origin", "HEAD:refs/heads/work"]);
    fx.git(&fx.primary, &["reset", "-q", "--hard", "origin/main"]);
    fx.git(&fx.primary, &["fetch", "-q", "origin"]);
    let path = fx.path("w");
    let r = add_branch(&fx, "w", "work", &[]);
    assert_eq!(r.code, 4, "{}", r.err);
    assert!(r.err.contains("1 commit(s) behind origin/work"), "{}", r.err);
    assert!(r.err.contains("git branch -f work origin/work"), "{}", r.err);
    assert!(!path.try_exists().unwrap());
}

#[test]
fn add_reports_how_far_an_attached_branch_is_from_its_remote() {
    let fx = Fixture::new();
    fx.git(&fx.primary, &["push", "-q", "origin", "origin/main:refs/heads/mine"]);
    fx.git(&fx.primary, &["fetch", "-q", "origin"]);
    fx.git(&fx.primary, &["branch", "mine", "origin/mine"]);
    fx.git(&fx.primary, &["commit", "-q", "--allow-empty", "-m", "local only"]);
    fx.git(&fx.primary, &["branch", "-f", "mine", "HEAD"]);
    fx.git(&fx.primary, &["reset", "-q", "--hard", "origin/main"]);
    let r = add_branch(&fx, "w", "mine", &[]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert_eq!(r.json["drift"]["remote"]["ref"], "origin/mine");
    assert_eq!(r.json["drift"]["remote"]["ahead"], 1);
    assert_eq!(r.json["drift"]["remote"]["behind"], 0);
    let text = fx
        .cmd_text(
            &fx.primary,
            &["worktree", "add", "w2", "-b", "mine", "--base", "origin/main", "--owner", "a:b"],
        )
        .output()
        .unwrap();
    // `mine` is now checked out in `w`, so git refuses: the text form is checked on a second branch below.
    assert!(!text.status.success());
    fx.git(&fx.primary, &["branch", "mine2", "mine"]);
    let t = fx
        .cmd_text(
            &fx.primary,
            &["worktree", "add", "w3", "-b", "mine2", "--base", "origin/main", "--owner", "a:b"],
        )
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&t.stdout);
    assert!(out.contains("The branch is 1 ahead of and 0 behind origin/main"), "{out}");
}

#[test]
fn add_for_a_new_branch_says_it_is_new() {
    let fx = Fixture::new();
    let r = add_branch(&fx, "w", "fresh", &[]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert!(r.json["attached"].is_null());
}

#[test]
fn add_refuses_a_branch_another_worktree_has_checked_out_and_leaves_no_entry() {
    let fx = Fixture::new();
    assert_eq!(add_branch(&fx, "one", "shared", &[]).code, 0);
    let path = fx.path("two");
    let r = add_branch(&fx, "two", "shared", &[]);
    assert_ne!(r.code, 0);
    assert!(r.err.contains("shared"), "{}", r.err);
    assert!(!path.try_exists().unwrap());
    assert_eq!(fx.owner_of(&path), None);
}

#[test]
fn add_without_a_profile_is_a_full_checkout_and_the_gates_profile_is_the_same() {
    // Agents made sparse worktrees and then hand-added folders for conformance, affected.mjs and `gates check`: a branch
    // worktree is the gates profile, a full checkout (measured: about 1 s and 350 MB more than a cone), unless it is a review copy.
    let fx = Fixture::new();
    std::fs::create_dir_all(fx.primary.join("other")).unwrap();
    std::fs::write(fx.primary.join("other/b.txt"), "b").unwrap();
    fx.git(&fx.primary, &["add", "."]);
    fx.git(&fx.primary, &["commit", "-q", "-m", "dirs"]);
    fx.git(&fx.primary, &["push", "-q", "origin", "main"]);
    fx.git(&fx.primary, &["fetch", "-q", "origin"]);
    for (name, extra) in [("plain", &[][..]), ("gates", &["--profile", "gates"][..])] {
        let r = add_branch(&fx, name, name, extra);
        assert_eq!(r.code, 0, "{} {}", r.json, r.err);
        assert!(fx.path(name).join("other/b.txt").try_exists().unwrap());
        assert!(!fx.git_ok(&fx.path(name), &["config", "--get", "core.sparseCheckout"]));
    }
}

#[test]
fn add_refuses_sparse_for_a_branch_worktree_and_says_what_to_use() {
    let fx = Fixture::new();
    let path = fx.path("sp");
    let r = add_branch(&fx, "sp", "sp", &["--sparse", "keep"]);
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(r.err.contains("--detach") && r.err.contains("full checkout"), "{}", r.err);
    assert!(!path.try_exists().unwrap());
    assert_eq!(fx.owner_of(&path), None);
    assert_eq!(add_branch(&fx, "sp2", "sp2", &["--profile", "gates", "--sparse", "keep"]).code, 2);
}

#[test]
fn add_with_sparse_makes_a_cone_review_copy_without_changing_the_primary() {
    let fx = Fixture::new();
    std::fs::create_dir_all(fx.primary.join("keep")).unwrap();
    std::fs::create_dir_all(fx.primary.join("other")).unwrap();
    std::fs::write(fx.primary.join("keep/a.txt"), "a").unwrap();
    std::fs::write(fx.primary.join("other/b.txt"), "b").unwrap();
    fx.git(&fx.primary, &["add", "."]);
    fx.git(&fx.primary, &["commit", "-q", "-m", "dirs"]);
    fx.git(&fx.primary, &["push", "-q", "origin", "main"]);
    fx.git(&fx.primary, &["fetch", "-q", "origin"]);
    let path = fx.path("sp");
    let r = fx.dev(&[
        "worktree",
        "add",
        "sp",
        "--detach",
        "--base",
        "origin/main",
        "--owner",
        "a:b",
        "--sparse",
        "keep",
    ]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert!(path.join("keep/a.txt").try_exists().unwrap());
    assert!(!path.join("other/b.txt").try_exists().unwrap());
    assert!(fx.primary.join("other/b.txt").try_exists().unwrap());
    assert!(fx.lock_reason(&path).is_some());
    // The primary stays a full checkout, which the probe also checks.
    assert!(
        !fx.git_ok(&fx.primary, &["config", "--get", "core.sparseCheckout"]),
        "sparse is set only in the worktree"
    );
}

#[test]
fn claim_and_drop_name_the_next_step_when_git_lost_the_worktree_but_its_folder_is_there() {
    // An `add` whose checkout timed out, or a prune, leaves a folder with a `.git` file that git no longer lists.
    let fx = Fixture::new();
    let path = fx.add("w1");
    std::fs::remove_dir_all(fx.primary.join(".git/worktrees/w1")).unwrap();
    assert!(paddock_testkit::path::is_file(path.join(".git")));
    for r in [
        fx.claim(&path, "agent-A"),
        fx.dev(&["worktree", "drop", p(&path), "--agent", "agent-A"]),
    ] {
        assert_eq!(r.code, 4, "{}", r.err);
        assert!(
            r.err.contains("git no longer lists it") && r.err.contains("./dev worktree add"),
            "{}",
            r.err
        );
    }
    // A plain folder keeps the short message.
    let plain = fx.path("plain");
    std::fs::create_dir_all(&plain).unwrap();
    assert!(!fx.claim(&plain, "agent-A").err.contains("no longer lists"));
}

#[test]
fn claim_binds_the_agent_and_is_idempotent_for_it() {
    let fx = Fixture::new();
    let path = fx.add("w1");
    let r = fx.claim(&path, "agent-A");
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert_eq!(r.json["already"], false);
    assert_eq!(fx.owner_of(&path).as_deref(), Some("agent-A"));
    let again = fx.claim(&path, "agent-A");
    assert_eq!(again.code, 0);
    assert_eq!(again.json["already"], true);
}

#[test]
fn claim_refuses_another_agents_worktree_until_the_coordinator_reassigns() {
    let fx = Fixture::new();
    let path = fx.add("w1");
    assert_eq!(fx.claim(&path, "agent-A").code, 0);
    let r = fx.claim(&path, "agent-B");
    assert_eq!(r.code, 4, "{}", r.err);
    assert!(r.err.contains("claimed by agent-A") && r.err.contains("reassign"), "{}", r.err);
    assert_eq!(fx.owner_of(&path).as_deref(), Some("agent-A"));
    assert_eq!(fx.dev(&["worktree", "reassign", p(&path)]).code, 0);
    assert_eq!(fx.claim(&path, "agent-B").code, 0);
    assert_eq!(fx.owner_of(&path).as_deref(), Some("agent-B"));
}

#[test]
fn claim_refuses_unknown_unlocked_and_primary_targets() {
    let fx = Fixture::new();
    let unknown = fx.path("nowhere");
    let r = fx.claim(&unknown, "agent-A");
    assert_eq!(r.code, 4, "{}", r.err);
    let plain = fx.path("plain");
    std::fs::create_dir_all(&plain).unwrap();
    assert_eq!(fx.claim(&plain, "agent-A").code, 4);
    let unlocked = fx.add("u");
    assert!(fx.git_ok(&fx.primary, &["worktree", "unlock", p(&unlocked)]));
    let r = fx.claim(&unlocked, "agent-A");
    assert_eq!(r.code, 4, "{}", r.err);
    assert!(r.err.contains("not locked"), "{}", r.err);
    assert_eq!(fx.claim(&fx.primary, "agent-A").code, 4);
    assert_eq!(
        fx.owners()["owners"].as_object().map_or(0, |m| m.len()),
        0,
        "a refused claim records no owner"
    );
}

#[test]
fn claim_takes_the_agent_from_the_environment_and_needs_one() {
    let fx = Fixture::new();
    let path = fx.add("w1");
    let none = fx.dev(&["worktree", "claim", p(&path)]);
    assert_eq!(none.code, 2, "{}", none.err);
    let out = fx
        .cmd(&fx.primary, &["worktree", "claim", p(&path)])
        .env("PADDOCK_AGENT_ID", "agent-E")
        .env("PADDOCK_AGENT_TYPE", "implementer")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(fx.owner_of(&path).as_deref(), Some("agent-E"));
    let bad = fx.dev(&["worktree", "claim", p(&path), "--agent", "a b"]);
    assert_eq!(bad.code, 2, "{}", bad.err);
}

#[test]
fn reassign_is_for_the_coordinator_and_keeps_the_lock() {
    let fx = Fixture::new();
    let path = fx.add("w1");
    assert_eq!(fx.claim(&path, "agent-A").code, 0);
    let by_agent = fx.dev(&["worktree", "reassign", p(&path), "--agent", "agent-B"]);
    assert_eq!(by_agent.code, 4, "{}", by_agent.err);
    assert!(by_agent.err.contains("coordinator"), "{}", by_agent.err);
    assert_eq!(fx.owner_of(&path).as_deref(), Some("agent-A"));
    let r = fx.dev(&["worktree", "reassign", p(&path)]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert_eq!(r.json["previous"], "agent-A");
    assert_eq!(r.json["locked"], true);
    assert_eq!(fx.owner_of(&path), None);
    assert!(fx.lock_reason(&path).is_some(), "the lock stays");
    let unknown = fx.dev(&["worktree", "reassign", p(&fx.path("nowhere"))]);
    assert_eq!(unknown.code, 4, "{}", unknown.err);
}

#[test]
fn release_unlocks_for_the_owner_or_the_coordinator_only() {
    let fx = Fixture::new();
    let path = fx.add("w1");
    assert_eq!(fx.claim(&path, "agent-A").code, 0);
    let other = fx.dev(&["worktree", "release", p(&path), "--agent", "agent-B"]);
    assert_eq!(other.code, 4, "{}", other.err);
    assert!(fx.lock_reason(&path).is_some());
    let owner = fx.dev(&["worktree", "release", p(&path), "--agent", "agent-A"]);
    assert_eq!(owner.code, 0, "{} {}", owner.json, owner.err);
    assert_eq!(fx.lock_reason(&path), None);
    assert_eq!(fx.owner_of(&path), None);
    assert!(path.try_exists().unwrap(), "release never removes the folder");
    let again = fx.dev(&["worktree", "release", p(&path), "--agent", "agent-A"]);
    assert_eq!(again.code, 4, "an unlocked worktree cannot be released: {}", again.err);
    // The coordinator can release another's, and an unclaimed one is the coordinator's alone.
    let w2 = fx.add("w2");
    let unclaimed = fx.dev(&["worktree", "release", p(&w2), "--agent", "agent-B"]);
    assert_eq!(unclaimed.code, 4, "{}", unclaimed.err);
    assert_eq!(fx.dev(&["worktree", "release", p(&w2)]).code, 0);
    assert_eq!(fx.lock_reason(&w2), None);
}

fn add_copy(fx: &Fixture, name: &str, agent: &str) -> std::path::PathBuf {
    let path = fx.path(name);
    let r = fx.dev(&[
        "worktree",
        "add",
        name,
        "--base",
        "origin/main",
        "--detach",
        "--owner",
        "reviewer:t",
        "--agent",
        agent,
        "--agent-type",
        "reviewer",
    ]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    path
}

#[test]
fn drop_removes_the_owners_clean_review_copy_with_its_lock_and_entry() {
    let fx = Fixture::new();
    let path = add_copy(&fx, "copy", "agent-R");
    let r = fx.dev(&["worktree", "drop", p(&path), "--agent", "agent-R"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert!(!path.try_exists().unwrap());
    assert!(!fx.porcelain().contains(p(&path)));
    assert_eq!(fx.owner_of(&path), None);
}

#[test]
fn drop_removes_the_build_folders_recorded_for_that_worktree_and_no_others() {
    use paddock_dev::disk::record::{self, Kind, Record};
    let fx = Fixture::new();
    let path = add_copy(&fx, "copy", "agent-R");
    let other = add_copy(&fx, "other", "agent-R");
    // The dev-targets folder is the parent of the worktree root: the fixture's own folder.
    let record_for = |rel: &str, wt: Option<&Path>| {
        let dir = fx.root.join(rel);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("artifact"), vec![1u8; 8192]).unwrap();
        if let Some(wt) = wt {
            let mut r = Record::new(Kind::Build, "dev:gen-check");
            r.link = wt.display().to_string();
            record::write(&dir, &r).unwrap();
        }
        dir
    };
    let mine = record_for("gen-check/copy-aaaa", Some(&path));
    let mine_top = record_for("copy-crates-target", Some(&path));
    let theirs = record_for("gen-check/other-bbbb", Some(&other));
    let unrecorded = record_for("copy-unrecorded", None);
    let r = fx.dev(&["worktree", "drop", p(&path), "--agent", "agent-R"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert!(!path.try_exists().unwrap());
    assert!(
        !mine.try_exists().unwrap() && !mine_top.try_exists().unwrap(),
        "the dropped worktree's own folders go: {}",
        r.json
    );
    assert!(theirs.try_exists().unwrap(), "another worktree's folder stays");
    assert!(unrecorded.try_exists().unwrap(), "a folder with no owner record is never touched");
    assert_eq!(r.json["evicted"]["removed"].as_array().unwrap().len(), 2, "{}", r.json);
    assert!(r.json["evicted"]["bytes"].as_u64().unwrap() >= 2 * 8192, "{}", r.json);
}

#[test]
fn drop_refuses_what_it_does_not_own() {
    let fx = Fixture::new();
    let mine = add_copy(&fx, "copy", "agent-R");
    let other = fx.dev(&["worktree", "drop", p(&mine), "--agent", "agent-S"]);
    assert_eq!(other.code, 4, "{}", other.err);
    let coordinator = fx.dev(&["worktree", "drop", p(&mine)]);
    assert_eq!(
        coordinator.code, 4,
        "another agent's worktree is not the coordinator's to drop: {}",
        coordinator.err
    );
    let unclaimed = fx.add("w1");
    let r = fx.dev(&["worktree", "drop", p(&unclaimed), "--agent", "agent-R"]);
    assert_eq!(r.code, 4, "{}", r.err);
    assert!(unclaimed.try_exists().unwrap() && mine.try_exists().unwrap());
    assert_eq!(fx.dev(&["worktree", "drop", p(&fx.primary), "--agent", "agent-R"]).code, 4);
    assert!(fx.primary.join("README.md").try_exists().unwrap());
}

/// A branch worktree that is pushed and clean, claimed by `agent`.
fn pushed_branch(fx: &Fixture, name: &str, agent: &str) -> std::path::PathBuf {
    let path = fx.path(name);
    let r = fx.dev(&[
        "worktree",
        "add",
        name,
        "-b",
        name,
        "--base",
        "origin/main",
        "--owner",
        "a:b",
        "--agent",
        agent,
    ]);
    assert_eq!(r.code, 0, "{}", r.err);
    fx.commit_in(&path, "f.txt");
    fx.git(&path, &["push", "-q", "origin", name]);
    path
}

#[test]
fn release_then_drop_works_for_the_owner_and_for_the_coordinator() {
    let fx = Fixture::new();
    let mine = pushed_branch(&fx, "w1", "agent-A");
    assert_eq!(fx.dev(&["worktree", "release", p(&mine), "--agent", "agent-A"]).code, 0);
    let r = fx.dev(&["worktree", "drop", p(&mine), "--agent", "agent-A"]);
    assert_eq!(r.code, 0, "agents run release and then drop: {} {}", r.json, r.err);
    assert!(!mine.try_exists().unwrap() && fx.owner_of(&mine).is_none());
    let theirs = pushed_branch(&fx, "w2", "agent-B");
    assert_eq!(fx.dev(&["worktree", "release", p(&theirs), "--agent", "agent-B"]).code, 0);
    let r = fx.dev(&["worktree", "drop", p(&theirs)]);
    assert_eq!(
        r.code, 0,
        "the coordinator drops a free worktree without an agent id: {} {}",
        r.json, r.err
    );
    assert!(!theirs.try_exists().unwrap() && fx.owner_of(&theirs).is_none());
}

#[test]
fn drop_of_a_free_worktree_still_refuses_unpushed_and_uncommitted_work() {
    let fx = Fixture::new();
    let path = fx.path("w1");
    let r = fx.dev(&[
        "worktree",
        "add",
        "w1",
        "-b",
        "w1",
        "--base",
        "origin/main",
        "--owner",
        "a:b",
        "--agent",
        "agent-A",
    ]);
    assert_eq!(r.code, 0, "{}", r.err);
    fx.commit_in(&path, "f.txt");
    assert_eq!(fx.dev(&["worktree", "release", p(&path), "--agent", "agent-A"]).code, 0);
    let unpushed = fx.dev(&["worktree", "drop", p(&path)]);
    assert_eq!(unpushed.code, 4, "{}", unpushed.err);
    assert!(unpushed.err.contains("no remote"), "{}", unpushed.err);
    fx.git(&path, &["push", "-q", "origin", "w1"]);
    std::fs::write(path.join("new.txt"), "x").unwrap();
    let dirty = fx.dev(&["worktree", "drop", p(&path), "--agent", "agent-A"]);
    assert_eq!(dirty.code, 4, "{}", dirty.err);
    assert!(path.join("new.txt").try_exists().unwrap());
}

#[cfg(unix)]
#[test]
fn drop_of_a_free_worktree_refuses_while_a_process_works_in_it() {
    let fx = Fixture::new();
    let path = pushed_branch(&fx, "w1", "agent-A");
    assert_eq!(fx.dev(&["worktree", "release", p(&path), "--agent", "agent-A"]).code, 0);
    // An agent's shell, a build or an editor: any process whose current folder is at or below the worktree.
    let mut sleeper = paddock_proc::command("sleep");
    sleeper.arg("60").current_dir(&path);
    let mut child = sleeper.spawn().unwrap();
    let refused = fx.dev(&["worktree", "drop", p(&path)]);
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(refused.code, 4, "pushed and clean is not unused: {} {}", refused.json, refused.err);
    assert!(refused.err.contains("current folder"), "{}", refused.err);
    assert!(path.try_exists().unwrap());
    assert_eq!(fx.dev(&["worktree", "drop", p(&path)]).code, 0, "dropped once nothing runs in it");
}

#[test]
fn drop_refuses_a_locked_unowned_worktree_even_for_the_coordinator() {
    let fx = Fixture::new();
    let locked = fx.add("w1");
    let r = fx.dev(&["worktree", "drop", p(&locked)]);
    assert_eq!(r.code, 4, "{}", r.err);
    assert!(locked.try_exists().unwrap() && fx.lock_reason(&locked).is_some());
}

#[test]
fn drop_refuses_uncommitted_changes_and_untracked_files() {
    let fx = Fixture::new();
    let path = add_copy(&fx, "copy", "agent-R");
    std::fs::write(path.join("README.md"), "changed\n").unwrap();
    let r = fx.dev(&["worktree", "drop", p(&path), "--agent", "agent-R"]);
    assert_eq!(r.code, 4, "{}", r.err);
    assert!(r.err.contains("uncommitted"), "{}", r.err);
    assert!(path.join("README.md").try_exists().unwrap());
    fx.git(&path, &["checkout", "--", "README.md"]);
    std::fs::write(path.join("new.txt"), "x").unwrap();
    assert_eq!(fx.dev(&["worktree", "drop", p(&path), "--agent", "agent-R"]).code, 4);
    assert!(fx.lock_reason(&path).is_some(), "a refused drop keeps the lock");
    assert_eq!(fx.owner_of(&path).as_deref(), Some("agent-R"));
}

#[test]
fn drop_refuses_staged_modified_and_untracked_work_and_counts_each_kind() {
    // A commit that failed (a hook, a bad message) leaves staged files; a removal chained after it must not take them along.
    let fx = Fixture::new();
    let path = add_copy(&fx, "copy", "agent-R");
    std::fs::write(path.join("staged.txt"), "s").unwrap();
    fx.git(&path, &["add", "staged.txt"]);
    let r = fx.dev(&["worktree", "drop", p(&path), "--agent", "agent-R"]);
    assert_eq!(r.code, 4, "{}", r.err);
    assert!(r.err.contains("1 staged") && !r.err.contains("untracked,"), "{}", r.err);
    std::fs::write(path.join("README.md"), "changed\n").unwrap();
    std::fs::write(path.join("new.txt"), "x").unwrap();
    let r = fx.dev(&["worktree", "drop", p(&path), "--agent", "agent-R"]);
    assert_eq!(r.code, 4, "{}", r.err);
    assert!(r.err.contains("1 staged, 1 modified, 1 untracked"), "{}", r.err);
    for f in ["staged.txt", "README.md", "new.txt"] {
        assert!(path.join(f).try_exists().unwrap(), "{f} survives");
    }
    assert!(fx.lock_reason(&path).is_some() && fx.owner_of(&path).as_deref() == Some("agent-R"));
}

#[test]
fn drop_refuses_commits_that_are_on_no_remote_and_allows_them_once_pushed() {
    let fx = Fixture::new();
    let path = fx.path("w1");
    let r = fx.dev(&[
        "worktree",
        "add",
        "w1",
        "-b",
        "w1",
        "--base",
        "origin/main",
        "--owner",
        "a:b",
        "--agent",
        "agent-A",
    ]);
    assert_eq!(r.code, 0, "{}", r.err);
    fx.commit_in(&path, "f.txt");
    let refused = fx.dev(&["worktree", "drop", p(&path), "--agent", "agent-A"]);
    assert_eq!(refused.code, 4, "{}", refused.err);
    assert!(refused.err.contains("no remote"), "{}", refused.err);
    assert!(path.try_exists().unwrap());
    fx.git(&path, &["push", "-q", "origin", "w1"]);
    let ok = fx.dev(&["worktree", "drop", p(&path), "--agent", "agent-A"]);
    assert_eq!(ok.code, 0, "{} {}", ok.json, ok.err);
    assert!(!path.try_exists().unwrap());
    assert!(
        fx.git_ok(&fx.primary, &["rev-parse", "--verify", "-q", "refs/heads/w1"]),
        "drop keeps the branch"
    );
}

/// A worktree `w1` of agent A with one commit no remote has, and a bundle at `root/<name>.bundle` of the given refs made in it.
fn local_only_worktree(fx: &Fixture) -> std::path::PathBuf {
    let path = fx.path("w1");
    let r = fx.dev(&[
        "worktree",
        "add",
        "w1",
        "-b",
        "w1",
        "--base",
        "origin/main",
        "--owner",
        "a:b",
        "--agent",
        "agent-A",
    ]);
    assert_eq!(r.code, 0, "{}", r.err);
    fx.commit_in(&path, "f.txt");
    path
}

fn bundle_of(fx: &Fixture, from: &std::path::Path, name: &str, refs: &[&str]) -> std::path::PathBuf {
    let file = fx.root.join(format!("{name}.bundle"));
    let mut args = vec!["bundle", "create", "-q", p(&file)];
    args.extend_from_slice(refs);
    fx.git(from, &args);
    file
}

#[test]
fn drop_with_kept_in_accepts_commits_that_only_a_bundle_holds() {
    let fx = Fixture::new();
    let path = local_only_worktree(&fx);
    let bundle = bundle_of(&fx, &path, "holds", &["w1"]);
    let tip = fx.git(&path, &["rev-parse", "HEAD"]);
    let plain = fx.dev(&["worktree", "drop", p(&path), "--agent", "agent-A"]);
    assert_eq!(plain.code, 4, "without a bundle the commit still refuses: {}", plain.err);
    let plan = fx.dev(&[
        "worktree",
        "drop",
        p(&path),
        "--agent",
        "agent-A",
        "--kept-in",
        p(&bundle),
        "--dry-run",
    ]);
    assert_eq!(plan.code, 0, "{} {}", plan.json, plan.err);
    assert!(path.try_exists().unwrap(), "a dry run removes nothing");
    assert_eq!(plan.json["removed"], false, "{}", plan.json);
    let ok = fx.dev(&["worktree", "drop", p(&path), "--agent", "agent-A", "--kept-in", p(&bundle)]);
    assert_eq!(ok.code, 0, "{} {}", ok.json, ok.err);
    assert!(!path.try_exists().unwrap());
    assert_eq!(ok.json["kept_in"]["commits"], 1, "{}", ok.json);
    assert!(
        ok.json["kept_in"]["covered"][0].as_str().unwrap().starts_with(&tip[..12]),
        "{}",
        ok.json
    );
    assert!(
        ok.json["kept_in"]["bundle"].as_str().unwrap().ends_with("holds.bundle"),
        "{}",
        ok.json
    );
    assert!(
        fx.git_ok(&fx.primary, &["rev-parse", "--verify", "-q", "refs/heads/w1"]),
        "drop keeps the branch"
    );
    assert!(
        fx.git(&fx.primary, &["for-each-ref", "refs/kept"]).is_empty(),
        "the check leaves no ref in the repository"
    );
}

#[test]
fn drop_with_kept_in_still_refuses_a_bundle_that_lacks_the_commit() {
    let fx = Fixture::new();
    let path = local_only_worktree(&fx);
    let bundle = bundle_of(&fx, &path, "lacks", &["main"]);
    let r = fx.dev(&["worktree", "drop", p(&path), "--agent", "agent-A", "--kept-in", p(&bundle)]);
    assert_eq!(r.code, 4, "{} {}", r.json, r.err);
    assert!(r.err.contains("bundle"), "{}", r.err);
    assert!(path.try_exists().unwrap());
}

#[test]
fn drop_with_kept_in_refuses_a_bundle_that_is_not_one_and_a_path_that_is_not_a_file() {
    let fx = Fixture::new();
    let path = local_only_worktree(&fx);
    let junk = fx.root.join("junk.bundle");
    std::fs::write(&junk, "not a bundle\n").unwrap();
    let missing = fx.root.join("missing.bundle");
    for (what, b) in [("junk", &junk), ("missing", &missing), ("a folder", &fx.root)] {
        let r = fx.dev(&["worktree", "drop", p(&path), "--agent", "agent-A", "--kept-in", p(b)]);
        assert_eq!(r.code, 4, "{what}: {} {}", r.json, r.err);
        assert!(path.try_exists().unwrap(), "{what}");
    }
}

#[test]
fn drop_with_kept_in_takes_a_thin_bundle_only_when_a_remote_holds_its_prerequisites() {
    let fx = Fixture::new();
    let path = local_only_worktree(&fx);
    // One commit past main: the thin bundle leaves out main's commit, which origin holds.
    let thin = bundle_of(&fx, &path, "thin", &["w1", "^origin/main"]);
    let ok = fx.dev(&[
        "worktree",
        "drop",
        p(&path),
        "--agent",
        "agent-A",
        "--kept-in",
        p(&thin),
        "--dry-run",
    ]);
    assert_eq!(ok.code, 0, "{} {}", ok.json, ok.err);
    // A second local commit: a bundle of only that one leans on the first, which no remote has.
    fx.commit_in(&path, "g.txt");
    let leaning = bundle_of(&fx, &path, "leaning", &["w1", "^w1~1"]);
    let r = fx.dev(&["worktree", "drop", p(&path), "--agent", "agent-A", "--kept-in", p(&leaning)]);
    assert_eq!(r.code, 4, "{} {}", r.json, r.err);
    assert!(r.err.contains("prerequisite"), "{}", r.err);
    assert!(path.try_exists().unwrap());
    // The thin bundle that holds both local commits works for the longer branch.
    let both = bundle_of(&fx, &path, "both", &["w1", "^origin/main"]);
    let done = fx.dev(&["worktree", "drop", p(&path), "--agent", "agent-A", "--kept-in", p(&both)]);
    assert_eq!(done.code, 0, "{} {}", done.json, done.err);
    assert_eq!(done.json["kept_in"]["commits"], 2, "{}", done.json);
}

#[test]
fn drop_with_kept_in_keeps_every_other_refusal() {
    let fx = Fixture::new();
    let path = local_only_worktree(&fx);
    let bundle = bundle_of(&fx, &path, "holds", &["w1"]);
    std::fs::write(path.join("dirty.txt"), "d\n").unwrap();
    let r = fx.dev(&["worktree", "drop", p(&path), "--agent", "agent-A", "--kept-in", p(&bundle)]);
    assert_eq!(r.code, 4, "{} {}", r.json, r.err);
    assert!(r.err.contains("uncommitted"), "{}", r.err);
    assert!(path.try_exists().unwrap());
    // A commit made after the bundle was written is not in it.
    std::fs::remove_file(path.join("dirty.txt")).unwrap();
    fx.commit_in(&path, "later.txt");
    let late = fx.dev(&["worktree", "drop", p(&path), "--agent", "agent-A", "--kept-in", p(&bundle)]);
    assert_eq!(late.code, 4, "{} {}", late.json, late.err);
    assert!(path.try_exists().unwrap());
}

#[test]
fn a_corrupt_owner_map_stops_claims_and_is_not_overwritten() {
    let fx = Fixture::new();
    let path = fx.add("w1");
    let file = fx.primary.join(".git/paddock-worktree-owners.json");
    std::fs::write(&file, "{ not json").unwrap();
    let r = fx.claim(&path, "agent-A");
    assert_eq!(r.code, 1, "{}", r.err);
    assert!(r.err.contains("owner map"), "{}", r.err);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ not json");
}

#[test]
fn the_tool_finds_the_repository_from_inside_a_worktree() {
    let fx = Fixture::new();
    let a = fx.add("w1");
    let b = fx.add("w2");
    let r = fx.dev_in(&a, &["worktree", "claim", p(&b), "--agent", "agent-A"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert_eq!(fx.owner_of(&b).as_deref(), Some("agent-A"));
}

#[test]
fn the_owner_map_file_is_versioned_and_lives_in_the_common_dir_under_the_adrs_names() {
    let fx = Fixture::new();
    let path = fx.add("w1");
    assert_eq!(fx.claim(&path, "agent-A").code, 0);
    let m = fx.owners();
    assert_eq!(m["version"], 1);
    assert!(m["owners"][p(&path)]["claimed"].as_str().unwrap().ends_with('Z'));
    assert!(m["pending"].as_object().unwrap().is_empty(), "no reservation is left behind");
    assert!(fx.primary.join(".git/paddock-worktree-owners.lock").try_exists().unwrap());
    assert!(
        !fx.primary.join(".git/paddock-worktree-owners.lock.holder").try_exists().unwrap(),
        "the holder file is removed when the command ends"
    );
    assert!(
        std::fs::read_dir(fx.primary.join(".git"))
            .unwrap()
            .all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".tmp"))
    );
}

#[test]
fn a_claim_does_not_wait_behind_an_add_inside_git() {
    // P1-1: `add` holds the owner map's lock only to reserve and to confirm, never across git. A fake `git` held inside
    // `worktree add` (the seam: a script first on the PATH) until the test releases it must not hold up a claim of another
    // worktree: the claim ends while the add is still held. Judged by that order, not by how long the claim took (decision
    // 711; it was a 1 s bound against a 3 s sleep, FLAKY on run 10889). Were the lock held across git, the claim would wait for
    // the release, and the hang guard ends the wait.
    let fx = Fixture::new();
    let other = fx.add("other");
    let held = fx.fake_held_add("slow");
    let mut slow = fx
        .cmd(
            &fx.primary,
            &[
                "worktree",
                "add",
                "slow",
                "--base",
                "origin/main",
                "--owner",
                "a:b",
                "--agent",
                "agent-S",
            ],
        )
        .path_first(&held.path_env)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // Wait for the add to be inside its held git call (the reservation is in place).
    fx.wait_inside_add(&held);
    let (got, add_still_inside) = std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel();
        let (fx, other) = (&fx, &other);
        s.spawn(move || {
            let _ = tx.send(fx.claim(other, "agent-A"));
        });
        let got = rx.recv_timeout(paddock_testkit::HANG_GUARD);
        // Order, not time: the claim has ended (or the guard gave up) while the add is still held.
        let add_still_inside = slow.try_wait().unwrap().is_none();
        if got.is_err() {
            // Let the add go on, so that the claim thread ends and the scope can join it.
            held.release();
        }
        (got, add_still_inside)
    });
    let r = got.expect("a claim of another worktree waited behind an add held inside git");
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert!(add_still_inside, "the held add ended before the claim did: it failed early");
    // A second add of the same path meanwhile is refused by the reservation.
    let dup = fx.dev(&[
        "worktree",
        "add",
        "slow",
        "--base",
        "origin/main",
        "--owner",
        "a:b",
        "--agent",
        "agent-T",
    ]);
    assert_eq!(dup.code, 4, "{}", dup.err);
    assert!(dup.err.contains("being made"), "{}", dup.err);
    held.release();
    let out = slow.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(fx.owner_of(&fx.path("slow")).as_deref(), Some("agent-S"));
    assert!(fx.owners()["pending"].as_object().unwrap().is_empty());
}

#[test]
fn a_second_add_of_a_reserved_path_is_refused_while_git_lists_a_half_made_worktree() {
    // The CI failure (run 9539, macOS): while the first add is inside `git worktree add`, git has made `.git/worktrees/<name>`
    // but not yet its `commondir`, and `git worktree list` (the nesting check) fails on it with exit 1. The same path is already
    // reserved, so the second add must say "being made" (exit 4) before it lists anything. Git's own docs say nothing of
    // concurrent adds (git-worktree(1)); the half-made admin folder is made by `add_worktree` in builtin/worktree.c.
    let fx = Fixture::new();
    let held = fx.fake_held_add("half");
    let slow = fx
        .cmd(
            &fx.primary,
            &[
                "worktree",
                "add",
                "half",
                "--base",
                "origin/main",
                "--owner",
                "a:b",
                "--agent",
                "agent-S",
            ],
        )
        .path_first(&held.path_env)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    fx.wait_inside_add(&held);
    let admin = fx.primary.join(".git/worktrees/half-made");
    std::fs::create_dir_all(&admin).unwrap();
    std::fs::write(admin.join("gitdir"), format!("{}\n", fx.path("half-made").join(".git").display())).unwrap();
    // A folder where git expects the `commondir` file makes the read fail the same way (fatal, exit 1) without a timing window.
    std::fs::create_dir_all(admin.join("commondir")).unwrap();
    let dup = fx.dev(&[
        "worktree",
        "add",
        "half",
        "--base",
        "origin/main",
        "--owner",
        "a:b",
        "--agent",
        "agent-T",
    ]);
    std::fs::remove_dir_all(&admin).unwrap();
    assert_eq!(dup.code, 4, "{} {}", dup.json, dup.err);
    assert!(dup.err.contains("being made"), "{}", dup.err);
    held.release();
    assert!(slow.wait_with_output().unwrap().status.success());
}

#[test]
fn a_failed_add_removes_its_reservation() {
    let fx = Fixture::new();
    assert_eq!(add_branch(&fx, "other", "taken", &[]).code, 0);
    let r = fx.dev(&["worktree", "add", "w", "-b", "taken", "--base", "origin/main", "--owner", "a:b"]);
    assert_ne!(r.code, 0);
    assert!(fx.owners()["pending"].as_object().unwrap().is_empty(), "{}", fx.owners());
    // The same name works at once afterwards.
    let again = fx.dev(&["worktree", "add", "w", "--base", "origin/main", "--owner", "a:b"]);
    assert_eq!(again.code, 0, "{}", again.err);
}

#[test]
fn add_places_the_worktree_under_the_root_and_the_root_comes_from_arg_then_config_then_env() {
    let fx = Fixture::new();
    let (a, b) = (fx.root.join("rootA"), fx.root.join("rootB"));
    // env only (the fixture sets PADDOCK_WORKTREE_ROOT): the first add lands there.
    let r = fx.dev(&["worktree", "add", "e", "--base", "origin/main", "--owner", "a:b"]);
    assert_eq!(r.json["path"], p(&fx.path("e")), "{}", r.err);
    // git config beats env.
    fx.git(&fx.primary, &["config", "paddock.worktreeRoot", p(&b)]);
    let r = fx.dev(&["worktree", "add", "g", "--base", "origin/main", "--owner", "a:b"]);
    assert_eq!(r.json["path"], p(&b.join("g")), "{}", r.err);
    // --root beats both.
    let r = fx.dev(&["worktree", "add", "x", "--base", "origin/main", "--owner", "a:b", "--root", p(&a)]);
    assert_eq!(r.json["path"], p(&a.join("x")), "{}", r.err);
}

#[test]
fn add_without_any_root_fails_with_the_fix() {
    let fx = Fixture::new();
    let out = fx
        .cmd(&fx.primary, &["worktree", "add", "w", "--base", "origin/main", "--owner", "a:b"])
        .env_remove("PADDOCK_WORKTREE_ROOT")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    for fix in ["--root", "paddock.worktreeRoot", "PADDOCK_WORKTREE_ROOT"] {
        assert!(err.contains(fix), "{fix} in {err}");
    }
    assert!(!fx.path("w").try_exists().unwrap());
}

#[test]
fn add_refuses_a_path_inside_the_primary_or_inside_any_worktree_and_makes_nothing() {
    // P1-2: one agent must not create a worktree inside another's, or inside the primary.
    let fx = Fixture::new();
    let other = fx.add("other");
    let inside_primary = fx.dev(&[
        "worktree",
        "add",
        "n1",
        "--base",
        "origin/main",
        "--owner",
        "a:b",
        "--root",
        p(&fx.primary),
    ]);
    assert_eq!(inside_primary.code, 4, "{}", inside_primary.err);
    assert!(
        inside_primary.err.contains("inside") && inside_primary.err.contains("primary"),
        "{}",
        inside_primary.err
    );
    let inside_worktree = fx.dev(&[
        "worktree",
        "add",
        "n2",
        "--base",
        "origin/main",
        "--owner",
        "a:b",
        "--root",
        p(&other),
    ]);
    assert_eq!(inside_worktree.code, 4, "{}", inside_worktree.err);
    assert!(inside_worktree.err.contains("another worktree"), "{}", inside_worktree.err);
    // Deeper, and through a path spelled with `..` (canonical comparison).
    let sneaky = format!("{}/../wt/other/sub", p(&fx.wt));
    let r = fx.dev(&[
        "worktree",
        "add",
        "n3",
        "--base",
        "origin/main",
        "--owner",
        "a:b",
        "--root",
        &sneaky,
    ]);
    assert_eq!(r.code, 4, "{}", r.err);
    #[cfg(unix)]
    {
        let link = fx.root.join("link");
        std::os::unix::fs::symlink(&fx.primary, &link).unwrap();
        let r = fx.dev(&[
            "worktree",
            "add",
            "n4",
            "--base",
            "origin/main",
            "--owner",
            "a:b",
            "--root",
            p(&link),
        ]);
        assert_eq!(r.code, 4, "a symlink into the primary is still the primary: {}", r.err);
    }
    for n in ["n1", "n2", "n3", "n4"] {
        assert!(
            !fx.primary.join(n).try_exists().unwrap()
                && !other.join(n).try_exists().unwrap()
                && !other.join("sub").join(n).try_exists().unwrap()
        );
        assert!(
            !fx.git_ok(&fx.primary, &["rev-parse", "--verify", "-q", &format!("refs/heads/{n}")]),
            "{n}: no branch"
        );
    }
}

#[test]
fn add_takes_only_a_plain_folder_name() {
    let fx = Fixture::new();
    for bad in ["../x", "a/b", "/abs", ".hidden", "-x", "", "a b"] {
        let r = fx.dev(&["worktree", "add", bad, "--base", "origin/main", "--owner", "a:b"]);
        assert_eq!(r.code, 2, "{bad:?}: {}", r.err);
    }
}

#[test]
fn drop_says_so_when_the_lock_could_not_be_put_back() {
    let fx = Fixture::new();
    let path = add_copy(&fx, "copy", "agent-R");
    // git refuses the removal, and then refuses to lock again.
    let refuse = || Actions::new().stderr("fatal: simulated").exit(1);
    let path_env = fx.fake_git(
        "nolock",
        Actions::new(),
        vec![
            (Case::new().args_text_contains("worktree remove"), refuse()),
            (Case::new().args_text_contains("worktree lock"), refuse()),
        ],
    );
    let out = fx
        .cmd(&fx.primary, &["worktree", "drop", p(&path), "--agent", "agent-R"])
        .path_first(&path_env)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("could NOT be put back") && err.contains("git worktree lock"), "{err}");
    assert!(
        path.try_exists().unwrap() && fx.owner_of(&path).as_deref() == Some("agent-R"),
        "nothing was removed, the entry stays"
    );
}

#[test]
fn two_adds_with_different_roots_cannot_nest_through_a_reservation() {
    // Add A is inside its slow git call (its path is only reserved, nothing on disk yet); add B names A's folder as its root.
    let fx = Fixture::new();
    let held = fx.fake_held_add("nest");
    let slow = fx
        .cmd(&fx.primary, &["worktree", "add", "a", "--base", "origin/main", "--owner", "a:b"])
        .path_first(&held.path_env)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    fx.wait_inside_add(&held);
    let inside = fx.dev(&[
        "worktree",
        "add",
        "b",
        "--base",
        "origin/main",
        "--owner",
        "a:b",
        "--root",
        p(&fx.path("a")),
    ]);
    assert_eq!(inside.code, 4, "{}", inside.err);
    assert!(
        inside.err.contains("inside") && inside.err.contains("another `add`"),
        "{}",
        inside.err
    );
    // And the other way round: a root that would put a new worktree around the reserved one.
    let around = fx.dev(&[
        "worktree",
        "add",
        "wt",
        "--base",
        "origin/main",
        "--owner",
        "a:b",
        "--root",
        p(&fx.root),
    ]);
    assert_eq!(around.code, 4, "{}", around.err);
    assert!(around.err.contains("around"), "{}", around.err);
    held.release();
    assert!(slow.wait_with_output().unwrap().status.success());
    assert!(fx.path("a").try_exists().unwrap() && !fx.path("a").join("b").try_exists().unwrap());
    // Once made, the same nesting is refused against the real worktree.
    let after = fx.dev(&[
        "worktree",
        "add",
        "b",
        "--base",
        "origin/main",
        "--owner",
        "a:b",
        "--root",
        p(&fx.path("a")),
    ]);
    assert_eq!(after.code, 4, "{}", after.err);
}

// ---- claim by name ----

#[test]
fn claim_takes_a_worktree_name_as_well_as_its_path() {
    let fx = Fixture::new();
    let path = fx.add("by-name");
    let r = fx.dev(&["worktree", "claim", "by-name", "--agent", "agent-A"]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    assert_eq!(r.json["path"], p(&path));
    assert_eq!(fx.owner_of(&path).as_deref(), Some("agent-A"));
    let unknown = fx.dev(&["worktree", "claim", "no-such-name", "--agent", "agent-A"]);
    assert_ne!(unknown.code, 0, "{} {}", unknown.json, unknown.err);
}

/// `worktree add` of `name` on branch `branch` from `base`, as the coordinator, with a `--json` run: the full result.
fn add_from(fx: &Fixture, name: &str, branch: &str, base: &str, owner: &str) -> super::Run {
    let r = fx.dev(&["worktree", "add", name, "-b", branch, "--base", base, "--owner", owner]);
    assert_eq!(r.code, 0, "{} {}", r.json, r.err);
    r
}

/// A branch `feat/base-work` off `origin/main` with one unlanded commit that changes `shared.txt`.
fn base_branch_with_shared_file(fx: &Fixture) {
    fx.git(&fx.primary, &["checkout", "-q", "-b", "feat/base-work", "origin/main"]);
    std::fs::write(fx.primary.join("shared.txt"), "x\n").unwrap();
    fx.git(&fx.primary, &["add", "."]);
    fx.git(&fx.primary, &["commit", "-q", "-m", "feat: base work"]);
    fx.git(&fx.primary, &["checkout", "-q", "main"]);
}

#[test]
fn add_warns_naming_the_other_worktree_its_owner_and_the_shared_files_and_still_makes_the_worktree() {
    let fx = Fixture::new();
    base_branch_with_shared_file(&fx);
    let first = fx.path("first");
    add_from(&fx, "first", "feat/first-job", "origin/main", "implementer:T-7");
    std::fs::write(first.join("shared.txt"), "edit\n").unwrap();
    let r = add_from(&fx, "second", "feat/second-job", "feat/base-work", "implementer:T-8");
    let warn = r.json["overlap"].as_str().unwrap();
    assert!(
        warn.contains("::warning::worktree add:")
            && warn.contains(p(&first))
            && warn.contains("implementer:T-7")
            && warn.contains("shared.txt")
            && warn.contains("nothing was refused"),
        "{warn}"
    );
    assert!(paddock_testkit::path::is_dir(fx.path("second")), "a warning never blocks");
}

#[test]
fn add_warns_for_unlanded_commits_and_for_the_same_topic_and_is_silent_otherwise() {
    let fx = Fixture::new();
    base_branch_with_shared_file(&fx);
    let first = fx.path("first");
    add_from(&fx, "first", "feat/overlap-job", "origin/main", "implementer:T-7");
    std::fs::write(first.join("shared.txt"), "committed\n").unwrap();
    fx.git(&first, &["add", "."]);
    fx.git(&first, &["commit", "-q", "-m", "feat: first"]);
    // A commit not on origin/main overlaps the base's file; no uncommitted change is needed.
    let a = add_from(&fx, "second", "feat/other-thing", "feat/base-work", "implementer:T-8");
    assert!(a.json["overlap"].as_str().unwrap().contains("shared.txt"), "{}", a.json);
    // Same topic stem, nothing shared (the base is main).
    let b = add_from(&fx, "third", "fix/overlap-job-again", "origin/main", "implementer:T-9");
    let w = b.json["overlap"].as_str().unwrap();
    assert!(w.contains(p(&first)) && w.contains("same topic"), "{w}");
    // Nothing shared and another topic: silent.
    let c = add_from(&fx, "fourth", "feat/something-else", "origin/main", "implementer:T-10");
    assert_eq!(c.json["overlap"], "", "{}", c.json);
    assert!(!c.err.contains("overlap"), "{}", c.err);
}

/// Whether something has the name can't be looked at (a file stands where the folder around it should be, for root too): nothing is made.
#[cfg(unix)]
#[test]
fn add_makes_nothing_where_it_cannot_look() {
    let fx = Fixture::new();
    let file = fx.root.join("a-file");
    std::fs::write(&file, "x").unwrap();
    let look = file.join("w1").symlink_metadata();
    assert!(look.is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound), "the look fails here");
    let r = fx.dev(&[
        "worktree",
        "add",
        "w1",
        "--base",
        "origin/main",
        "--owner",
        "a:b",
        "--root",
        p(&file),
    ]);
    assert_ne!(r.code, 0, "{}", r.json);
    assert!(
        r.err.contains("already exists is not known") && r.err.contains("--root"),
        "{}",
        r.err
    );
    assert!(
        !fx.git_ok(&fx.primary, &["rev-parse", "--verify", "-q", "refs/heads/w1"]),
        "no branch either"
    );
}

#[test]
fn add_ignores_an_unlocked_worktree() {
    let fx = Fixture::new();
    base_branch_with_shared_file(&fx);
    let first = fx.path("first");
    add_from(&fx, "first", "feat/first-job", "origin/main", "implementer:T-7");
    std::fs::write(first.join("shared.txt"), "edit\n").unwrap();
    fx.git(&fx.primary, &["worktree", "unlock", p(&first)]);
    let r = add_from(&fx, "second", "feat/first-job-two", "feat/base-work", "implementer:T-8");
    assert_eq!(r.json["overlap"], "", "an unlocked worktree is nobody's: {}", r.json);
}
