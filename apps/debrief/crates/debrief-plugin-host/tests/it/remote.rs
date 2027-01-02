//! A plugin process supervised by the host, against the fake plugin: imports stream back with credits, a crash,
//! a panic or a hang is a failure attributed to the plugin (and quarantines it when it repeats), typed errors are
//! not, settings are restored after a restart, annotators read the events through callbacks, path arguments need
//! a grant, and the normal process refuses the operations of the elevated one.

use debrief_core::guard::Budgets;
use debrief_core::plugin::annotate::AnnotationsRequest;
use debrief_core::plugin::tools::{NoTasks, PathAccess, PathKind, PathPolicy, TaskSink, ToolCtx, ToolError, ToolTask};
use debrief_core::plugin::PluginStatus;
use debrief_core::workspace::{ImportProgress, NOT_IMPORTED};
use debrief_core::{PluginRegistry, Profile, Workspace};
use debrief_ipc::IpcError;
use debrief_plugin_api::protocol::PluginRequest;
use debrief_plugin_host::{Builtins, Patience};
use paddock_proc::{Presence, ProcessId};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
    let notes = ws.annotations(&AnnotationsRequest::default()).into_parts().0;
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
        spec.patience = patience
    });
    assert!(b.problem().is_none(), "{:?}", b.problem());
    b
}

/// Opens a file of which the importer does `what`, with the time budgets of calls in this process: a thousandth of a second each.
fn after_import(b: &Builtins, what: &str, times: usize) -> debrief_core::plugin::PluginInfo {
    let dir = tempfile::tempdir().unwrap();
    let r = registry(b);
    let short = Some(Duration::from_millis(1));
    r.set_budgets(Budgets {
        sniff: short,
        import: short,
        ..Budgets::default()
    });
    let mut ws = Workspace::with_registry(Profile::default_profile(), r).unwrap();
    for i in 0..times {
        let _ = ws.open(&[file(dir.path(), &format!("{what}-{i}.log"), what)]);
    }
    ws.summary().plugins.into_iter().find(|p| p.id == ID).unwrap()
}

#[test]
fn a_plugin_that_stands_still_or_only_computes_is_given_up() {
    let (soon, never) = (Duration::from_secs(1), Duration::MAX);
    for (what, patience) in [("hang", (soon, never)), ("spin", (never, soon))] {
        let (stall, spin) = patience;
        let patience = Patience {
            stall,
            spin,
            ..Patience::default()
        };
        let b = builtins_with(patience);
        let info = after_import(&b, what, 1);
        assert_eq!(info.failures, 1, "{what}: {info:?}");
        let error = info.last_error.unwrap_or_default();
        assert!(
            error.contains("(import) no longer worked on the call; its process was stopped"),
            "{what}: {error}"
        );
    }
}

/// Nothing but a Cancel ends a call, and the import says at once which plugin it waits for.
fn endless() -> Builtins {
    builtins_with(Patience {
        stall: Duration::MAX,
        spin: Duration::MAX,
        tell: Duration::ZERO,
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
        self.ended
            .recv_timeout(paddock_testkit::HANG_GUARD)
            .expect("the import ends after its Cancel")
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
    let info = after_import(&builtins(), "late", 4);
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
    let refused: Result<Result<debrief_ipc::Json, debrief_plugin_api::protocol::ToolFail>, IpcError> =
        p.call(&req, Some(Duration::from_secs(10)), false);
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

/// Task reports with the time they arrived.
#[derive(Default)]
struct Reports(Mutex<Vec<(String, Instant)>>);

impl TaskSink for Reports {
    fn started(&self, tool: &str, task: &ToolTask) {
        self.0.lock().unwrap().push((format!("started {tool} {}", task.id), Instant::now()));
    }
    fn progress(&self, tool: &str, task: &str, fraction: Option<f32>) {
        self.0
            .lock()
            .unwrap()
            .push((format!("progress {tool} {task} {fraction:?}"), Instant::now()));
    }
    fn finished(&self, tool: &str, task: &str) {
        self.0.lock().unwrap().push((format!("finished {tool} {task}"), Instant::now()));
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
    let reports = Arc::new(Reports::default());
    let ctx = ToolCtx::new(None, reports.clone());
    for op in [json!({"op": "admin-steps"}), json!(null)] {
        // Through the normal process (`ToolCtx::elevated`), and called directly in the elevated process.
        reports.0.lock().unwrap().clear();
        let out = if op.is_null() {
            r.tools().invoke("fake.tool", "admin-steps", json!({}), &ctx).unwrap()
        } else {
            r.tools().invoke("fake.tool", "via-admin", op, &ctx).unwrap()
        };
        let answered = Instant::now();
        assert_eq!(out, json!("done"));
        let got = reports.0.lock().unwrap().clone();
        let names: Vec<&str> = got.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "started fake.tool steps",
                "progress fake.tool steps Some(0.5)",
                "progress fake.tool steps Some(1.0)",
                "finished fake.tool steps"
            ]
        );
        // The first progress arrived while the operation was still working (it pauses 600 ms before answering).
        let early = answered.duration_since(got[1].1);
        assert!(early >= Duration::from_millis(400), "progress arrived {early:?} before the answer");
    }
    process.shutdown();
}
