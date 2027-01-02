//! The program: its start, its menus and its end.

use crate::agent_start::{self, Parts, Started};
use crate::data::{self, Bridge};
use crate::desk::Windows;
use crate::engine_settings;
use crate::front::Front;
use crate::gate::{self, Decided};
use crate::health::Hub;
use crate::link::AgentLink;
use crate::quit::Left;
use crate::shell::TrayPixels;
use crate::tray_edge::{self, Edge};
use crate::window::Main;
use crate::{ai_access, mcp, quit, LEGAL, VERSION};
use dyno_agent::paths::Dirs;
use dyno_core::names;
use dyno_core::protocol::{Reply, Request};
use futures::FutureExt;
use gpui::theme::{Accent, Look};
use gpui::{App, AppContext, Entity, Global, Result, SharedString, Task};
use paddock_desktop::about::About;
use paddock_desktop::app::{self, Program, Spec};
use paddock_desktop::layout::{self, Sizes};
use paddock_desktop::menus::{self, Command, Entry, Menu};
use paddock_desktop::notices::{self, NewNotice, NoticeScope, NoticeSeverity, OsSettings, SharedOsSettings, SystemClock, Toaster};
use paddock_desktop::settings::store::SettingsSection;
use paddock_desktop::tray::{self, Events, Icon};
use paddock_desktop::windows::{self, Follows, LastWork, OnClose, Out, Showing, Worked};
use paddock_desktop::{about, health, jobs, logging, palette, report, safe_mode, settings, updates};
use paddock_service::stop::StopTimings;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

mod new_versions;
mod removal;
mod warning;

pub use new_versions::NewVersions;

/// So long the end waits for the agent.
const END: Duration = Duration::from_secs(10);

/// What the kit has to know about Dyno. A build without the key for updates, as every one that is no release, never updates itself.
fn spec() -> Spec {
    spec_with(crate::UPDATE_KEY)
}

/// [`spec`] of a build with this key, or without one.
fn spec_with(key: Option<&'static str>) -> Spec {
    Spec {
        id: names::SHORT,
        name: names::NAME,
        version: VERSION,
        accent: Accent::MAGENTA,
        schemes: &[],
        updates: updates::Published::new(names::ID, key, crate::UPDATE_FEED),
    }
}

/// Runs Dyno until it ends.
pub fn run() -> ExitCode {
    let first = std::env::args_os().nth(1);
    // The self-test checks the program and touches no folder.
    if first.is_some_and(|a| a == paddock_proc::self_test::FLAG) {
        return run_windows();
    }
    if let Some(code) = without_a_window(&std::env::args().skip(1).collect::<Vec<_>>()) {
        return code;
    }
    // The window has folders of its own, which a variable for the agent alone doesn't move.
    if let Err(why) = dyno_core::places::window() {
        return refuse(spec(), why.to_string());
    }
    begin(&Dirs::current(), run_windows, |why| refuse(spec(), why))
}

/// What a start does that shows no window: it writes a problem report. That also works where no window opens. `None`: Dyno starts.
fn without_a_window(args: &[String]) -> Option<ExitCode> {
    crate::report::export_cli(args).map(|code| if code == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

/// The data folder is asked first: in one that is refused nothing is read, written or started.
fn begin(dirs: &Dirs, windows: impl FnOnce() -> ExitCode, refuse: impl FnOnce(String) -> ExitCode) -> ExitCode {
    match gate::start(dirs, || (), windows) {
        Decided::Go((), code) => code,
        Decided::Refused(why) => refuse(why),
    }
}

fn run_windows() -> ExitCode {
    let start = move |cx: &mut App| {
        let toaster = Arc::new(notices::Native::new(names::ID, names::NAME, cx));
        let parts = |bridge, pixels, hub, jobs| Parts::installed(Dirs::current(), bridge, pixels, hub, jobs);
        let icon = |events, cx: &App| -> Rc<dyn Icon> { Rc::new(tray::Native::new(tray_edge::PICTURES, events, cx)) };
        let data = Program::get(cx).map(|p| p.dirs.data().to_owned());
        let data = data.ok_or_else(|| std::io::Error::other("the folder for Dyno's data is not known"))?;
        self::start(NewVersions::of(&spec(), &data)?, parts, toaster, icon, cx)?;
        // Without an icon nobody would find a Dyno that starts hidden, so the window shows then.
        Ok((!Program::starts_hidden(cx)).then(|| show(cx)))
    };
    app::run(spec(), gpui::assets::Assets, start, |_, cx| drop(show(cx)))
}

/// Says why Dyno did not start, in a window where one can open.
#[expect(
    clippy::disallowed_methods,
    reason = "nothing that `app::run` brings may start, and no test calls this"
)]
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
    started: Rc<Started>,
    name: SharedString,
    health: Entity<health::Health>,
    jobs: Entity<jobs::Jobs>,
    /// "Quit and stop measuring" while it is under way.
    stops: Option<Stop>,
}

