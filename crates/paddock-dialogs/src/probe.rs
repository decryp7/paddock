//! The ADR 0026 §6 real-window probe: opens the REAL dialog frame (`DialogShell` of the built shell-demo, route
//! `index.html#/dialog?id=sd.rename&...`, the URL Rust loads) in a real hidden window, lets it measure itself and send
//! `dialog_ready`, and checks that the window was shown by that ready and not by the deadline, that the page's viewport is
//! exactly the measured content height after the show (no cut-off footer, no scroll bar: the 1.1-0 spike's two failures)
//! and that the footer is fully visible. It needs the real webview, a window system and the built UI, so the ordinary
//! test run skips it: it exits 0 at once unless `PADDOCK_REAL_WINDOWS=1`, and with a message unless `PADDOCK_PROBE_DIST`
//! names the built shell-demo (`npm run build -w ui` then `npx ng build shell-demo` in `ui`: `ui/dist/shell-demo/browser`).
//! The workflow job `dialog-window-probe` (manual runs, or opt-in with the variable `PADDOCK_REAL_WINDOW_PROBE`) sets
//! both. The parent is a visible host window and the dialog is modal; the probe also asserts that the dialog window is
//! still hidden when its page's `dialog_ready` reaches Rust (it is shown by that ready, not before).
//!
//! Run it (from `crates`; `--features tauri`, NOT `--all-features`, which pulls in the mock runtime):
//! `PADDOCK_REAL_WINDOWS=1 PADDOCK_PROBE_DIST=../ui/dist/shell-demo/browser cargo test -p paddock-dialogs
//! --features tauri --test show_probe -- --nocapture` (an absolute `PADDOCK_PROBE_DIST` works from any folder). The
//! probe stands in for the app's shell plugin: the page sends the shell's commands (`dialog_take_input`, `dialog_ready`, ...)
//! as `plugin:paddock-shell|<command>`, so the probe registers a plugin of that name and an ACL that lets the `d-*`
//! windows call it (`probe_context`, built from the app's real `paddock-shell:dialog` capability and the plugin's
//! generated permission set); without either Tauri refuses the calls before the probe sees them, the page never
//! gets its input and the run ends "no report within 90s" (2026-10-29: a harness gap, not a product fault). Every call
//! the page makes is printed with its time (`show_probe: <ms> ms  <command> from <label>`). The capability is read
//! at run time from `apps/shell-demo` (missing: exit 1 "needs apps/shell-demo checked out"), so a sparse worktree still
//! compiles. A Tauri app owns the main thread, hence `harness = false`; the result is the exit code (0 pass, 1 failed,
//! 2 timed out).

use crate::contract::Kind;
use crate::tauri::WindowHooks;
use crate::{Contracts, DialogRequest, Dialogs, Entry, Shape, Width};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use tauri::test::mock_context;
use tauri::utils::acl::capability::Capability;
use tauri::utils::acl::manifest::{Manifest, PermissionFile};
use tauri::utils::acl::resolved::Resolved;
use tauri::utils::assets::{AssetKey, AssetsIter, CspHash};
use tauri::{Assets, Listener, Manager, Runtime, WebviewUrl, WebviewWindowBuilder, Wry};

/// Far longer than the probe waits: only the page's `dialog_ready` can show the window in time.
const DEADLINE: Duration = Duration::from_secs(300);
/// The probe gives up (exit 2) after this: a hung webview must fail the run, not hold it.
const GIVE_UP: Duration = Duration::from_secs(90);

/// The hidden host window's page: the dialog's parent needs none of the demo.
const HOST: &str = "<!doctype html><html><head><meta charset=\"utf-8\"></head><body></body></html>";

/// Sent to the shown dialog window: what the user sees, read at once and once more from a short timer. Not from
/// animation frames: a sleeping display runs none, and the report must still come (ER-12: it waits on the event).
const REPORT_SCRIPT: &str = r#"(() => {
  const send = (phase) => {
    const f = document.querySelector('[data-testid=dialog-footer]');
    const r = f ? f.getBoundingClientRect() : null;
    window.__TAURI_INTERNALS__.invoke('probe_report', {
      phase, inner: window.innerHeight, scroll: document.scrollingElement.scrollHeight,
      footerBottom: r ? r.bottom : -1, footerHeight: r ? r.height : 0 });
  };
  send('now');
  setTimeout(() => send('timer'), 50);
})();"#;

/// The built shell-demo, served from disk as the app's assets.
struct DistAssets {
    dist: PathBuf,
}

