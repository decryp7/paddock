//! A plugin process supervised by the host, against the fake plugin: imports stream back with credits, a crash,
//! a panic or a hang is a failure attributed to the plugin (and quarantines it when it repeats), typed errors are
//! not, settings are restored after a restart, annotators read the events through callbacks, path arguments need
//! a grant, and the normal process refuses the operations of the elevated one.

use debrief_core::guard::Budgets;
use debrief_core::plugin::annotate::AnnotationsRequest;
use debrief_core::plugin::tools::{NoTasks, PathAccess, PathKind, PathPolicy, TaskSink, ToolCtx, ToolError, ToolTask, Waiter};
use debrief_core::plugin::PluginStatus;
use debrief_core::workspace::{ImportProgress, NOT_IMPORTED};
use debrief_core::{PluginRegistry, Profile, Workspace};
use debrief_ipc::waiting::Sooner;
use debrief_ipc::IpcError;
use debrief_plugin_api::protocol::PluginRequest;
use debrief_plugin_host::{Builtins, Patience};
use paddock_proc::{Presence, ProcessId};
use paddock_testkit::HANG_GUARD;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const ID: &str = "test.fake";

fn builtins() -> Builtins {
    let b = Builtins::load(Path::new(env!("CARGO_BIN_EXE_debrief-plugin-host-fake")));
    assert!(b.problem().is_none(), "{:?}", b.problem());
    b
}

fn registry(b: &Builtins) -> PluginRegistry {
    let mut r = PluginRegistry::new();
    for p in b.plugins() {
        r.install_shared(p).unwrap();
    }
    r.resolve();
    r
}

fn workspace(b: &Builtins) -> Workspace {
    Workspace::with_registry(Profile::default_profile(), registry(b)).unwrap()
}

/// A file whose first line makes the fake importer pick it.
fn file(dir: &Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, format!("#fake\n{body}\n")).unwrap();
    p
}

fn pid(r: &PluginRegistry) -> u64 {
    r.tools()
        .invoke("fake.tool", "pid", json!({}), &ToolCtx::new(None, Arc::new(NoTasks)))
        .unwrap()
        .as_u64()
        .unwrap()
}

fn process_of(ws: &Workspace) -> ProcessId {
    ProcessId::of(pid(ws.registry()) as u32).expect("the plugin's process runs")
}

#[test]
fn imports_stream_back_and_annotators_read_through_the_host() {
    let b = builtins();
    let dir = tempfile::tempdir().unwrap();
    let mut ws = workspace(&b);
    ws.open(&[file(dir.path(), "a.log", "hello\nworld")]).unwrap();
    assert_eq!(ws.records().len(), 2);
    assert_eq!(ws.summary().sources[0].importer, "fake");
    // Identity fields and problems cross the contract (ADR 0020).
    assert_eq!(ws.registry().importers().find("fake").unwrap().identity_fields(), ["Host", "App"]);
    let mut ws = workspace(&b);
    ws.open(&[file(
        dir.path(),
        "p.log",
        "one
?bad
?worse
two",
    )])
    .unwrap();
    assert_eq!(ws.records().len(), 2);
    let problems = &ws.summary().sources[0].problems;
    let p = problems
        .iter()
        .find(|p| p.kind == debrief_plugin_api::problems::ProblemKind::LineNotParsed)
        .expect("the plugin's problems");
    assert_eq!((p.count, p.sample_lines.clone()), (2, vec![3, 4]));
    // More records than one item holds, over several credits.
    let mut ws = workspace(&b);
    ws.open(&[file(dir.path(), "many.log", "many 20000")]).unwrap();
    assert_eq!(ws.records().len(), 20_000);
    let notes = ws.annotations(&AnnotationsRequest::default());
    let seen = notes.iter().find(|a| a.kind == "test.fake/seen").expect("the annotator ran");
    assert!(seen.label.starts_with("1000 events"), "{}", seen.label);
}

#[test]
fn crashes_and_panics_count_against_the_plugin_and_restart_its_process() {
    let b = builtins();
    let dir = tempfile::tempdir().unwrap();
    let mut ws = workspace(&b);
    let r_pid = |ws: &Workspace| pid(ws.registry());
    let first = r_pid(&ws);
    // A typed failure is just an error.
    let _ = ws.open(&[file(dir.path(), "fail.log", "fail")]);
    let info = ws.summary().plugins.into_iter().find(|p| p.id == ID).unwrap();
    assert_eq!(info.failures, 0, "{info:?}");
    // A crash fails the import and counts; the next call runs in a fresh process.
    let _ = ws.open(&[file(dir.path(), "crash.log", "crash")]);
    let info = ws.summary().plugins.into_iter().find(|p| p.id == ID).unwrap();
    assert_eq!(info.failures, 1, "{info:?}");
    assert!(info.last_error.unwrap_or_default().contains("crashed"));
    let second = r_pid(&ws);
    assert_ne!(first, second, "restarted");
    // A panic inside the plugin's code is contained in its process, counted, and the process restarted.
    let _ = ws.open(&[file(dir.path(), "panic.log", "panic")]);
    let info = ws.summary().plugins.into_iter().find(|p| p.id == ID).unwrap();
    assert_eq!(info.failures, 2, "{info:?}");
    assert_ne!(r_pid(&ws), second);
    // A third failure quarantines the plugin.
    let _ = ws.open(&[file(dir.path(), "crash2.log", "crash")]);
    let info = ws.summary().plugins.into_iter().find(|p| p.id == ID).unwrap();
    assert_eq!(info.status, PluginStatus::Quarantined, "{info:?}");
}

fn plugin(ws: &Workspace) -> debrief_core::plugin::PluginInfo {
    ws.summary().plugins.into_iter().find(|p| p.id == ID).unwrap()
}

/// The plugins with a memory cap of 64 MB, the smallest there is.
fn small_cap() -> Builtins {
    let b = builtins();
    b.set_limits(&debrief_plugin_host::PluginLimits {
        default_memory: Some(64 << 20),
        ..Default::default()
    });
    b
}