impl Global for Dyno {}

/// The stop of everything that measures, for all who wait for it.
type Stop = futures::future::Shared<futures::future::BoxFuture<'static, Result<Left, String>>>;

/// Whether the agent goes on after a plain Quit: a service runs it. `None`: not known yet.
pub fn goes_on_after_quit(cx: &App) -> Option<bool> {
    cx.global::<Dyno>().started.shell.keeps_measuring()
}

/// The agent's jobs, for a page or a dialog that begins one.
pub fn jobs(cx: &App) -> Entity<jobs::Jobs> {
    cx.global::<Dyno>().jobs.clone()
}

/// Starts Dyno's own part without a window. `parts` gives what the agent's link works with, and `icon` what shows the icons. `new` says where
/// newer versions come from.
///
/// # Errors
/// The data folder is refused, or a part of the kit or the link did not start.
pub fn start(
    new: NewVersions,
    parts: impl FnOnce(Arc<dyn Front>, Arc<dyn TrayPixels>, Hub, Arc<paddock_jobs::JobRegistry>) -> Parts,
    toaster: Arc<dyn Toaster>,
    icon: impl FnOnce(Events, &App) -> Rc<dyn Icon>,
    cx: &mut App,
) -> Result<()> {
    gpui::init(Look::new(Accent::MAGENTA), cx)?;
    start_settings(new.section(), cx)?;
    layout::start(cx);
    menus(&spec(), cx)?;
    new.start(about(crate::BUILD_COMMIT)?, cx)?;
    let hub = Hub::default();
    let (watched, news) = health::watched(hub.services())?;
    hub.attach_health(watched.clone());
    let faults = cx.new(|cx| health::Health::new(watched, health::Program::default(), cx).hears(news, cx));
    start_notices(&faults, toaster, cx);
    // Dyno goes on measuring with its icon. Nobody is asked, so there is no answer to keep.
    windows::on_last_close(|_| OnClose::Tray, |_, _| (), cx);
    let (bridge, called) = Bridge::new();
    // What is shown are the agent's jobs. "Start Dyno at login", which the shell registers here, shows its progress at its switch.
    let own = Arc::new(paddock_jobs::JobRegistry::new(jobs::news().0));
    let (edge, changed) = Edge::new();
    let parts = parts(bridge.clone(), edge.clone(), hub.clone(), own.clone());
    let (more, mcp_program) = (parts.report, parts.mcp_program);
    let started = agent_start::start(parts)?;
    start_report(&started.link, more, own, cx);
    let (dirs, shell) = (folders(&started.link, cx), started.shell.clone());
    ai_access::start(
        mcp_program,
        move |emit| mcp::control(&dirs, names::NAME, VERSION, emit, shell.clone()),
        cx,
    );
    let desk = Windows::start(show, cx);
    let system = started.login.app_item();
    let front = bridge.clone();
    let behind = data::start(bridge, called, started, desk, cx);
    let entry = StartAtLogin {
        system,
        commands: behind.commands,
        shell: behind.started.shell.clone(),
        link: behind.started.link.clone(),
    };
    paddock_desktop::login::start(names::NAME, entry, cx);
    engine_settings::start(cx);
    end_with_the_agent(cx);
    warning::start(cx);
    let jobs = data::job::start(cx);
    cx.set_global(Dyno {
        started: behind.started,
        name: names::NAME.into(),
        health: faults,
        jobs,
        stops: None,
    });
    removal::start(cx);
    icons::start(edge, changed, (front, hub), icon, cx);
    Ok(())
}

/// The switch "start at login". What it shows is what the system says; what it changes is Dyno's setting, and with it the agent's service
/// and the app's own login item.
struct StartAtLogin {
    system: Box<dyn paddock_desktop::login::Item>,
    commands: Arc<crate::commands::Commands>,
    shell: Arc<crate::shell::Shell>,
    link: Arc<crate::link::AgentLink>,
}

