//! The guardian's logic against a scripted [`Ends`], and the whole guard against a real owner process that is killed with
//! SIGKILL (the CI slot whose test process was killed and left a headless browser running for 2.5 h). The owner is this
//! test binary run again on [`guard_owner_process`]; each of its children is a shell with a grandchild in its group, as a
//! browser has helpers.

use super::*;
use crate::{Leftover, RunState, Supervised, kill_tree, run_state};
use std::io::BufReader;

/// Not a test: the guardian of the owner processes below (this binary run with [`GUARDIAN_ENV`]).
#[test]
fn guardian_entry() {
    serve_if_guardian();
}

/// Set for [`hook_probe_process`].
const PROBE_ENV: &str = "PADDOCK_PROC_TEST_HOOK_PROBE";

/// Not a test: a process that runs the test entry as a plain test and says whether it marked itself as one that runs the
/// guardian with no arguments (it must not: see [`serve_if_guardian`]).
#[test]
fn hook_probe_process() {
    if std::env::var_os(PROBE_ENV).is_none() {
        return;
    }
    guardian_entry();
    println!("hook-unset={}", HOOK.get().is_none());
}

/// Not a test: a process that calls `run_if_requested` as a `main` does and says what it did to the guardian hook.
#[test]
fn run_if_requested_probe_process() {
    if std::env::var_os(PROBE_ENV).is_none() {
        return;
    }
    run_if_requested();
    println!("hook-empty={}", HOOK.get().is_some_and(Vec::is_empty));
}

#[test]
fn run_if_requested_marks_a_plain_process_and_serves_in_the_guardian_process() {
    let probe = |guardian: bool| {
        let mut cmd = crate::command(std::env::current_exe().unwrap());
        cmd.args([
            "guardian::unix::tests::run_if_requested_probe_process",
            "--exact",
            "--nocapture",
        ])
        .env(PROBE_ENV, "1")
        .env_remove(OWNER_ENV);
        if guardian {
            cmd.env(GUARDIAN_ENV, "1");
        } else {
            cmd.env_remove(GUARDIAN_ENV);
        }
        cmd.output().unwrap()
    };
    let plain = probe(false);
    assert!(
        String::from_utf8_lossy(&plain.stdout).contains("hook-empty=true"),
        "{plain:?}"
    );
    // As the guardian, with no owner named, it refuses to serve and exits (REFUSED_EXIT, or 3 for root) before printing.
    let guardian = probe(true);
    assert!(
        matches!(guardian.status.code(), Some(REFUSED_EXIT | 3)),
        "{guardian:?}"
    );
    assert!(!String::from_utf8_lossy(&guardian.stdout).contains("hook-empty"));
}

#[test]
fn the_test_entry_run_as_a_plain_test_does_not_mark_the_process_as_a_guardian_host() {
    let out = crate::command(std::env::current_exe().unwrap())
        .args([
            "guardian::unix::tests::hook_probe_process",
            "--exact",
            "--nocapture",
        ])
        .env(PROBE_ENV, "1")
        .env_remove(GUARDIAN_ENV)
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("hook-unset=true"),
        "the entry set the guardian hook in a plain run: {out:?}"
    );
}

thread_local! {
    static ACT_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the calling thread acts as the unprivileged user although it runs as root (see [`ACT_AS_USER_ENV`]).
pub(super) fn acting_as_user_here() -> bool {
    ACT_HERE.with(std::cell::Cell::get)
}

/// Makes the calling thread act as the unprivileged user (and the guardians it starts) until dropped; only this thread, so
/// the tests that assert the root behaviour are not affected.
struct ActAsUser;

impl ActAsUser {
    fn here() -> Self {
        ACT_HERE.with(|c| c.set(true));
        ActAsUser
    }
}

impl Drop for ActAsUser {
    fn drop(&mut self) {
        ACT_HERE.with(|c| c.set(false));
    }
}

const ENTRY: &str = "guardian::unix::tests::guardian_entry";
const OWNER_FOLDERS_ENV: &str = "PADDOCK_GUARD_TEST_OWNER_FOLDERS";
const OWNER_TEST: &str = "guardian::unix::tests::guard_owner_process";

// ---- the logic ----

#[derive(Default)]
struct Script {
    /// Groups whose keeper no longer holds them.
    unheld: Vec<u32>,
    /// How many looks each ended group takes to empty.
    empties_after: u32,
    looks: u32,
    ended: Vec<u32>,
    removed: Vec<PathBuf>,
    /// Every removal fails with this text.
    remove_error: Option<&'static str>,
    lines: Vec<String>,
}

impl Ends for Script {
    fn end_group(&mut self, g: &Guarded) -> bool {
        if self.unheld.contains(&g.group) {
            return false;
        }
        self.ended.push(g.group);
        self.looks = 0;
        true
    }
    fn group_exists(&mut self, _: u32) -> bool {
        self.looks < self.empties_after
    }
    fn remove(&mut self, folder: &Path) -> Result<(), String> {
        if let Some(e) = self.remove_error {
            return Err(e.into());
        }
        self.removed.push(folder.to_path_buf());
        Ok(())
    }
    fn pause(&mut self) {
        self.looks += 1;
    }
    fn log(&mut self, line: &str) {
        self.lines.push(line.to_string());
    }
}

fn add(group: u32, folder: Option<&str>) -> String {
    let keeper = ProcessId::new(group + 1, crate::StartTime::from_micros(77));
    format!("{}\n", add_line(group, keeper, folder.map(Path::new)))
}

#[test]
fn lines_round_trip_and_odd_ones_are_refused() {
    assert_eq!(
        parse(add(10, Some("/tmp/a b\n%")).trim_end_matches('\n')),
        Some(Line::Add(Guarded {
            group: 10,
            keeper: ProcessId::new(11, crate::StartTime::from_micros(77)),
            folder: Some(PathBuf::from("/tmp/a b\n%")),
        }))
    );
    assert_eq!(parse("del 10"), Some(Line::Del(10)));
    for odd in [
        "",
        "add 1 2 3",
        "add x 2 3 0 -",
        "add 1 2 3 1 -",
        "add 1 2 3 3 abc",
        "add 1 2 3 2 zz",
        "add 1 2 3 0 2f",
        "del",
        "del -1",
        "done",
    ] {
        assert_eq!(parse(odd), None, "{odd:?}");
    }
}

/// Review P1-2: a line the owner did not finish (it died while writing it) has no newline. A prefix of a folder's hex
/// could name an ancestor folder (`/home/u` of `/home/u/profile`): such a line is dropped, as is one whose hex is shorter
/// than it declares.
#[test]
fn a_line_without_its_end_or_with_its_folder_cut_short_is_dropped() {
    let whole = add(10, Some("/p/a/profile"));
    let cut = &whole[..whole.len() - 1 - 8];
    let mut s = Script::default();
    guard(cut.as_bytes(), &mut s, 5);
    assert!(s.ended.is_empty() && s.removed.is_empty(), "{:?}", s.lines);
    assert!(
        s.lines
            .iter()
            .any(|l| l.starts_with("dropped a line without its end")),
        "{:?}",
        s.lines
    );
    let short = whole.replacen(&hex(b"/p/a/profile"), &hex(b"/p/a"), 1);
    let mut s = Script::default();
    guard(short.as_bytes(), &mut s, 5);
    assert!(s.ended.is_empty() && s.removed.is_empty(), "{:?}", s.lines);
}

/// The pipe fails while the owner may still live: the log says that the end of the owner is only assumed.
#[test]
fn an_owner_that_cannot_be_heard_is_said() {
    struct Broken;
    impl std::io::Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("the pipe failed"))
        }
    }
    use std::io::Read as _;
    for start in [add(10, None), "y".repeat(MAX_LINE)] {
        let mut s = Script::default();
        guard(BufReader::new(start.as_bytes().chain(Broken)), &mut s, 5);
        let said = s.lines.iter().any(|l| l.contains("the pipe failed"));
        assert!(said, "{:?}", s.lines);
    }
}