/// A stop at the memory cap is what the setting asks for: the files say so, and the plugin stays switched on however often.
#[test]
fn files_over_the_memory_cap_do_not_switch_the_plugin_off() {
    use debrief_core::limits::{PLUGIN_MEMORY, REGISTRY};
    let b = small_cap();
    let dir = tempfile::tempdir().unwrap();
    for round in 0..2 {
        let mut ws = workspace(&b);
        let files = ["a", "b"].map(|n| file(dir.path(), &format!("{n}{round}.log"), "big 200"));
        // The open itself may say that nothing could be read; what counts is what each file says.
        let _ = ws.open(&files);
        let refused = ws.summary().unrecognized;
        assert_eq!(refused.len(), 2, "{refused:?}");
        for u in &refused {
            let stop = u.limit.unwrap_or_else(|| panic!("the limit: {u:?}"));
            assert_eq!((stop.id, stop.limit), (PLUGIN_MEMORY.id, paddock_limits::Quantity::Bytes(64 << 20)));
            assert!(stop.reached.is_some_and(|r| r.amount() > stop.limit.amount()), "{stop:?}");
            assert_eq!(stop.setting_path(&REGISTRY).map(|p| p.as_str()), Some("performance.pluginMemoryMb"));
            assert!(!u.crashed && !u.reason.contains("crash"), "{}", u.reason);
        }
        let info = plugin(&ws);
        assert_eq!((info.status, info.failures), (PluginStatus::Active, 0), "{info:?}");
    }
    let mut ws = workspace(&b);
    ws.open(&[file(dir.path(), "small.log", "many 3")]).unwrap();
    assert_eq!(ws.summary().total, 3, "the plugin reads the next file");
}

/// Nobody else knows the file, so what stopped the plugin is the answer, and not that the file is of no known kind.
#[test]
fn a_file_that_a_plugin_could_not_judge_within_its_cap_names_the_cap() {
    let b = small_cap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.odd");
    std::fs::write(&path, "#big\njust words\n").unwrap();
    let mut ws = workspace(&b);
    let _ = ws.open(&[path]);
    let refused = ws.summary().unrecognized;
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(
        refused[0].limit.map(|l| l.id),
        Some(debrief_core::limits::PLUGIN_MEMORY.id),
        "{refused:?}"
    );
    assert!(refused[0].reason.contains("import this file again"), "{}", refused[0].reason);
    assert_eq!(plugin(&ws).failures, 0);
}

/// A document or profile reader that ends by itself counts against its plugin; one that is stopped at the cap doesn't.
#[test]
fn readers_of_documents_and_profiles_count_for_a_crash_and_not_for_the_cap() {
    use debrief_dump::{DumpImporter, ErrorCode, ImportOptions};
    use debrief_profile::CaptureImporter;
    let b = small_cap();
    let r = registry(&b);
    let doc = r
        .contributions::<dyn DumpImporter>(debrief_dump::IMPORTERS_POINT)
        .into_iter()
        .find(|i| i.call(|i| i.id() == "fake.doc").unwrap_or(false))
        .expect("the fake document reader");
    let prof = r
        .contributions::<dyn CaptureImporter>(debrief_profile::IMPORTERS_POINT)
        .into_iter()
        .find(|i| i.call(|i| i.id() == "fake.prof").unwrap_or(false))
        .expect("the fake profile reader");
    let ws = Workspace::with_registry(Profile::default_profile(), r).unwrap();
    let read_doc = |file: &[u8]| {
        let file = Arc::new(file.to_vec());
        doc.call(|i| i.import("a.dmp", file, &ImportOptions::default()).map(drop))
            .unwrap()
            .unwrap_err()
    };
    let read_prof = |file: &[u8]| {
        prof.call(|i| i.import("a.prof", file, &debrief_profile::Limits::default()).map(drop))
            .unwrap()
            .unwrap_err()
    };
    let (e, p) = (read_doc(b"big"), read_prof(b"big"));
    assert_eq!(
        (e.code, p.code()),
        (ErrorCode::Limit, debrief_profile::error::ErrorCode::Limit),
        "{e}; {p}"
    );
    assert_eq!(plugin(&ws).failures, 0, "a stop at the cap");
    read_doc(b"crash");
    assert_eq!(plugin(&ws).failures, 1, "a document reader that ended");
    read_prof(b"crash");
    assert_eq!(plugin(&ws).failures, 2, "a profile reader that ended");
}

#[test]
fn revoking_a_permission_restarts_the_plugin_with_fewer() {
    use debrief_plugin_api::manifest::Permission;
    let b = builtins();
    let ws = workspace(&b);
    let p = b.process(ID).unwrap();
    assert_eq!(p.granted_now(), [Permission::Network]);
    assert!(p.sandbox().network && p.granted(Permission::Network));
    let before = pid(ws.registry());
    p.set_granted(Vec::new());
    assert!(!p.sandbox().network && !p.granted(Permission::Network));
    let after = pid(ws.registry());
    assert_ne!(before, after, "the process was restarted with the new grants");
    assert!(!p.third_party());
    assert_eq!(
        p.tool_data_dir(Some(Path::new("/app"))).as_deref(),
        Some(Path::new("/app").to_str().unwrap())
    );
}

/// The plugins, given up after `patience`.
fn builtins_with(patience: Patience) -> Builtins {
    let b = Builtins::load_with(Path::new(env!("CARGO_BIN_EXE_debrief-plugin-host-fake")), |spec| {
        spec.patience = patience;
        // No test can answer the administrator prompt: the elevated process runs as an ordinary one.
        spec.elevate = false;
    });
    assert!(b.problem().is_none(), "{:?}", b.problem());
    b
}

/// A workspace in which the calls in this process have a thousandth of a second each: that budget is none of a plugin's process.
fn hurried(b: &Builtins) -> Workspace {
    Workspace::with_registry(Profile::default_profile(), hurried_registry(b)).unwrap()
}

fn hurried_registry(b: &Builtins) -> PluginRegistry {
    let r = registry(b);
    let short = Some(Duration::from_millis(1));
    r.set_budgets(Budgets {
        sniff: short,
        import: short,
        ..Budgets::default()
    });
    r
}

/// Asks the importer alone, without what a workspace asks of the plugin before and after the import.
fn import_alone(r: &PluginRegistry, path: &Path) -> anyhow::Result<debrief_core::importers::Imported> {
    let parsers = r
        .compile_parsers(&Profile::default_profile(), &debrief_core::parser::ParserSetup::builtins())
        .unwrap();
    let ctx = debrief_core::importers::ImportCtx {
        profile: parsers.base(),
        path,
        file_date: None,
        progress: None,
    };
    let content = std::fs::read_to_string(path).unwrap();
    r.importers().find("fake").unwrap().import(&ctx, &content)
}