impl paddock_desktop::login::Item for StartAtLogin {
    fn state(&mut self) -> Result<paddock_desktop::login::State, String> {
        self.system.state()
    }
    fn set(&mut self, on: bool) -> Result<(), String> {
        self.shell.switch_login(on, &self.commands, &self.link)
    }
    fn open_system_settings(&mut self) {
        self.system.open_system_settings();
    }
}

/// Shows the main window, also when it was closed.
pub fn show(cx: &mut App) -> Showing {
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

/// What goes on after Quit. Only a service that the system runs keeps the agent; Windows and an AppImage have none (`quit::keeps_measuring`).
fn what_quitting_ends(os: &str, in_appimage: bool) -> &'static str {
    match os {
        _ if in_appimage => {
            "This Dyno is an AppImage, so it measures only while it is open. When you quit it, it stops measuring, and planned sleep doesn't \
             come until you open it again."
        }
        "windows" => "When you quit Dyno, it stops measuring, and planned sleep doesn't come until you open it again.",
        _ => {
            "With it, Dyno also goes on measuring after you quit it, and planned sleep still comes. Without it, both stop until you open \
             Dyno again."
        }
    }
}

/// The agent reads the same settings, but only when it starts (`dyno_agent::logging::install`).
fn agent_log() -> String {
    format!(
        "Dyno's agent, which measures, writes a log of its own. It takes these settings over when it starts the next time. To start it \
         again, choose \"{}\" in Dyno's menu and open Dyno once more.",
        quit::QUIT_STOP_LABEL
    )
}

fn start_settings(updates: SettingsSection, cx: &mut App) -> Result<()> {
    let settings = settings::open(cx);
    settings.register(Arc::new(settings::appearance()))?;
    let login = paddock_desktop::login::section();
    let about = format!(
        "{} {}",
        login.description,
        what_quitting_ends(std::env::consts::OS, paddock_desktop::login::is_appimage())
    );
    settings.register(Arc::new(login.describe(about)))?;
    settings.register(Arc::new(updates))?;
    settings.register(Arc::new(ai_access::section()))?;
    settings.register(logging::section(Some(&agent_log()), cx))?;
    if let Some(removal) = removal::section() {
        settings.register(Arc::new(removal))?;
    }
    settings::start(Arc::new(settings), App::restart, cx);
    Ok(())
}

/// What the About window says about a program that was built from `commit`.
fn about(commit: Option<&str>) -> Result<About> {
    let mut facts = About::new(names::NAME, VERSION).build(commit, None);
    for (id, title, text) in LEGAL {
        facts = facts.legal(id, title, text)?;
    }
    Ok(facts)
}

/// The app's own folders. `dyno mcp` looks in them for the way to this window, so the agent's folder below them would not do.
fn folders(link: &crate::link::AgentLink, cx: &App) -> paddock_env::AppDirs {
    // In a test there is no program, and the agent's folders are all there is.
    Program::get(cx).map_or_else(|| link.dirs.places().clone(), |p| p.dirs.clone())
}

/// "Report a problem": the files of the window and of the agent, and what the system says about the helper and the service.
fn start_report(link: &Arc<crate::link::AgentLink>, more: agent_start::ReportSections, work: Arc<paddock_jobs::JobRegistry>, cx: &mut App) {
    let folders = folders(link, cx);
    let all = more(&link.dirs, link.clone());
    let add = |setup| all.into_iter().fold(setup, report::Setup::section);
    report::start(crate::report::app_info(), folders, add, work, cx);
}

fn start_notices(faults: &Entity<health::Health>, toaster: Arc<dyn Toaster>, cx: &mut App) {
    notices::start(messages(faults, cx), toaster, cx);
    notices::lead_to_list("Show in past messages", |_, cx| show_messages(cx), cx);
    // The countdown of an earlier run has ended, and so has its stop.
    for over in crate::shell::COUNTDOWNS {
        notices::resolve_kind(over, None, cx);
    }
    // Whoever reads these has quit Dyno and opened it again, as the second one asks.
    for over in [STOPS, STAYED] {
        notices::resolve(over, cx);
    }
}