impl<R: Runtime> Assets<R> for DistAssets {
    fn get(&self, key: &AssetKey) -> Option<Cow<'_, [u8]>> {
        let path: &str = key.as_ref();
        let path = path.trim_start_matches('/');
        if path == "host.html" {
            return Some(Cow::Borrowed(HOST.as_bytes()));
        }
        let path = if path.is_empty() { "index.html" } else { path };
        if path.split('/').any(|c| c == ".." || c.contains('\\')) {
            return None;
        }
        std::fs::read(self.dist.join(path)).ok().map(Cow::Owned)
    }
    fn iter(&self) -> Box<AssetsIter<'_>> {
        Box::new(std::iter::empty())
    }
    fn csp_hashes(&self, _: &AssetKey) -> Box<dyn Iterator<Item = CspHash<'_>> + '_> {
        Box::new(std::iter::empty())
    }
}

paddock_commands::command_table! {
    static TABLE, macro handler;
    Mutation [MAIN | DIALOG] limit 9 * paddock_commands::MIB => crate::tauri::dialog_open,
    Query [DIALOG] => crate::tauri::dialog_take_input,
    Mutation [DIALOG] limit 2 * paddock_commands::MIB => crate::tauri::dialog_close,
    Quiet [DIALOG] => crate::tauri::dialog_ready,
    Quiet [DIALOG] => crate::tauri::dialog_measure,
}

#[derive(serde::Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct Report {
    phase: String,
    inner: f64,
    scroll: f64,
    footer_bottom: f64,
    footer_height: f64,
}

/// The shell plugin's name, as the page's `shellInvoke` addresses it.
const SHELL_PLUGIN: &str = "paddock-shell";

/// What a probe run needs from the app it stands in for: the built UI, the dialog-window capability and the shell plugin's
/// permission files (read at run time), the dialogs to try, and which one and which scenario this run is.
pub struct Probe {
    /// The built app UI (a folder with `index.html`).
    pub dist: PathBuf,
    /// The app's dialog-window capability (`capabilities/dialog.json`).
    pub capability: PathBuf,
    /// The shell plugin's `permissions` folder (with `window-classes.toml` and `autogenerated/commands`).
    pub shell_permissions: PathBuf,
    /// The dialogs the app can be probed with; `select` names one.
    pub fixtures: Vec<Fixture>,
    pub select: String,
    /// `remember` or `resize` (see [`scenario`]); none for the opening checks only.
    pub scenario: Option<String>,
}

/// One dialog of the app under probe and how its opening height is judged.
#[derive(Clone)]
pub struct Fixture {
    pub name: &'static str,
    pub entry: Entry,
    pub expect: Expect,
}

static PROBE: std::sync::OnceLock<Probe> = std::sync::OnceLock::new();

fn probe() -> &'static Probe {
    PROBE.get().expect("the probe is configured before it runs")
}

/// Every permission file of the shell plugin: Tauri's per-command ones and the generated sets.
fn shell_permission_files() -> Result<Vec<PermissionFile>, String> {
    let shell = probe().shell_permissions.clone();
    let mut paths = vec![shell.join("window-classes.toml")];
    let commands = std::fs::read_dir(shell.join("autogenerated/commands"))
        .map_err(|e| format!("cannot read the shell plugin's permission files: {e}"))?;
    paths.extend(commands.filter_map(|e| e.ok()).map(|e| e.path()));
    paths
        .iter()
        .map(|p| {
            let text = std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?;
            toml::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))
        })
        .collect()
}

/// The mock context with an ACL resolved by Tauri from the REAL dialog capability (`apps/shell-demo`, the same file the
/// app ships) and the shell plugin's generated permission sets, as `crates/paddock-shell/tests/it/plugin.rs` does. A
/// missing or wrong capability (the set left out, a command left out of the set, a window pattern that is not `d-*`)
/// fails the probe the way it fails an app's dialogs: Tauri refuses `plugin:paddock-shell|...` and the page never readies.
/// `core:event:default` is not resolvable here (Tauri's own plugin), so the two event commands the dialog shell uses to
/// listen for its close request are granted to the same windows by hand.
fn probe_context<A: Assets<Wry>>(assets: A) -> Result<tauri::Context<Wry>, String> {
    let path = probe().capability.clone();
    let text = std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "needs apps/shell-demo checked out ({}: {e})",
            path.display()
        )
    })?;
    let mut json: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if let Some(p) = json.get_mut("permissions").and_then(|p| p.as_array_mut()) {
        p.retain(|x| !x.as_str().is_some_and(|s| s.starts_with("core:")));
    }
    let capability: Capability =
        serde_json::from_value(json).map_err(|e| format!("{}: {e}", path.display()))?;
    let acl = BTreeMap::from([
        (
            SHELL_PLUGIN.to_string(),
            Manifest::new(shell_permission_files()?, None),
        ),
        // Names Tauri's `event` plugin in the ACL (an empty manifest: its permissions are not resolved here, see above), so
        // a refusal of its commands reads "not allowed" rather than "Plugin not found".
        ("event".to_string(), Manifest::new(Vec::new(), None)),
    ]);
    let mut resolved = Resolved::resolve(
        &acl,
        BTreeMap::from([(capability.identifier.clone(), capability)]),
        tauri::utils::platform::Target::current(),
    )
    .map_err(|e| format!("the dialog capability does not resolve: {e}"))?;
    // The windows the capability resolved for the dialog commands (none: the capability grants the page nothing).
    let granted = resolved
        .allowed_commands
        .get(&format!("plugin:{SHELL_PLUGIN}|dialog_ready"))
        .and_then(|c| c.first().cloned())
        .ok_or("the dialog capability grants no dialog_ready: the dialog page could never become ready")?;
    for c in ["listen", "unlisten"] {
        resolved
            .allowed_commands
            .insert(format!("plugin:event|{c}"), vec![granted.clone()]);
    }
    let mut context = mock_context(assets);
    *context.runtime_authority_mut() = tauri::runtime_authority!(acl, resolved);
    Ok(context)
}

