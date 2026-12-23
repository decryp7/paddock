//! What a crash leaves behind, and what the next start does with it. A panic anywhere (a view, a worker thread, with a dialog open)
//! writes `crash-<time>.txt` into the data folder (message, place, thread, version, graphics adapter, stack) and ends the program: a
//! half-alive program with a dead view is worse than a clean restart. The next start finds the file, says what happened, puts the
//! saved layout aside and starts with the default one.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The graphics adapter the main window drew with, for the report; set when the window opens.
static ADAPTER: Mutex<String> = Mutex::new(String::new());

/// A crash report not yet told to the user.
const PREFIX: &str = "crash-";
const SEEN: &str = ".seen";

pub fn set_adapter(text: &str) {
    *ADAPTER.lock().unwrap_or_else(|e| e.into_inner()) = text.to_string();
}

/// The report's text.
fn text(info: &std::panic::PanicHookInfo<'_>, version: &str, at_ms: u128) -> String {
    let message = match info.payload().downcast_ref::<&str>() {
        Some(s) => (*s).to_string(),
        None => info.payload().downcast_ref::<String>().cloned().unwrap_or_else(|| "(no message)".into()),
    };
    let place = info.location().map_or_else(|| "unknown".to_string(), |l| format!("{}:{}", l.file(), l.line()));
    let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
    let adapter = ADAPTER.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let adapter = if adapter.is_empty() { "no window had opened yet" } else { &adapter };
    format!(
        "message: {message}\nwhere: {place}\nthread: {thread}\nversion: {version}\nadapter: {adapter}\ntime: {at_ms}\nstack:\n{}\n",
        std::backtrace::Backtrace::force_capture()
    )
}

/// Writes the report into `data`; the error is for the log, never a second panic.
fn write(data: &Path, report: &str, at_ms: u128) -> std::io::Result<PathBuf> {
    let path = data.join(format!("{PREFIX}{at_ms}.txt"));
    std::fs::write(&path, report)?;
    Ok(path)
}

/// From now on a panic writes its report and ends the program (exit code 101). `then` is told the report's text first (the log).
pub fn install(data: &Path, version: &'static str, then: impl Fn(&str) + Send + Sync + 'static) {
    let data = data.to_path_buf();
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
        let report = text(info, version, at);
        let saved = write(&data, &report, at);
        then(&format!("{}{}", report.lines().take(2).collect::<Vec<_>>().join("; "), match &saved {
            Ok(p) => format!("; report {}", p.display()),
            Err(e) => format!("; the report could not be written: {e}"),
        }));
        usual(info);
        std::process::exit(101);
    }));
}

/// What the last run left, once: the first line of the newest report. The file is kept under a new name so that it is told only once.
pub fn take_previous(data: &Path) -> Option<String> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(data)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(PREFIX) && n.ends_with(".txt")))
        .collect();
    found.sort();
    let newest = found.last()?.clone();
    let first = std::fs::read_to_string(&newest).ok()?.lines().next().unwrap_or("message: (empty report)").to_string();
    for p in &found {
        let mut seen = p.clone().into_os_string();
        seen.push(SEEN);
        if let Err(e) = std::fs::rename(p, &seen) {
            log::warn!("the crash report {} could not be marked as told: {e}", p.display());
        }
    }
    Some(first.trim_start_matches("message: ").to_string())
}

/// The hidden command of the crash proof: panics where `kind` says. `dialog` needs a dialog that is open (the caller opens it).
pub fn plant(kind: &str, cx: &mut gpui::App) -> Result<(), String> {
    use crate::shell::Shell;
    use gpui::AppContext as _;
    let main = cx.global::<Shell>().main().map(|(w, _)| *w).ok_or("no main window is open")?;
    match kind {
        "view" => {
            let _ = main.update(cx, |_, _, _| panic!("planted: a panic in a view"));
            Ok(())
        }
        "worker" => {
            cx.background_spawn(async { panic!("planted: a panic in a worker task") }).detach();
            Ok(())
        }
        "dialog" => {
            let dialog = crate::dialogs::blocking(main.window_id(), cx).ok_or("no dialog is open")?;
            let _ = dialog.update(cx, |_, _, _| panic!("planted: a panic while a dialog is open"));
            Ok(())
        }
        "thread" => {
            // A plain operating-system thread of our own, the way a library's worker would be.
            let worker = std::thread::Builder::new().name("trial-worker".into()).spawn(|| panic!("planted: a panic in a worker thread"));
            let _ = worker.map(|w| w.join());
            Ok(())
        }
        other => Err(format!("no crash kind {other}; known: view, worker, thread, dialog")),
    }
}
