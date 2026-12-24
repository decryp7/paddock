//! The register of helper programs against real processes (`docs/known-helpers.toml`): a helper stand-in under the program's name is
//! never ended by a tree or a group, and the real compile cache server's work counts for the client that waits for it. Nothing here
//! waits a fixed time: each wait is for a file a stand-in wrote, a process that ended, or the end of a client.
//!
//! The real server is the pinned `sccache` named by `PADDOCK_SCCACHE_BIN`, started on a port and in a cache folder of this test only
//! (never the machine's server), and a real `rustc` on the `PATH`; without them its tests say `NOT MEASURED`.

use paddock_proc::helper::use_register;
use paddock_proc::{OsSource, ProcessId, command, kill_tree, tree_progress_from};
use paddock_testkit::stand_in::Spawn;
use paddock_testkit::wait::{wait_for, wait_until};
use paddock_testkit::{Actions, Scratch, StandIn};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::Duration;

/// The longest a stand-in lives if nothing ends it: the longest the kit lets one sleep.
const LIFE: Duration = paddock_testkit::stand_in::MAX_SLEEP;

/// Installs a stand-in `name` that starts `child`, then sleeps (or only starts it).
fn install(dir: &Path, name: &str, child: Option<Spawn>, sleeps: bool) -> PathBuf {
    let mut s = StandIn::new(dir, name);
    if let Some(c) = child {
        s = s.spawns(&c);
    }
    if sleeps {
        s = s.sleeps(LIFE);
    }
    s.install()
        .expect("the stand-in installs")
        .program()
        .to_path_buf()
}

fn pid_from(file: &Path) -> ProcessId {
    let pid: u32 = wait_for("the helper stand-in's pid file", || {
        std::fs::read_to_string(file).ok()?.trim().parse().ok()
    });
    // conformance: recorded-pid — the pid file is written by our own stand-in, which sleeps until this test ends it: nothing ends it earlier, so the pid cannot be handed on
    ProcessId::of(pid).expect("the helper stand-in runs")
}

/// Ends a stand-in this test started (the register is emptied for the call, which is how a helper is ended on purpose).
fn end_on_purpose(id: ProcessId) {
    let _none = use_register(&[]);
    kill_tree(id);
}

/// A leader that starts a helper stand-in (`sccache` with no arguments) into its own group and either sleeps or exits.
struct Group {
    _scratch: Scratch,
    leader: Child,
    leader_id: ProcessId,
    helper: ProcessId,
}

fn group(leader_sleeps: bool) -> Group {
    group_with(leader_sleeps, false)
}

/// A group of a leader and a helper; the helper stand-in stops itself first when `helper_stops`.
fn group_with(leader_sleeps: bool, helper_stops: bool) -> Group {
    let scratch = Scratch::new();
    let bin = scratch.work().join("bin");
    std::fs::create_dir_all(&bin).expect("the stand-in folder");
    let pid_file = scratch.work().join("helper.pid");
    // The helper is a stand-in named `sccache` and started with no arguments: the register's cache server.
    if helper_stops {
        StandIn::new(&bin, "sccache")
            .answers(Actions::new().stops_itself().sleeps(LIFE))
            .install()
            .expect("the stopping helper stand-in installs");
    } else {
        install(&bin, "sccache", None, true);
    }
    let leader_path = install(
        &bin,
        "leader",
        Some(Spawn::new("sccache").pid_file(&pid_file)),
        leader_sleeps,
    );
    let mut cmd = command(&leader_path);
    paddock_proc::own::own_group(&mut cmd);
    let leader = cmd.spawn().expect("the leader starts");
    let leader_id = ProcessId::of(leader.id()).expect("the leader runs");
    let helper = pid_from(&pid_file);
    Group {
        _scratch: scratch,
        leader,
        leader_id,
        helper,
    }
}