/// The calls the page made, with the milliseconds since the probe started: printed as it goes (the per-step timings of a
/// good run) and again when the probe gives up, so a page whose calls are refused or never made shows it.
struct Trace {
    start: std::time::Instant,
    calls: std::sync::Mutex<Vec<String>>,
}

impl Default for Trace {
    fn default() -> Self {
        Self {
            // conformance: clock — start of a monotonic timer kept in this value; no test needs to set it
            start: std::time::Instant::now(),
            calls: Default::default(),
        }
    }
}

impl Trace {
    fn note(&self, what: &str) {
        let line = format!("{:>5} ms  {what}", self.start.elapsed().as_millis());
        eprintln!("show_probe: {line}");
        self.calls.lock().unwrap().push(line);
    }
    fn seen(&self) -> String {
        let calls = self.calls.lock().unwrap();
        if calls.is_empty() {
            "none".into()
        } else {
            calls.join("; ")
        }
    }
}

/// A setup failure: the reason on stderr and exit code 1 (the probe's contract: 0 pass, 1 failed, 2 timed out).
fn die<E: std::fmt::Debug>(what: &str, e: E) -> ! {
    eprintln!("show_probe: FAILED: {what}: {e:?}");
    std::process::exit(1);
}

/// The built shell-demo's folder, or why the probe does not run.
fn dist() -> Result<PathBuf, String> {
    let dist = std::env::var_os("PADDOCK_PROBE_DIST").map(PathBuf::from);
    match dist {
        Some(d) if d.join("index.html").is_file() => Ok(d),
        Some(d) => Err(format!("PADDOCK_PROBE_DIST={} has no index.html; build the shell-demo first", d.display())),
        None => Err("PADDOCK_PROBE_DIST is not set; point it at the built shell-demo (ui/dist/shell-demo/browser)".into()),
    }
}

/// How the shown window's height is judged, per kind (ADR 0043 §1).
#[derive(Clone, Copy)]
pub enum Expect {
    /// `Height { Always }`: the viewport is the measured content, at least the dialog floor.
    Fitted,
    /// `Height { Never }`: opens at the content, at least the viewer's preferred height.
    Viewer,
    /// `Manual`: the declared size; only that nothing is cut off and the window is at least the floor.
    Tool,
}

/// The fixture this run opens.
fn spec() -> &'static Fixture {
    let p = probe();
    p.fixtures
        .iter()
        .find(|f| f.name == p.select)
        .unwrap_or_else(|| die("no such fixture", &p.select))
}

/// The shell-demo's dialogs, one of each kind: `rename` (a form, the default), `confirm-reset` (a decision), `about` (a
/// viewer) and `settings` (a tool).
pub fn shell_demo_fixtures() -> Vec<Fixture> {
    vec![
        Fixture {
            name: "confirm-reset",
            entry: Entry::new("sd.confirm-reset", Shape::Decision),
            expect: Expect::Fitted,
        },
        Fixture {
            name: "about",
            entry: Entry {
                width: Some(Width::Wide),
                height: Some(560),
                ..Entry::new("sd.about", Shape::Viewer)
            },
            expect: Expect::Viewer,
        },
        Fixture {
            name: "settings",
            entry: Entry {
                height: Some(620),
                ..Entry::new("pd.settings", Shape::Tool)
            },
            expect: Expect::Tool,
        },
        Fixture {
            name: "rename",
            entry: Entry {
                width: Some(Width::Narrow),
                ..Entry::new("sd.rename", Shape::Form(crate::Modality::Modal))
            },
            expect: Expect::Fitted,
        },
    ]
}

/// The dialogs' own log lines (the fit log of ADR 0043 §3) on stderr, so a run that ends "no report" shows why.
struct StderrLog;