/// The owner sends each line as one buffer with a single write.
#[test]
fn the_owner_sends_a_whole_line_in_one_write() {
    let (mut r, mut w) = std::io::pipe().unwrap();
    let long = "/x".repeat(2000);
    let line = add_line(
        7,
        ProcessId::new(8, crate::StartTime::from_micros(9)),
        Some(Path::new(&long)),
    );
    send(&mut w, &line).unwrap();
    drop(w);
    let mut got = String::new();
    std::io::Read::read_to_string(&mut r, &mut got).unwrap();
    assert_eq!(got, format!("{line}\n"));
    assert!(
        matches!(parse(got.trim_end_matches('\n')), Some(Line::Add(g)) if g.folder.as_deref() == Some(Path::new(&long)))
    );
}

// ---- who may be served, what may be removed, where it logs (review P1-1) ----

fn me() -> ProcessId {
    ProcessId::of(std::process::id()).unwrap()
}

#[test]
fn only_its_parent_running_the_same_executable_is_served() {
    let owner = me();
    let exe = Path::new("/opt/app/bin/app");
    assert!(check_owner(owner, owner.pid(), true, Some(exe), Some(exe)).is_ok());
    // A forged environment: the owner it names is not its parent.
    assert!(check_owner(owner, owner.pid() + 1, true, Some(exe), Some(exe)).is_err());
    // The parent runs another program (a shell that started this binary with a forged environment and input).
    assert!(
        check_owner(
            owner,
            owner.pid(),
            true,
            Some(Path::new("/bin/sh")),
            Some(exe)
        )
        .is_err()
    );
    let why = check_owner(owner, owner.pid(), true, None, Some(exe)).unwrap_err();
    assert!(why.contains("not known"), "{why}");
    // The pid names another process now (rule 53).
    assert!(check_owner(owner, owner.pid(), false, Some(exe), Some(exe)).is_err());
}

fn marked(dir: &Path, name: &str, owner: ProcessId) -> PathBuf {
    #[expect(
        clippy::disallowed_methods,
        reason = "a real canonical path of an existing file; Unix has no verbatim form"
    )]
    let f = std::fs::canonicalize(dir).unwrap().join(name);
    std::fs::create_dir_all(&f).unwrap();
    std::fs::write(f.join(MARKER), identity_text(owner)).unwrap();
    f
}

#[test]
fn only_a_canonical_folder_with_the_owners_marker_is_removed() {
    let d = tempfile::tempdir().unwrap();
    let owner = me();
    let good = marked(d.path(), "good", owner);
    assert_eq!(removable(&good, owner, None), Ok(()));
    // A folder of the user's without the owner's marker: a forged line cannot name it.
    #[expect(
        clippy::disallowed_methods,
        reason = "a real canonical path of an existing file; Unix has no verbatim form"
    )]
    let plain = std::fs::canonicalize(d.path()).unwrap().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let why = removable(&plain, owner, None).unwrap_err();
    assert!(why.contains("its marker cannot be read"), "{why}");
    let why = removable(&plain.join("x\0y"), owner, None).unwrap_err();
    assert!(why.contains("cannot be looked at"), "{why}");
    // The marker of another owner.
    let other = marked(
        d.path(),
        "other",
        ProcessId::new(owner.pid(), crate::StartTime::from_micros(1)),
    );
    assert!(removable(&other, owner, None).is_err());
    // Through a link: the link itself, and a path that goes through one.
    let link = d.path().join("link");
    std::os::unix::fs::symlink(&good, &link).unwrap();
    assert!(removable(&link, owner, None).is_err());
    #[expect(
        clippy::disallowed_methods,
        reason = "a real canonical path of an existing file; Unix has no verbatim form"
    )]
    let canonical_link = std::fs::canonicalize(d.path()).unwrap().join("link");
    assert!(removable(&canonical_link, owner, None).is_err());
    assert!(
        removable(&canonical_link.join("..").join("good"), owner, None).is_err(),
        "not canonical"
    );
    // A marker that is a link to a file naming the owner.
    #[expect(
        clippy::disallowed_methods,
        reason = "a real canonical path of an existing file; Unix has no verbatim form"
    )]
    let linked = std::fs::canonicalize(d.path())
        .unwrap()
        .join("linked-marker");
    std::fs::create_dir_all(&linked).unwrap();
    std::os::unix::fs::symlink(good.join(MARKER), linked.join(MARKER)).unwrap();
    assert!(removable(&linked, owner, None).is_err());
    // A path outside any marked folder (the user's home) and a relative one.
    assert!(removable(Path::new("/"), owner, None).is_err());
    assert!(removable(Path::new("good"), owner, None).is_err());
}

#[test]
fn the_log_is_never_opened_through_a_link_or_in_a_shared_folder() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("logs");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let log = dir.join("guardian.log");
    let f = open_log(&log).expect("a private folder of this user");
    drop(f);
    use std::os::unix::fs::MetadataExt;
    assert_eq!(std::fs::metadata(&log).unwrap().mode() & 0o777, 0o600);
    // A link where the log should be (to a file the attacker wants appended to).
    let target = d.path().join("victim");
    std::fs::write(&target, "").unwrap();
    let linked = dir.join("linked.log");
    std::os::unix::fs::symlink(&target, &linked).unwrap();
    assert!(open_log(&linked).is_err());
    // A folder others can write to (as /tmp).
    let shared = d.path().join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o1777)).unwrap();
    let why = open_log(&shared.join("guardian.log")).unwrap_err();
    assert!(why.to_string().contains("others can write to it"), "{why}");
}

/// A guardian started by someone who is not its owner (a forged environment naming another process, any input) does
/// nothing and says so in its log.
#[test]
fn a_guardian_with_a_forged_owner_refuses_and_ends_nothing() {
    forged_owner(true);
}

/// As root and left to itself the guardian serves nobody (exit 3, before it reads its owner).
#[test]
fn a_guardian_running_as_root_serves_nobody() {
    forged_owner(false);
}

fn forged_owner(act_as_user: bool) {
    let d = tempfile::tempdir().unwrap();
    std::fs::set_permissions(
        d.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    // A victim: its own group, a keeper in it, and a folder marked for it.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test holds and ends the child"
    )]
    let mut victim = crate::command("/bin/sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .unwrap();
    let victim_id = ProcessId::of(victim.id()).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test holds and ends the child"
    )]
    let mut keeper = crate::command(cat().unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .process_group(i32::try_from(victim.id()).unwrap())
        .spawn()
        .unwrap();
    let keeper_id = ProcessId::of(keeper.id()).unwrap();
    let folder = marked(d.path(), "profile", victim_id);
    #[expect(
        clippy::disallowed_methods,
        reason = "a real canonical path of an existing file; Unix has no verbatim form"
    )]
    let log = std::fs::canonicalize(d.path())
        .unwrap()
        .join("guardian.log");
    let mut guardian = crate::command(std::env::current_exe().unwrap());
    if act_as_user {
        guardian.env(ACT_AS_USER_ENV, "1");
    }
    let mut g = guardian
        .args([ENTRY, "--exact"])
        .env(GUARDIAN_ENV, "1")
        .env(OWNER_ENV, identity_text(victim_id))
        .env(LOG_ENV, &log)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let line = add_line(victim.id(), keeper_id, Some(&folder));
    let mut input = g.stdin.take().unwrap();
    let _ = send_to(&mut input, &line);
    drop(input);
    // The event a wrongly acting guardian is done with: it has ended (the wait); then the one read.
    let mut ended = None;
    let alive =
        crate::statewait::still_running_after(victim_id, || ended = Some(g.wait().unwrap()));
    let status = ended.unwrap();
    let kept = folder.try_exists().unwrap();
    // Ended through the handles of this test's own children before any assert can fail (ER-14).
    let _ = keeper.kill();
    let _ = keeper.wait();
    let _ = victim.kill();
    let _ = victim.wait();
    assert!(!status.success(), "{status}");
    assert!(alive && kept, "a forged owner made the guardian act");
    if !act_as_user && crate::sys::effective_uid() == 0 {
        // Root: the guardian exits before anything, and the log variable is ignored for root.
        assert_eq!(
            status.code(),
            Some(3),
            "a guardian running as root serves nobody"
        );
        return;
    }
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(text.contains("refused to serve"), "{text}");
}

