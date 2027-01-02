//! The program: its start and its end.

use super::{bus, desk, menus, status, system, tray};
use crate::activity;
use crate::app::App as Debrief;
use crate::app_context::AppContext;
use crate::background::{BackgroundTasks, TaskKind};
use crate::jobs::Jobs;
use crate::window_manager;
use crate::window_prefs::{self, SharedPrefs};
use debrief_ipc::gate::{self, NotEnded};
use futures::FutureExt;
use gpui::theme::{Accent, Look};
use gpui::{App, AppContext as _, Result, Task};
use paddock_desktop::about::About;
use paddock_desktop::app::{self, Open, Program, Spec};
use paddock_desktop::notices::{self, NoticeSeverity, SharedOsSettings, SystemClock, Toaster};
use paddock_desktop::tray::Native;
use paddock_desktop::windows::{self, Ended, Follows, LastWork, OnClose, Out, Showing};
use paddock_desktop::{about, layout, logging, settings};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// So long the end waits for Debrief's last work, all its steps together ([`crate::lifecycle::exit_teardown`]).
pub(crate) const LAST: Duration = Duration::from_secs(10);
/// So long an update waits for the plugins and the store worker. An idle one ends within two seconds. Shorter than [`LAST`], so that the log
/// can name who still runs.
const CHILDREN: Duration = Duration::from_secs(8);

/// What the kit has to know about Debrief.
pub const SPEC: Spec = Spec {
    id: "debrief",
    name: "Debrief",
    version: env!("CARGO_PKG_VERSION"),
    accent: Accent::BLUE,
    schemes: &[],
    updates: None,
};

/// Runs Debrief until it ends.
pub fn run() -> ExitCode {
    let first = std::env::args_os().nth(1);
    // The self-test checks the program and touches no folder.
    let checks_itself = first.is_some_and(|first| first == paddock_proc::self_test::FLAG);
    let ended = if checks_itself {
        None
    } else {
        crate::start::ends_before_it_starts()
    };
    if let Some(code) = ended {
        return u8::try_from(code).map_or(ExitCode::FAILURE, ExitCode::from);
    }
    app::run(SPEC, gpui::assets::Assets, begin, open)
}

/// The parts of the real system, and then [`start`].
fn begin(cx: &mut App) -> Result<Option<Showing>> {
    gpui::init(Look::new(SPEC.accent), cx)?;
    if let Some(log) = Program::get(cx).and_then(|program| program.log.clone()) {
        crate::logging::uses(log);
    }
    let toaster = Arc::new(notices::Native::new(activity::report::cli::IDENTIFIER, SPEC.name, cx));
    let icon: tray::Make = Box::new(|events, cx| Rc::new(Native::new(tray::PICTURES, events, cx)));
    start(toaster, icon, cx)
}

/// How the kit began this run.
pub(super) fn context(program: &Program, safe_mode: bool) -> AppContext {
    AppContext {
        resources: std::env::current_exe().ok().and_then(|exe| shipped_with(&exe)),
        safe_mode,
        hidden: program.open.hidden,
        // Else another Debrief may run beside this one.
        single_instance: program.state_folder() == program.dirs.data(),
        ..AppContext::of(&program.dirs)
    }
}

/// The folder with what ships beside the program `exe`.
fn shipped_with(exe: &Path) -> Option<PathBuf> {
    let beside = exe.parent()?;
    match beside.parent() {
        Some(contents) if beside.ends_with("Contents/MacOS") => Some(contents.join("Resources")),
        _ => Some(beside.to_owned()),
    }
}

