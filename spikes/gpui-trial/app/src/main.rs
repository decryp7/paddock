#![cfg_attr(windows, windows_subsystem = "windows")]
//! Starts the trial app, or one of its self-tests (`--selftest <name>`), which open real windows without taking the focus.

#[cfg(target_os = "macos")]
mod selftest;
#[cfg(target_os = "linux")]
mod selftest_linux;

use gpui::QuitMode;
use gpui_trial::shell::{Config, start};
use gpui_trial::system::message;
use gpui_trial::tray::NativeTray;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;
use std::time::SystemTime;

/// The log starts anew above this size.
const MAX_LOG: u64 = 4 * 1024 * 1024;

struct Args {
    data: PathBuf,
    hidden: bool,
    selftest: Option<String>,
    /// `--crash <view|worker|dialog>`: a hidden command that panics there, for the crash proof.
    crash: Option<String>,
}

fn args() -> Result<Args, String> {
    let mut a = Args {
        data: default_data()?,
        hidden: false,
        selftest: None,
        crash: None,
    };
    let mut given = std::env::args().skip(1);
    while let Some(arg) = given.next() {
        match arg.as_str() {
            "--data" => a.data = given.next().ok_or("--data needs a folder")?.into(),
            "--selftest" => a.selftest = Some(given.next().ok_or("--selftest needs a name")?),
            "--write-events" => {
                let rows = given
                    .next()
                    .and_then(|n| n.parse().ok())
                    .ok_or("--write-events needs a number of rows and a file")?;
                write_events(rows, &given.next().ok_or("--write-events needs a file")?)?;
                std::process::exit(0);
            }
            "--crash" => a.crash = Some(given.next().ok_or("--crash needs view, worker or dialog")?),
            "--hidden" => a.hidden = true,
            // The old Tauri demo of the update proof starts this program again with the arguments it was started with.
            "--update-now" => {}
            other => {
                return Err(format!(
                    "unknown argument {other}; known: --data <folder>, --hidden, --selftest <name>, --write-events <rows> <file>"
                ));
            }
        }
    }
    Ok(a)
}

/// The table's rows as a log file that Debrief reads, to show the same data there.
fn write_events(rows: u64, path: &str) -> Result<(), String> {
    let write = || -> std::io::Result<()> {
        let mut file = std::io::BufWriter::new(File::create_new(path)?);
        for n in 0..rows {
            writeln!(file, "{}", gpui_trial::events::rows::row(n).clef())?;
        }
        file.flush()
    };
    write().map_err(|e| format!("{path}: {e}"))
}

/// `Paddock trial data` beside the `.app` (or beside the program): deleting the folder they are in removes everything.
fn default_data() -> Result<PathBuf, String> {
    // The update proof (docs: brief G1, proof 2): built as the demo it replaces, this program keeps its data where the demo kept it.
    if let Some(id) = option_env!("TRIAL_DATA_ID") {
        return demo_data(id);
    }
    let exe = std::env::current_exe().map_err(|e| format!("the program's own place is unknown: {e}"))?;
    let bundle = exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app"));
    let beside = bundle.unwrap_or(&exe).parent().ok_or("the program has no folder")?;
    Ok(beside.join("Paddock trial data"))
}

/// Where Tauri puts `app_data_dir()` for the identifier `id`: the folder the demo being replaced already uses.
fn demo_data(id: &str) -> Result<PathBuf, String> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let home = var("HOME");
    let base = if cfg!(target_os = "macos") {
        home.map(|h| h.join("Library/Application Support"))
    } else if cfg!(windows) {
        var("APPDATA")
    } else {
        var("XDG_DATA_HOME").or_else(|| home.map(|h| h.join(".local/share")))
    };
    Ok(base.ok_or("no home folder to find the data folder in")?.join(id))
}

struct FileLog(Mutex<File>);