fn send_to(w: &mut impl Write, line: &str) -> std::io::Result<()> {
    w.write_all(format!("{line}\n").as_bytes())
}

#[test]
fn at_end_of_file_every_group_still_registered_is_ended_and_its_folder_removed() {
    let input = [
        add(10, Some("/p/a")),
        add(20, None),
        add(30, Some("/p/c")),
        "del 20\n".into(),
        "junk\n".into(),
    ]
    .concat();
    let mut s = Script {
        empties_after: 2,
        ..Script::default()
    };
    guard(input.as_bytes(), &mut s, 5);
    assert_eq!(s.ended, [10, 30]);
    assert_eq!(s.removed, [PathBuf::from("/p/a"), PathBuf::from("/p/c")]);
    assert!(
        s.lines.iter().any(|l| l.contains("ignored")),
        "{:?}",
        s.lines
    );
    assert!(
        s.lines.iter().any(|l| l.contains("2 child group(s)")),
        "{:?}",
        s.lines
    );
    assert!(
        s.lines
            .iter()
            .any(|l| l == "ended group 10 (emptied) and removed /p/a"),
        "{:?}",
        s.lines
    );
}

#[test]
fn a_group_its_keeper_no_longer_holds_is_left_alone_and_logged() {
    let input = add(10, Some("/p/a"));
    let mut s = Script {
        unheld: vec![10],
        ..Script::default()
    };
    guard(input.as_bytes(), &mut s, 5);
    assert!(s.ended.is_empty() && s.removed.is_empty());
    assert!(
        s.lines.iter().any(|l| l.starts_with("left group 10")),
        "{:?}",
        s.lines
    );
}

#[test]
fn the_folder_of_a_group_that_does_not_empty_stays() {
    let lines = format!(
        "{}{}",
        add(10, Some("/a/b/ten")),
        add(12, Some("/a/b/twelve"))
    );
    let mut s = Script {
        empties_after: 8,
        ..Script::default()
    };
    guard(lines.as_bytes(), &mut s, 7);
    assert_eq!(s.ended, [10, 12]);
    assert!(s.removed.is_empty(), "{:?}", s.removed);
    for folder in ["left /a/b/ten: ", "left /a/b/twelve: "] {
        assert!(s.lines.iter().any(|l| l.contains(folder)), "{:?}", s.lines);
    }
    // One look more, and the last one finds it empty.
    let mut s = Script {
        empties_after: 8,
        ..Script::default()
    };
    guard(lines.as_bytes(), &mut s, 8);
    assert_eq!(s.removed.len(), 2);
}

#[test]
fn a_group_that_does_not_empty_is_waited_for_a_bounded_number_of_looks() {
    let mut s = Script {
        empties_after: u32::MAX,
        ..Script::default()
    };
    guard(add(10, None).as_bytes(), &mut s, 7);
    assert_eq!(s.looks, 7);
    assert!(
        s.lines
            .iter()
            .any(|l| l == "ended group 10 (still had members)"),
        "{:?}",
        s.lines
    );
}

#[test]
fn an_owner_that_ended_everything_leaves_the_guardian_nothing_to_do() {
    let mut s = Script::default();
    guard(
        [add(10, Some("/p/a")), "del 10\n".into()]
            .concat()
            .as_bytes(),
        &mut s,
        5,
    );
    assert!(s.ended.is_empty() && s.removed.is_empty() && s.lines.is_empty());
}

// ---- the whole guard ----

/// Not a test: the owner process. Starts one guarded child per folder in [`OWNER_FOLDERS_ENV`] (`:`-separated), names their
/// pids and blocks until it is killed (or its standard input ends, when the test itself has gone).
#[test]
fn guard_owner_process() {
    let Ok(folders) = std::env::var(OWNER_FOLDERS_ENV) else {
        return;
    };
    enable_in_test_binary(ENTRY);
    if std::env::var_os(OWNER_DIES_ENV).is_some() {
        let mut cmd = crate::command("/bin/sleep");
        // Not this process's output: the test reads that to its end, which must come with this process's death.
        cmd.arg("60").stdout(Stdio::null()).stderr(Stdio::null());
        let first = folders.split(':').next().unwrap_or_default();
        let s = Supervised::spawn_owning_folder(cmd, None, Path::new(first)).unwrap();
        // Its identity, read while it is alive and this owner still holds it: the guardian ends the child as soon as the owner is
        // dead, so a reader that looks the pid up afterwards finds nothing (CI runs 9225 and 9238, macOS).
        let id = ProcessId::of(s.id().unwrap()).unwrap();
        println!("child {} {}", id.pid(), id.started().as_micros());
        // SAFETY: raise takes a signal number; SIGKILL ends this process at once, so none of its clean-up runs.
        unsafe { libc::raise(libc::SIGKILL) };
    }
    let mut held = Vec::new();
    for folder in folders.split(':') {
        let mut cmd = crate::command("/bin/sh");
        cmd.args(["-c", "sleep 60 & echo \"$!\"; wait"])
            .stdout(Stdio::piped());
        let mut s = Supervised::spawn_owning_folder(cmd, None, Path::new(folder)).unwrap();
        let mut line = String::new();
        BufReader::new(s.take_stdout().unwrap())
            .read_line(&mut line)
            .unwrap();
        println!("child {} grandchild {}", s.id().unwrap(), line.trim());
        held.push(s);
    }
    println!("ready");
    let _ = std::io::stdin().read_line(&mut String::new());
    std::process::exit(0);
}

/// What a failed guard left (ER-27): each process's state, each folder, and the guardian's log.
#[expect(
    clippy::disallowed_methods,
    reason = "a failure message: it names each state once and no verdict rests on the read"
)]
fn what_is_left(ids: &[ProcessId], folders: &[PathBuf], log: &Path) -> String {
    let mut lines: Vec<String> = ids
        .iter()
        .map(|id| format!("{id}: {:?}", run_state(*id)))
        .collect();
    lines.extend(
        folders
            .iter()
            .map(|f| format!("{}: {:?}", f.display(), f.try_exists())),
    );
    let text = std::fs::read_to_string(log).unwrap_or_default();
    format!("{}\nthe guardian's log:\n{text}", lines.join("\n"))
}

/// Set for [`guard_owner_process`]: it starts one guarded child for the first folder, names it, and kills itself the moment the
/// spawn returns, before its guardian could have done anything else.
const OWNER_DIES_ENV: &str = "PADDOCK_GUARD_TEST_OWNER_DIES";

/// [`fail`] unless `ok`.
fn fail_unless(ok: bool, ids: &[ProcessId], why: &str) {
    if !ok {
        fail(ids, why);
    }
}

/// Ends what a failed test would leave behind (ER-14), by identity, then fails with `why`.
fn fail(ids: &[ProcessId], why: &str) -> ! {
    for id in ids {
        kill_tree(*id);
    }
    panic!("{why}");
}

#[test]
fn an_owner_killed_with_three_guarded_children_leaves_none_and_no_folder() {
    owner_killed(true);
}

