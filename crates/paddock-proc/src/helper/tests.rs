//! The register of helper programs: its generated table, how a command line is judged, the filter in the two listings, and what a
//! helper's work counts for. The processes are made up (a table with command lines and CPU times), so nothing here looks at the machine
//! and nothing depends on time; the same walk against real processes is `tests/it/helpers.rs`.

use super::*;
use crate::identity::StartTime;
use crate::usage::{CpuSample, ProcEntry, ProcessSource, Table, table_from, tree_progress_from};
use std::collections::HashMap;

fn cl(args: &[&str]) -> CommandLine {
    CommandLine::new(args.iter().copied())
}

// ---- the generated table (test 19, library half) ----

/// Rust source of the table that `docs/known-helpers.toml` says (empty when the repository has no such file).
fn table_source(file: Option<&str>) -> String {
    let mut out = String::from(
        "// Generated from docs/known-helpers.toml by `generated_known_helpers`. Do not edit: PADDOCK_WRITE_TS=1 cargo test -p paddock-proc --lib generated.\n",
    );
    let helpers = file.map_or_else(Vec::new, |text| {
        let doc: toml::Table = text.parse().expect("docs/known-helpers.toml is TOML");
        doc.get("helper")
            .and_then(toml::Value::as_array)
            .cloned()
            .unwrap_or_default()
    });
    if helpers.is_empty() {
        out.push_str("use super::HelperDef;\n\npub(super) const KNOWN: &[HelperDef] = &[];\n");
        return out;
    }
    out.push_str("use super::{Args, ClientDef, HelperDef};\n\n#[rustfmt::skip]\npub(super) const KNOWN: &[HelperDef] = &[\n");
    for h in &helpers {
        let text = |t: &toml::Value, key: &str| {
            t.get(key)
                .and_then(toml::Value::as_str)
                .unwrap_or_else(|| panic!("a helper entry has no `{key}`"))
                .to_owned()
        };
        let args = |name: &str| match name {
            "none" => "Args::None",
            "some" => "Args::Some",
            "any" => "Args::Any",
            other => panic!("`args` is none, some or any, not {other}"),
        };
        out.push_str("    HelperDef {\n");
        out.push_str(&format!("        id: {:?},\n", text(h, "id")));
        out.push_str(&format!("        program: {:?},\n", text(h, "program")));
        out.push_str(&format!("        args: {},\n", args(&text(h, "args"))));
        out.push_str("        clients: &[\n");
        for c in h
            .get("clients")
            .and_then(toml::Value::as_array)
            .expect("a helper entry has `clients`")
        {
            out.push_str(&format!(
                "            ClientDef {{ program: {:?}, args: {} }},\n",
                text(c, "program"),
                args(&text(c, "args"))
            ));
        }
        out.push_str("        ],\n    },\n");
    }
    out.push_str("];\n");
    out
}

#[test]
fn generated_known_helpers() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let file = std::fs::read_to_string(root.join("docs/known-helpers.toml")).ok();
    let want = table_source(file.as_deref());
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/known_helpers.rs");
    if std::env::var_os("PADDOCK_WRITE_TS").is_some() {
        std::fs::write(&path, &want).expect("the table is written");
    }
    let have = std::fs::read_to_string(&path).expect("src/known_helpers.rs exists");
    assert_eq!(
        have, want,
        "src/known_helpers.rs is stale: PADDOCK_WRITE_TS=1 cargo test -p paddock-proc --lib generated"
    );
}

#[test]
fn a_repository_without_the_file_has_no_helpers() {
    assert!(table_source(None).contains("KNOWN: &[HelperDef] = &[];"));
}

#[test]
fn the_built_in_register_knows_both_entries() {
    let ids: Vec<&str> = known_helpers().iter().map(|h| h.id).collect();
    assert_eq!(ids, ["compile-cache-server", "mspdbsrv"]);
}

// ---- how a command line is judged ----