#[test]
fn ending_a_tree_leaves_a_helper_that_runs_in_it() {
    let mut g = group(true);
    kill_tree(g.leader_id);
    wait_until("the leader ends", || {
        g.leader.try_wait().expect("the leader is ours").is_some()
    });
    // conformance: ordered — kill_tree has returned: the tree's ending is complete, and a helper that was spared cannot end by itself
    assert!(
        g.helper.confirmed_running(),
        "the helper was ended with the tree"
    );
    end_on_purpose(g.helper);
}

#[test]
fn control_with_the_entry_removed_the_helper_is_ended_with_the_tree() {
    let mut g = group(true);
    {
        let _none = use_register(&[]);
        kill_tree(g.leader_id);
    }
    wait_until("the leader ends", || {
        g.leader.try_wait().expect("the leader is ours").is_some()
    });
    wait_until("the helper ends with the tree", || g.helper.has_ended());
}

/// The helper stays in the group of a leader that has gone (it is nobody's child any more): only the group signal can reach it.
/// Starts `cmd` into the group `group` (a held child of this test, ended through `kill_tree`).
#[cfg(unix)]
#[expect(
    clippy::disallowed_methods,
    reason = "a held child of this test joins the group of its own leader; it is ended through kill_tree"
)]
fn join_group(cmd: &mut std::process::Command, group: u32) {
    std::os::unix::process::CommandExt::process_group(
        cmd,
        i32::try_from(group).expect("a pid fits"),
    );
}

#[cfg(unix)]
#[test]
fn a_group_signal_ends_every_member_but_the_helper() {
    let mut g = group(false);
    wait_until("the leader has exited", || {
        g.leader.try_wait().expect("the leader is ours").is_some()
    });
    // conformance: ordered — the helper was running before the leader started to exit, and nothing has signalled the group yet
    assert!(g.helper.confirmed_running());
    // The group, led by the leader, now holds the helper only; a second member is started into it.
    let scratch = Scratch::new();
    let mate = install(scratch.work().as_path(), "mate", None, true);
    let mut cmd = command(&mate);
    join_group(&mut cmd, g.leader_id.pid());
    let mut mate = cmd.spawn().expect("the second member starts");
    kill_tree(g.leader_id);
    wait_until("the other member ends", || {
        mate.try_wait().expect("ours").is_some()
    });
    // conformance: ordered — kill_tree has returned: the group signal was sent, and a helper that was spared cannot end by itself
    assert!(
        g.helper.confirmed_running(),
        "the group signal reached the helper"
    );
    end_on_purpose(g.helper);
}

#[cfg(unix)]
#[test]
fn control_a_group_signal_without_the_entry_ends_the_helper_too() {
    let mut g = group(false);
    wait_until("the leader has exited", || {
        g.leader.try_wait().expect("the leader is ours").is_some()
    });
    {
        let _none = use_register(&[]);
        kill_tree(g.leader_id);
    }
    wait_until("the helper ends with the group", || g.helper.has_ended());
}

// ---- the real compile cache server ----

/// The pinned `sccache`, the folder of its own cache and the port of its own server; `None` (with the reason) when the test cannot look.
struct Server {
    bin: PathBuf,
    scratch: Scratch,
    port: u16,
}

/// The pinned `sccache` this test run was given, if any.
fn pinned_bin() -> Option<PathBuf> {
    std::env::var_os("PADDOCK_SCCACHE_BIN")
        .map(PathBuf::from)
        .filter(|b| b.is_file())
}

/// Starts the test's own server, or says the test could not look.
macro_rules! server_or_not_measured {
    () => {
        match pinned_bin() {
            Some(bin) => Server::start(bin),
            None => paddock_testkit::not_measured!(
                "no pinned sccache was named",
                "set PADDOCK_SCCACHE_BIN to the pinned sccache (`./dev sccache env` installs it)"
            ),
        }
    };
}