/// A root owner has no guardian: its killed owner's children stay (and are ended here).
#[test]
fn a_root_owner_killed_has_no_guardian() {
    owner_killed(false);
}

fn owner_killed(act_as_user: bool) {
    let dir = tempfile::tempdir().unwrap();
    let folders: Vec<PathBuf> = (0..3)
        .map(|i| dir.path().join(format!("profile-{i}")))
        .collect();
    for f in &folders {
        std::fs::create_dir_all(f.join("Default")).unwrap();
    }
    let log = dir.path().join("guardian.log");
    let joined = folders
        .iter()
        .map(|f| f.display().to_string())
        .collect::<Vec<_>>()
        .join(":");
    let mut owner_cmd = crate::command(std::env::current_exe().unwrap());
    if act_as_user {
        owner_cmd.env(ACT_AS_USER_ENV, "1");
    }
    let mut owner = owner_cmd
        .args([OWNER_TEST, "--exact", "--nocapture"])
        .env(OWNER_FOLDERS_ENV, &joined)
        .env(LOG_ENV, &log)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let owner_id = ProcessId::of(owner.id()).unwrap();
    let mut out = BufReader::new(owner.stdout.take().unwrap());
    let mut ids = Vec::new();
    let mut line = String::new();
    while line.trim() != "ready" {
        line.clear();
        if out.read_line(&mut line).unwrap() == 0 {
            fail(
                &[owner_id],
                "the owner ended before its children were ready",
            );
        }
        let w: Vec<&str> = line.split_whitespace().collect();
        if let ["child", c, "grandchild", g] = w[..] {
            for p in [c, g] {
                ids.push(
                    crate::recorded::descendant_of(owner_id, p.parse().unwrap())
                        .expect_running("a child of the owner"),
                );
            }
        }
    }
    // N children cost N + 1 more processes: a keeper each and one guardian. Below the owner: 3 children, 3 grandchildren,
    // 3 keepers and the guardian.
    let helpers = crate::descendants_of(owner_id)
        .unwrap()
        .len()
        .saturating_sub(ids.len());
    if !act_as_user && crate::sys::effective_uid() == 0 {
        // Root (the Linux CI containers): the guardian is off for root binaries (ADR 0076 amendment 2026-11-09), so a
        // killed owner's children stay. Asserted, then ended by identity; the guarded path runs as a user (macOS, and the
        // Linux run as uid 1000).
        if helpers != 0 {
            fail(
                &[owner_id],
                &format!("a root owner started {helpers} helper processes"),
            );
        }
        owner.kill().unwrap();
        owner.wait().unwrap();
        #[expect(
            clippy::disallowed_methods,
            reason = "one read after the owner was reaped (owner.wait above), the event a guardian would act on; root has none"
        )]
        let stayed = ids.iter().all(|id| run_state(*id) == RunState::Running);
        fail_unless(
            stayed,
            &ids,
            "a root owner's children were ended without a guardian",
        );
        for id in &ids {
            kill_tree(*id);
        }
        return;
    }
    if helpers != 4 {
        fail(
            &[owner_id],
            &format!("3 guarded children need 4 helper processes, not {helpers}"),
        );
    }
    // SIGKILL through the handle of this process's own child: none of the owner's own clean-up runs.
    owner.kill().unwrap();
    owner.wait().unwrap();
    let gone = ids
        .iter()
        .all(|id| crate::statewait::wait_exited(*id, paddock_testkit::wait::HANG_GUARD))
        && paddock_testkit::wait::poll_until_within(paddock_testkit::wait::HANG_GUARD, || {
            folders.iter().all(|f| !f.try_exists().unwrap())
        });
    if !gone {
        fail(
            &ids,
            &format!(
                "the orphaned children's groups did not end, or their folders stayed\n{}",
                what_is_left(&ids, &folders, &log)
            ),
        );
    }
    // The guardian logs a group after it removed its folder: wait for the lines, not for the folders alone.
    let logged = |l: &str| l.matches(") and removed ").count() >= 3;
    let _ = paddock_testkit::wait::poll_until_within(paddock_testkit::wait::HANG_GUARD, || {
        logged(&std::fs::read_to_string(&log).unwrap_or_default())
    });
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(text.matches(") and removed ").count(), 3, "{text}");
    // Ending a group does not wait out its bound: on Linux the SIGKILLed members stay zombies where init does not reap, and
    // the guardian must read that as emptied (the old code looked 10 s per group and logged "still had members").
    assert_eq!(text.matches(" (emptied) and removed ").count(), 3, "{text}");
    assert!(!text.contains("still had members"), "{text}");
}

/// The owner dies the moment its guarded spawn returns (no reader of its output, no wait): the guardian must already serve it.
/// Before the guardian said it served, the spawn returned while the guardian was still starting; the guardian then found its
/// parent was init, refused, and the child and its folder stayed (the whole-workspace Linux run, 2026-11-25).
#[test]
fn an_owner_killed_the_moment_its_guarded_spawn_returns_leaves_no_child() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("profile");
    std::fs::create_dir_all(&folder).unwrap();
    let log = dir.path().join("guardian.log");
    let mut owner = crate::command(std::env::current_exe().unwrap())
        .args([OWNER_TEST, "--exact", "--nocapture"])
        .env(ACT_AS_USER_ENV, "1")
        .env(OWNER_FOLDERS_ENV, &folder)
        .env(OWNER_DIES_ENV, "1")
        .env(LOG_ENV, &log)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let status = owner.wait().unwrap();
    let folders = [folder];
    // The owner's report is read only after the guardian has done its work (the folder is its last step): the worst order of the two
    // is the only order, so the report has to carry the child's identity, which no look-up of the pid can give any more.
    let guarded =
        paddock_testkit::wait::poll_until_within(paddock_testkit::wait::HANG_GUARD, || {
            folders.iter().all(|f| !f.try_exists().unwrap())
        });
    let mut ids = Vec::new();
    for line in BufReader::new(owner.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        if let ["child", pid, started] = line.split_whitespace().collect::<Vec<_>>()[..] {
            ids.push(ProcessId::new(
                pid.parse().unwrap(),
                crate::StartTime::from_micros(started.parse().unwrap()),
            ));
        }
    }
    fail_unless(
        ids.len() == 1
            && std::os::unix::process::ExitStatusExt::signal(&status) == Some(libc::SIGKILL),
        &ids,
        &format!("the owner did not start its child and kill itself ({status}, children {ids:?})"),
    );
    let gone = guarded
        && ids
            .iter()
            .all(|id| crate::statewait::wait_exited(*id, paddock_testkit::wait::HANG_GUARD));
    if !gone {
        fail(
            &ids,
            &format!(
                "the child of an owner killed as its spawn returned stayed, or its folder did\n{}",
                what_is_left(&ids, &folders, &log)
            ),
        );
    }
}

/// A root process registers nothing (ADR 0076 amendment 2026-11-09); any other user's does.
#[test]
fn a_root_process_registers_no_child_with_a_guardian() {
    enable_in_test_binary(ENTRY);
    let mut cmd = crate::command("/bin/sh");
    cmd.args(["-c", "sleep 60"]);
    let mut s = Supervised::spawn(cmd).unwrap();
    let registered = s.guard.is_some();
    drop(s.kill());
    assert_eq!(registered, crate::sys::effective_uid() != 0);
}

