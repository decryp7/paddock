//! The clone against a real git in temporary repositories (a bare origin and a clone of it). No server, no network (ER-14).

use super::*;
use crate::git_played::recorded::{self, Piece};
use crate::git_played::{Bad, MockStart, Plan, Played};
use paddock_testkit::path::abs;
use std::collections::BTreeMap;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = crate::git_env::git()
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@invalid", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A bare origin with one commit on `main`, and a clone of it.
struct Repos {
    _tmp: tempfile::TempDir,
    origin: PathBuf,
    clone: PathBuf,
}

impl Repos {
    fn new() -> Repos {
        let tmp = tempfile::tempdir().unwrap();
        let (origin, clone) = (tmp.path().join("origin.git"), tmp.path().join("clone"));
        let at = |p: &Path| p.to_str().unwrap().to_string();
        git(tmp.path(), &["init", "--quiet", "--bare", "-b", "main", &at(&origin)]);
        git(tmp.path(), &["clone", "--quiet", &at(&origin), &at(&clone)]);
        git(&clone, &["checkout", "--quiet", "-B", "main"]);
        git(&clone, &["commit", "--quiet", "--allow-empty", "-m", "chore: start"]);
        git(&clone, &["push", "--quiet", "origin", "main"]);
        Repos { _tmp: tmp, origin, clone }
    }

    fn origin_ref(&self, r: &str) -> String {
        git(&self.origin, &["rev-parse", r])
    }
}

#[test]
fn every_git_child_runs_with_hooks_off_no_file_transport_and_no_token_but_the_push_gets_one_scoped_to_it() {
    let scratch = tempfile::tempdir().unwrap();
    let mut g = ToolClone::for_clone(scratch.path().to_path_buf(), "https://example.invalid/o/r.git");
    g.token = Some("s3cret-token".into());
    g.allow_file = false;
    let args = |c: &std::process::Command| c.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
    let envs = |c: &std::process::Command| {
        c.get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
            .collect::<BTreeMap<_, _>>()
    };
    for kind in [Child::Local, Child::Authed] {
        let c = g.command(None, kind);
        let a = args(&c);
        for want in [
            "core.hooksPath=/dev/null",
            "protocol.file.allow=never",
            "core.fsmonitor=false",
            "credential.helper=",
        ] {
            assert!(a.iter().any(|x| x == want), "{kind:?} lacks -c {want}: {a:?}");
        }
        assert!(!a.iter().any(|x| x.contains("s3cret")), "the token is never an argument");
        let e = envs(&c);
        assert_eq!(e.get("GIT_TERMINAL_PROMPT"), Some(&Some("0".into())));
        assert!(
            e.get("GIT_CONFIG_GLOBAL").is_some_and(|v| v.is_some()),
            "no global git configuration"
        );
    }
    let local = envs(&g.command(None, Child::Local));
    assert_eq!(local.get("GITEA_TOKEN"), Some(&None));
    assert!(
        !local.contains_key("GIT_ASKPASS") || local.get("GIT_ASKPASS") == Some(&None),
        "a local child has no askpass"
    );
    assert!(!local.contains_key("PADDOCK_QUEUE_PUSH_TOKEN"));
    let push = envs(&g.command(None, Child::Authed));
    assert_eq!(push.get("PADDOCK_QUEUE_PUSH_TOKEN"), Some(&Some("s3cret-token".into())));
    assert!(
        push.get("GIT_ASKPASS")
            .is_some_and(|v| v.as_deref().is_some_and(|p| p.ends_with("askpass.sh")))
    );
    // Production never allows the file transport; the tests' local origin needs it.
    g.allow_file = true;
    assert!(args(&g.command(None, Child::Local)).iter().any(|x| x == "protocol.file.allow=user"));
}

#[test]
fn the_planner_child_runs_in_the_trusted_checkout_without_the_token() {
    let parent: Vec<String> = ["PATH", "GITEA_TOKEN", "QUEUE_BOT_TOKEN", "CARGO_REGISTRY_TOKEN"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let trusted = abs(["x", "trusted"]);
    let c = planner_command(&abs(["x", "dev"]), &trusted, "m", "h", &parent);
    assert_eq!(c.get_current_dir(), Some(trusted.as_path()));
    assert_eq!(
        c.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>(),
        ["plan", "m", "h"]
    );
    let envs: BTreeMap<String, Option<String>> = c
        .get_envs()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
        .collect();
    for gone in ["GITEA_TOKEN", "QUEUE_BOT_TOKEN", "CARGO_REGISTRY_TOKEN"] {
        assert_eq!(envs.get(gone), Some(&None), "{gone}");
    }
}

/// The way to the server fails after the server took the push, and before it did.
#[test]
fn a_push_that_fails_on_its_way_is_done_when_the_server_has_the_commit() {
    let w = Repos::new();
    let g = ToolClone::for_clone(w.clone.clone(), w.origin.to_str().unwrap());
    let head = git(&w.clone, &["rev-parse", "HEAD"]);
    let receives = |program: &str| git(&w.clone, &["config", "remote.origin.receivepack", program]);
    receives("f() { git receive-pack \"$@\"; exit 1; }; f");
    g.push(&[], &head, "refs/heads/taken").unwrap();
    assert_eq!(w.origin_ref("refs/heads/taken"), head);
    receives("f() { exit 1; }; f");
    let why = g.push(&[], &head, "refs/heads/not-taken").unwrap_err();
    assert!(why.contains("the server has nothing at refs/heads/not-taken"), "{why}");
}

/// A push that nobody prepared an answer for starts no real git.
#[test]
#[should_panic(expected = "nobody prepared an answer")]
fn a_push_is_played_too() {
    let w = tempfile::tempdir().unwrap();
    let _played = Played::new(MockStart::new());
    let push = || ToolClone::for_clone(w.path().into(), "x").push(&[], "abc", "refs/heads/x");
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(push)).unwrap_err();
}