fn plugin_of(r: &PluginRegistry) -> debrief_core::plugin::PluginInfo {
    r.plugins().into_iter().find(|p| p.id == ID).unwrap()
}

#[test]
fn a_plugin_that_stands_still_or_only_computes_is_given_up() {
    let dir = tempfile::tempdir().unwrap();
    let hangs = || {
        let sooner = Sooner::new();
        let b = builtins_with(Patience {
            spin: Duration::MAX,
            sooner: Some(sooner),
            ..Patience::default()
        });
        let r = hurried_registry(&b);
        // The process has started then, and may take its time for that.
        pid(&r);
        // clock: expires — the import that stands still runs out of it, and no other call is made
        sooner.set(Some(Duration::from_secs(1)));
        assert!(import_alone(&r, &file(dir.path(), "a.log", "hang")).is_err());
        plugin_of(&r)
    };
    let spins = || {
        let b = builtins_with(Patience {
            stall: Duration::MAX,
            // clock: expires — the import that only computes runs out of it; a pause of the computer uses no processor time
            spin: Duration::from_secs(1),
            ..Patience::default()
        });
        let mut ws = hurried(&b);
        let _ = ws.open(&[file(dir.path(), "b.log", "spin")]);
        plugin_of(ws.registry())
    };
    for (what, info, why) in [
        ("hang", hangs(), "it stood still for "),
        ("spin", spins(), "of processor time without getting any further"),
    ] {
        assert_eq!(info.failures, 1, "{what}: {info:?}");
        let error = info.last_error.unwrap_or_default();
        assert!(
            error.contains("(import) was ended, because it ") && error.contains(why) && !error.contains("crashed"),
            "{what}: {error}"
        );
    }
}

#[test]
fn a_plugin_that_stands_still_or_only_computes_is_given_up_before() {
    let dir = tempfile::tempdir().unwrap();
    let hangs = || {
        let sooner = Sooner::new();
        let b = builtins_with(Patience {
            spin: Duration::MAX,
            tell: Duration::ZERO,
            sooner: Some(sooner),
            ..Patience::default()
        });
        // The quick look at the file before it may take its time.
        let running = Running::start(hurried(&b), file(dir.path(), "a.log", "hang"));
        // clock: expires — the import that stands still runs out of it
        sooner.set(Some(Duration::from_secs(1)));
        plugin_of(paddock_testkit::recv("the import ends", &running.ended).registry())
    };
    let spins = || {
        let b = builtins_with(Patience {
            stall: Duration::MAX,
            // clock: expires — the import that only computes runs out of it; a pause of the computer uses no processor time
            spin: Duration::from_secs(1),
            ..Patience::default()
        });
        let mut ws = hurried(&b);
        let _ = ws.open(&[file(dir.path(), "b.log", "spin")]);
        plugin_of(ws.registry())
    };
    for (what, info, why) in [
        ("hang", hangs(), "it stood still for "),
        ("spin", spins(), "of processor time without getting any further"),
    ] {
        assert_eq!(info.failures, 1, "{what}: {info:?}");
        let error = info.last_error.unwrap_or_default();
        assert!(
            error.contains("(import) was ended, because it ") && error.contains(why) && !error.contains("crashed"),
            "{what}: {error}"
        );
    }
}

/// Who waits for a tool's call: hears for which plugin, and cancels the call then if it is to.
#[derive(Default)]
struct Person {
    cancels: bool,
    heard: Mutex<Vec<Option<String>>>,
}

impl Waiter for Person {
    fn cancelled(&self) -> bool {
        self.cancels && !self.heard.lock().unwrap().is_empty()
    }

    fn waits_for(&self, plugin: Option<&str>) {
        self.heard.lock().unwrap().push(plugin.map(str::to_string));
    }
}

/// Calls a tool's operation, and says what the person who waits has heard.
fn asked(r: &PluginRegistry, op: &str, cancels: bool) -> (Result<serde_json::Value, ToolError>, Vec<Option<String>>) {
    asked_with(r, op, json!({}), cancels)
}

fn asked_with(
    r: &PluginRegistry,
    op: &str,
    args: serde_json::Value,
    cancels: bool,
) -> (Result<serde_json::Value, ToolError>, Vec<Option<String>>) {
    let person = Arc::new(Person {
        cancels,
        ..Person::default()
    });
    let ctx = ToolCtx::new(None, Arc::new(NoTasks)).with_waiter(Some(person.clone()));
    let answer = r.tools().invoke("fake.tool", op, args, &ctx);
    let heard = person.heard.lock().unwrap().clone();
    (answer, heard)
}

fn standing(r: &PluginRegistry) -> (u32, PluginStatus) {
    let info = r.plugins().into_iter().find(|p| p.id == ID).unwrap();
    (info.failures, info.status)
}

#[test]
fn a_tool_that_stands_still_or_only_computes_is_given_up() {
    // clock: expires — the one call that is made runs out of it
    let (soon, never) = (Duration::from_secs(1), Duration::MAX);
    for (op, stall, spin, why) in [
        ("hang", soon, never, "it stood still for "),
        ("spin", never, soon, "of processor time without getting any further"),
    ] {
        let b = builtins_with(Patience {
            stall,
            spin,
            ..Patience::default()
        });
        let r = registry(&b);
        let error = asked(&r, op, false).0.unwrap_err().to_string();
        assert!(
            error.contains(&format!("(tool fake.tool {op}) was ended, because it ")) && error.contains(why),
            "{error}"
        );
        assert!(!error.contains("crashed"), "{error}");
        assert_eq!(standing(&r).0, 1);
    }
}

/// The person hears which plugin the call waits for, and the Cancel ends the call and the process that went on.
#[test]
fn a_cancelled_tool_does_not_wait_for_its_plugin() {
    for op in ["hang", "spin"] {
        let b = endless();
        let r = registry(&b);
        let process = ProcessId::of(pid(&r) as u32).expect("the plugin's process runs");
        let (answer, heard) = asked(&r, op, true);
        assert_eq!(answer, Err(ToolError::Cancelled), "{op}");
        assert_eq!(heard, [Some("Fake".to_string()), None], "{op}");
        assert_eq!(standing(&r), (0, PluginStatus::Active), "a Cancel is no failure of the plugin");
        assert_eq!(process.presence(), Presence::Gone, "{op}: the process that went on has ended");
        assert!(asked(&r, "pid", false).0.is_ok(), "{op}: a fresh process answers");
    }
}