/// What the messages need of Dyno.
fn messages(faults: &Entity<health::Health>, cx: &App) -> notices::Program {
    notices::Program {
        show: Box::new(|cx| drop(show(cx))),
        actions: health::actions(faults)
            .into_iter()
            .chain([updates::action(), stop_countdown(), crate::tray_hint::opens_settings()])
            .collect(),
        // The agent keeps the quiet hours, and Dyno's switch "notifications" is about alarms only.
        settings: SharedOsSettings::new(OsSettings::default()),
        list: Some(Box::new(show_messages)),
        file: notices::file(cx),
        clock: Arc::new(SystemClock),
    }
}

/// Shows the page with the past messages, also when the window was closed.
fn show_messages(cx: &mut App) {
    let shows = show(cx);
    cx.spawn(async move |cx| {
        // Without a window the log has the reason.
        if shows.await.is_ok() {
            cx.update(|cx| crate::pages::go(crate::pages::messages::ID, cx));
        }
    })
    .detach();
}

/// The button of the message that the computer is about to sleep.
fn stop_countdown() -> notices::Action {
    notices::Action::new(crate::shell::STOP_COUNTDOWN, "Don't do it", |_, cx| {
        let asked = data::act(Request::PowerIdleCancel, |reply| matches!(reply, Reply::Power(_)).then_some(()), cx);
        cx.spawn(async move |cx| {
            // When it worked, the countdown's end takes the message away. It may be seconds until the computer sleeps, so a failure is said.
            if let Some(e) = asked.await.problem() {
                cx.update(|cx| {
                    let shell = cx.global::<Dyno>().started.shell.clone();
                    if let Some(notice) = shell.countdown_not_stopped(&e.message) {
                        notices::post(notice, cx);
                    }
                });
            }
        })
        .detach();
        Ok(())
    })
}

/// The link to the agent, for a program that shows Dyno's pages without being Dyno, such as the one that makes their pictures.
pub fn link(cx: &App) -> Arc<AgentLink> {
    cx.global::<Dyno>().started.link.clone()
}

/// Quit ends the agent, unless a service keeps it measuring. Before an update the service's agent ends too, because it runs from the files that
/// are replaced. The new version brings the service back, or Dyno itself when it stays or ends without a new start.
fn end_with_the_agent(cx: &mut App) {
    windows::before_end("the agent", cx, |follows, cx| {
        // An end of its own would find a service that still runs, and leave the stop half done.
        if let Some(stop) = cx.try_global::<Dyno>().and_then(|dyno| dyno.stops.clone()) {
            return after_the_stop(stop, cx);
        }
        let mut steps = cx.global::<Dyno>().started.stop_steps();
        let timings = StopTimings {
            gone_wait: END,
            ..StopTimings::default()
        };
        let (tell, told) = futures::channel::oneshot::channel();
        // On a thread of its own, because it waits for other programs.
        // thread: the end of the program waits for it, with a limit, when no window is left.
        let runs = crate::background::run("dyno-quit", move || {
            // Nobody listens any more when the limit is over.
            let _ = tell.send(match follows {
                Follows::Nothing => quit::quit_plainly(&mut steps, timings),
                Follows::AnUpdate => quit::stop_all(&mut steps),
            });
        });
        let ended = told.map(move |ended| {
            ended.unwrap_or_else(|_| {
                Err(if runs {
                    "The work for it broke off.".into()
                } else {
                    "The computer has no room for one more thread.".into()
                })
            })
        });
        let limit = match follows {
            Follows::Nothing => quit::longest_quit(timings) + Duration::from_secs(2),
            Follows::AnUpdate => quit::longest_stop(),
        };
        last_work(ended.boxed().shared(), limit, follows, cx)
    });
}

/// The program's last work: `stop`. When the program stays, a message says how it stands.
fn last_work(stop: Stop, limit: Duration, follows: Follows, cx: &App) -> LastWork {
    let left = stop.clone();
    let ended = stop.map(|ended| ended.map(Into::into).map_err(|why| std::io::Error::other(why).into()));
    let updates = follows == Follows::AnUpdate;
    LastWork {
        limit,
        // thread: no work is done here; the agent is ended elsewhere, and the windows wait for it with a limit of their own.
        task: cx.background_spawn(ended),
        must_end: false,
        if_stays: Some(Box::new(move |worked, cx| {
            let left = left.now_or_never().and_then(Result::ok);
            if !updates {
                return has_stayed(&worked, left, cx);
            }
            let back = service_comes_back(quit::Files::AsBefore, cx);
            cx.spawn(async move |cx| {
                let (worked, left) = stands(worked, left, back.await);
                cx.update(|cx| has_stayed(&worked, left, cx));
            })
            .detach();
        })),
        if_ends: updates.then(|| -> windows::IfEnds {
            Box::new(|out, cx| match out {
                Out::Quit | Out::SystemEnds => {
                    let back = service_comes_back(quit::Files::Replaced, cx);
                    // thread: no work is done here; it only hands on that the service was asked.
                    cx.background_spawn(back.map(drop))
                }
                // Dyno or its new version starts, and brings the service back itself.
                Out::Restart | Out::RestartToUpdate | Out::RestartForSafeMode => Task::ready(()),
            })
        }),
    }
}