impl log::Log for StderrLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.target().starts_with("paddock")
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            eprintln!("show_probe: log {} {}", r.level(), r.args());
        }
    }
    fn flush(&self) {}
}

/// The shell-demo probe of the environment: `PADDOCK_REAL_WINDOWS=1` to run at all, `PADDOCK_PROBE_DIST` (the built
/// shell-demo), `PADDOCK_PROBE_DIALOG` (a fixture of [`shell_demo_fixtures`]), `PADDOCK_PROBE_SCENARIO`,
/// `PADDOCK_PROBE_CRATE_DIR` (another copy of this crate's folder, for a machine that did not build the probe) and
/// `PADDOCK_PROBE_HOLD` (a file whose existence releases the shown window). Returns at once when skipped.
pub fn run_from_env() {
    if std::env::var("PADDOCK_REAL_WINDOWS").as_deref() != Ok("1") {
        eprintln!("show_probe: skipped (set PADDOCK_REAL_WINDOWS=1 to open a real window)");
        return;
    }
    let dist = match dist() {
        Ok(d) => d,
        Err(why) => {
            eprintln!("show_probe: skipped: {why}");
            return;
        }
    };
    let base = PathBuf::from(
        std::env::var("PADDOCK_PROBE_CRATE_DIR")
            .unwrap_or_else(|_| env!("CARGO_MANIFEST_DIR").to_string()),
    );
    run(Probe {
        dist,
        capability: base.join("../../apps/shell-demo/src-tauri/capabilities/dialog.json"),
        shell_permissions: base.join("../paddock-shell/permissions"),
        fixtures: shell_demo_fixtures(),
        select: std::env::var("PADDOCK_PROBE_DIALOG").unwrap_or_else(|_| "rename".into()),
        scenario: std::env::var("PADDOCK_PROBE_SCENARIO").ok(),
    });
}