#[test]
fn an_owner_that_ends_its_child_itself_keeps_the_folder_and_ends_the_keeper() {
    enable_in_test_binary(ENTRY);
    let _acting = ActAsUser::here();
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("kept");
    std::fs::create_dir_all(&folder).unwrap();
    let mut cmd = crate::command("/bin/sh");
    cmd.args(["-c", "sleep 60"]);
    let mut s = Supervised::spawn_owning_folder(cmd, None, &folder).unwrap();
    let child = s.process().unwrap();
    let keeper = s.guard.as_ref().and_then(|r| ProcessId::of(r.keeper.id()));
    let Some(keeper) = keeper else {
        fail(&[child], "the child was not registered");
    };
    // Keeper first (ADR 0119 WP-1, review round 2): the keeper leads the registered group and the child starts inside it.
    assert_eq!(
        crate::sys::group_of(child.pid()),
        Some(keeper.pid()),
        "the child starts in the keeper's registered group"
    );
    drop(s.kill());
    assert!(
        crate::statewait::wait_exited(child, paddock_testkit::wait::HANG_GUARD),
        "the child is ended with the registration"
    );
    assert!(
        crate::statewait::wait_exited(keeper, paddock_testkit::wait::HANG_GUARD),
        "the keeper is ended and reaped with the registration"
    );
    assert!(
        folder.try_exists().unwrap(),
        "a child its owner ended keeps its folder for the owner"
    );
}

/// The number of a group that is over can be another program's by now.
#[test]
fn a_group_whose_number_another_process_has_is_not_signalled() {
    let mut cmd = crate::command("/bin/sh");
    cmd.args(["-c", "sleep 60"]);
    let mut s = Supervised::spawn(cmd).unwrap();
    let now = s.group_leader().unwrap();
    let before = ProcessId::new(now.pid(), crate::StartTime::from_micros(1));
    let over = crate::tree::end_whole_group(now.pid(), Some(before)).left;
    assert_eq!(over, Leftover::Nobody);
    assert!(now.confirmed_running(), "a stranger's program was ended");
    // Positive control: the one it belongs to is ended.
    let over = crate::tree::end_whole_group(now.pid(), Some(now)).left;
    assert_eq!(over, Leftover::Nobody);
    assert!(crate::own::has_ended(now));
    drop(s.kill());
}

/// One link as a fork of the one before, which is faster than a program (`dash` nests no function deeper than 1000). The last one becomes this
/// test binary, which stays ([`Mode::Chain`](crate::testchild::Mode)).
const LINK: &str = r#"
end() { printf E >>"$PADDOCK_PROC_READY_FILE"; exit; }
link() {
    [ ! -e "$PADDOCK_PROC_STOP" ] || end
    [ "$1" -gt 0 ] || PADDOCK_PROC_LEFT=0 exec "$LAST" $LAST_ARGS
    printf . >>"$PADDOCK_PROC_READY_FILE"
    link $(($1 - 1)) &
}
link "$0""#;

fn shell_chain(chain: &crate::testchild::Chain) -> Supervised {
    let mut cmd = crate::command("/bin/sh");
    chain.give(&mut cmd);
    cmd.env("LINK", LINK)
        .env("LAST", std::env::current_exe().unwrap())
        .env("LAST_ARGS", crate::testchild::CHILD_ARGS.join(" "))
        .env("LLVM_PROFILE_FILE", crate::testchild::NO_PROFILE)
        .args([
            "-c",
            r#"/bin/sh -c "$LINK" "$PADDOCK_PROC_LEFT"; exec sleep 30"#,
        ]);
    Supervised::spawn(cmd).unwrap()
}

/// The guarded group is ended twice, with the tree and when the child is released: the second end is the one that knows who is left.
#[test]
fn the_last_end_of_a_guarded_group_says_who_is_left() {
    use crate::tree::{Os, RealOs};
    /// Ends nothing of the group, and names its keeper.
    struct FirstEnd;
    impl Os for FirstEnd {
        fn table(&self) -> crate::usage::Table {
            RealOs.table()
        }
        fn start_of(&self, pid: u32) -> Option<crate::StartTime> {
            RealOs.start_of(pid)
        }
        fn exists(&self, pid: u32) -> crate::sys::Exists {
            RealOs.exists(pid)
        }
        fn end_group(&self, _: ProcessId) -> crate::tree::GroupEnd {
            crate::Leftover::Nobody.into()
        }
        fn kill_pid(&self, _: u32) -> bool {
            true
        }
        fn pinned_group(&self, root: ProcessId) -> Option<(u32, ProcessId)> {
            RealOs.pinned_group(root)
        }
        fn end_pinned(&self, _: u32, keeper: ProcessId) -> crate::tree::GroupEnd {
            crate::Leftover::Programs(vec![keeper], None).into()
        }
    }
    enable_in_test_binary(ENTRY);
    let _acting = ActAsUser::here();
    let mut cmd = crate::command("/bin/sh");
    cmd.args(["-c", "exec sleep 30"]);
    let mut step = Supervised::spawn(cmd).unwrap();
    assert!(step.guard.is_some());
    assert_eq!(step.kill_on(&FirstEnd), crate::Leftover::Nobody);
}

#[test]
fn a_guarded_step_that_keeps_starting_programs_is_ended_whole() {
    enable_in_test_binary(ENTRY);
    let _acting = ActAsUser::here();
    crate::testchild::chains_end_whole(|chain| {
        let step = shell_chain(chain);
        assert!(step.guard.is_some());
        step
    });
}

#[test]
fn an_unguarded_step_that_keeps_starting_programs_is_ended_whole() {
    crate::testchild::chains_end_whole(|chain| {
        let step = shell_chain(chain);
        assert!(step.guard.is_none());
        step
    });
}

/// A child whose start time couldn't be read at its start has no identity to compare. It isn't reaped, so its number is still its own, and
/// that its start can be read by now makes it no stranger.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "a held child of this test, ended below; it needs a group of its own"
)]
fn an_unreaped_group_without_an_identity_is_ended_and_says_so() {
    let mut cmd = crate::command("/bin/sh");
    cmd.args(["-c", "sleep 60 & wait"]).process_group(0);
    let mut leader = cmd.spawn().unwrap();
    let id = ProcessId::of(leader.id()).unwrap();
    let helper =
        paddock_testkit::wait_for("the helper", || crate::descendants_of(id)?.first().copied());
    let left = crate::end_unreaped_group(leader.id());
    leader.kill().unwrap();
    leader.wait().unwrap();
    let ended = crate::own::has_ended(helper);
    crate::end(helper);
    assert!(ended, "the helper goes on");
    assert_eq!(left, Leftover::Nobody);
}

/// Tests never write into the user's folders (ER-14): a test binary's guardian has no log unless the test names one.
#[test]
fn a_test_binary_has_no_default_log() {
    enable_in_test_binary(ENTRY);
    if std::env::var_os(LOG_ENV).is_none() {
        assert_eq!(log_path(), None);
    }
}

/// Review P2: a line longer than the cap is skipped up to its newline, and the lines after it still count (it is not taken
/// for the owner's end).
#[test]
fn a_line_over_the_cap_is_skipped_and_the_next_lines_count() {
    let input = [
        "x".repeat(MAX_LINE + 100),
        "\n".into(),
        add(10, None),
        add(20, None),
        "del 20\n".into(),
    ]
    .concat();
    let mut s = Script::default();
    guard(input.as_bytes(), &mut s, 5);
    assert_eq!(s.ended, [10]);
    assert!(
        s.lines
            .iter()
            .any(|l| l.starts_with("skipped a line longer than")),
        "{:?}",
        s.lines
    );
    // Exactly at the cap with no newline after it, then the end: dropped, nothing registered.
    let mut s = Script::default();
    guard("y".repeat(MAX_LINE * 2).as_bytes(), &mut s, 5);
    assert!(s.ended.is_empty());
}