/// Starts Debrief as the kit's [`Program`] says. `toaster` shows what is said on the desktop, and `icon` makes the icon. The answer is the first
/// window, unless Debrief starts hidden.
///
/// # Errors
/// A part of the kit or one of Debrief's services did not start.
pub fn start(toaster: Arc<dyn Toaster>, icon: tray::Make, cx: &mut App) -> Result<Option<Showing>> {
    let Some(program) = Program::get(cx) else {
        anyhow::bail!("Debrief's folders are not known");
    };
    let paths = program.open.what.paths.clone();
    let context = context(program, Program::is_safe(cx));
    let all = Arc::new(settings::open(cx));
    all.register(Arc::new(settings::appearance()))?;
    all.register(logging::section(None, cx))?;
    layout::start(cx);
    crate::pages::start(cx);
    about::start(facts()?, cx)?;
    let (bus, heard) = bus::new();
    let (wishes, wished) = system::new();
    let (desk, ordered) = desk::new();
    let app = crate::start::start(&paths, context, all.clone(), None, Box::new(bus), desk, Box::new(wishes))?;
    status::start(&app, cx);
    notices::start(messages(cx), toaster, cx);
    // Every section is there now.
    settings::start(all, App::restart, cx);
    let showing = desk::start(app, ordered, cx);
    bus::start(heard, cx);
    system::start(wished, icon, cx);
    menus::refresh(cx);
    windows::on_last_close(on_close, remember, cx);
    windows::before_end("Debrief", cx, |follows, cx| last_work(follows, cx));
    Ok(showing)
}

/// What a later start or the system asks for.
pub(super) fn open(asked: Open, cx: &mut App) {
    let app = desk::app(cx);
    crate::instance::open_files(app, crate::instance::existing(&asked.what.paths), asked.new_window);
}

/// What the About window says.
fn facts() -> Result<About> {
    let mut facts = About::new(SPEC.name, SPEC.version).build(option_env!("PADDOCK_BUILD_COMMIT"), None);
    for (id, title) in [
        ("notices", "Third-party notices"),
        ("mit", "MIT licence"),
        ("apache", "Apache licence 2.0"),
    ] {
        facts = facts.legal(id, title, crate::legal::text(id)?)?;
    }
    Ok(facts)
}

fn messages(cx: &App) -> notices::Program {
    notices::Program {
        show: Box::new(system::show),
        actions: status::actions(cx),
        settings: SharedOsSettings::default(),
        list: None,
        file: notices::file(cx),
        clock: Arc::new(SystemClock),
    }
}

/// What the person wants when the last window closes.
fn on_close(cx: &App) -> OnClose {
    match desk::app(cx).state::<SharedPrefs>().get().on_close {
        window_prefs::OnClose::Ask => OnClose::Ask,
        window_prefs::OnClose::Quit => OnClose::Quit,
        window_prefs::OnClose::Tray => OnClose::Tray,
    }
}

/// The answer becomes the setting. The file is written beside the window's thread.
fn remember(answer: OnClose, cx: &mut App) {
    let answer = match answer {
        OnClose::Ask => return,
        OnClose::Quit => window_prefs::OnClose::Quit,
        OnClose::Tray => window_prefs::OnClose::Tray,
    };
    let app = desk::app(cx).clone();
    crate::runtime::spawn_blocking(move || window_manager::remember_close(&app, answer));
}

/// Until nobody can refuse any more Debrief runs as before. Only an update needs more: it takes the place of the files that the plugins and
/// the store worker run from, so all of them have to end first, and none may start meanwhile. Nothing under way is broken off for it: a
/// question, an import or another job refuses the update, and then nobody has ended. What only listens in the background ends, as it does with
/// Debrief. If the program stays after that, whoever ended starts again when it is needed; a process monitor doesn't, so the person is told.
pub(super) fn last_work(follows: Follows, cx: &App) -> LastWork {
    let app = desk::app(cx).clone();
    let shut = (follows == Follows::AnUpdate).then(|| Arc::new(Halted::new(&app)));
    let task = match shut.clone() {
        None => Task::ready(Ok(Ended::SomethingRunsOn)),
        Some(shut) => {
            let ended = crate::runtime::spawn_blocking(move || shut.all_ended());
            // thread: no work is done here; it only hands on what Debrief's own thread has found out.
            cx.background_spawn(async move { Ok(ended.await?) })
        }
    };
    let opens_again = shut.clone();
    LastWork {
        limit: LAST,
        task,
        must_end: false,
        if_stays: Some(Box::new(move |_, cx| {
            let Some(halted) = opens_again else {
                return;
            };
            let told = crate::sync::lock(&halted.told).split_off(0);
            // The work has ended by now, or ends at its limit, and then nobody holds it any more.
            drop(halted);
            for text in told {
                menus::tell(NoticeSeverity::Warning, text, cx);
            }
        })),
        if_ends: Some(Box::new(move |out, cx| {
            // Nothing starts any more from files that are being replaced, until this process has gone.
            std::mem::forget(shut);
            match out {
                // Each start finds the same, so each way out leaves the same.
                Out::Quit | Out::Restart | Out::RestartToUpdate | Out::RestartForSafeMode | Out::SystemEnds => {
                    crate::start::stops(&app);
                }
            }
            let ended = crate::runtime::spawn_blocking(move || crate::start::stopped(&app));
            cx.background_spawn(ended.map(|ended| {
                if let Err(e) = ended {
                    log::error!("the end broke off: {e}");
                }
            }))
        })),
    }
}