/// Opens the selected fixture of `probe` in a real window and checks it; never returns (the process exits with 0 on a
/// pass, 1 on a failure, 2 on a timeout). Call it from a binary or test with `harness = false`: Tauri owns the main thread.
pub fn run(config: Probe) -> ! {
    let dist = config.dist.clone();
    if PROBE.set(config).is_err() {
        die("the probe was configured twice", "run");
    }
    let _ = log::set_logger(&StderrLog).map(|()| log::set_max_level(log::LevelFilter::Debug));
    let context = match probe_context(DistAssets { dist }) {
        Ok(c) => c,
        Err(why) => {
            eprintln!("show_probe: FAILED: {why}");
            std::process::exit(1);
        }
    };
    let (report_tx, report_rx) = mpsc::channel::<Report>();
    let guard = paddock_commands::tauri::Guard::new(&TABLE).dialog_grants(crate::tauri::grant_of);
    let guarded = guard.wrap(handler!());
    let report_tx = std::sync::Mutex::new(report_tx);
    // Whether the dialog window was still hidden when its page's `dialog_ready` arrived (checked before it is handled).
    let hidden_at_ready = Arc::new(AtomicBool::new(false));
    let saw_ready = Arc::new(AtomicBool::new(false));
    // The content height (CSS px) of the last `dialog_measure` the page sent: what the window should have been sized to.
    let measured_content = Arc::new(Mutex::new(None::<f64>));
    let measured_sink = measured_content.clone();
    let (hidden_flag, ready_flag) = (hidden_at_ready.clone(), saw_ready.clone());
    let trace = Arc::new(Trace::default());
    let watchdog_trace = trace.clone();
    let on_invoke = Arc::new(move |invoke: tauri::ipc::Invoke<Wry>| -> bool {
        trace.note(&format!(
            "{} from {}",
            invoke.message.command(),
            invoke.message.webview().label()
        ));
        match invoke.message.command() {
            "probe_report" => {
                if let tauri::ipc::InvokeBody::Json(v) = invoke.message.payload()
                    && let Ok(r) = serde_json::from_value::<Report>(v.clone())
                {
                    let _ = report_tx.lock().unwrap().send(r);
                }
                invoke.resolver.resolve(());
                true
            }
            // The shell plugin's start-up handshake (every dialog window's base commands): nothing to answer here.
            "window_pong" | "window_ready" => {
                invoke.resolver.resolve(());
                true
            }
            "dialog_measure" => {
                if let tauri::ipc::InvokeBody::Json(v) = invoke.message.payload() {
                    *measured_sink.lock().unwrap() = v["measure"]["content"]["height"].as_f64();
                }
                guarded(invoke)
            }
            "dialog_ready" => {
                let hidden = invoke
                    .message
                    .webview()
                    .window()
                    .is_visible()
                    .map(|v| !v)
                    .unwrap_or(false);
                hidden_flag.store(hidden, Ordering::SeqCst);
                ready_flag.store(true, Ordering::SeqCst);
                guarded(invoke)
            }
            _ => guarded(invoke),
        }
    });
    // The page sends the shell's commands (`dialog_*` among them) as `plugin:paddock-shell|<command>` (`shellInvoke`),
    // which only a plugin of that name receives; the probe's own `probe_*` calls go to the app.
    let plugin_invoke = on_invoke.clone();
    let app_invoke = on_invoke.clone();
    let app = tauri::Builder::<Wry>::new()
        .plugin(
            tauri::plugin::Builder::<Wry, ()>::new("paddock-shell")
                .invoke_handler(move |invoke| plugin_invoke(invoke))
                .build(),
        )
        .invoke_handler(move |invoke| app_invoke(invoke))
        // The app forwards window events to the dialogs (its `Resized` is what lets a measured dialog be shown, ADR 0043 §3).
        .on_window_event(crate::tauri::on_window_event)
        .build(context)
        .unwrap_or_else(|e| die("the real-runtime app does not build", e));
    let contracts = Contracts::from_entries(&[spec().entry], &[])
        .unwrap_or_else(|e| die("the dialog contract is invalid", e));
    app.manage(Dialogs::new(std::sync::Arc::new(contracts)).with_show_deadline(DEADLINE));
    app.manage(WindowHooks::<Wry>::new().built(no_transitions));
    // A visible host window: the modal's parent, as in an app.
    WebviewWindowBuilder::new(&app, "main", WebviewUrl::App("host.html".into()))
        .visible(true)
        .build()
        .unwrap_or_else(|e| die("the host window does not open", e));

    // When the dialog is shown, ask its page what it looks like after two frames.
    let handle = app.handle().clone();
    app.listen_any(crate::SHOWN_EVENT, {
        let handle = handle.clone();
        move |_| {
            let label = handle.state::<Dialogs>().of_host("main").into_iter().next();
            if let Some(w) = label.and_then(|l| handle.get_webview_window(&l)) {
                let _ = w.eval(REPORT_SCRIPT);
            }
        }
    });

    // The size-mode events the glue tells the page of (a user resize turns `Height` into `Manual`, ADR 0043 D4).
    let (mode_tx, mode_rx) = mpsc::channel::<String>();
    app.listen_any(crate::SIZE_MODE_EVENT, move |e| {
        let _ = mode_tx.send(e.payload().to_string());
    });
    let (done_tx, done_rx) = mpsc::channel::<()>();
    // Only a failure path: the probe is event-driven, this just stops a hung webview from holding the run.
    let watchdog_handle = handle.clone();
    std::thread::spawn(move || {
        if done_rx.recv_timeout(GIVE_UP).is_err() {
            eprintln!(
                "show_probe: no report within {GIVE_UP:?}: the dialog page never became ready; calls seen: {}",
                watchdog_trace.seen()
            );
            watchdog_handle.exit(2);
        }
    });
    std::thread::spawn({
        let handle = handle.clone();
        move || {
            // The first report (read at once) decides when it holds; if not, the second (from the timer) gets a say:
            // the layout of a just-shown window can take a moment, and neither is awaited by sleeping.
            let code = match report_rx.recv() {
                Ok(first) => {
                    let mut failures = check(
                        &handle,
                        &first,
                        &hidden_at_ready,
                        &saw_ready,
                        &measured_content,
                    );
                    if !failures.is_empty()
                        && let Ok(second) = report_rx.recv()
                    {
                        failures = check(
                            &handle,
                            &second,
                            &hidden_at_ready,
                            &saw_ready,
                            &measured_content,
                        );
                    }
                    if failures.is_empty() {
                        failures.extend(scenario(&handle, &mode_rx, &measured_content));
                    }
                    finish(&failures)
                }
                Err(_) => 1,
            };
            // A run that takes screenshots names a file; the window stays up until it exists (or 30 s pass).
            if let Ok(file) = std::env::var("PADDOCK_PROBE_HOLD") {
                // conformance: clock — deadline of a bounded wait, a hang detector no test needs to set
                let end = std::time::Instant::now() + Duration::from_secs(30);
                // conformance: clock — deadline of a bounded wait, a hang detector no test needs to set
                while !std::path::Path::new(&file).exists() && std::time::Instant::now() < end {
                    std::thread::yield_now();
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            let _ = done_tx.send(());
            handle.exit(code);
        }
    });

    app.run(move |app, event| {
        if let tauri::RunEvent::Ready = event {
            let request = DialogRequest {
                dialog_id: spec().entry.id.into(),
                instance: None,
                title: "Probe".into(),
                input: Some(serde_json::json!({ "current": "Shell demo" })),
                remembered: (probe().scenario.as_deref() == Some("remember")).then_some(
                    crate::placement::Remembered {
                        dx: 20.0,
                        dy: 20.0,
                        width: REMEMBERED.0,
                        height: REMEMBERED.1,
                    },
                ),
                theme: Some(crate::Theme::Dark),
            };
            if let Err(e) = crate::tauri::open(app, "main", request) {
                eprintln!("show_probe: the dialog did not open: {e:?}");
                app.exit(1);
            }
        }
    });
    std::process::exit(2)
}

/// What the report shows is wrong (empty: the probe's expectations hold).
fn check(
    app: &tauri::AppHandle<Wry>,
    r: &Report,
    hidden_at_ready: &AtomicBool,
    saw_ready: &AtomicBool,
    measured_content: &Mutex<Option<f64>>,
) -> Vec<String> {
    let dialogs = app.state::<Dialogs>();
    let Some(label) = dialogs.of_host("main").into_iter().next() else {
        return vec!["the dialog is gone".into()];
    };
    let Some(entry) = dialogs.get(&label) else {
        return vec!["the dialog is not registered".into()];
    };
    let mut failures = Vec::new();
    if !saw_ready.load(Ordering::SeqCst) {
        failures.push("the page never sent dialog_ready".to_string());
    } else if !hidden_at_ready.load(Ordering::SeqCst) {
        failures
            .push("the dialog window was already visible when dialog_ready arrived".to_string());
    }
    // Shown by the page's ready (the deadline is minutes away), and ready recorded the frame's measure.
    if !entry.shown {
        failures.push("the window was not shown".to_string());
    }
    let Some(measured) = *measured_content.lock().unwrap() else {
        failures.push("the page sent no dialog_measure".to_string());
        return failures;
    };
    // Exact after the show: the viewport is the measured content height (nothing cut off, no scroll) and the whole
    // footer is inside it.
    // ADR 0043 through `crate::expect` (the spec, independent of the size state): max(floor, min(content, cap)),
    // lowered to what the work area holds. The frame is outer minus inner, which on Windows counts the invisible resize
    // borders (about 8 px a side), so the expected height is a range between the two readings of the frame.
    let (lo, hi) = expected_range(app, &label, measured);
    let wrong = r.inner < lo - 1.0 || r.inner > hi + 1.0;
    if wrong {
        failures.push(format!(
            "the viewport is {} px for a measured frame of {measured} px (floor, then a viewport delta)",
            r.inner
        ));
    }
    if r.scroll - r.inner > 1.0 {
        failures.push(format!(
            "the page scrolls: {} px of content in {} px",
            r.scroll, r.inner
        ));
    }
    if r.footer_height <= 0.0 || r.footer_bottom > r.inner + 0.5 {
        failures.push(format!(
            "the footer is cut off: it is {} px tall and ends at {} px of a {} px viewport",
            r.footer_height, r.footer_bottom, r.inner
        ));
    }
    if failures.is_empty() {
        eprintln!(
            "show_probe: ok on the {} report ({r:?}, measured {measured} px)",
            r.phase
        );
        eprintln!("show_probe: window {}", geometry(app, &label));
    }
    failures
}

/// Windows fades a window in over a quarter of a second; a screenshot taken the moment the window is shown would catch it
/// half transparent. DWM's own switch turns the transition off for the window, so the shown state is the final picture
/// (nothing waits a fixed time).
#[cfg(windows)]
fn no_transitions(w: &tauri::WebviewWindow<Wry>) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
    use windows::core::BOOL;
    if let Ok(h) = w.hwnd() {
        let off = BOOL(1);
        // SAFETY: a BOOL attribute of a live window, set once at its creation.
        let _ = unsafe {
            DwmSetWindowAttribute(
                HWND(h.0),
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&raw const off).cast(),
                size_of::<BOOL>() as u32,
            )
        };
    }
}