/// The elevated process is asked directly, and nothing is asked of the normal one: with this limit a call is given up too when the computer
/// pauses for a second.
#[test]
fn an_elevated_process_that_stands_still_is_ended_and_the_normal_one_lives() {
    let b = builtins_with(Patience {
        // conformance: expiry-under-test — the elevated process runs out of it; no other call is made here
        stall: Duration::from_secs(1),
        spin: Duration::MAX,
        ..Patience::default()
    });
    let r = registry(&b);
    let plugin = b.process(ID).unwrap();
    plugin.warm_up();
    let normal = plugin.status().pid;
    assert!(normal.is_some(), "the normal process runs");
    let error = asked(&r, "admin-hang", false).0.unwrap_err().to_string();
    assert!(error.contains("admin-hang) was ended, because it stood still for "), "{error}");
    assert_eq!(plugin.status().pid, normal);
}

/// The call hears at once that its elevated operation has no answer, however long it would have waited for one.
#[test]
fn an_elevated_process_that_crashes_fails_its_call_and_the_normal_one_lives() {
    let b = builtins_with(Patience::default());
    let r = registry(&b);
    let normal = pid(&r);
    let (answer, _) = asked_with(&r, "via-admin", json!({"op": "admin-crash"}), false);
    let error = answer.unwrap_err().to_string();
    assert!(error.contains("admin-crash (elevated): "), "{error}");
    assert_eq!(pid(&r), normal);
    assert_eq!(standing(&r), (0, PluginStatus::Active));
}

/// Cancels when it is told to, and knows when a call waits and when its operation has begun.
#[derive(Default)]
struct Switch {
    off: AtomicBool,
    waits: AtomicBool,
    begun: AtomicBool,
    /// Work that Jobs shows now.
    shown: Mutex<Vec<String>>,
}

impl Waiter for Switch {
    fn cancelled(&self) -> bool {
        self.off.load(Ordering::SeqCst)
    }
    fn waits_for(&self, _: Option<&str>) {
        self.waits.store(true, Ordering::SeqCst);
    }
}

impl TaskSink for Switch {
    fn started(&self, _: &str, task: &ToolTask) {
        self.shown.lock().unwrap().push(task.id.clone());
    }
    fn progress(&self, _: &str, _: &str, _: Option<f32>) {
        self.begun.store(true, Ordering::SeqCst);
    }
    fn finished(&self, _: &str, task: &str) {
        self.shown.lock().unwrap().retain(|t| t != task);
    }
}

type Answer = std::sync::mpsc::Receiver<Result<serde_json::Value, ToolError>>;

/// A call that runs beside the test, until its switch is thrown.
fn beside(r: &Arc<PluginRegistry>, op: &'static str, args: serde_json::Value) -> (Arc<Switch>, Answer) {
    let switch = Arc::new(Switch::default());
    let (tx, answer) = std::sync::mpsc::channel();
    let (calls, its) = (r.clone(), switch.clone());
    std::thread::spawn(move || {
        let ctx = ToolCtx::new(None, its.clone()).with_waiter(Some(its));
        let _ = tx.send(calls.tools().invoke("fake.tool", op, args, &ctx));
    });
    paddock_testkit::wait_until("the call waits", || switch.waits.load(Ordering::SeqCst));
    (switch, answer)
}

/// Another call holds the plugin's normal process. The Cancel reaches the elevated operation all the same, and ends nothing else.
#[test]
fn a_cancel_ends_the_elevated_operation_and_nothing_else() {
    let b = endless();
    let r = Arc::new(registry(&b));
    let normal = pid(&r);
    let (answer, _) = asked_with(&r, "via-admin", json!({"op": "admin"}), false);
    let elevated = ProcessId::of(answer.unwrap()["pid"].as_u64().unwrap() as u32).expect("the elevated process runs");
    let (other, holds) = beside(&r, "hang", json!({}));
    let (call, answer) = beside(&r, "via-admin", json!({"op": "admin-hang"}));
    paddock_testkit::wait_until("the elevated operation runs", || call.begun.load(Ordering::SeqCst));
    call.off.store(true, Ordering::SeqCst);
    let answer = answer
        .recv_timeout(paddock_testkit::HANG_GUARD)
        .expect("the call ends after its Cancel");
    assert_eq!(answer, Err(ToolError::Cancelled));
    paddock_testkit::wait_until("nothing elevated goes on", || elevated.presence() == Presence::Gone);
    assert_eq!(pid(&r), normal, "the normal process goes on");
    assert!(holds.try_recv().is_err(), "and the other call in it");
    other.off.store(true, Ordering::SeqCst);
    assert_eq!(holds.recv_timeout(paddock_testkit::HANG_GUARD).unwrap(), Err(ToolError::Cancelled));
}

/// Work that a plugin does in the background is not lost because somebody cancels a call.
#[test]
fn a_cancel_leaves_a_process_with_background_work() {
    let b = endless();
    let r = registry(&b);
    let normal = pid(&r);
    assert!(asked(&r, "background", false).0.is_ok());
    assert_eq!(asked(&r, "hang", true).0, Err(ToolError::Cancelled));
    assert_eq!(pid(&r), normal);
}

/// Cancels a call that runs beside the test, and waits until it has ended.
fn cancelled(call: &Switch, answer: &Answer) {
    call.off.store(true, Ordering::SeqCst);
    let answer = answer
        .recv_timeout(paddock_testkit::HANG_GUARD)
        .expect("the call ends after its Cancel");
    assert_eq!(answer, Err(ToolError::Cancelled));
}

/// A call that reports work of its own is cancelled and doesn't stop: the work ends with it, and Jobs no longer shows it.
#[test]
fn a_cancel_ends_the_work_of_its_own_call() {
    let b = endless();
    let r = Arc::new(registry(&b));
    let process = ProcessId::of(pid(&r) as u32).expect("the plugin's process runs");
    let (call, answer) = beside(&r, "collects", json!({}));
    paddock_testkit::wait_until("Jobs shows the work", || *call.shown.lock().unwrap() == ["collection"]);
    cancelled(&call, &answer);
    paddock_testkit::wait_until("Jobs shows it no longer", || call.shown.lock().unwrap().is_empty());
    paddock_testkit::wait_until("the work has ended", || process.presence() == Presence::Gone);
}