/// Review P2: the home folder, its ancestors and shallow paths are never removed, even with a marker.
#[test]
fn home_its_ancestors_and_shallow_paths_are_never_removed() {
    let home = Path::new("/Users/someone");
    for refused in ["/", "/Users", "/Users/someone", "/tmp/x", "/home/u"] {
        assert!(
            never_removed(Path::new(refused), Some(home)).is_some(),
            "{refused}"
        );
    }
    let deep_home = Path::new("/srv/users/someone/home");
    assert!(
        never_removed(Path::new("/srv/users/someone"), Some(deep_home)).is_some(),
        "an ancestor of home"
    );
    assert!(
        never_removed(deep_home, Some(deep_home)).is_some(),
        "home itself"
    );
    assert_eq!(
        never_removed(
            Path::new("/srv/users/someone/home/cache/profile-1"),
            Some(deep_home)
        ),
        None
    );
    // With a marker of the owner, home is still refused.
    let d = tempfile::tempdir().unwrap();
    let owner = me();
    let folder = marked(d.path(), "home", owner);
    assert_eq!(removable(&folder, owner, None), Ok(()));
    assert!(removable(&folder, owner, Some(&folder.join("sub"))).is_err());
    assert!(removable(&folder, owner, Some(&folder)).is_err());
}

#[test]
fn a_folder_that_cannot_be_removed_is_left_and_the_reason_logged() {
    let mut s = Script {
        remove_error: Some("busy"),
        ..Script::default()
    };
    guard(add(10, Some("/p/a")).as_bytes(), &mut s, 5);
    assert_eq!(s.ended, [10]);
    assert!(s.removed.is_empty());
    assert!(
        s.lines
            .iter()
            .any(|l| l == "ended group 10 (emptied); left /p/a: busy"),
        "{:?}",
        s.lines
    );
}

#[test]
fn a_file_is_not_a_folder_to_remove() {
    let d = tempfile::tempdir().unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "a real canonical path of an existing file; Unix has no verbatim form"
    )]
    let file = std::fs::canonicalize(d.path()).unwrap().join("file");
    std::fs::write(&file, "").unwrap();
    assert_eq!(
        removable(&file, me(), None),
        Err("refused: not a folder".into())
    );
}

#[test]
fn the_default_log_is_in_the_users_own_folder() {
    let home = || Some(PathBuf::from("/home/u"));
    let xdg = || Some(PathBuf::from("/state"));
    assert_eq!(
        default_log_path(home(), xdg(), true),
        Some("/home/u/Library/Logs/paddock-proc-guardian.log".into())
    );
    assert_eq!(
        default_log_path(home(), xdg(), false),
        Some("/state/paddock-proc-guardian.log".into())
    );
    assert_eq!(
        default_log_path(home(), None, false),
        Some("/home/u/.local/state/paddock-proc-guardian.log".into())
    );
    assert_eq!(default_log_path(None, None, false), None);
    assert_eq!(default_log_path(None, xdg(), true), None);
}

#[test]
fn the_log_reads_as_its_path_or_off() {
    assert_eq!(log_text(None), "off");
    assert_eq!(log_text(Some(Path::new("/l/g.log"))), "/l/g.log");
}

#[test]
fn a_folder_whose_marker_cannot_be_written_is_not_guarded() {
    let d = tempfile::tempdir().unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "a real canonical path of an existing file; Unix has no verbatim form"
    )]
    let folder = std::fs::canonicalize(d.path()).unwrap();
    // The marker's place is taken by a link: it is never written through (O_NOFOLLOW).
    std::os::unix::fs::symlink(folder.join("elsewhere"), folder.join(MARKER)).unwrap();
    assert_eq!(mark(&folder, me()), None);
    crate::testchild::log_lines();
    assert_eq!(mark(&folder.join("missing"), me()), None);
    let said = crate::testchild::log_lines().join("\n");
    assert!(said.contains("cannot be marked"), "{said}");
}

/// That the guard is off is said once, and also when the logger starts a child itself, which wants the guard too.
#[test]
fn a_logger_may_ask_for_the_guard_while_it_is_said_that_it_is_off() {
    fn both() {
        assert!(!off_now("a test says so") && !off_as_decided());
    }
    let (say, done) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        crate::testchild::log_lines();
        crate::testchild::ON_LINE.set(Some(both));
        both();
        say.send(crate::testchild::log_lines())
    });
    let said = done
        .recv_timeout(paddock_testkit::wait::HANG_GUARD)
        .expect("a warning about the guard never ends");
    let said: Vec<_> = said
        .iter()
        .filter(|l| l.contains("The orphan guard is off"))
        .collect();
    assert_eq!(said.len(), 2, "{said:?}");
}

/// A guardian that is refused starts (this binary on [`ENTRY`], acting as the user) and ends with code 2 and a log line.
fn refused_guardian(owner_env: Option<String>, stdin: Stdio) -> (Option<i32>, String) {
    let d = tempfile::tempdir().unwrap();
    std::fs::set_permissions(
        d.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "a real canonical path of an existing file; Unix has no verbatim form"
    )]
    let log = std::fs::canonicalize(d.path())
        .unwrap()
        .join("guardian.log");
    let mut cmd = crate::command(std::env::current_exe().unwrap());
    cmd.args([ENTRY, "--exact"])
        .env(ACT_AS_USER_ENV, "1")
        .env(GUARDIAN_ENV, "1")
        .env_remove(OWNER_ENV)
        .env(LOG_ENV, &log)
        .stdin(stdin)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(o) = owner_env {
        cmd.env(OWNER_ENV, o);
    }
    let status = cmd.status().unwrap();
    (
        status.code(),
        std::fs::read_to_string(&log).unwrap_or_default(),
    )
}

#[test]
fn a_guardian_without_an_owner_refuses_and_says_so() {
    let (code, text) = refused_guardian(None, Stdio::null());
    assert_eq!(code, Some(REFUSED_EXIT));
    assert!(text.contains("names no owner"), "{text}");
}

#[test]
fn a_guardian_whose_input_is_not_a_pipe_refuses_and_says_so() {
    // The owner is right (this process, which started it), but its standard input is a null device, not the owner's pipe.
    let (code, text) = refused_guardian(Some(identity_text(me())), Stdio::null());
    assert_eq!(code, Some(REFUSED_EXIT));
    assert!(text.contains("standard input is not a pipe"), "{text}");
}

/// What a logger does that starts a program itself: it needs the guardian. Under its lock the line would never end.
fn the_guardian_is_free() {
    let (free, seen) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        drop(lock());
        let _ = free.send(());
    });
    paddock_testkit::wait::recv("the guardian's lock, free while a line is logged", &seen);
}

/// A guardian that ended is started again for the next child, and nothing of it is logged under the lock. The test kills the process-wide guardian, so it needs a process of
/// its own: nextest runs every test in one (the guardian-as-user step and the crates job do), and plain libtest would let this
/// kill take the keepers of other tests' children with it (CI run 9011).
#[test]
fn a_guardian_that_ended_is_started_again_for_the_next_child() {
    enable_in_test_binary(ENTRY);
    let _acting = ActAsUser::here();
    let mut first = crate::command("/bin/sh");
    first.args(["-c", "sleep 60"]);
    let mut first = Supervised::spawn(first).unwrap();
    let end_guardian = || {
        let mut running = lock();
        let r = running.as_mut().expect("a guardian is running");
        let id = r.child.id();
        r.child.kill().unwrap();
        r.child.wait().unwrap();
        id
    };
    let guardian = end_guardian();
    crate::testchild::log_lines();
    crate::testchild::ON_LINE.set(Some(the_guardian_is_free));
    let mut second = crate::command("/bin/sh");
    second.args(["-c", "sleep 60"]);
    let mut second = Supervised::spawn(second).unwrap();
    let again = lock().as_ref().map(|r| r.child.id());
    assert!(second.guard.is_some(), "the second child is guarded");
    assert_ne!(again, Some(guardian), "a new guardian serves it");
    end_guardian();
    drop(second.kill());
    drop(second);
    crate::testchild::ON_LINE.set(None);
    let said = crate::testchild::log_lines().join("\n");
    for line in [
        format!("The orphan guardian (pid {guardian}) had ended"),
        "unregistering a child from the orphan guardian".into(),
    ] {
        assert!(said.contains(&line), "{line}: {said}");
    }
    drop(first.kill());
}