impl Server {
    fn start(bin: PathBuf) -> Server {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .map(|a| a.port())
            .expect("a free port");
        let s = Server {
            bin,
            scratch: Scratch::new(),
            port,
        };
        let out = s
            .sccache(["--start-server"])
            .output()
            .expect("sccache --start-server runs");
        assert!(
            out.status.success(),
            "the server did not start: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        s
    }

    /// `sccache <args>` with the environment of this server only: its folder, its port, and a compile that is never read from the cache.
    fn sccache<S: AsRef<std::ffi::OsStr>>(
        &self,
        args: impl IntoIterator<Item = S>,
    ) -> std::process::Command {
        let mut c = command(&self.bin);
        // Nothing of the machine's own cache settings (a remote cache, a prefix, a base folder) reaches this server: a hit there would
        // serve the compile without running it.
        for (name, _) in
            std::env::vars_os().filter_map(|(k, v)| k.into_string().ok().map(|k| (k, v)))
        {
            if name.starts_with("SCCACHE_") || name == "RUSTC_WRAPPER" {
                c.env_remove(name);
            }
        }
        c.args(args)
            .env("SCCACHE_DIR", self.scratch.work().join("cache"))
            .env("SCCACHE_SERVER_PORT", self.port.to_string())
            .env("SCCACHE_IDLE_TIMEOUT", "120")
            .env("SCCACHE_RECACHE", "1");
        c
    }

    /// A generated crate big enough that its compile takes a while, and the client command that compiles it through the server.
    fn client(&self, name: &str) -> std::process::Command {
        let work = self.scratch.work();
        let src = work.join(format!("{name}.rs"));
        let body: String = (0..6000)
            .map(|i| {
                format!(
                    "pub fn f{i}(x: u64) -> u64 {{ let mut a = x; for k in 0..{} {{ a = a.wrapping_mul(31).wrapping_add(k as u64 ^ {i}); }} a }}\n",
                    i % 7 + 3
                )
            })
            .collect();
        std::fs::write(&src, body).expect("the source is written");
        let out = work.join(format!("{name}-out"));
        std::fs::create_dir_all(&out).expect("the output folder");
        let mut c = self.sccache(["rustc"]);
        c.arg("--crate-name")
            .arg(name)
            .args([
                "--crate-type",
                "lib",
                "--edition=2021",
                "--emit=dep-info,metadata,link",
                "-C",
                "opt-level=3",
            ])
            .args(["-C", "embed-bitcode=no"])
            .arg(&src)
            .arg("--out-dir")
            .arg(&out);
        c
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // The server is ours: it ends by its own request, with its own port.
        let _ = self.sccache(["--stop-server"]).output();
    }
}

#[test]
fn a_slow_compile_through_the_real_server_is_alive_and_dead_without_the_helpers_children() {
    let server = server_or_not_measured!();
    let mut client = server.client("slow").spawn().expect("the client starts");
    let id = ProcessId::of(client.id()).expect("the client runs");
    let mut most_the_helper_added = 0u64;
    // Sampled until the client ends: with the register the sum holds the compiler the server runs for this client, without it it does not.
    while client.try_wait().expect("ours").is_none() {
        let with = tree_progress_from(&OsSource::default(), id).map_or(0, |p| p.cpu_micros);
        let without = {
            let _none = use_register(&[]);
            tree_progress_from(&OsSource::default(), id).map_or(0, |p| p.cpu_micros)
        };
        most_the_helper_added = most_the_helper_added.max(with.saturating_sub(without));
    }
    assert!(
        most_the_helper_added >= 100_000,
        "the server's compiler never counted for its client (largest addition {most_the_helper_added} microseconds)"
    );
}

#[test]
fn a_stuck_client_beside_a_busy_server_is_still_found() {
    let server = server_or_not_measured!();
    // The stuck client: a stand-in named `sccache` with a compile's arguments that never sends its request.
    let scratch = Scratch::new();
    let stuck_bin = StandIn::new(&scratch.work(), "sccache")
        .sleeps(LIFE)
        .install()
        .expect("installs");
    let mut stuck = command(stuck_bin.program())
        .args(["rustc", "--crate-name", "stuck", "--out-dir"])
        .arg(scratch.work().join("nowhere"))
        .spawn()
        .expect("the stuck client starts");
    let stuck_id = ProcessId::of(stuck.id()).expect("it runs");
    // The busy server: another tree's client compiles through the same server.
    let mut busy = server
        .client("busy")
        .spawn()
        .expect("the busy client starts");
    let busy_id = ProcessId::of(busy.id()).expect("it runs");
    let (mut busy_peak, mut stuck_peak) = (0u64, 0u64);
    while busy.try_wait().expect("ours").is_none() {
        busy_peak = busy_peak
            .max(tree_progress_from(&OsSource::default(), busy_id).map_or(0, |p| p.cpu_micros));
        stuck_peak = stuck_peak
            .max(tree_progress_from(&OsSource::default(), stuck_id).map_or(0, |p| p.cpu_micros));
    }
    let _ = stuck.kill();
    wait_until("the stuck client ends", || {
        stuck.try_wait().expect("ours").is_some()
    });
    assert!(
        busy_peak >= 100_000,
        "the busy tree's compile was not seen ({busy_peak} microseconds)"
    );
    assert!(
        stuck_peak < busy_peak / 10,
        "the stuck client took the server's work for another tree: {stuck_peak} against {busy_peak} microseconds"
    );
}

/// Where the real server runs: not in the group of its starter, so a group signal cannot reach it (test 10). The server is found by the
/// port only this test's server was given (it is in its environment), never by its name: the machine's own server is not taken for it,
/// and when it cannot be found the test says so.
#[cfg(unix)]
#[test]
fn the_real_server_leaves_the_group_of_its_starter() {
    let server = server_or_not_measured!();
    let ours = paddock_proc::own::group_of(std::process::id());
    let port = server.port.to_string();
    let found = paddock_testkit::wait::poll_for(paddock_testkit::wait::HANG_GUARD, || {
        paddock_proc::own::look(Some(("SCCACHE_SERVER_PORT", port.as_str())), &[])
            .into_iter()
            .find(|row| {
                row.carries
                    && !row.zombie
                    && matches!(
                        paddock_proc::helper::os_role(row.id),
                        paddock_proc::helper::Role::Helper(_)
                    )
            })
    });
    let Some(row) = found else {
        paddock_testkit::not_measured!(
            "the test's own cache server could not be found by its port",
            "the system does not give the environment of the server (a program of the system hides it), so its group cannot be judged"
        )
    };
    assert_ne!(
        row.group, ours,
        "the server stayed in the group of its starter, where a group signal reaches it"
    );
}

/// A helper stand-in started by this test, as a program of its own: what a caller finds when a tree it names has a helper for a root.
fn lone_helper() -> (Scratch, Child, ProcessId) {
    let scratch = Scratch::new();
    let bin = scratch.work().join("bin");
    std::fs::create_dir_all(&bin).expect("the stand-in folder");
    let program = install(&bin, "sccache", None, true);
    let child = command(&program).spawn().expect("the helper starts");
    // conformance: recorded-pid — a child of this test that sleeps until the test ends it: its pid cannot be handed on
    let id = ProcessId::of(child.id()).expect("the helper runs");
    (scratch, child, id)
}

#[test]
fn a_tree_whose_root_is_a_helper_is_not_ended() {
    let (_scratch, _child, id) = lone_helper();
    let ended = kill_tree(id);
    assert_eq!(
        ended,
        vec![(id, paddock_proc::Ending::Spared)],
        "a helper that is the root of a tree was not spared"
    );
    // conformance: ordered — kill_tree has returned and a spared helper cannot end by itself
    assert!(id.confirmed_running(), "the helper was ended as a root");
    end_on_purpose(id);
}

#[test]
fn control_a_root_that_is_not_a_helper_is_ended() {
    let (_scratch, _child, id) = lone_helper();
    {
        let _none = use_register(&[]);
        kill_tree(id);
    }
    wait_until("the root ends", || id.has_ended());
}

/// A scope that ends finds what its marker names: a helper started below its child carries the marker too, and is not ended with it.
#[test]
fn a_scope_that_ends_leaves_a_helper_that_carries_its_marker() {
    let scratch = Scratch::new();
    let bin = scratch.work().join("bin");
    std::fs::create_dir_all(&bin).expect("the stand-in folder");
    let pid_file = scratch.work().join("helper.pid");
    install(&bin, "sccache", None, true);
    let leader = install(
        &bin,
        "leader",
        Some(Spawn::new("sccache").pid_file(&pid_file)),
        true,
    );
    let folder = Scratch::new();
    let scope = paddock_proc::scope::Scope::new("helper", folder.work().as_path()).expect("scope");
    let held = scope.start(command(&leader)).expect("the leader starts");
    let helper = pid_from(&pid_file);
    let summary = scope.finish();
    drop(held);
    assert!(
        summary.reports.iter().all(|r| r.id != Some(helper)),
        "the scope reported the helper as one of its members: {summary:?}"
    );
    // conformance: ordered — finish has returned: what it ends is ended, and a spared helper cannot end by itself
    assert!(helper.confirmed_running(), "the scope ended the helper");
    end_on_purpose(helper);
}

/// How a supervised child holding a helper is ended: the child itself, then the rest of its tree (a job on Windows, a guarded group
/// elsewhere).
#[derive(Clone, Copy)]
enum Way {
    Kill,
    Drop,
}

/// A supervised leader that starts a helper stand-in, ended by `way`: the helper runs on, the leader does not.
fn supervised_with_a_helper(way: Way) {
    let scratch = Scratch::new();
    let bin = scratch.work().join("bin");
    std::fs::create_dir_all(&bin).expect("the stand-in folder");
    let pid_file = scratch.work().join("helper.pid");
    install(&bin, "sccache", None, true);
    let leader = install(
        &bin,
        "leader",
        Some(Spawn::new("sccache").pid_file(&pid_file)),
        true,
    );
    let mut supervised =
        paddock_proc::Supervised::spawn(command(&leader)).expect("the leader starts");
    let leader_id = supervised.process().expect("the leader runs");
    let helper = pid_from(&pid_file);
    match way {
        Way::Kill => supervised.kill(),
        Way::Drop => drop(supervised),
    }
    wait_until("the leader ends", || leader_id.has_ended());
    // conformance: ordered — the ending is complete: the leader is gone, and a spared helper cannot end by itself
    assert!(
        helper.confirmed_running(),
        "a supervised child's ending ended the helper in its tree"
    );
    end_on_purpose(helper);
}

#[test]
fn killing_a_supervised_child_leaves_the_helper_in_its_tree() {
    supervised_with_a_helper(Way::Kill);
}

#[test]
fn dropping_a_supervised_child_leaves_the_helper_in_its_tree() {
    supervised_with_a_helper(Way::Drop);
}

#[test]
fn what_a_child_left_behind_never_names_a_helper() {
    let scratch = Scratch::new();
    let bin = scratch.work().join("bin");
    std::fs::create_dir_all(&bin).expect("the stand-in folder");
    let pid_file = scratch.work().join("helper.pid");
    install(&bin, "sccache", None, true);
    let leader = install(
        &bin,
        "leader",
        Some(Spawn::new("sccache").pid_file(&pid_file)),
        false,
    );
    let mut supervised =
        paddock_proc::Supervised::spawn(command(&leader)).expect("the leader starts");
    let helper = pid_from(&pid_file);
    assert!(supervised.wait().is_some(), "the leader did not end");
    let left = supervised.left_behind();
    assert!(
        !left.contains(&helper),
        "the helper is named as left behind, and so would be ended: {left:?}"
    );
    // The control: with the entry removed it is what the child left.
    {
        let _none = use_register(&[]);
        assert!(supervised.left_behind().contains(&helper));
    }
    drop(supervised);
    end_on_purpose(helper);
}

#[test]
fn ending_one_process_or_asking_one_to_stop_spares_a_helper() {
    let (_scratch, _child, id) = lone_helper();
    assert_eq!(paddock_proc::end(id), paddock_proc::Ending::Spared);
    assert_eq!(paddock_proc::ask_outcome(id), paddock_proc::Ending::Spared);
    // conformance: ordered — both calls have returned and a spared helper cannot end by itself
    assert!(
        id.confirmed_running(),
        "a helper was ended or asked to stop"
    );
    end_on_purpose(id);
}

#[cfg(unix)]
#[test]
fn passing_a_signal_on_does_not_reach_a_helper_that_is_the_root() {
    let (_scratch, _child, id) = lone_helper();
    let passed = paddock_proc::pass_on(id, 15);
    assert!(!passed.root, "the signal reached a helper that is the root");
    // conformance: ordered — pass_on has returned and a helper that was not signalled cannot end by itself
    assert!(id.confirmed_running(), "a helper was signalled and ended");
    end_on_purpose(id);
}

/// An update of the tool removes its old file while the server runs: the program is still the helper it was.
#[cfg(unix)]
#[test]
fn a_helper_whose_program_file_was_removed_is_still_a_helper() {
    let (scratch, _child, id) = lone_helper();
    assert!(paddock_proc::helper::is_helper(id));
    std::fs::remove_file(scratch.work().join("bin").join("sccache")).expect("the file goes");
    assert!(
        paddock_proc::helper::is_helper(id),
        "a helper whose file is gone is not known, and would be ended: program {:?}",
        paddock_proc::program_name(id)
    );
    // conformance: ordered — only the file went, the process still runs
    assert!(id.confirmed_running());
    end_on_purpose(id);
}

/// N1: a step whose own command is the helper (a foreground cache server under `run`) is the step's own program, ended by `kill_held`.
#[test]
fn a_helper_that_this_process_started_is_ended_through_kill_held() {
    let (_scratch, mut child, id) = lone_helper();
    let held = paddock_proc::Held::child(&mut child).expect("the helper runs and is not reaped");
    assert_eq!(held.id(), id);
    let ended = paddock_proc::kill_held(held);
    assert_eq!(
        ended.first(),
        Some(&(id, paddock_proc::Ending::Ended)),
        "{ended:?}"
    );
    wait_until("the helper ends", || id.has_ended());
    let _ = child.wait();
}

/// N5: `terminate` of a helper that was only found says `Spared`, never `Killed`, and the helper runs on.
#[test]
fn terminating_a_found_helper_says_spared_and_ends_nothing() {
    let (_scratch, _child, id) = lone_helper();
    let said = paddock_proc::terminate(id, paddock_testkit::wait::HANG_GUARD);
    assert_eq!(said, paddock_proc::Terminated::Spared);
    // conformance: ordered — terminate has returned and a spared helper cannot end by itself
    assert!(id.confirmed_running());
    end_on_purpose(id);
}

/// B: a registered helper that is found stopped (our own death between two signals of an ending left it so) runs again at the next
/// ending of its group. The stand-in stops itself.
#[cfg(unix)]
#[test]
fn a_helper_found_stopped_runs_again_when_its_group_is_ended() {
    let mut g = group_with(false, true);
    wait_until("the leader has exited", || {
        g.leader.try_wait().expect("the leader is ours").is_some()
    });
    assert!(paddock_proc::statewait::wait_state(
        g.helper,
        paddock_testkit::wait::HANG_GUARD,
        |s| s == paddock_proc::RunState::Stopped
    ));
    kill_tree(g.leader_id);
    assert!(paddock_proc::statewait::wait_state(
        g.helper,
        paddock_testkit::wait::HANG_GUARD,
        |s| s != paddock_proc::RunState::Stopped
    ));
    // conformance: ordered — the helper left the stopped state by the signal of the ending, and was never ended
    assert!(g.helper.confirmed_running());
    end_on_purpose(g.helper);
}