#[test]
fn the_cache_server_is_told_from_its_clients_by_its_arguments() {
    assert_eq!(
        role(&cl(&["/opt/bin/sccache"])),
        Role::Helper("compile-cache-server")
    );
    assert_eq!(
        role(&cl(&["/opt/bin/sccache", "rustc", "--crate-name", "a"])),
        Role::Client("compile-cache-server")
    );
    // The program's name is read the way each OS writes it.
    assert_eq!(
        role(&cl(&[r"C:\Tools\SCCACHE.EXE"])),
        Role::Helper("compile-cache-server")
    );
}

#[test]
fn mspdbsrv_is_a_helper_whatever_its_command_line_and_has_no_clients() {
    assert_eq!(
        role(&cl(&["mspdbsrv.exe", "-start", "-spawn"])),
        Role::Helper("mspdbsrv")
    );
    // The linker and the compiler only use it: reading their command lines would cost and count for nothing.
    assert_eq!(role(&cl(&["link.exe", "/OUT:a.exe"])), Role::Other);
    assert_eq!(role(&cl(&["CL.EXE"])), Role::Other);
}

#[test]
fn another_program_is_neither() {
    assert_eq!(role(&cl(&["rustc", "--crate-name", "a"])), Role::Other);
    assert_eq!(role(&CommandLine::new(Vec::<&str>::new())), Role::Other);
    // A name that merely contains a helper's.
    assert_eq!(role(&cl(&["sccache-dist"])), Role::Other);
}

#[test]
fn a_command_line_is_never_printed() {
    let secret = cl(&["sccache", "--token", "hunter2"]);
    let shown = format!("{secret:?}");
    assert!(
        !shown.contains("hunter2") && !shown.contains("sccache"),
        "{shown}"
    );
}

#[test]
fn work_belongs_to_the_client_that_names_the_same_unit() {
    let client = cl(&[
        "sccache",
        "rustc",
        "--crate-name",
        "a",
        "--out-dir",
        "/t/x",
        "-C",
        "debuginfo=0",
    ]);
    assert!(cl(&["rustc", "--crate-name", "a", "--out-dir=/t/x"]).is_work_for(&client));
    assert!(!cl(&["rustc", "--crate-name", "b", "--out-dir", "/t/x"]).is_work_for(&client));
    assert!(!cl(&["rustc", "--crate-name", "a", "--out-dir", "/t/y"]).is_work_for(&client));
    // A command line that names no unit counts for nobody, even beside a client that names none either.
    assert!(!cl(&["rustc", "--version"]).is_work_for(&cl(&["sccache", "rustc", "--version"])));
}

// ---- a made-up machine ----

struct Proc {
    parent: u32,
    argv: Option<&'static [&'static str]>,
    cpu: u64,
}

/// Process N started at N microseconds, so a child (a higher pid) starts after its parent.
struct Machine(
    HashMap<u32, Proc>,
    std::cell::Cell<u32>,
    /// The pids whose command line was read, in order.
    std::cell::RefCell<Vec<u32>>,
    /// The program file of a process whose file is not what its argument 0 says (`exec -a`).
    HashMap<u32, &'static str>,
);

impl Machine {
    fn of(procs: &[(u32, u32, Option<&'static [&'static str]>, u64)]) -> Machine {
        Machine(
            procs
                .iter()
                .map(|(pid, parent, argv, cpu)| {
                    (
                        *pid,
                        Proc {
                            parent: *parent,
                            argv: *argv,
                            cpu: *cpu,
                        },
                    )
                })
                .collect(),
            std::cell::Cell::new(0),
            std::cell::RefCell::new(Vec::new()),
            HashMap::new(),
        )
    }

    /// The same machine where process `pid` runs the program file `file`, whatever its argument 0 says.
    fn runs_file(mut self, pid: u32, file: &'static str) -> Machine {
        self.3.insert(pid, file);
        self
    }
}

fn start(pid: u32) -> StartTime {
    StartTime::from_micros(u64::from(pid))
}

