//! The program: its start, its menus and its end.

use crate::agent_start::{self, Parts};
use crate::data::{self, Bridge, Toast};
use crate::desk::Windows;
use crate::dto::{AgentState, AgentStatus};
use crate::front::Front;
use crate::gate::{self, Decided};
use crate::health::Hub;
use crate::quit::Left;
use crate::shell::NoPixels;
use crate::window::Main;
use crate::{quit, CHANGELOG, LEGAL, VERSION};
use dyno_agent::paths::Dirs;
use dyno_core::edition::Edition;
use dyno_core::protocol::{Reply, Request};
use futures::FutureExt;
use gpui::theme::{Accent, Look};
use gpui::{App, AppContext, Entity, Global, Result, SharedString, Task};
use paddock_desktop::about::{About, RecordStore};
use paddock_desktop::app::{self, Program, Spec};
use paddock_desktop::jobs::{JobId, JobSnapshot};
use paddock_desktop::layout::{self, Sizes};
use paddock_desktop::menus::{self, Command, Entry, Menu};
use paddock_desktop::notices::{self, NewNotice, NoticeScope, NoticeSeverity, OsSettings, SharedOsSettings, SystemClock, Toaster};
use paddock_desktop::windows::{self, LastWork, Showing, Worked};
use paddock_desktop::{about, health, jobs, palette, settings, updates};
use paddock_health::notify::os::{OsLevel, OsToast};
use paddock_service::stop::StopTimings;
use std::process::ExitCode;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// So long the end waits for the agent.
const END: Duration = Duration::from_secs(10);

/// What the kit has to know about this Dyno. It never updates itself yet.
fn spec(edition: &'static Edition) -> Spec {
    Spec {
        id: edition.short,
        name: edition.name,
        version: VERSION,
        accent: Accent::MAGENTA,
        schemes: &[],
        updates: None,
    }
}

/// The names of today's Dyno. Under one of them this program would take that one's settings, its agent and its start at login.
const TODAYS: [&str; 5] = [
    "Dyno",
    "net.decryptology.dyno",
    "dyno",
    "net.decryptology.dyno.agent.ondemand",
    "net.decryptology.dyno.agent",
];

/// Whether this edition stands apart from today's Dyno.
///
/// # Errors
/// It has one of its names, in words for the person.
fn stands_apart(edition: &Edition) -> std::result::Result<(), String> {
    let mine = [edition.name, edition.id, edition.short, edition.agent_job];
    let mut mine = mine.into_iter().chain(edition.login.map(|login| login.service));
    match mine.find(|name| TODAYS.contains(name)) {
        None => Ok(()),
        Some(name) => Err(format!(
            "This new Dyno can't start yet: it still has the name \"{name}\" of the Dyno that you use today, and would change its settings \
             and stop its measuring. Nothing was read or changed. Go on with the Dyno that you have."
        )),
    }
}

/// Runs Dyno until it ends.
pub fn run(edition: &'static Edition) -> ExitCode {
    // Before everything else: not even the self-test runs under a name of today's Dyno.
    if let Err(why) = stands_apart(edition) {
        return refuse(spec(edition), why);
    }
    paddock_proc::guardian::run_if_requested();
    let first = std::env::args_os().nth(1);
    // The self-test checks the program and touches no folder.
    if first.is_some_and(|a| a == paddock_proc::self_test::FLAG) {
        return run_windows(edition);
    }
    begin(&Dirs::current(edition), || run_windows(edition), |why| refuse(spec(edition), why))
}

/// The data folder is asked first: in one that is refused nothing is read, written or started.
fn begin(dirs: &Dirs, windows: impl FnOnce() -> ExitCode, refuse: impl FnOnce(String) -> ExitCode) -> ExitCode {
    match gate::start(dirs, || (), windows) {
        Decided::Go((), code) => code,
        Decided::Refused(why) => refuse(why),
    }
}

fn run_windows(edition: &'static Edition) -> ExitCode {
    let start = move |cx: &mut App| {
        let toaster = Arc::new(notices::Native::new(edition.id, edition.name, cx));
        let parts = |bridge, hub, jobs| Parts::installed(Dirs::current(edition), bridge, Arc::new(NoPixels), hub, jobs);
        // Without a tray nobody would find a Dyno that starts hidden, so the window always shows.
        self::start(edition, parts, toaster, cx).map(Some)
    };
    app::run(spec(edition), gpui::assets::Assets, start, |_, cx| drop(show(cx)))
}

/// Says why Dyno did not start, in a window where one can open.
fn refuse(spec: Spec, why: String) -> ExitCode {
    const REFUSED: u8 = dyno_agent::cli::EXIT_DATA_FOLDER_REFUSED as u8;
    eprintln!("{}: {why}", spec.name);
    #[cfg(target_os = "linux")]
    if gpui::seat::missing().is_some() {
        return ExitCode::from(REFUSED);
    }
    gpui::application().with_assets(gpui::assets::Assets).run(move |cx| {
        // macOS ends the program without coming back here.
        cx.on_app_quit(move |_| async move { std::process::exit(REFUSED.into()) }).detach();
        app::failed(&spec, why.into(), cx);
    });
    ExitCode::from(REFUSED)
}