/// One push of a commit that the server doesn't have.
struct Pushed {
    tmp: tempfile::TempDir,
    head: String,
    /// The server of the test can be asked.
    real: bool,
}

impl Pushed {
    /// `real`: with its two repositories; else only the folder in which the clone would be.
    fn new(real: bool) -> Pushed {
        let tmp = tempfile::tempdir().unwrap();
        if !real {
            std::fs::create_dir(tmp.path().join("clone")).unwrap();
            return Pushed {
                tmp,
                head: "ab".repeat(20),
                real,
            };
        }
        let made = paddock_testkit::git_fixture::template("tool-clone-push", "a bare origin with main, and a clone of it", |dir, _| {
            let w = Repos::new();
            paddock_testkit::git_fixture::copy_tree(&w.origin, &dir.join("origin.git"));
            paddock_testkit::git_fixture::copy_tree(&w.clone, &dir.join("clone"));
        });
        paddock_testkit::git_fixture::copy_tree(&made, tmp.path());
        let clone = tmp.path().join("clone");
        git(
            &clone,
            &["remote", "set-url", "origin", tmp.path().join("origin.git").to_str().unwrap()],
        );
        let head = git(&clone, &["rev-parse", "HEAD"]);
        Pushed { tmp, head, real }
    }

    fn on_the_server(&self) -> bool {
        let refs = git(&self.tmp.path().join("origin.git"), &["for-each-ref", "refs/heads/trial/x"]);
        refs.starts_with(&self.head)
    }
}

/// What a push says after each bad end.
fn push_piece(test: fn(&Piece<'_, Pushed>)) {
    test(&Piece {
        file: "push",
        new: &Pushed::new,
        folders: &|p| {
            vec![
                (p.tmp.path().join("clone"), "<clone>"),
                (p.tmp.path().join("origin.git"), "<origin>"),
            ]
        },
        work: &|p| {
            let g = ToolClone::for_clone(p.tmp.path().join("clone"), "<origin>");
            g.push(&[], &p.head, "refs/heads/trial/x").err().unwrap_or("pushed".into())
        },
        judge: &|plan, p, said| {
            let wanted = match plan.map(|Plan { how, and_all_after, .. }| (how, and_all_after)) {
                None | Some((Bad::Cut | Bad::Warns | Bad::DoneAndLost, false)) => "pushed",
                Some((_, false)) => "the server has nothing at refs/heads/trial/x now",
                Some((_, true)) => "whether the server took it is not known",
            };
            assert!(said.contains(wanted), "{plan:?}: {said}");
            assert!(!p.real || said != "pushed" || p.on_the_server(), "{plan:?}: it isn't there");
        },
    });
}

#[test]
fn a_push_is_never_called_done_or_failed_without_knowing() {
    push_piece(recorded::replayed);
}

#[test]
fn real_a_push_is_never_called_done_or_failed_without_knowing() {
    push_piece(recorded::real);
}

#[test]
fn open_makes_its_own_clone_of_the_given_url_and_resets_a_wrong_origin() {
    let w = Repos::new();
    let scratch = tempfile::tempdir().unwrap();
    let url = w.origin.to_str().unwrap();
    let g = ToolClone::open(url, scratch.path(), None, false, true).unwrap();
    assert!(
        g.root.join(".git").try_exists().unwrap() && g.root != w.clone,
        "a clone of its own, not the job's checkout"
    );
    git(&g.root, &["remote", "set-url", "origin", "https://example.invalid/evil.git"]);
    drop(g); // the clone is held by one run at a time
    let g = ToolClone::open(url, scratch.path(), None, false, true).unwrap();
    assert_eq!(
        git(&g.root, &["remote", "get-url", "origin"]),
        url,
        "the URL is ours, whatever the clone says"
    );
}

/// ER-51: the trial clone is one folder every agent's trial shares; one lock is held for the whole use of it.
#[test]
fn a_second_run_cannot_use_the_clone_while_the_first_holds_it_and_gets_it_once_the_first_lets_go() {
    let w = Repos::new();
    let scratch = tempfile::tempdir().unwrap();
    let url = w.origin.to_str().unwrap();
    let wait = Some(Duration::ZERO);
    let mut first = ToolClone::open_waiting(url, scratch.path(), None, false, true, wait).unwrap();
    let err = ToolClone::open_waiting(url, scratch.path(), None, false, true, wait)
        .err()
        .expect("the clone is held")
        .to_string();
    assert!(
        err.contains("clone.lock is held by") && err.contains(&format!("pid {}", std::process::id())),
        "{err}"
    );
    // The wait ends at its limit, never before, and says which run holds the clone.
    first.release_clone();
    let again = ToolClone::open_waiting(url, scratch.path(), None, false, true, wait).unwrap();
    assert!(again.clone_hold.is_some(), "the second run now holds it");
    drop(again);
    // A hold ends with its holder: a run that died leaves nothing to clean up.
    ToolClone::open_waiting(url, scratch.path(), None, false, true, wait).unwrap();
}