#[test]
fn the_guardians_plumbing_is_not_counted_as_the_callers_starts() {
    // Whether a guardian and its keeper start depends on the OS and the user, never on the code under a budget test.
    let counter = paddock_env::starts::count_starts();
    let _ = plumbing("true");
    let _ = crate::command("true");
    assert_eq!(counter.starts(), 1, "only the caller's own command counts");
}

// ---- the guardian serves before the first child exists (ADR 0119 WP-1, review P1-4) ----

const GATE_OWNER_ENV: &str = "PADDOCK_GUARD_TEST_GATE_OWNER";
const GATE_OWNER_TEST: &str = "guardian::unix::tests::gate_owner_process";
const GATE_MARK: &str = "PADDOCK_GUARD_TEST_GATE_MARK";

/// Not a test: an owner that starts one guarded child carrying [`GATE_MARK`], while its guardian is held at the test gate.
#[test]
fn gate_owner_process() {
    let Ok(token) = std::env::var(GATE_OWNER_ENV) else {
        return;
    };
    enable_in_test_binary(ENTRY);
    let mut cmd = crate::testchild::child(crate::testchild::Mode::Sleep);
    cmd.env(GATE_MARK, &token);
    let s = Supervised::spawn(cmd);
    println!("started {}", s.is_ok());
    let _ = std::io::stdin().read_line(&mut String::new());
    std::process::exit(0);
}