#[cfg(not(windows))]
fn no_transitions(_: &tauri::WebviewWindow<Wry>) {}

/// The size a dialog is asked to open at in the `remember` scenario (logical px): a tool keeps it, nothing else does (D3).
const REMEMBERED: (f64, f64) = (520.0, 420.0);

/// The window's inner size, logical px.
fn inner_logical(app: &tauri::AppHandle<Wry>) -> Option<(f64, f64)> {
    let label = app.state::<Dialogs>().of_host("main").into_iter().next()?;
    let w = app.get_webview_window(&label)?;
    let scale = w.scale_factor().ok()?;
    let s = w.inner_size().ok()?;
    Some((f64::from(s.width) / scale, f64::from(s.height) / scale))
}

/// The scenario after the opening checks passed (`PADDOCK_PROBE_SCENARIO`): `remember` (the dialog was asked to open at a
/// remembered size: only a tool keeps it) or `resize` (the user resizes it: a `Height` kind turns `Manual` and says so,
/// a tool, already `Manual`, stays quiet; the size stays what the user made it).
fn scenario(
    app: &tauri::AppHandle<Wry>,
    modes: &mpsc::Receiver<String>,
    measured_content: &Mutex<Option<f64>>,
) -> Vec<String> {
    let Some(which) = probe().scenario.clone() else {
        return Vec::new();
    };
    let tool = matches!(spec().expect, Expect::Tool);
    let Some((w, h)) = inner_logical(app) else {
        return vec!["the dialog is gone".into()];
    };
    let mut failures = Vec::new();
    match which.as_str() {
        "remember" => {
            let (work, frame) =
                screen_facts(app, &app.state::<Dialogs>().of_host("main").remove(0));
            let fits = work - frame >= REMEMBERED.1;
            let kept = (w - REMEMBERED.0).abs() <= 1.0 && (h - REMEMBERED.1).abs() <= 1.0;
            if tool && fits && !kept {
                failures.push(format!("a tool did not keep its remembered size: {w}x{h}"));
            }
            if !tool && (w - REMEMBERED.0).abs() <= 1.0 {
                failures.push(format!("a non-tool took the remembered width: {w}x{h}"));
            }
            eprintln!("show_probe: scenario remember: {w}x{h} logical (tool {tool})");
        }
        "resize" => {
            let label = app.state::<Dialogs>().of_host("main").remove(0);
            let Some(win) = app.get_webview_window(&label) else {
                return vec!["the dialog is gone".into()];
            };
            // The window system resizes it, not the dialogs layer: what a user dragging an edge looks like to the glue.
            let _ = win.set_size(tauri::LogicalSize::new(w + 60.0, h + 60.0));
            // conformance: clock — deadline of a bounded wait, a hang detector no test needs to set
            let end = std::time::Instant::now() + Duration::from_secs(20);
            let mut got = None;
            // conformance: clock — deadline of a bounded wait, a hang detector no test needs to set
            while got.is_none() && std::time::Instant::now() < end {
                got = inner_logical(app).filter(|(nw, nh)| {
                    (nw - (w + 60.0)).abs() <= 1.0 && (nh - (h + 60.0)).abs() <= 1.0
                });
                if got.is_none() {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            if got.is_none() {
                failures.push("the window did not take the new size".into());
            }
            if tool {
                if let Ok(m) = modes.try_recv() {
                    failures.push(format!(
                        "a tool (already Manual) announced a mode change: {m}"
                    ));
                }
            } else {
                match modes.recv_timeout(Duration::from_secs(20)) {
                    Ok(m) if m.contains("manual") => {}
                    Ok(m) => failures.push(format!("a user resize announced {m}, not Manual")),
                    Err(_) => {
                        failures.push("a user resize did not switch the dialog to Manual".into())
                    }
                }
            }
            eprintln!(
                "show_probe: scenario resize: {w}x{h} -> {:?} logical (tool {tool})",
                got
            );
        }
        "user" => {
            // Real input (a border drag, Win+Left) is made by the script that runs this probe, which sees the line below.
            eprintln!("show_probe: awaiting user input at {w}x{h} logical (tool {tool})");
            // conformance: clock — deadline of a bounded wait, a hang detector no test needs to set
            let end = std::time::Instant::now() + Duration::from_secs(90);
            let mut now = (w, h);
            // conformance: clock — deadline of a bounded wait, a hang detector no test needs to set
            while std::time::Instant::now() < end
                && ((now.0 - w).abs() < 1.0 && (now.1 - h).abs() < 1.0)
            {
                std::thread::sleep(Duration::from_millis(50));
                now = inner_logical(app).unwrap_or(now);
            }
            if (now.0 - w).abs() < 1.0 && (now.1 - h).abs() < 1.0 {
                failures.push("the window did not change size under the user's input".into());
            } else if !tool {
                match modes.recv_timeout(Duration::from_secs(20)) {
                    Ok(m) if m.contains("manual") => {}
                    Ok(m) => failures.push(format!("a user resize announced {m}, not Manual")),
                    Err(_) => {
                        failures.push("a user resize did not switch the dialog to Manual".into())
                    }
                }
            } else if let Ok(m) = modes.try_recv() {
                failures.push(format!("a tool announced a mode change: {m}"));
            }
            eprintln!(
                "show_probe: scenario user: {w}x{h} -> {:.1}x{:.1} logical (tool {tool})",
                now.0, now.1
            );
        }
        "dpi" => {
            // The display scale is changed from outside while the dialog is open (WM_DPICHANGED); the window keeps its
            // logical size, or is re-judged on the new screen.
            let label = app.state::<Dialogs>().of_host("main").remove(0);
            let scale_of = || {
                app.get_webview_window(&label)
                    .and_then(|win| win.scale_factor().ok())
            };
            let s0 = scale_of().unwrap_or(1.0);
            eprintln!("show_probe: awaiting a scale change from {s0} at {w}x{h} logical");
            // conformance: clock — deadline of a bounded wait, a hang detector no test needs to set
            let end = std::time::Instant::now() + Duration::from_secs(90);
            while scale_of().is_some_and(|s| (s - s0).abs() < 0.01)
                // conformance: clock — deadline of a bounded wait, a hang detector no test needs to set
                && std::time::Instant::now() < end
            {
                std::thread::sleep(Duration::from_millis(100));
            }
            let s1 = scale_of().unwrap_or(s0);
            if (s1 - s0).abs() < 0.01 {
                return vec!["the scale did not change".into()];
            }
            let measured = measured_content.lock().unwrap().unwrap_or(0.0);
            // conformance: clock — deadline of a bounded wait, a hang detector no test needs to set
            let end = std::time::Instant::now() + Duration::from_secs(30);
            let mut ok = false;
            let mut now = (w, h);
            // conformance: clock — deadline of a bounded wait, a hang detector no test needs to set
            while !ok && std::time::Instant::now() < end {
                now = inner_logical(app).unwrap_or(now);
                let (lo, hi) = expected_range(app, &label, measured);
                let width_kept = (now.0 - w).abs() <= 2.0;
                ok = width_kept && now.1 >= lo - 2.0 && now.1 <= hi + 2.0;
                if !ok {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            if !ok {
                failures.push(format!("after the scale change {s0} -> {s1} the window is {:.1}x{:.1} logical, was {w}x{h}", now.0, now.1));
            }
            eprintln!(
                "show_probe: scenario dpi: scale {s0} -> {s1}, {w}x{h} -> {:.1}x{:.1} logical ({})",
                now.0,
                now.1,
                geometry(app, &label)
            );
        }
        other => failures.push(format!("unknown PADDOCK_PROBE_SCENARIO {other}")),
    }
    failures
}

/// The work area's height and the frame's (outer minus inner), logical px, of the dialog window as it is now.
fn screen_facts(app: &tauri::AppHandle<Wry>, label: &str) -> (f64, f64) {
    let Some(w) = app.get_webview_window(label) else {
        return (0.0, 0.0);
    };
    let scale = w.scale_factor().unwrap_or(1.0);
    let (outer, inner) = (
        w.outer_size().unwrap_or_default(),
        w.inner_size().unwrap_or_default(),
    );
    let work = w
        .current_monitor()
        .ok()
        .flatten()
        .map_or(0.0, |m| f64::from(m.work_area().size.height) / scale);
    (
        work,
        f64::from(outer.height.saturating_sub(inner.height)) / scale,
    )
}

/// The inner height range ADR 0043 allows for the dialog `label` now (see [`crate::expect`]), from the screen it is on.
fn expected_range(app: &tauri::AppHandle<Wry>, label: &str, measured: f64) -> (f64, f64) {
    let (floor, mode) = match spec().expect {
        Expect::Viewer => (crate::contract::VIEWER_MIN.height, Kind::Viewer),
        Expect::Tool => (crate::contract::DIALOG_MIN.height, Kind::Tool),
        Expect::Fitted => (crate::contract::DIALOG_MIN.height, Kind::Form),
    };
    let (work, frame) = screen_facts(app, label);
    crate::expect::opening_range(
        mode.policy().size_mode,
        floor,
        measured,
        spec().entry.height.map(f64::from),
        work,
        frame,
        16.0,
    )
}

/// The window as the OS has it (physical px, and the logical size from its scale), for the run record.
fn geometry(app: &tauri::AppHandle<Wry>, label: &str) -> String {
    let Some(w) = app.get_webview_window(label) else {
        return "gone".into();
    };
    let scale = w.scale_factor().unwrap_or(0.0);
    let inner = w.inner_size().unwrap_or_default();
    let outer = w.outer_size().unwrap_or_default();
    let at = w.outer_position().unwrap_or_default();
    let work = w.current_monitor().ok().flatten().map(|m| *m.work_area());
    format!(
        "scale {scale} inner {}x{} physical = {:.1}x{:.1} logical, outer {}x{} at {},{}, work area {:?}",
        inner.width,
        inner.height,
        f64::from(inner.width) / scale,
        f64::from(inner.height) / scale,
        outer.width,
        outer.height,
        at.x,
        at.y,
        work.map(|a| (a.position.x, a.position.y, a.size.width, a.size.height)),
    )
}

/// The exit code for the failures found.
fn finish(failures: &[String]) -> i32 {
    for f in failures {
        eprintln!("show_probe: FAILED: {f}");
    }
    i32::from(!failures.is_empty())
}