/// While this is there, no job begins and no program of Debrief's own starts. Dropped, the programs may start again first, and then the jobs.
struct Halted {
    shut: gate::Shut,
    jobs: JobsHeld,
    app: Debrief,
    /// What the person hears when the program stays.
    told: Mutex<Vec<String>>,
}

struct JobsHeld(Jobs);

impl Halted {
    fn new(app: &Debrief) -> Halted {
        let jobs = app.state::<Jobs>().clone();
        jobs.hold_starts(true);
        Halted {
            shut: gate::shut(),
            jobs: JobsHeld(jobs),
            app: app.clone(),
            told: Mutex::default(),
        }
    }

    /// Whether none of Debrief's own programs runs any more.
    fn all_ended(&self) -> Ended {
        // An import goes on in the store worker, and a plugin's work in its process, while nobody asks either of them anything.
        let holds = Mutex::new(String::new());
        let under_way = || {
            let job = self.jobs.0.first_active()?;
            // The log gets no title: it can be a question or a file's name.
            *crate::sync::lock(&holds) = format!(" (job {}, {})", job.id, job.kind.as_str());
            Some(job.title)
        };
        // Asked before anybody ends: afterwards the list has lost it.
        let records = self.records();
        let ended = self.shut.wait(CHILDREN, &under_way);
        let (told, ended) = match ended {
            Ok(()) => {
                log::info!("The plugins and the store worker have ended, so an update may be installed");
                (records, Ended::Everything)
            }
            Err(why) => {
                log::warn!("No update is installed now, because {why}{}", crate::sync::lock(&holds));
                let told = match why {
                    NotEnded::UnderWay(job) => vec![format!(
                        "The update wasn't installed, because this is still under way: {job}. Wait for it or cancel it, then try again."
                    )],
                    NotEnded::StillRuns { others_ended: true, .. } => records,
                    NotEnded::StillRuns { .. } => Vec::new(),
                };
                (told, Ended::SomethingRunsOn)
            }
        };
        *crate::sync::lock(&self.told) = told;
        ended
    }

    /// What nobody starts again once its plugin has ended.
    fn records(&self) -> Vec<String> {
        let tasks = self
            .app
            .state::<BackgroundTasks>()
            .list()
            .into_iter()
            .filter(|task| task.kind == TaskKind::ProcessMonitor);
        tasks
            .map(|task| {
                format!(
                    "{} has ended for an update that wasn't installed. Start it again if you need it.",
                    task.label
                )
            })
            .collect()
    }
}

impl Drop for JobsHeld {
    fn drop(&mut self) {
        self.0.hold_starts(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_ships_with_debrief_stands_beside_it_and_on_a_mac_in_its_own_folder() {
        let of = |exe: &str| shipped_with(Path::new(exe));
        assert_eq!(
            of("/Applications/Debrief.app/Contents/MacOS/debrief"),
            Some("/Applications/Debrief.app/Contents/Resources".into())
        );
        assert_eq!(of("/usr/lib/Debrief/debrief"), Some("/usr/lib/Debrief".into()));
    }
}