/// How it stands after an update that didn't come, with `back`: whether the service that was stopped for it measures again.
fn stands(worked: Worked, left: Option<Left>, back: Result<bool, String>) -> (Worked, Option<Left>) {
    match back {
        Ok(true) => (worked, Some(Left::TheService)),
        Ok(false) => (worked, left),
        // The agent had ended, but the service may have started one since then.
        Err(why) if matches!(worked, Worked::Done(_)) => {
            let why = dyno_core::read_via::sentence(&why);
            let why = format!("Dyno stopped measuring for the update, and whether its service measures again is not known. {why}");
            (Worked::Failed(why.into()), None)
        }
        // How it stands was not known before, and the reason for that is told.
        Err(_) => (worked, None),
    }
}

/// Starts the service again that was stopped for an update. True: it measures. An error: nobody could say.
fn service_comes_back(files: quit::Files, cx: &App) -> impl std::future::Future<Output = Result<bool, String>> + Send + use<> {
    let steps = cx.global::<Dyno>().started.stop_steps();
    // Before anybody can quit again: the next quit has to wait for it.
    let work = steps.ops.begin_again();
    let (tell, told) = futures::channel::oneshot::channel();
    // thread: the message after a stopped update waits for it on no window's thread.
    let runs = crate::background::run("dyno-service-back", move || {
        // Nobody listens any more when the program has gone.
        let _ = tell.send(quit::bring_back(&steps, &work, files));
    });
    if !runs {
        log::error!("the computer has no room for one more thread, so the service comes back at the next start");
    }
    told.map(move |back| match back {
        Ok(back) => back,
        // It may have started the service before that.
        Err(_) if runs => Err("The work for it broke off.".into()),
        Err(_) => Ok(false),
    })
}

/// The last work of a plain Quit during "Quit and stop measuring": that stop. When it fails Dyno stays, and the stop itself says why.
fn after_the_stop(stop: Stop, cx: &App) -> LastWork {
    let left = stop.clone();
    LastWork {
        must_end: true,
        if_stays: Some(Box::new(|worked, cx| {
            if matches!(worked, Worked::Done(_)) {
                has_stayed(&worked, left.now_or_never().and_then(Result::ok), cx);
            }
        })),
        ..last_work(stop, quit::longest_stop(), Follows::Nothing, cx)
    }
}

/// What the message is known by that the program stays after all.
const STAYED: &str = "dy.quit.stayed";

/// Says that the program stays after all.
fn has_stayed(worked: &Worked, left: Option<Left>, cx: &mut App) {
    let (title, text) = stays(worked, left);
    let notice = NewNotice::new(
        STAYED,
        crate::pages::messages::DYNO,
        NoticeSeverity::Warning,
        title,
        NoticeScope::App,
    );
    notices::post(notice.body(text), cx);
}

/// What the message about "Quit and stop measuring" is known by.
const STOPS: &str = "dy.quit.stop";