fn id(pid: u32) -> ProcessId {
    ProcessId::new(pid, start(pid))
}

impl ProcessSource for Machine {
    fn memory(&self, pid: u32) -> Option<u64> {
        self.0.contains_key(&pid).then_some(1)
    }
    fn listed_children(&self, pid: u32) -> Vec<u32> {
        let mut kids: Vec<u32> = self
            .0
            .iter()
            .filter(|(_, p)| p.parent == pid)
            .map(|(k, _)| *k)
            .collect();
        kids.sort_unstable();
        kids
    }
    fn started(&self, pid: u32) -> Option<StartTime> {
        self.0.contains_key(&pid).then(|| start(pid))
    }
    fn cpu_sample(&self, pid: u32) -> Option<CpuSample> {
        let p = self.0.get(&pid)?;
        Some(CpuSample {
            micros: p.cpu,
            started: Some(start(pid)),
            stopped: None,
            waited_micros: None,
            io: None,
            threads: None,
        })
    }
    fn table(&self) -> Table {
        self.1.set(self.1.get() + 1);
        table_from(self.0.iter().map(|(pid, p)| ProcEntry {
            pid: *pid,
            parent: Some(p.parent),
            rss: 0,
            started: Some(start(*pid)),
            is_thread: false,
        }))
    }
    fn command_line(&self, id: ProcessId) -> Option<CommandLine> {
        self.2.borrow_mut().push(id.pid());
        let argv = self.0.get(&id.pid())?.argv?;
        let mut line = CommandLine::new(argv);
        if let Some(file) = self.3.get(&id.pid()) {
            line = CommandLine::new(std::iter::once(*file).chain(argv.iter().skip(1).copied()));
        }
        Some(line)
    }
    fn program_file(&self, id: ProcessId) -> Option<String> {
        if let Some(file) = self.3.get(&id.pid()) {
            return Some((*file).to_owned());
        }
        let first = self.0.get(&id.pid())?.argv?.first()?;
        Some(first.rsplit('/').next().unwrap_or(first).to_owned())
    }
}

const SERVER: &[&str] = &["/h/sccache"];
const CLIENT_A: &[&str] = &[
    "/h/sccache",
    "rustc",
    "--crate-name",
    "a",
    "--out-dir",
    "/t",
];
const CLIENT_B: &[&str] = &[
    "/h/sccache",
    "rustc",
    "--crate-name",
    "b",
    "--out-dir",
    "/t",
];
const COMPILE_A: &[&str] = &["/h/rustc", "--crate-name", "a", "--out-dir", "/t"];
const COMPILE_B: &[&str] = &["/h/rustc", "--crate-name", "b", "--out-dir", "/t"];
const TEST: &[&str] = &["/h/test-binary", "--exact", "it"];

#[test]
fn a_listing_leaves_a_helper_out_and_what_runs_below_it() {
    // 10 the test, 11 a server it started and that is still its child (Windows keeps parents), 12 the server's compiler.
    let m = Machine::of(&[
        (10, 1, Some(TEST), 0),
        (11, 10, Some(SERVER), 0),
        (12, 11, Some(COMPILE_A), 5),
    ]);
    assert!(
        m.children(id(10)).is_empty(),
        "the helper is not a child of ours"
    );
    assert_eq!(
        m.children_with_helpers(id(10)),
        [id(11)],
        "the raw listing still has it"
    );
    let table = m.table();
    assert!(crate::usage::descendants_with(&table, id(10), |i| m.role(i)).is_empty());
}

#[test]
fn control_with_the_entry_removed_the_helper_is_a_child_again() {
    let m = Machine::of(&[(10, 1, Some(TEST), 0), (11, 10, Some(SERVER), 0)]);
    let _removed = use_register(&[]);
    assert_eq!(m.children(id(10)), [id(11)]);
}