impl log::Log for FileLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level()
            <= if m.target().starts_with("gpui_trial") {
                log::Level::Debug
            } else {
                log::Level::Warn
            }
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            let at = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            let line = format!("{at} {} {} {}\n", r.level(), r.target(), r.args());
            eprint!("{line}");
            // A full disk must not stop the app; the line is on stderr too.
            let _ = self.0.lock().unwrap_or_else(|e| e.into_inner()).write_all(line.as_bytes());
        }
    }
    fn flush(&self) {}
}

fn start_log(data: &Path) -> Result<(), String> {
    let path = data.join("trial.log");
    let big = std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG);
    let file = OpenOptions::new().create(true).write(true).append(!big).truncate(big).open(&path);
    let file = file.map_err(|e| format!("{}: {e}", path.display()))?;
    log::set_boxed_logger(Box::new(FileLog(Mutex::new(file)))).map_err(|e| e.to_string())?;
    log::set_max_level(log::LevelFilter::Debug);
    Ok(())
}

fn main() {
    let args = args().unwrap_or_else(|e| fail(&e));
    if let Err(e) = std::fs::create_dir_all(&args.data) {
        fail(&format!("{}: {e}", args.data.display()));
    }
    start_log(&args.data).unwrap_or_else(|e| fail(&e));
    log::info!("start, pid {}, data {}", std::process::id(), args.data.display());
    // A panic anywhere writes a report into the data folder and ends the program; the next start says what happened.
    gpui_trial::crash::install(&args.data, env!("CARGO_PKG_VERSION"), |what| {
        log::error!("panic: {what}");
        // GPUI's Windows part panics when it cannot start; without a console nobody would see why.
        if cfg!(windows) {
            message("Paddock trial stopped", &format!("{what}\n\nThe details are in trial.log."));
        }
    });
    let app = gpui_platform::application()
        .with_assets(gpui_trial::assets::Assets)
        .with_quit_mode(QuitMode::Explicit);
    app.on_reopen(gpui_trial::shell::show_main);
    // The tray test needs its host on the session bus before the program starts, as a desktop has it.
    #[cfg(target_os = "linux")]
    let tray_host = match args.selftest.as_deref().map(selftest_linux::prepare) {
        Some(Ok(host)) => host,
        Some(Err(e)) => fail(&e),
        None => None,
    };
    app.run(move |cx| {
        let (send, events) = futures::channel::mpsc::unbounded();
        let tray = Rc::new(NativeTray::new(send.clone()));
        let config = Config {
            data: args.data,
            tray: tray.clone(),
            tell: Rc::new(|text| message("Paddock trial", text)),
            events,
            foreground: args.selftest.is_none(),
            hidden: args.hidden,
        };
        if let Err(e) = start(config, cx) {
            log::error!("the app did not start: {e:#}");
            return cx.quit();
        }
        if let Some(kind) = args.crash.clone() {
            // The hidden command of the crash proof: a moment after the window is up, then (for the dialog) with a dialog open.
            cx.spawn(async move |cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(800)).await;
                if kind == "dialog" {
                    cx.update(|cx| gpui_trial::shell::run(&gpui_trial::commands::Command::new(gpui_trial::commands::ABOUT), cx));
                    cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                }
                if let Err(e) = cx.update(|cx| gpui_trial::crash::plant(&kind, cx)) {
                    eprintln!("--crash: {e}");
                    std::process::exit(2);
                }
            })
            .detach();
        }
        #[cfg(target_os = "macos")]
        if let Some(name) = args.selftest {
            selftest::run(name, tray, send, cx);
        }
        #[cfg(target_os = "linux")]
        if let Some(name) = args.selftest {
            selftest_linux::run(name, tray_host, tray, send, cx);
        }
        // The other self-tests look at AppKit's own windows and menus.
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        if args.selftest.is_some() {
            log::error!("the self-tests are written for macOS only");
            cx.quit();
        }
    });
}

fn fail(why: &str) -> ! {
    message("Paddock trial", why);
    std::process::exit(2)
}