/// What the main window needs of the program.
struct Dyno {
    name: SharedString,
    health: Entity<health::Health>,
    jobs: Entity<jobs::Jobs>,
}

impl Global for Dyno {}

/// Starts Dyno's own part and shows the main window. `parts` gives what the agent's link works with.
///
/// # Errors
/// The data folder is refused, or a part of the kit or the link did not start.
pub(crate) fn start(
    edition: &'static Edition,
    parts: impl FnOnce(Arc<dyn Front>, Hub, Arc<paddock_jobs::JobRegistry>) -> Parts,
    toaster: Arc<dyn Toaster>,
    cx: &mut App,
) -> Result<Showing> {
    gpui::init(Look::new(Accent::MAGENTA), cx)?;
    start_settings(cx)?;
    layout::start(cx);
    menus(edition, cx)?;
    start_about(edition, cx)?;
    let hub = Hub::default();
    let (watched, news) = health::watched(hub.services())?;
    hub.attach_health(watched.clone());
    let faults = cx.new(|cx| health::Health::new(watched, health::Program::default(), cx).hears(news, cx));
    start_notices(&faults, toaster.clone(), cx);
    let (bridge, called) = Bridge::new(toast(toaster));
    // What is shown are the agent's jobs. "Start Dyno at login", which the shell registers here, is shown nowhere yet: that comes with
    // its switch in the settings.
    let own = Arc::new(paddock_jobs::JobRegistry::new(jobs::news().0));
    let started = agent_start::start(parts(bridge.clone(), hub, own))?;
    let desk = Windows::start(show, cx);
    data::start(bridge, called, started, desk, cx);
    end_with_the_agent(cx);
    let jobs = start_jobs(cx);
    cx.set_global(Dyno {
        name: edition.name.into(),
        health: faults,
        jobs,
    });
    Ok(show(cx))
}

/// Shows the main window, also when it was closed.
pub(crate) fn show(cx: &mut App) -> Showing {
    let sizes = Sizes {
        default: (1280.0, 800.0),
        min: (900.0, 600.0),
    };
    let dyno = cx.global::<Dyno>();
    let (name, health, jobs) = (dyno.name.clone(), dyno.health.clone(), dyno.jobs.clone());
    layout::show_window("main", sizes, cx, move |window, cx| {
        window.set_window_title(&name);
        cx.new(|cx| Main::new(name, &health, &jobs, window, cx))
    })
}

fn start_settings(cx: &mut App) -> Result<()> {
    let settings = settings::open(cx);
    settings.register(Arc::new(settings::appearance()))?;
    settings::start(Arc::new(settings), App::restart, cx);
    Ok(())
}

fn start_about(edition: &Edition, cx: &mut App) -> Result<()> {
    let folder = Program::get(cx).map(|p| p.dirs.data().to_owned());
    let records = Arc::new(RecordStore::new(folder.as_deref()));
    let mut facts = About::new(edition.name, VERSION, records).changelog(CHANGELOG);
    for (id, title, text) in LEGAL {
        facts = facts.legal(id, title, text)?;
    }
    about::start(facts, cx)
}

fn start_notices(faults: &Entity<health::Health>, toaster: Arc<dyn Toaster>, cx: &mut App) {
    let program = notices::Program {
        show: Box::new(|cx| drop(show(cx))),
        actions: health::actions(faults).into_iter().chain([updates::action()]).collect(),
        // Dyno's shell decides itself what the system shows ([`crate::front::Front::notify`]).
        settings: SharedOsSettings::new(OsSettings {
            level: OsLevel::Off,
            ..OsSettings::default()
        }),
        list: None,
        file: None,
        clock: Arc::new(SystemClock),
    };
    notices::start(program, toaster, cx);
}

fn toast(toaster: Arc<dyn Toaster>) -> Toast {
    Box::new(move |title, body| {
        let toast = OsToast {
            notice: notices::NoticeId(0),
            // One of the same title takes the place of the older one.
            cause: title.to_owned(),
            title: title.into(),
            body: body.into(),
            buttons: Vec::new(),
        };
        toaster.show(&toast).map_err(|e| e.to_string())
    })
}

/// Quit ends the agent, unless a service keeps it measuring.
fn end_with_the_agent(cx: &mut App) {
    windows::before_end("the agent", cx, |cx| {
        let mut steps = data::link(cx).read(cx).started().stop_steps();
        let timings = StopTimings {
            gone_wait: END,
            ..StopTimings::default()
        };
        let (tell, told) = futures::channel::oneshot::channel();
        let left: Arc<OnceLock<Left>> = Arc::default();
        let note = left.clone();
        // On a thread of its own, because it waits for other programs.
        let runs = crate::background::run("dyno-quit", move || {
            // Nobody listens any more when the limit is over.
            let _ = tell.send(quit::quit_plainly(&mut steps, timings));
        });
        let task = cx.background_spawn(told.map(move |ended| {
            let ended = ended.unwrap_or_else(|_| {
                Err(if runs {
                    "the work for it stopped".into()
                } else {
                    "the computer has no room for one more thread".into()
                })
            });
            ended
                .map(|left| {
                    note.get_or_init(|| left);
                })
                .map_err(|why| std::io::Error::other(why).into())
        }));
        LastWork {
            limit: quit::longest_quit(timings) + Duration::from_secs(2),
            task,
            must_end: false,
            if_stays: Some(Box::new(move |worked, cx| {
                let (title, text) = stays(&worked, left.get().copied());
                let notice = NewNotice::new("dy.quit.stayed", "dyno", NoticeSeverity::Warning, title, NoticeScope::App);
                notices::post(notice.body(text), cx);
            })),
        }
    });
}