/// The owner is killed while its first guarded start waits for the guardian (held at the gate, before its owner check). The
/// guardian then finds pid 1 as its parent and refuses: a child started before the guardian served would run on unguarded.
/// The guardian must serve before any child exists, so nothing carrying the owner's mark is left.
#[test]
fn an_owner_killed_while_its_guardian_starts_has_started_no_child() {
    let dir = tempfile::tempdir().unwrap();
    let gate = dir.path().join("gate");
    let token = format!(
        "gate-{}-{}",
        std::process::id(),
        crate::own::now().as_micros()
    );
    let mut owner = crate::command(std::env::current_exe().unwrap())
        .args([GATE_OWNER_TEST, "--exact", "--nocapture"])
        .env(ACT_AS_USER_ENV, "1")
        .env(GATE_ENV, &gate)
        .env(GATE_OWNER_ENV, &token)
        .env(LOG_ENV, dir.path().join("guardian.log"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let owner_id = ProcessId::of(owner.id()).unwrap();
    let waiting = dir.path().join("gate.waiting");
    let held = paddock_testkit::wait::poll_until_within(paddock_testkit::wait::HANG_GUARD, || {
        waiting.try_exists().unwrap()
    });
    if !held {
        fail(&[owner_id], "the owner's guardian never reached the gate");
    }
    owner.kill().unwrap();
    owner.wait().unwrap();
    std::fs::write(&gate, b"").unwrap();
    let since =
        crate::StartTime::from_micros(owner_id.started().as_micros().saturating_sub(1_000_000));
    let mut unit = crate::own::Unit::new(since, std::process::id());
    unit.set_marker(GATE_MARK, &token);
    let left: Vec<ProcessId> = crate::own::members(&unit.look().unwrap(), &unit)
        .members
        .iter()
        .map(|m| m.id)
        .collect();
    fail_unless(
        left.is_empty(),
        &left,
        "a child was started before the guardian served, and ran on after the owner was killed",
    );
}

// ---- the owner's wait for the guardian's answer (review P2-2) ----

#[test]
fn the_owner_reads_serving_past_other_lines_and_end_of_file_as_a_refusal() {
    let (r, mut w) = std::io::pipe().unwrap();
    w.write_all(format!("running 1 test\n{SERVING}\n").as_bytes())
        .unwrap();
    assert_eq!(serving(r, paddock_testkit::wait::HANG_GUARD), Serving::Yes);
    let (r, mut w) = std::io::pipe().unwrap();
    w.write_all(b"refused, no answer\n").unwrap();
    drop(w);
    assert_eq!(
        serving(r, paddock_testkit::wait::HANG_GUARD),
        Serving::Refused
    );
}

#[test]
fn a_guardian_that_never_answers_ends_the_wait_at_its_bound() {
    let (r, w) = std::io::pipe().unwrap();
    // conformance: expiry-under-test — the bound itself is what this test examines
    let bound = Duration::from_millis(100);
    assert_eq!(serving(r, bound), Serving::NoAnswer);
    drop(w);
}

// ---- no window between a child's start and its registration (review round 2, P1-A) ----

const HOLD_OWNER_ENV: &str = "PADDOCK_GUARD_TEST_HOLD_OWNER";
const HOLD_OWNER_TEST: &str = "guardian::unix::tests::hold_owner_process";

/// Not a test: an owner whose supervised start holds right after its child exists ([`HOLD_ENV`]).
#[test]
fn hold_owner_process() {
    let Ok(token) = std::env::var(HOLD_OWNER_ENV) else {
        return;
    };
    enable_in_test_binary(ENTRY);
    let mut cmd = crate::testchild::child(crate::testchild::Mode::Sleep);
    cmd.env(GATE_MARK, &token);
    let s = Supervised::spawn(cmd);
    println!("started {}", s.is_ok());
    let _ = std::io::stdin().read_line(&mut String::new());
    std::process::exit(0);
}

/// The owner is killed after its child exists and before its start returned: the child must already be in a group the
/// guardian holds, so the guardian ends it. A child that was registered only after its start ran on (review round 2, P1-A).
#[test]
fn an_owner_killed_right_after_its_child_exists_leaves_no_child() {
    let dir = tempfile::tempdir().unwrap();
    let hold = dir.path().join("hold");
    let token = format!(
        "hold-{}-{}",
        std::process::id(),
        crate::own::now().as_micros()
    );
    let mut owner = crate::command(std::env::current_exe().unwrap())
        .args([HOLD_OWNER_TEST, "--exact", "--nocapture"])
        .env(ACT_AS_USER_ENV, "1")
        .env(HOLD_ENV, &hold)
        .env(HOLD_OWNER_ENV, &token)
        .env(LOG_ENV, dir.path().join("guardian.log"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // conformance: test-steps — every failure path below ends the owner and what carries its mark before it fails
        .spawn()
        .unwrap();
    let owner_id = ProcessId::of(owner.id()).unwrap();
    let waiting = dir.path().join("hold.waiting");
    if !paddock_testkit::wait::poll_until_within(paddock_testkit::wait::HANG_GUARD, || {
        waiting.try_exists().unwrap()
    }) {
        fail(
            &[owner_id],
            "the owner's start never reached the hold point",
        );
    }
    owner.kill().unwrap();
    owner.wait().unwrap();
    let since =
        crate::StartTime::from_micros(owner_id.started().as_micros().saturating_sub(1_000_000));
    let mut unit = crate::own::Unit::new(since, std::process::id());
    unit.set_marker(GATE_MARK, &token);
    let marked = || -> Vec<ProcessId> {
        crate::own::members(&unit.look().unwrap(), &unit)
            .members
            .iter()
            .map(|m| m.id)
            .collect()
    };
    let gone = paddock_testkit::wait::poll_until_within(paddock_testkit::wait::HANG_GUARD, || {
        marked().is_empty()
    });
    let left = marked();
    fail_unless(
        gone,
        &left,
        "the child started just before its owner was killed ran on: it was not yet in a guarded group",
    );
}

// ---- a guarded child's group is ended through its keeper (review round 3, P1-1) ----

/// A guarded child (its group is the keeper's, not its own) that left a helper in that group and exited, with the helper's
/// identity. `bound` false takes the child out of the map of guarded children (the control: a child `kill_tree` cannot map
/// to its group). The reader of the child's output comes back too: the helper shares that pipe, and a closed pipe would end
/// it (its harness's first write fails), which is not the end under test.
fn guarded_child_with_a_helper(
    bound: bool,
) -> (
    Supervised,
    ProcessId,
    ProcessId,
    BufReader<std::process::ChildStdout>,
) {
    enable_in_test_binary(ENTRY);
    let _acting = ActAsUser::here();
    let mut cmd = crate::testchild::child(crate::testchild::Mode::Leave);
    cmd.stdout(Stdio::piped());
    let spawned = crate::recorded::Stamp::now();
    let mut s = Supervised::spawn(cmd).unwrap();
    let child = s.process().unwrap();
    assert!(s.guard.is_some(), "the child is guarded");
    if !bound {
        s.guard.as_mut().unwrap().unbind();
    }
    // libtest prints its own lines first: read up to the child's line naming its helper.
    let mut reader = BufReader::new(s.take_stdout().unwrap());
    let mut line = String::new();
    let helper_pid: u32 = loop {
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            fail(&[child], "the child ended before it named its helper");
        }
        if let Some(pid) = crate::testchild::lines(&line)
            .first()
            .and_then(|l| l.strip_prefix("pid "))
            .and_then(|p| p.trim().parse().ok())
        {
            break pid;
        }
    };
    // The child exits at once, so its helper is no longer below it: the helper's holder must have started after this stamp.
    let helper = crate::recorded::printed(helper_pid, spawned)
        .running()
        .unwrap_or_else(|| fail(&[child], "the helper has no identity"));
    let exited =
        paddock_testkit::wait::poll_until_within(paddock_testkit::wait::HANG_GUARD, || {
            s.exit_status().is_some()
        });
    fail_unless(
        exited,
        &[child, helper],
        "the child did not exit after starting its helper",
    );
    (s, child, helper, reader)
}

/// The map path (review rounds 3 and 4): `kill_tree` of a guarded child ends the helper it left in its group by itself,
/// before the owner's release runs. Callers (Dyno's cancel, the browser watchdogs, the memory cap, the registry) end a child
/// with `kill_tree(id)`.
#[test]
fn kill_tree_of_a_guarded_child_ends_the_helper_it_left_in_its_group() {
    let (mut s, child, helper, _out) = guarded_child_with_a_helper(true);
    kill_tree(child);
    let gone = crate::statewait::wait_exited(helper, paddock_testkit::wait::HANG_GUARD);
    fail_unless(
        gone,
        &[helper],
        "kill_tree of the guarded child left its helper running",
    );
    // That took the group's keeper too. The owner's own end can't signal through it any more, and still finds that nobody is left.
    assert_eq!(s.kill(), Leftover::Nobody);
}

/// A guarded child is not the leader of its group, and it is still nobody that it left behind.
#[test]
fn a_guarded_child_that_runs_alone_leaves_nobody_behind() {
    enable_in_test_binary(ENTRY);
    let _acting = ActAsUser::here();
    let mut s = Supervised::spawn(crate::testchild::child(crate::testchild::Mode::Sleep)).unwrap();
    let (guarded, runs) = (s.guard.is_some(), s.is_running());
    let left = s.left_behind();
    assert_eq!(s.kill(), Leftover::Nobody);
    assert!(guarded && runs);
    assert_eq!(left, Leftover::Nobody);
}

/// The control: a child the map does not know keeps its helper through `kill_tree` (its pid names no group), and the
/// owner's release (`wait`) ends it through the keeper.
#[test]
fn a_child_kill_tree_cannot_map_keeps_its_helper_until_the_release_ends_the_group() {
    let (mut s, child, helper, _out) = guarded_child_with_a_helper(false);
    kill_tree(child);
    // One read after kill_tree returned: the event that would have ended the helper if the map had known the child.
    let survived = crate::statewait::still_running_after(helper, || {});
    s.wait();
    let gone = crate::statewait::wait_exited(helper, paddock_testkit::wait::HANG_GUARD);
    fail_unless(
        gone,
        &[helper],
        "the release did not end the helper in the guarded group",
    );
    assert!(
        survived,
        "without the map, kill_tree reached the helper: the test above would prove nothing"
    );
}

/// A recorder of group signals over the real OS (the guardian's map and tombstones included).
struct Recorder(Mutex<Vec<u32>>);

impl crate::tree::Os for Recorder {
    fn table(&self) -> crate::Table {
        crate::tree::RealOs.table()
    }
    fn start_of(&self, pid: u32) -> Option<crate::StartTime> {
        crate::tree::RealOs.start_of(pid)
    }
    fn exists(&self, pid: u32) -> crate::sys::Exists {
        crate::tree::RealOs.exists(pid)
    }
    fn end_group(&self, root: ProcessId) -> crate::tree::GroupEnd {
        self.0.lock().unwrap().push(root.pid());
        Leftover::Nobody.into()
    }
    fn kill_pid(&self, _pid: u32) -> bool {
        false
    }
    fn pinned_group(&self, root: ProcessId) -> Option<(u32, ProcessId)> {
        crate::tree::RealOs.pinned_group(root)
    }
    fn was_guarded(&self, root: ProcessId) -> bool {
        crate::tree::RealOs.was_guarded(root)
    }
}

/// Rule 53 (round 4, P2-2): a caller that still holds a guarded child's identity after the child was reaped and released
/// never gets the child's pid signalled as a group: that pid may name a stranger's group by then. The control is the same
/// end of an identity that was never guarded, which does signal it.
#[test]
fn a_released_guarded_child_is_never_signalled_as_a_group() {
    enable_in_test_binary(ENTRY);
    let _acting = ActAsUser::here();
    let mut cmd = crate::testchild::child(crate::testchild::Mode::Exit3);
    cmd.stdout(Stdio::null());
    let mut s = Supervised::spawn(cmd).unwrap();
    let id = s.process().unwrap();
    assert!(s.guard.is_some(), "the child is guarded");
    s.wait();
    let rec = Recorder(Mutex::new(Vec::new()));
    crate::tree::kill_tree_on(&rec, id, false, None);
    assert!(
        rec.0.lock().unwrap().is_empty(),
        "a released guarded child's pid was signalled as a group"
    );
    let stranger = ProcessId::new(
        id.pid(),
        crate::StartTime::from_micros(id.started().as_micros() + 1),
    );
    crate::tree::kill_tree_on(&rec, stranger, false, None);
    assert_eq!(
        *rec.0.lock().unwrap(),
        vec![id.pid()],
        "the control: an unguarded gone root's group is signalled"
    );
}

/// The reap of a guardian that lost a start race is bounded (review round 3, P2-2): one that ends is reaped, one that does not
/// is ended through its handle at the bound.
#[test]
fn a_reap_is_bounded_and_ends_a_process_that_does_not_end() {
    let mut quick = crate::testchild::child(crate::testchild::Mode::Exit3)
        .stdout(Stdio::null())
        // conformance: test-steps — reap_within, the call under test, waits for it and ends it at its bound on every path
        .spawn()
        .unwrap();
    assert!(reap_within(
        &mut quick,
        paddock_testkit::wait::HANG_GUARD,
        "a quick child"
    ));
    let mut stays = crate::testchild::child(crate::testchild::Mode::Sleep)
        // conformance: test-steps — reap_within, the call under test, ends it through its handle at the bound and reaps it
        .spawn()
        .unwrap();
    let id = ProcessId::of(stays.id()).unwrap();
    // conformance: expiry-under-test — the bound itself is what this test examines
    assert!(!reap_within(
        &mut stays,
        Duration::from_millis(100),
        "a child that stays"
    ));
    assert!(
        crate::statewait::wait_exited(id, paddock_testkit::wait::HANG_GUARD),
        "the child that stayed was ended"
    );
}