#[test]
fn a_command_line_that_cannot_be_read_is_not_known_and_is_never_a_helper() {
    let m = Machine::of(&[(10, 1, Some(TEST), 0), (11, 10, None, 0)]);
    assert_eq!(m.children(id(10)), [id(11)]);
    assert_eq!(m.role(id(11)), Role::Other);
}

// ---- what a helper's work counts for ----

fn progress(m: &Machine, root: u32) -> u64 {
    tree_progress_from(m, id(root))
        .expect("the root is there")
        .cpu_micros
}

/// 10 the test (its own CPU 1), 20 its client, 30 the server (CPU 1000: never counted) with 31 the compiler for A and 32 for B, and 40 the
/// test of another tree with its client 41 (CPU 1) for B.
fn busy_server() -> Machine {
    Machine::of(&[
        (10, 1, Some(TEST), 1),
        (20, 10, Some(CLIENT_A), 1),
        (30, 1, Some(SERVER), 1000),
        (31, 30, Some(COMPILE_A), 100),
        (32, 30, Some(COMPILE_B), 10_000),
        (40, 1, Some(TEST), 1),
        (41, 40, Some(CLIENT_B), 1),
    ])
}

#[test]
fn a_slow_compile_through_the_server_counts_for_the_client_that_waits_for_it() {
    let m = busy_server();
    // 1 (test) + 1 (client) + 100 (its compiler): the server's own time and the other tree's compiler are not ours.
    assert_eq!(progress(&m, 10), 102);
    // Tree 40 gets the compiler it waits for.
    assert_eq!(progress(&m, 40), 10_002);
}

#[test]
fn without_the_helpers_children_in_the_sum_the_same_tree_looks_idle() {
    let m = busy_server();
    // The tree 10 beside a machine where the compiler of A is not there (the client's request is not served): only its own time.
    let idle = Machine::of(&[
        (10, 1, Some(TEST), 1),
        (20, 10, Some(CLIENT_A), 1),
        (30, 1, Some(SERVER), 1000),
        (32, 30, Some(COMPILE_B), 10_000),
    ]);
    assert_eq!(
        progress(&idle, 10),
        2,
        "a stuck client beside a busy server is still found"
    );
    assert!(progress(&m, 10) > progress(&idle, 10));
}

#[test]
fn the_servers_work_counts_only_while_a_client_is_alive_in_the_tree() {
    let m = Machine::of(&[
        (10, 1, Some(TEST), 1),
        (30, 1, Some(SERVER), 1000),
        (31, 30, Some(COMPILE_A), 100),
    ]);
    assert_eq!(progress(&m, 10), 1);
}

#[test]
fn a_helper_inside_the_tree_adds_nothing_of_its_own() {
    // The server is a child of the test (Windows), with the compiler of the client beside it.
    let m = Machine::of(&[
        (10, 1, Some(TEST), 1),
        (20, 10, Some(CLIENT_A), 1),
        (30, 10, Some(SERVER), 1000),
        (31, 30, Some(COMPILE_A), 100),
    ]);
    assert_eq!(progress(&m, 10), 102);
}

#[test]
fn with_the_entry_removed_the_servers_time_is_ours_and_its_compilers_are_walked() {
    let m = Machine::of(&[
        (10, 1, Some(TEST), 1),
        (30, 10, Some(SERVER), 1000),
        (31, 30, Some(COMPILE_A), 100),
    ]);
    let _removed = use_register(&[]);
    assert_eq!(progress(&m, 10), 1101);
}

#[test]
fn memory_never_counts_a_helper_or_what_runs_below_it() {
    let m = Machine::of(&[
        (10, 1, Some(TEST), 0),
        (30, 10, Some(SERVER), 0),
        (31, 30, Some(COMPILE_A), 0),
    ]);
    assert_eq!(crate::usage::tree_memory_from(&m, id(10)), 1);
}

// ---- one listing (test 11) ----

/// The parent-link walks in a source text: each place that reads a row's parent to build a tree or lists children by parent.
fn walks_in(text: &str) -> usize {
    [
        "row.parent",
        "listed_children(",
        "children_with_helpers(",
        "direct_children(",
    ]
    .iter()
    .map(|m| text.matches(m).count())
    .sum()
}