/// A process that stays only for its background work, and still works on a call that was cancelled, ends with that background work.
#[test]
fn a_process_that_did_not_stop_ends_with_its_background_work() {
    let b = endless();
    let r = registry(&b);
    let process = ProcessId::of(pid(&r) as u32).expect("the plugin's process runs");
    assert!(asked(&r, "background", false).0.is_ok());
    assert_eq!(asked(&r, "hang", true).0, Err(ToolError::Cancelled));
    assert_eq!(process.presence(), Presence::Running);
    assert!(asked(&r, "background-ends", false).0.is_ok());
    paddock_testkit::wait_until("the process has ended", || process.presence() == Presence::Gone);
    assert!(asked(&r, "pid", false).0.is_ok(), "a fresh one answers");
}

/// The same when the background work ends by itself and no call is running: nobody else would end the process.
#[test]
fn a_process_that_did_not_stop_ends_when_its_background_work_ends_by_itself() {
    let b = endless();
    let r = registry(&b);
    let process = ProcessId::of(pid(&r) as u32).expect("the plugin's process runs");
    let data = tempfile::tempdir().unwrap();
    let ctx = ToolCtx::new(Some(data.path().to_path_buf()), Arc::new(NoTasks));
    assert_eq!(
        r.tools().invoke("fake.tool", "background-until", json!({}), &ctx),
        Ok(json!("started"))
    );
    assert_eq!(asked(&r, "hang", true).0, Err(ToolError::Cancelled));
    assert_eq!(process.presence(), Presence::Running);
    std::fs::write(data.path().join("ends"), "").unwrap();
    paddock_testkit::wait_until("the process has ended", || process.presence() == Presence::Gone);
}

/// A call doesn't stop after its Cancel, while another one in the same process is about to begin a recording. Nothing is said to be over that
/// goes on, the recording is not lost, and the process ends with it.
#[test]
fn a_cancel_leaves_the_call_that_begins_a_recording() {
    let b = endless();
    let r = Arc::new(registry(&b));
    let process = ProcessId::of(pid(&r) as u32).expect("the plugin's process runs");
    let (records, its_answer) = beside(&r, "records-later", json!({}));
    paddock_testkit::wait_until("the other call runs", || records.begun.load(Ordering::SeqCst));
    let (call, answer) = beside(&r, "collects", json!({}));
    paddock_testkit::wait_until("Jobs shows the work", || *call.shown.lock().unwrap() == ["collection"]);
    cancelled(&call, &answer);
    assert_eq!(*call.shown.lock().unwrap(), ["collection"], "it goes on, so Jobs shows it");
    assert!(asked(&r, "goes-on", false).0.is_ok());
    let started = its_answer
        .recv_timeout(paddock_testkit::HANG_GUARD)
        .expect("the other call is answered");
    assert_eq!(started, Ok(json!("started")));
    assert_eq!(process.presence(), Presence::Running, "the recording goes on");
    assert!(asked(&r, "background-ends", false).0.is_ok());
    paddock_testkit::wait_until("the process has ended", || process.presence() == Presence::Gone);
}

/// The call that kept the process of a cancelled one was the last: both end with it.
#[test]
fn a_process_that_did_not_stop_ends_with_the_last_call_on_it() {
    let b = endless();
    let r = Arc::new(registry(&b));
    let process = ProcessId::of(pid(&r) as u32).expect("the plugin's process runs");
    let (records, its_answer) = beside(&r, "records-later", json!({}));
    paddock_testkit::wait_until("the other call runs", || records.begun.load(Ordering::SeqCst));
    assert_eq!(asked(&r, "hang", true).0, Err(ToolError::Cancelled));
    assert_eq!(process.presence(), Presence::Running);
    cancelled(&records, &its_answer);
    paddock_testkit::wait_until("the process has ended", || process.presence() == Presence::Gone);
    assert!(asked(&r, "pid", false).0.is_ok(), "a fresh one answers");
}

/// A process crashes while it records, and nobody calls the plugin any more: Jobs shows the recording no longer.
#[test]
fn a_recording_is_over_when_its_process_crashes() {
    let b = endless();
    let r = Arc::new(registry(&b));
    let data = tempfile::tempdir().unwrap();
    let jobs = Arc::new(Switch::default());
    let ctx = ToolCtx::new(Some(data.path().to_path_buf()), jobs.clone());
    assert_eq!(r.tools().invoke("fake.tool", "admin-dies", json!({}), &ctx), Ok(json!("started")));
    assert_eq!(*jobs.shown.lock().unwrap(), ["recording"]);
    std::fs::write(data.path().join("dies"), "").unwrap();
    paddock_testkit::wait_until("Jobs shows it no longer", || jobs.shown.lock().unwrap().is_empty());
}

/// A question what runs, a Stop and the Cancel of Jobs start no elevated process, so they open no prompt. That is no failure of the plugin.
#[test]
fn what_only_asks_or_ends_starts_no_elevated_process() {
    let b = builtins_with(Patience::default());
    let r = registry(&b);
    let ctx = ToolCtx::new(None, Arc::new(NoTasks));
    let calls = || {
        let tools = r.tools();
        [
            tools.invoke("fake.admin", "status", json!({}), &ctx).map(drop),
            tools.invoke("fake.admin", "stop", json!({}), &ctx).map(drop),
            tools.stop("fake.admin", "recording", &ctx).map(drop),
        ]
    };
    for answer in calls() {
        let error = answer.unwrap_err().to_string();
        assert!(error.contains("its process does not run"), "{error}");
    }
    assert_eq!(standing(&r), (0, PluginStatus::Active));
    assert_eq!(r.tools().invoke("fake.admin", "start", json!({}), &ctx), Ok(json!("start")));
    for answer in calls() {
        assert!(answer.is_ok(), "{answer:?}");
    }
}

/// The elevated process gets the permissions that hold when it starts.
#[cfg(unix)] // Windows doesn't restrict the network of Debrief's own plugins
#[test]
fn the_elevated_process_starts_with_the_permissions_of_now() {
    let b = builtins_with(Patience::default());
    let r = registry(&b);
    // The test asks about the network. Whether files are confined here has no say in that.
    let gaps = b.process(ID).unwrap().sandbox_status();
    if let Some(gap) = gaps.iter().find(|gap| *gap != debrief_ipc::sandbox::FILES_NOT_CONFINED) {
        paddock_testkit::not_measured!(gap);
    }
    assert_eq!(asked(&r, "admin-network", false).0, Ok(json!(true)));
    b.process(ID).unwrap().set_granted(Vec::new());
    assert_eq!(asked(&r, "admin-network", false).0, Ok(json!(false)));
}