/// What the person reads when the program stays after all, although its link to the agent has ended.
fn stays(worked: &Worked, left: Option<Left>) -> (&'static str, String) {
    const NEXT: &str = "Quit Dyno and open it again.";
    match (worked, left) {
        (Worked::Done, Some(Left::Nothing)) => (
            "Dyno no longer measures",
            format!("Its agent has ended already, because Dyno was about to quit. {NEXT}"),
        ),
        (Worked::Done, Some(Left::TheService)) => (
            "Dyno shows nothing new",
            format!("Its service goes on measuring, but the window let go of it, because Dyno was about to quit. {NEXT}"),
        ),
        (Worked::Failed(why), _) => ("It is not known whether Dyno still measures", format!("{why} {NEXT}")),
        (Worked::Done, None) | (Worked::TooLate, _) => (
            "It is not known whether Dyno still measures",
            format!("Its agent did not end in time when Dyno was about to quit. {NEXT}"),
        ),
    }
}

/// The agent's jobs, as the kit shows them.
struct AgentsJobs;

impl jobs::Owner for AgentsJobs {
    fn jobs(&self, cx: &mut App) -> Task<Result<Vec<JobSnapshot>, SharedString>> {
        let asked = data::ask(
            Request::Jobs,
            |reply| match reply {
                Reply::Jobs(all) => Some(all.into_iter().map(JobSnapshot::from).collect()),
                _ => None,
            },
            cx,
        );
        cx.foreground_executor().spawn(asked.map(|all| all.map_err(|e| e.message.into())))
    }

    fn cancel(&self, id: JobId, cx: &mut App) -> Task<Result<(), SharedString>> {
        let asked = data::ask(
            Request::CancelJob { id: id.0 },
            // Not found: it ended meanwhile, and says so itself.
            |reply| matches!(reply, Reply::JobCancelled(_)).then_some(()),
            cx,
        );
        cx.foreground_executor().spawn(asked.map(|done| done.map_err(|e| e.message.into())))
    }
}

fn start_jobs(cx: &mut App) -> Entity<jobs::Jobs> {
    let work = cx.new(|cx| jobs::Jobs::new(AgentsJobs, [], cx));
    let link = data::link(cx).clone();
    let (to, again, lost) = (work.clone(), work.clone(), work.clone());
    cx.subscribe(&link, move |_, job: &JobSnapshot, cx| {
        to.update(cx, |jobs, cx| jobs.hear([job.clone()], cx))
    })
    .detach();
    let (mut ran, mut run) = (false, link.read(cx).started().link.agent_run());
    cx.subscribe(&link, move |link, status: &AgentStatus, cx| {
        let runs = status.state == AgentState::Running;
        let now = link.read(cx).started().link.agent_run();
        // Asked each time: of a short break only the end may be heard here.
        if runs && now != run {
            // Only another agent has forgotten its jobs.
            let first = std::mem::replace(&mut run, now).is_none();
            again.update(cx, |jobs, cx| if first { jobs.ask(cx) } else { jobs.begin_anew(cx) });
        } else if runs && !ran {
            again.update(cx, |jobs, cx| jobs.ask(cx));
        }
        ran = runs;
    })
    .detach();
    cx.subscribe(&link, move |_, missed: &data::Missed, cx| {
        if missed.jobs > 0 {
            lost.update(cx, |jobs, cx| jobs.ask(cx));
        }
    })
    .detach();
    work
}

fn menus(edition: &'static Edition, cx: &mut App) -> Result<()> {
    let name = edition.name;
    let about = Command::new("about", format!("About {name}"), |cx| drop(about::show(cx)));
    let news = Command::new("news", "What's new", |cx| drop(about::show_news(cx)));
    let settings = Command::new("settings", "Settings...", |cx| drop(settings::show(cx))).keys("Mod+,");
    let quit = Command::quit(format!("Quit {name}"), windows::quit);
    let close = Command::new("window.close", "Close window", |cx| {
        if let Some(window) = cx.active_window() {
            windows::ask_to_close(window, cx);
        }
    });
    let app = [
        Entry::from(about),
        news.into(),
        Entry::Separator,
        settings.into(),
        Entry::Separator,
        quit.into(),
    ];
    let menus = vec![
        Menu::new("app", name, app),
        Menu::new("file", "File", [Entry::from(close.keys("Mod+W"))]),
        Menu::new("view", "View", palette::commands().map(Entry::from)),
    ];
    Ok(menus::set(name, menus, cx)?)
}

#[cfg(test)]
pub(crate) mod tests;