/// Stops the agent, also one that a service runs, and quits. When the stop can't be confirmed, Dyno stays and says why; the next click tries
/// it again. A click while it is under way changes nothing, and a plain Quit waits for it. The service comes back at the next start.
pub(crate) fn quit_and_stop(cx: &mut App) {
    if cx.global::<Dyno>().stops.is_some() {
        return;
    }
    let text = "Dyno closes when its agent has ended. That can take a minute. It measures again when you open it or, if it starts at login, when you log in.";
    let notice = NewNotice::new(
        STOPS,
        crate::pages::messages::DYNO,
        NoticeSeverity::Info,
        "Dyno stops measuring...",
        NoticeScope::App,
    );
    notices::post(notice.body(text).until_over(), cx);
    let mut steps = cx.global::<Dyno>().started.stop_steps();
    let (tell, told) = futures::channel::oneshot::channel();
    // thread: a plain Quit can wait for the same end, which a task of a window can't give it.
    let runs = crate::background::run("dyno-quit-stop", move || {
        // Only the end of the program stops listening.
        let _ = tell.send(quit::stop_all(&mut steps));
    });
    let stop = told.map(move |stopped| {
        stopped.unwrap_or_else(|_| {
            Err(if runs {
                "The work for it broke off.".into()
            } else {
                "The computer has no room for one more thread.".into()
            })
        })
    });
    let stop = stop.boxed().shared();
    cx.global_mut::<Dyno>().stops = Some(stop.clone());
    let by = windows::asked(cx);
    cx.spawn(async move |cx| {
        let stopped = stop.await;
        cx.update(|cx| {
            cx.global_mut::<Dyno>().stops = None;
            notices::resolve(STOPS, cx);
            match stopped {
                Ok(_) => windows::for_a_person(by, cx, windows::quit),
                Err(why) => {
                    let (title, text) = not_stopped(&why);
                    let notice = NewNotice::new(STOPS, crate::pages::messages::DYNO, NoticeSeverity::Error, title, NoticeScope::App);
                    notices::post(notice.body(text), cx);
                }
            }
        });
    })
    .detach();
}

/// What the person reads when the stop is not confirmed.
fn not_stopped(why: &str) -> (&'static str, String) {
    let next = "This window shows nothing new until you quit Dyno and open it again.";
    ("Dyno may still measure", format!("{why} {next}"))
}

/// What the person reads when the program stays after all, although its link to the agent has ended.
fn stays(worked: &Worked, left: Option<Left>) -> (&'static str, String) {
    const NEXT: &str = "Quit Dyno and open it again.";
    match (worked, left) {
        (Worked::Done(_), Some(Left::Nothing(_))) => (
            "Dyno no longer measures",
            format!("Its agent has ended already, because Dyno was about to quit. {NEXT}"),
        ),
        (_, Some(Left::TheService)) => (
            "Dyno shows nothing new",
            format!("Its service goes on measuring, but the window let go of it, because Dyno was about to quit. {NEXT}"),
        ),
        (Worked::Failed(why), _) => ("It is not known whether Dyno still measures", format!("{why} {NEXT}")),
        (Worked::Done(_), _) | (Worked::TooLate, _) => (
            "It is not known whether Dyno still measures",
            format!("Its agent did not end in time when Dyno was about to quit. {NEXT}"),
        ),
    }
}

/// Quit in the menu bar. macOS names the whole app there, as each app does; the title bar of Windows and Linux says what the icon's menu says.
fn quit_in_the_menu(macos: bool) -> String {
    if macos {
        format!("Quit {}", names::NAME)
    } else {
        quit::QUIT_LABEL.into()
    }
}

/// The menus of the program `spec`. "What's new" stands there only in a build that belongs to a release.
fn menus(spec: &Spec, cx: &mut App) -> Result<()> {
    let name = names::NAME;
    let about = Command::new("about", format!("About {name}"), |cx| drop(about::show(cx)));
    let settings = Command::new("settings", "Settings...", |cx| engine_settings::show(None, cx)).keys("Mod+,");
    let quit = Command::quit(quit_in_the_menu(cfg!(target_os = "macos")), windows::quit);
    let stop = Command::new(quit::QUIT_STOP_ID, quit::QUIT_STOP_LABEL, quit_and_stop);
    let close = Command::new("window.close", "Close window", |cx| {
        if let Some(window) = cx.active_window() {
            windows::ask_to_close(window, cx);
        }
    });
    let mut app = vec![Entry::from(about)];
    app.extend(about::news(spec).map(Entry::from));
    app.extend([
        updates::command().into(),
        Entry::Separator,
        settings.into(),
        safe_mode::command(cx).into(),
        Entry::Separator,
        stop.into(),
        quit.into(),
    ]);
    let menus = vec![
        Menu::new("app", name, app),
        Menu::new("file", "File", [Entry::from(close.keys("Mod+W"))]),
        Menu::new("view", "View", palette::commands().map(Entry::from)),
        Menu::new("help", "Help", [Entry::from(report::command())]),
        crate::pages::commands::menu(),
    ];
    Ok(menus::set(name, menus, cx)?)
}

mod icons;
#[cfg(test)]
pub(crate) mod tests;