/// The elevated process writes a file in the background, and an operation of it that somebody cancels does not stop.
#[test]
fn a_cancel_leaves_the_file_that_the_elevated_process_writes() {
    let b = endless();
    let r = Arc::new(registry(&b));
    let data = tempfile::tempdir().unwrap();
    let asks = |op: &str| {
        let ctx = ToolCtx::new(Some(data.path().to_path_buf()), Arc::new(NoTasks));
        r.tools().invoke("fake.tool", "via-admin", json!({ "op": op }), &ctx)
    };
    assert_eq!(asks("admin-records"), Ok(json!("records")));
    let (call, answer) = beside(&r, "via-admin", json!({"op": "admin-hang"}));
    paddock_testkit::wait_until("the elevated operation runs", || call.begun.load(Ordering::SeqCst));
    cancelled(&call, &answer);
    assert_eq!(asks("admin-saves"), Ok(json!(11)));
    let file = data.path().join("captures").join("fake").join("recording.bin");
    assert_eq!(std::fs::read(file).unwrap(), b"begun ended");
}

/// A tool keeps its way to the elevated process from one call and uses it in the next: it works for the next one. For the first one, which
/// is over, and for no call it would be refused.
#[test]
fn a_kept_way_to_the_elevated_process_serves_the_call_that_uses_it() {
    let b = builtins_with(Patience::default());
    let r = registry(&b);
    assert_eq!(asked(&r, "keep", false).0, Ok(json!("kept")));
    let answer = asked(&r, "via-kept", false).0;
    assert!(answer.is_ok(), "{answer:?}");
    assert_eq!(standing(&r), (0, PluginStatus::Active));
}

/// An elevated operation for no call runs while the elevated process does, and never starts it: that would open a prompt nobody asked for.
#[test]
fn an_elevated_operation_that_nobody_asked_for_starts_no_process() {
    let b = builtins_with(Patience::default());
    let r = registry(&b);
    let error = asked(&r, "unasked", false).0.unwrap_err().to_string();
    assert!(error.contains("its process does not run"), "{error}");
    assert!(asked_with(&r, "via-admin", json!({"op": "admin"}), false).0.is_ok());
    assert!(asked(&r, "unasked", false).0.is_ok());
}

/// A plugin that hears the Cancel of its call and then asks for an elevated operation is refused, because of that Cancel.
#[test]
fn a_cancelled_call_gets_no_elevated_operation() {
    let b = endless();
    let r = Arc::new(registry(&b));
    let (call, answer) = beside(&r, "asks-too-late", json!({}));
    paddock_testkit::wait_until("the call runs", || call.begun.load(Ordering::SeqCst));
    cancelled(&call, &answer);
    let heard = asked(&r, "heard", false).0.unwrap();
    assert_eq!(heard, json!("fake.tool admin (elevated): the call was cancelled"));
}

/// The elevated process never connects. The Cancel of the only call that waits for it ends its start.
#[test]
fn a_cancelled_call_leaves_no_start_of_the_elevated_process() {
    let (dir, b) = starting("parks", debrief_ipc::process::UNTIL_CONNECTED);
    let r = Arc::new(registry(&b));
    pid(&r);
    let program = dir.path().join("debrief-plugin-host-fake-parks");
    std::fs::write(program.with_extension("park"), "").unwrap();
    let (call, answer) = beside(&r, "via-admin", json!({"op": "admin"}));
    let elevated = paddock_testkit_start::recorded::read_pid_file(&program.with_extension("pid"), "the elevated process");
    assert!(!elevated.has_ended());
    cancelled(&call, &answer);
    paddock_testkit::wait_until("the start has ended", || elevated.has_ended());
}

/// Somebody waits for a process of the plugin while its permissions change: the call gets the process of the new ones, and nobody hears of a
/// Cancel. The elevated process does it, because only that one may write down for the test that it has started.
#[test]
fn a_call_that_waits_gets_the_process_of_the_new_permissions() {
    let (dir, b) = starting("parks", debrief_ipc::process::UNTIL_CONNECTED);
    let r = Arc::new(registry(&b));
    let program = dir.path().join("debrief-plugin-host-fake-parks");
    let (parks, started) = (program.with_extension("park"), program.with_extension("pid"));
    std::fs::write(&parks, "").unwrap();
    let (_call, answer) = beside(&r, "admin", json!({}));
    let first = paddock_testkit_start::recorded::read_pid_file(&started, "the elevated process");
    std::fs::remove_file(&parks).unwrap();
    b.process(ID).unwrap().set_granted(Vec::new());
    let answer = answer.recv_timeout(paddock_testkit::HANG_GUARD).expect("the next process answers");
    assert!(answer.is_ok(), "{answer:?}");
    assert!(first.has_ended(), "the start with the old permissions was stopped");
    assert_eq!(standing(&r), (0, PluginStatus::Active));
}

/// The plugins, whose program starts and never connects. It is waited for while it does nothing for as long as `idle`.
fn silent(idle: Duration) -> (tempfile::TempDir, Builtins) {
    starting("silent", idle)
}

/// The plugins, whose program does `what` when it starts.
fn starting(what: &str, idle: Duration) -> (tempfile::TempDir, Builtins) {
    let (dir, exe) = crate::manifests::fake_as(what);
    let b = Builtins::load_with(Path::new(env!("CARGO_BIN_EXE_debrief-plugin-host-fake")), |spec| {
        spec.exe = exe.clone();
        spec.elevate = false;
        // conformance: expiry-under-test — a start that stands still is what the first user of this runs out of
        spec.connect_window = idle;
        spec.patience.tell = Duration::ZERO;
    });
    assert!(b.problem().is_none(), "{:?}", b.problem());
    (dir, b)
}

#[test]
fn a_cancel_is_heard_while_the_plugin_starts() {
    let (_dir, b) = silent(debrief_ipc::process::UNTIL_CONNECTED);
    let r = registry(&b);
    let (answer, heard) = asked(&r, "pid", true);
    assert_eq!(answer, Err(ToolError::Cancelled));
    assert_eq!(heard, [Some("Fake".to_string()), None]);
    assert_eq!(standing(&r), (0, PluginStatus::Active));
}

#[test]
fn a_start_that_stands_still_is_ended_and_not_called_a_crash() {
    let (_dir, b) = silent(Duration::from_secs(1));
    let error = asked(&registry(&b), "pid", false).0.unwrap_err().to_string();
    assert!(
        error.contains("was ended, because it did not connect: ") && !error.contains("crashed"),
        "{error}"
    );
}