/// Every source file of this crate, with its text, except the tests.
fn sources() -> Vec<(String, String)> {
    fn visit(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
        for e in std::fs::read_dir(dir)
            .expect("the source folder is there")
            .flatten()
        {
            let path = e.path();
            if path.is_dir() {
                visit(&path, out);
            } else if path.extension().is_some_and(|x| x == "rs")
                && !path.to_string_lossy().ends_with("tests.rs")
            {
                let text = std::fs::read_to_string(&path).expect("a source file is readable");
                out.push((path.to_string_lossy().into_owned(), text));
            }
        }
    }
    let mut out = Vec::new();
    visit(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut out,
    );
    out
}

/// The files that may hold a parent-link walk, and how many places each: `usage.rs` (the two listings, the third, the table reader), the
/// sources that only name the raw listing in prose are counted too, so a new one is a deliberate edit of this table.
fn allowed_walks(file: &str) -> usize {
    match file.rsplit('/').next().unwrap_or(file) {
        "usage.rs" => usize::MAX,
        // `owner.rs` judges one row's parent against the owner (no tree is built); `look.rs` has a made-up source in its tests.
        "owner.rs" | "look.rs" => 1,
        _ => 0,
    }
}

#[test]
fn no_other_parent_link_walk_exists_in_this_crate() {
    let extra: Vec<String> = sources()
        .into_iter()
        .filter(|(file, text)| walks_in(text) > allowed_walks(file))
        .map(|(file, _)| file)
        .collect();
    assert!(
        extra.is_empty(),
        "another walk over parent links: {extra:?}"
    );
}

#[test]
fn control_a_planted_second_walk_is_found() {
    assert!(walks_in("let kids = table.iter().filter(|(_, row)| row.parent == Some(p));") > 0);
}

#[test]
fn no_kill_set_is_built_from_the_third_listing() {
    let used: Vec<String> = sources()
        .into_iter()
        .filter(|(file, text)| {
            !file.ends_with("helper.rs")
                && !file.ends_with("usage.rs")
                && !file.ends_with("lib.rs")
                && text.contains("helper_subtree")
        })
        .map(|(file, _)| file)
        .collect();
    assert!(
        used.is_empty(),
        "helper_subtree outside the register and the sums: {used:?}"
    );
}

// ---- real processes: the identity of a reading, and a job's member list ----

#[test]
fn a_command_line_is_read_only_for_the_process_it_names() {
    let me = ProcessId::of(std::process::id()).expect("this process runs");
    let ours = read(me).expect("the command line of this test is readable");
    assert!(ours.program().is_some());
    // The same pid with another start time names no process of ours (a pid handed on): nothing is read.
    let stranger = ProcessId::new(
        me.pid(),
        StartTime::from_micros(me.started().as_micros().wrapping_add(3_600_000_000)),
    );
    assert!(read(stranger).is_none());
}

/// A stand-in `sccache` with no arguments (the register's cache server) and a plain sleeper, both ours.
fn helper_and_sleeper() -> (
    std::process::Child,
    ProcessId,
    std::process::Child,
    ProcessId,
    paddock_testkit::Scratch,
) {
    let scratch = paddock_testkit::Scratch::new();
    let life = paddock_testkit::stand_in::MAX_SLEEP;
    let server = paddock_testkit::StandIn::new(&scratch.work(), "sccache")
        .sleeps(life)
        .install()
        .expect("installs");
    let sleeper = paddock_testkit::StandIn::new(&scratch.work(), "sleeper")
        .sleeps(life)
        .install()
        .expect("installs");
    let start = |p: &std::path::Path| {
        let child = crate::command(p).spawn().expect("starts");
        let id = ProcessId::of(child.id()).expect("runs");
        (child, id)
    };
    let (h, hid) = start(server.program());
    let (s, sid) = start(sleeper.program());
    (h, hid, s, sid, scratch)
}