/// Nothing but a Cancel ends a call, and the import says at once which plugin it waits for.
fn endless() -> Builtins {
    builtins_with(Patience {
        stall: Duration::MAX,
        spin: Duration::MAX,
        tell: Duration::ZERO,
        ..Patience::default()
    })
}

/// An import that runs beside the test. Its workspace comes back when it has ended.
struct Running {
    progress: Arc<ImportProgress>,
    ended: std::sync::mpsc::Receiver<Workspace>,
}

impl Running {
    /// Imports `path`, and returns when the import waits for the plugin, which computes on it: the quick look before it is over then.
    fn start(mut ws: Workspace, path: PathBuf) -> Running {
        let used = |process: ProcessId| paddock_proc::tree_progress(process).expect("the process runs").cpu_micros;
        let process = process_of(&ws);
        let before = used(process);
        let progress = ws.progress();
        let (tx, ended) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = ws.open(&[path]);
            let _ = tx.send(ws);
        });
        let running = Running { progress, ended };
        paddock_testkit::wait_until("the import waits for the plugin", || {
            running.waits_for().is_some() && used(process) > before + 50_000
        });
        running
    }

    fn waits_for(&self) -> Option<(String, String)> {
        self.progress.snapshot().waiting.map(|w| (w.plugin, w.file))
    }

    fn cancel(self) -> Workspace {
        self.progress.cancel();
        paddock_testkit::recv("the import ends", &self.ended)
    }
}

fn not_imported(ws: &Workspace) {
    let summary = ws.summary();
    let reasons: Vec<&str> = summary.unrecognized.iter().map(|u| u.reason.as_str()).collect();
    assert_eq!(reasons, [NOT_IMPORTED]);
    let info = summary.plugins.iter().find(|p| p.id == ID).unwrap();
    assert_eq!(
        (info.failures, info.status),
        (0, PluginStatus::Active),
        "a Cancel is no failure of the plugin"
    );
}

#[test]
fn a_cancelled_import_does_not_wait_for_its_plugin() {
    for what in ["hang", "spin"] {
        let b = endless();
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace(&b);
        let first = process_of(&ws);
        let running = Running::start(ws, file(dir.path(), "a.log", what));
        assert_eq!(running.waits_for().unwrap().1, "a.log");
        let mut ws = running.cancel();
        not_imported(&ws);
        assert_eq!(first.presence(), Presence::Gone, "{what}: the process that went on has ended");
        ws.open(&[file(dir.path(), "b.log", "many 3")]).unwrap();
        assert_eq!(ws.summary().total, 3, "{what}: a fresh process reads the next file");
    }
}

/// A dump is read by a plugin that asks for no byte of it and stands still: its Cancel ends that too.
#[test]
fn a_cancelled_dump_does_not_wait_for_its_plugin() {
    use debrief_dump::{DumpImporter, ImportOptions, ReadAt, IMPORTERS_POINT};
    use std::sync::atomic::{AtomicBool, Ordering};
    #[derive(Default)]
    struct Unread(AtomicBool);
    impl ReadAt for Unread {
        fn len(&self) -> u64 {
            1
        }
        fn read_at(&self, _: u64, _: usize) -> std::io::Result<Vec<u8>> {
            Ok(Vec::new())
        }
        fn cancelled(&self) -> bool {
            self.0.load(Ordering::SeqCst)
        }
    }
    let b = endless();
    let registry = registry(&b);
    let process = ProcessId::of(pid(&registry) as u32).expect("the plugin's process runs");
    let used = || paddock_proc::tree_progress(process).expect("the process runs").cpu_micros;
    let reader = registry.contributions::<dyn DumpImporter>(IMPORTERS_POINT).pop().unwrap();
    let (before, file) = (used(), Arc::new(Unread::default()));
    let (tx, ended) = std::sync::mpsc::channel();
    let lent = file.clone();
    std::thread::spawn(move || {
        let _ = tx.send(reader.call(|r| r.import("a.dmp", lent, &ImportOptions::default()).map(drop)));
    });
    paddock_testkit::wait_until("the plugin has the dump", || used() > before + 50_000);
    file.0.store(true, Ordering::SeqCst);
    let read = ended
        .recv_timeout(paddock_testkit::HANG_GUARD)
        .expect("the call ends after its Cancel");
    assert!(read.expect("no failure of the plugin").is_err());
    assert_eq!(process.presence(), Presence::Gone, "the process that went on has ended");
}

/// Two windows import with the same plugin, and one of them cancels.
#[test]
fn a_cancel_leaves_the_plugin_to_the_import_of_somebody_else() {
    let b = endless();
    let dir = tempfile::tempdir().unwrap();
    let (mine, other) = (workspace(&b), workspace(&b));
    let process = process_of(&mine);
    let other = Running::start(other, file(dir.path(), "other.log", "hang"));
    let mine = Running::start(mine, file(dir.path(), "mine.log", "spin")).cancel();
    not_imported(&mine);
    assert_eq!(process.presence(), Presence::Running, "the other import still uses it");
    assert_eq!(other.waits_for().unwrap().1, "other.log");
    not_imported(&other.cancel());
    assert_eq!(process.presence(), Presence::Gone, "it ends with the last import that used it");
}

/// A call that takes longer than any budget is no failure while the plugin works, and it is not held against it later.
#[test]
fn a_plugin_that_answers_late_stays_on() {
    let b = builtins();
    let (mut ws, dir) = (hurried(&b), tempfile::tempdir().unwrap());
    for i in 0..4 {
        let _ = ws.open(&[file(dir.path(), &format!("{i}.log"), "late")]);
    }
    let info = plugin_of(ws.registry());
    assert_eq!((info.failures, info.status), (0, PluginStatus::Active), "{:?}", info.last_error);
}

#[test]
fn settings_are_restored_after_a_restart() {
    let b = builtins();
    let r = registry(&b);
    let section = r.plugin_settings().into_iter().find(|s| s.plugin.id == ID).unwrap();
    let valid = debrief_core::settings::validate(&section.configurable.settings_section(), &json!({"level": 7})).unwrap();
    section.apply(&valid).unwrap();
    let ctx = ToolCtx::new(None, Arc::new(NoTasks));
    assert_eq!(r.tools().invoke("fake.tool", "settings", json!({}), &ctx).unwrap(), json!(7));
    // Kill the process; the restore hook applies the settings again in the next one.
    b.process(ID).unwrap().shutdown();
    assert_eq!(r.tools().invoke("fake.tool", "settings", json!({}), &ctx).unwrap(), json!(7));
}

struct Under(PathBuf);

impl PathPolicy for Under {
    fn check(&self, path: &str, _: PathKind, _: PathAccess) -> Result<PathBuf, String> {
        if Path::new(path).starts_with(&self.0) {
            Ok(PathBuf::from(path))
        } else {
            Err("not chosen".into())
        }
    }
}

#[test]
fn path_arguments_need_a_grant_and_elevated_operations_stay_out_of_the_normal_process() {
    let b = builtins();
    let r = registry(&b);
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("out.txt");
    let args = json!({"path": target.to_string_lossy()});
    let plain = ToolCtx::new(None, Arc::new(NoTasks));
    assert!(matches!(
        r.tools().invoke("fake.tool", "write", args.clone(), &plain),
        Err(ToolError::PathRefused { .. })
    ));
    assert!(!target.exists());
    // The tool runs locked down (low integrity), so writing a user folder may still be refused by the OS; the
    // host let the granted path through either way.
    let granted = plain.clone().with_paths(Arc::new(Under(dir.path().to_path_buf())));
    match r.tools().invoke("fake.tool", "write", args, &granted) {
        Ok(_) => assert!(target.exists()),
        Err(e) => assert!(!matches!(e, ToolError::PathRefused { .. }), "{e}"),
    }
    // The normal process refuses an elevated operation: only the elevated process serves it.
    let p = b.process(ID).unwrap();
    let req = PluginRequest::InvokeTool {
        tool: "fake.tool".into(),
        op: "admin".into(),
        args: json!({}).into(),
        data_dir: None,
    };
    let refused: Result<Result<debrief_ipc::Json, debrief_plugin_api::protocol::ToolFail>, IpcError> = p.call(req, false);
    match refused {
        Err(IpcError::Remote(e)) => assert!(e.message.contains("elevated process"), "{e:?}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_normal_process_runs_only_declared_elevated_operations_through_the_host() {
    // The elevated role as an ordinary process (the administrator prompt cannot run in tests).
    let exe = Path::new(env!("CARGO_BIN_EXE_debrief-plugin-host-fake"));
    let manifest = debrief_plugin_host::builtins::load_manifests(exe)
        .unwrap()
        .into_iter()
        .find(|m| &*m.id == ID)
        .unwrap();
    let mut spec = debrief_plugin_host::PluginSpec::new(exe, ID);
    spec.elevate = false;
    let process = debrief_plugin_host::PluginProcess::new(manifest, spec);
    let mut r = PluginRegistry::new();
    r.install_shared(Arc::new(debrief_plugin_host::RemotePlugin::new(process.clone())))
        .unwrap();
    r.resolve();
    let data = tempfile::tempdir().unwrap();
    let ctx = ToolCtx::new(Some(data.path().to_path_buf()), Arc::new(NoTasks));
    let normal = pid(&r);
    let out = r.tools().invoke("fake.tool", "via-admin", json!({}), &ctx).unwrap();
    // It ran in the other (elevated) process, with the host's data folder, and cannot elevate further.
    assert_ne!(out["pid"].as_u64().unwrap(), normal, "{out}");
    assert_eq!(out["dataDir"], json!(data.path().to_string_lossy()));
    assert_eq!(out["canElevate"], json!(false));
    // Only operations the manifest declares elevated: the host refuses anything else.
    let e = r
        .tools()
        .invoke("fake.tool", "via-admin", json!({"op": "pid"}), &ctx)
        .unwrap_err()
        .to_string();
    assert!(e.contains("not an elevated operation"), "{e}");
    process.shutdown();
}

#[derive(Default)]
struct Reports(Mutex<Vec<String>>);

impl TaskSink for Reports {
    fn started(&self, tool: &str, task: &ToolTask) {
        self.0.lock().unwrap().push(format!("started {tool} {}", task.id));
    }
    fn progress(&self, tool: &str, task: &str, fraction: Option<f32>) {
        self.0.lock().unwrap().push(format!("progress {tool} {task} {fraction:?}"));
    }
    fn finished(&self, tool: &str, task: &str) {
        self.0.lock().unwrap().push(format!("finished {tool} {task}"));
    }
}

#[test]
fn an_elevated_operation_reports_progress_while_it_runs_not_with_its_answer() {
    // The elevated role as an ordinary process (the administrator prompt cannot run in tests).
    let exe = Path::new(env!("CARGO_BIN_EXE_debrief-plugin-host-fake"));
    let manifest = debrief_plugin_host::builtins::load_manifests(exe)
        .unwrap()
        .into_iter()
        .find(|m| &*m.id == ID)
        .unwrap();
    let mut spec = debrief_plugin_host::PluginSpec::new(exe, ID);
    spec.elevate = false;
    let process = debrief_plugin_host::PluginProcess::new(manifest, spec);
    let mut r = PluginRegistry::new();
    r.install_shared(Arc::new(debrief_plugin_host::RemotePlugin::new(process.clone())))
        .unwrap();
    r.resolve();
    let r = &r;
    // Through the normal process (`ToolCtx::elevated`), and called directly in the elevated process.
    for (op, args) in [("via-admin", json!({"op": "admin-steps"})), ("admin-steps", json!({}))] {
        let reports = Arc::new(Reports::default());
        let data = tempfile::tempdir().unwrap();
        let ctx = ToolCtx::new(Some(data.path().to_path_buf()), reports.clone());
        let arrived = || reports.0.lock().unwrap().clone();
        let out = std::thread::scope(|s| {
            let call = s.spawn(move || r.tools().invoke("fake.tool", op, args, &ctx));
            // The operation goes on only with that file, so what is here by now came before its answer.
            // If nothing comes, it is let go all the same, and the comparison below says what there was.
            let came = paddock_testkit::wait::poll_until_within(HANG_GUARD, || arrived().len() >= 2 || call.is_finished());
            let early = arrived();
            std::fs::write(data.path().join("goes-on"), "").unwrap();
            let first = ["started fake.tool steps", "progress fake.tool steps Some(0.5)"];
            assert!(came && early == first, "{op}: before it went on there was {early:?}");
            call.join().unwrap()
        });
        assert_eq!(out, Ok(json!("done")), "{op}");
        let rest = ["progress fake.tool steps Some(1.0)", "finished fake.tool steps"];
        assert_eq!(arrived()[2..], rest, "{op}");
    }
    process.shutdown();
}