#[test]
fn a_member_list_that_names_a_helper_does_not_end_it() {
    let (mut helper, helper_id, mut root, root_id, _scratch) = helper_and_sleeper();
    // A Windows job lists its members itself: no listing of ours is walked, so the filter has to be applied to the list.
    crate::tree::kill_tree_on(&crate::tree::RealOs, root_id, true, Some(vec![helper_id]));
    paddock_testkit::wait::wait_until("the root ends", || root.try_wait().expect("ours").is_some());
    assert!(
        helper_id.confirmed_running(),
        "the helper was ended as a member of the job"
    );
    {
        let _none = use_register(&[]);
        crate::tree::kill_tree_on(&crate::tree::RealOs, helper_id, true, None);
    }
    paddock_testkit::wait::wait_until("the helper ends once it is no helper", || {
        helper.try_wait().expect("ours").is_some()
    });
}

#[test]
fn the_process_table_is_read_only_while_a_client_is_in_the_tree() {
    let none = Machine::of(&[
        (10, 1, Some(TEST), 1),
        (30, 1, Some(SERVER), 1000),
        (31, 30, Some(COMPILE_A), 100),
    ]);
    assert_eq!(progress(&none, 10), 1);
    assert_eq!(
        none.1.get(),
        0,
        "a tree with no client of a helper reads the whole table"
    );
    let with = busy_server();
    let _ = progress(&with, 10);
    assert_eq!(with.1.get(), 1, "one table read for the helper pass");
}

// ---- the readers of a command line, one per OS, over their texts ----

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

#[test]
fn a_windows_command_line_is_split_the_way_the_system_splits_it() {
    let split = |s: &str| -> Vec<String> {
        crate::sys::split_windows_command_line(&wide(s))
            .into_iter()
            .map(|a| String::from_utf16_lossy(&a))
            .collect()
    };
    assert_eq!(
        split(r#"C:\bin\sccache.exe rustc --crate-name a"#),
        [r"C:\bin\sccache.exe", "rustc", "--crate-name", "a"]
    );
    assert_eq!(
        split(r#""C:\Program Files\x.exe" "a b" c"#),
        [r"C:\Program Files\x.exe", "a b", "c"]
    );
    assert_eq!(
        split(r#"p "a\"b" \\"c d\\" e"#),
        ["p", r#"a"b"#, r"\c d\", "e"]
    );
    assert_eq!(split("  p  "), ["p"]);
    assert!(split("").is_empty());
}

#[test]
fn a_nul_separated_command_line_gives_its_arguments() {
    let args = |raw: &[u8], n| crate::sys::split_nul_arguments(raw, n);
    assert_eq!(
        args(b"sccache\0rustc\0", usize::MAX),
        Some(vec![b"sccache".to_vec(), b"rustc".to_vec()])
    );
    assert_eq!(args(b"", usize::MAX), None);
    // The text of a macOS KERN_PROCARGS2: count, the executable's path, padding, then that many arguments, then the environment.
    let mut buf = 2i32.to_ne_bytes().to_vec();
    buf.extend_from_slice(b"/opt/sccache\0\0\0sccache\0rustc\0HOME=/x\0");
    assert_eq!(
        crate::sys::procargs2_arguments(&buf),
        Some(vec![b"sccache".to_vec(), b"rustc".to_vec()])
    );
    assert_eq!(crate::sys::procargs2_arguments(&[1, 0]), None);
}

#[test]
fn this_process_reads_its_own_command_line_on_every_os() {
    let argv = crate::sys::command_line_of(std::process::id())
        .expect("the OS gives a process its own command line");
    let me = std::env::current_exe().expect("a path");
    let program = CommandLine::new(argv).program().expect("a program");
    assert_eq!(
        Some(program),
        me.file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
    );
}

// ---- review of part 7: the program file decides, the unit names its folder, the reads are few ----

#[test]
fn the_program_file_decides_what_a_process_is_and_argument_zero_never_does() {
    // A program that says it is the server (argument 0) but whose file is another: not a helper.
    let liar = Machine::of(&[(10, 1, Some(TEST), 1), (30, 1, Some(SERVER), 1000)])
        .runs_file(30, "someone-else");
    assert_eq!(liar.role(id(30)), Role::Other);
    // The real server under another argument 0 (a starter that chose it): still the helper.
    let renamed = Machine::of(&[(30, 1, Some(&["/h/a-name"]), 1000)]).runs_file(30, "sccache");
    assert_eq!(renamed.role(id(30)), Role::Helper("compile-cache-server"));
    // With the entry removed it is neither.
    let _none = use_register(&[]);
    assert_eq!(renamed.role(id(30)), Role::Other);
}

#[test]
fn a_relative_output_name_means_the_folder_of_its_process_and_two_folders_are_two_units() {
    let at = |dir: &str, args: &[&str]| {
        CommandLine::new(args.iter().copied()).in_folder(Some(dir.into()))
    };
    let a = at("/w/one", &["sccache", "cc", "-c", "x.c", "-o", "x.o"]);
    let same = at("/w/one", &["cc", "-c", "x.c", "-o", "x.o"]);
    let other = at("/w/two", &["cc", "-c", "x.c", "-o", "x.o"]);
    assert!(same.is_work_for(&a));
    assert!(
        !other.is_work_for(&a),
        "another worktree's compile of the same name counted"
    );
    // A relative name with no folder known names no unit: it counts for nobody.
    let blind = CommandLine::new(["cc", "-c", "x.c", "-o", "x.o"]);
    assert!(!blind.names_a_unit());
    assert!(!blind.is_work_for(&blind));
}

#[test]
fn the_msvc_output_flags_and_the_source_file_name_a_unit() {
    let at = |args: &[&str]| CommandLine::new(args.iter().copied()).in_folder(Some("/w".into()));
    let cl_a = at(&["cl", "/c", "/Fo/t/a.obj", "a.c"]);
    let cl_same = at(&["cl", "/c", "-Fo/t/a.obj", "a.c"]);
    assert!(cl_a.names_a_unit());
    assert_eq!(cl_same.unit_key(), cl_a.unit_key());
    // The source file with no output name still names a unit, once its folder is known.
    assert!(at(&["cc", "-c", "a.c"]).names_a_unit());
    assert!(!cl(&["sccache", "--show-stats"]).names_a_unit());
}

#[test]
fn a_client_that_names_no_unit_does_not_start_the_pass() {
    let m = Machine::of(&[
        (10, 1, Some(TEST), 1),
        (20, 10, Some(&["/h/sccache", "--show-stats"]), 1),
        (30, 1, Some(SERVER), 1000),
        (31, 30, Some(COMPILE_A), 100),
    ]);
    assert_eq!(progress(&m, 10), 2);
    assert_eq!(
        m.1.get(),
        0,
        "a client with no unit made the pass read the table"
    );
}

#[test]
fn only_a_program_the_register_names_has_its_command_line_read() {
    let m = busy_server();
    let _ = progress(&m, 10);
    let read = m.2.borrow().clone();
    // The tests and their own children are judged by their file names alone; the compilers below the server are read to match their unit.
    for pid in [10, 40] {
        assert!(
            !read.contains(&pid),
            "the command line of process {pid} was read: {read:?}"
        );
    }
    // The budget (rule 85): a program that is not in the register is never read; of those that are, the clients and the server once for
    // the walk and once for the pass, and the compilers below the server once.
    assert!(read.len() <= 7, "{read:?}");
}

// ---- the readers never panic and are bounded (P3-1) ----

#[test]
fn the_command_line_readers_survive_hostile_bytes_and_keep_a_bound() {
    let procargs: &[u8] = b"\x02\0\0\0/bin/prog\0\0\0prog\0--flag\0";
    let nul: &[u8] = b"sccache\0rustc\0--crate-name\0a\0";
    paddock_testkit::assert_never_panics(&[procargs, nul], |b| {
        let _ = crate::sys::procargs2_arguments(b);
        let _ = crate::sys::split_nul_arguments(b, usize::MAX);
        let _ = crate::sys::split_nul_arguments(b, 1);
        let wide: Vec<u16> = b
            .iter()
            .map(|x| u16::from(*x) | (u16::from(*x) << 8))
            .collect();
        let _ = crate::sys::split_windows_command_line(&wide);
    });
    // Very many arguments are cut, whichever reader gave them.
    let many = "a\0".repeat(100_000);
    let kept = crate::sys::split_nul_arguments(many.as_bytes(), usize::MAX).expect("arguments");
    assert!(kept.len() <= 8192, "{} arguments kept", kept.len());
    let wide: Vec<u16> = "a ".repeat(100_000).encode_utf16().collect();
    assert!(crate::sys::split_windows_command_line(&wide).len() <= 8192);
}

#[cfg(unix)]
#[test]
fn a_group_end_goes_on_until_a_pass_finds_nobody_and_a_member_started_meanwhile_is_found() {
    use std::cell::RefCell;
    let (a, b, c) = (id(21), id(22), id(23));
    // Pass 1 finds the leader (21) and a member (22), in that order of the listing; pass 2 finds 23, which 22 started before it ended.
    let passes = RefCell::new(vec![vec![a, b], vec![c], vec![]].into_iter());
    let ended = RefCell::new(Vec::new());
    let sent = crate::sys::end_in_passes(
        21,
        || passes.borrow_mut().next(),
        |m| {
            ended.borrow_mut().push(m.pid());
            true
        },
    );
    assert!(sent);
    // The leader goes last in its pass, and the member started in between is ended by the next one.
    assert_eq!(*ended.borrow(), vec![22, 21, 23]);
    // Without a helper the end is one plain group signal and no pass runs: nobody listed, nothing sent.
    assert!(!crate::sys::end_in_passes(
        21,
        || Some(Vec::new()),
        |_| true
    ));
    // A program that never stops starting the next one is left to the bound, never a loop without end.
    let mut calls = 0;
    crate::sys::end_in_passes(
        21,
        || {
            calls += 1;
            Some(vec![b])
        },
        |_| true,
    );
    assert!(calls <= 16, "{calls} passes");
}

#[test]
fn a_compile_the_server_gave_an_output_name_still_counts_for_the_client_that_did_not() {
    // `cc -c a.c`: the server adds `-o` for its compiler, so the keys differ, and every name the client gave is still the compiler's.
    let at = |args: &[&str]| CommandLine::new(args.iter().copied()).in_folder(Some("/w".into()));
    let client = at(&["sccache", "cc", "-c", "a.c"]);
    let compile = at(&["cc", "-c", "a.c", "-o", "/tmp/sccache/x.o"]);
    assert!(compile.is_work_for(&client));
    // Another source file is another unit.
    assert!(!at(&["cc", "-c", "b.c", "-o", "/tmp/y.o"]).is_work_for(&client));
    // Without a working folder a relative source names no unit at all.
    assert!(!CommandLine::new(["sccache", "cc", "-c", "a.c"]).names_a_unit());
}

#[cfg(unix)]
#[test]
fn the_saved_executable_path_names_a_program_whose_file_is_gone() {
    // KERN_PROCARGS2: an int count, the executable path saved at exec, padding NULs, then the arguments (argument 0 is the starter's).
    let buf: &[u8] = b"\x02\0\0\0/opt/tools/sccache\0\0\0liar\0--flag\0";
    assert_eq!(
        crate::sys::exec_path_in(buf),
        Some(std::path::PathBuf::from("/opt/tools/sccache"))
    );
    assert_eq!(crate::sys::exec_path_in(b"\x02\0\0\0"), None);
    paddock_testkit::assert_never_panics(&[buf], |b| {
        let _ = crate::sys::exec_path_in(b);
    });
}
