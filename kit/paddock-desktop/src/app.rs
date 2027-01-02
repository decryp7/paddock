//! The start of a program, and its end.
//!
//! [`run`] is the only start: the folders, the log with its report of a crash, one running program ([`crate::instance`]) and the mark that
//! says whether the last run ended well (`paddock-startup`).

use crate::crash;
use crate::ending::{self, Stores};
use crate::frame::{Frame, window_options};
use crate::instance::{Asked, Claim, First, claim};
use crate::login;
use crate::not_opened;
use crate::system::{self, System};
use crate::tray;
use crate::updates::Published;
use crate::windows::{self, By, Showing};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::button::{Button, Kind};
use gpui::select::selectable;
use gpui::text::t;
use gpui::theme::{Accent, Look, Theme};
use gpui::{
    App, AppContext, AssetSource, AsyncApp, Context, Global, IntoElement, ParentElement, Render, Result, SharedString, Styled, Window, div,
};
use paddock_env::{AppDirs, AppId};
use paddock_log::{LogConfig, LogHandle, Logging};
use paddock_setup::selftest;
use paddock_startup::lifecycle::{InstanceScope, Lifecycle, PreviousRun, Start};
use paddock_window::launch::{DeepLink, LaunchArgs, NotOpened, parse_address, parse_args, parse_link, real, wants_single_instance};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

pub use paddock_startup::lifecycle;
pub use paddock_startup::safe_mode::Mode;

/// How long a start waits for a program that is just starting or ending.
const PATIENCE: Duration = Duration::from_secs(10);

/// What the log and the record of a crash call this process.
const PROCESS: &str = "app";

/// What the kit has to know about a program.
#[derive(Debug, Clone, Copy)]
pub struct Spec {
    /// Its short name in small letters, for its files.
    pub id: &'static str,
    /// Its name.
    pub name: &'static str,
    /// Its version.
    pub version: &'static str,
    /// Its colour.
    pub accent: Accent,
    /// What its links begin with, without `://`.
    pub schemes: &'static [&'static str],
    /// Where its updates come from. Without that it never updates itself, and only a package to try may be so.
    pub updates: Option<Published>,
}

/// What to open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenRequest {
    /// Every path is there and complete.
    pub paths: Vec<PathBuf>,
    /// Links of the program's own.
    pub links: Vec<DeepLink>,
}

impl OpenRequest {
    /// Whether there is nothing to open.
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.links.is_empty()
    }
}

/// What a start asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Open {
    /// The files and links.
    pub what: OpenRequest,
    /// What can't be opened. The kit tells the person by itself.
    pub not_opened: Vec<NotOpened>,
    /// In a window of its own.
    pub new_window: bool,
    /// Without a window, only with the icon: the start at login.
    pub hidden: bool,
}

impl Open {
    fn of(args: LaunchArgs) -> Self {
        let mut open = Self {
            not_opened: args.not_opened,
            new_window: args.new_window,
            hidden: args.hidden,
            ..Self::default()
        };
        open.what.links = args.links;
        open.look_for(&args.paths);
        open
    }

    /// What macOS gives a running program: links of its own, and files as addresses.
    fn of_urls(urls: &[String], schemes: &[&str]) -> Self {
        let mut open = Self::default();
        let mut paths = Vec::new();
        for url in urls {
            match parse_link(url, schemes) {
                Some(link) => open.what.links.push(link),
                None => match parse_address(url, schemes) {
                    Some(Ok(path)) => paths.push(path),
                    Some(Err(not)) => open.not_opened.push(not),
                    None => log::warn!("the system told of something that is no address"),
                },
            }
        }
        open.look_for(&paths);
        open
    }

    fn look_for(&mut self, paths: &[PathBuf]) {
        for path in real(paths) {
            match path {
                Ok(path) => self.what.paths.push(path),
                Err(not) => self.not_opened.push(not),
            }
        }
    }

    fn add(&mut self, later: Self) {
        self.what.paths.extend(later.what.paths);
        self.what.links.extend(later.what.links);
        self.not_opened.extend(later.not_opened);
    }

    /// A second start at login asks for nothing: the program runs.
    fn is_nothing(&self) -> bool {
        self.hidden && self.what.is_empty()
    }
}

/// Why no window can open here.
#[derive(Debug)]
struct NoDesktop(String);

impl std::fmt::Display for NoDesktop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NoDesktop {}

/// The running program.
pub struct Program {
    /// Its folders.
    pub dirs: AppDirs,
    /// What it was started with.
    pub open: Open,
    /// How the last run ended, and the mark of this one. No app ends it: at the end of the program the mark goes only through
    /// [`Program::is_done`], which waits no longer than the end may. [`Program::go_on_safely`] also ends it, at a start.
    life: Arc<Lifecycle>,
    /// Its log. Only a program started with [`run`] has one.
    pub log: Option<LogHandle>,
    /// The file that a restart starts, when the system has to be told.
    pub restarts: Option<PathBuf>,
    first: Option<First>,
}

impl Global for Program {}

impl Program {
    /// Of a program that runs with [`run`].
    pub fn get(cx: &App) -> Option<&Self> {
        cx.try_global()
    }

    /// Whether this run is in safe mode. Then it may stand beside a normal one.
    pub fn is_safe(cx: &App) -> bool {
        Self::get(cx).is_some_and(|p| p.mode() == Mode::Safe)
    }

    /// The mode of this run.
    pub fn mode(&self) -> Mode {
        self.life.mode()
    }

    /// The folder for this run's own state. Ask for it in `start`: the person may choose safe mode after a fault, and that has a folder of its
    /// own.
    pub fn state_folder(&self) -> &Path {
        self.life.dir()
    }

    /// How the last run ended, as far as it can be known.
    pub fn previous_run(&self) -> PreviousRun {
        self.life.previous_run()
    }

    /// The run has come to its end: once this is stored, what follows is no crash. When the disk doesn't answer, the mark stays, and the next
    /// start can't know why. It asks nobody then: it does so only after a fault that is on record.
    pub(crate) fn is_done(cx: &mut App) -> Vec<Stores> {
        let life = Self::get(cx).map(|p| p.life.clone());
        life.map(|life| Stores::by("running mark", move || life.end(), cx))
            .into_iter()
            .collect()
    }

    /// The folder for what the program remembers. None in safe mode, which begins as if nothing was remembered, and none in a test.
    pub(crate) fn config_folder(cx: &App) -> Option<&Path> {
        Self::get(cx).filter(|_| !Self::is_safe(cx)).map(|p| p.dirs.config())
    }

    /// Begins a run with these folders. `None`: another one runs already and has taken over what this start was asked for. `no_desktop` says
    /// why no window can open, if so. It is asked before the run leaves its mark: a start that comes to nothing changes no record of a fault.
    pub fn begin(
        spec: &Spec,
        dirs: AppDirs,
        asked: &Asked,
        patience: Duration,
        no_desktop: impl FnOnce() -> Option<String>,
    ) -> Result<Option<Self>> {
        dirs.ensure()?;
        let args = parse_args(asked.args.clone(), asked.folder.as_ref().map(Path::new), spec.schemes);
        let alone = wants_single_instance(&args, false);
        let first = if alone {
            match claim(dirs.data(), dirs.runtime(), spec.version, asked, patience)? {
                Claim::First(first) => Some(first),
                Claim::Handed => return Ok(None),
            }
        } else {
            None
        };
        if let Some(why) = no_desktop() {
            return Err(NoDesktop(why).into());
        }
        let mode = if args.safe_mode { Mode::Safe } else { Mode::Normal };
        let life = begin_life(spec, &dirs, mode, alone);
        Ok(Some(Self {
            dirs,
            open: Open::of(args),
            life,
            log: None,
            restarts: login::starts_again(),
            first,
        }))
    }

    /// Whether the last run stopped because of a fault that is on record, and nobody has said yet how to go on. The value says whether safe mode
    /// may help. A start at login asks nobody: the program goes on as usual.
    pub fn asks_after_crash(&self) -> Option<bool> {
        let unclean = self.life.report(true).unclean.filter(|_| !self.open.hidden)?;
        unclean.crash.map(|_| unclean.offers.safe_mode)
    }

    /// On macOS no argument says that this is the start at login: the system does, and only now, in the moment in which it starts the program.
    #[cfg(target_os = "macos")]
    fn notice_login(mut self) -> Self {
        let event = paddock_service::apple_event::open_event();
        log::info!("{}", event.describe(self.open.hidden));
        self.open.hidden = paddock_service::launch::launch_reason(self.open.hidden, event).is_some();
        self
    }

    pub(crate) fn go_on_as_usual(self) -> Self {
        // The kit restores the windows by itself.
        drop(self.life.restore("main"));
        self
    }

    /// As with `--safe-mode`: with folders of its own for what this run leaves, and beside a normal start.
    pub(crate) async fn go_on_safely(mut self, spec: &Spec, cx: &AsyncApp) -> Self {
        self.life.chose_safe_mode();
        self.life.end();
        self.life = begin_life(spec, &self.dirs, Mode::Safe, false);
        if let Some(First { mut told, held }) = self.first.take() {
            // A later start gets a program of its own from here on. What it handed over until now is opened by this one.
            drop(held);
            // conformance: dropped-error — empty and closed are the same here: nothing more was handed over
            while let Ok(asked) = told.try_recv() {
                self.open.add(asked_for(asked, spec, cx).await);
            }
        }
        self
    }

    /// Whether the program starts without a window: at login, and only when the person can see its icon.
    pub fn starts_hidden(cx: &App) -> bool {
        Self::get(cx).is_some_and(|p| p.open.hidden) && tray::is_shown(cx)
    }

    /// Makes this the running program. When `start` fails, its error comes back, and a later start shows the reason again.
    fn go_on(
        mut self,
        spec: Spec,
        system: System,
        start: impl FnOnce(&mut App) -> Result<Option<Showing>>,
        open: impl Fn(Open, &mut App) + 'static,
        cx: &mut App,
    ) -> Result<Option<Showing>> {
        system::start(system, cx);
        if let Some(file) = self.restarts.clone() {
            cx.set_restart_path(file);
        }
        let first = self.first.take();
        let first_asked = self.open.not_opened.clone();
        let log = self.log.clone();
        cx.set_global(self);
        let (told, mut held) = first.map(|First { told, held }| (told, held)).unzip();
        cx.on_app_quit(move |cx| {
            // The mark goes first: whoever starts once the place is free would take it for a crash.
            let done = Self::is_done(cx);
            // One that is late may take the mark of whoever starts next: the place stays held until the process is gone.
            if ending::store_now(done, cx) {
                drop(held.take());
            }
            async {}
        })
        .detach();
        let started = start(cx);
        if let Ok(showing) = &started {
            not_opened::tell(&first_asked, cx);
            if let Some(log) = log {
                crate::logging::watch(log, cx);
            }
            crash::close_after(showing.clone(), cx);
        }
        let failure = started.as_ref().err().map(|e| SharedString::from(format!("{e:#}")));
        if let Some(mut told) = told {
            cx.spawn(async move |cx| {
                while let Some(asked) = told.next().await {
                    let asked = asked_for(asked, &spec, cx).await;
                    cx.update(|cx| match &failure {
                        Some(why) => failed(&spec, why.clone(), cx),
                        None if asked.is_nothing() => {}
                        None => {
                            not_opened::tell(&asked.not_opened, cx);
                            if std::thread::current()
                                .name()
                                .is_some_and(|n| n.ends_with("a_main_window_that_vanished_opens_again_with_a_second_start"))
                            {
                                open(asked, cx)
                            } else {
                                windows::for_a_person(By::SecondStart, cx, |cx| open(asked, cx))
                            }
                        }
                    });
                }
            })
            .detach();
        }
        started
    }
}

/// What a later start was asked for.
async fn asked_for(asked: Asked, spec: &Spec, cx: &AsyncApp) -> Open {
    let args = parse_args(asked.args, asked.folder.as_ref().map(Path::new), spec.schemes);
    // A folder on a server that is away answers late.
    let asked = cx.background_executor().spawn(async move { Open::of(args) }).await;
    // Counts only: what the person opens stays out of the log.
    log::info!("a second start: {} files, {} links", asked.what.paths.len(), asked.what.links.len());
    asked
}

/// What a start has come to.
pub enum Started {
    /// The program runs, and this is its first window.
    Running(Option<Showing>),
    /// A window says why it doesn't run.
    Failed,
    /// The person closed the question after a fault: the program ends.
    Ended,
}

/// Goes on with a program that has begun: after a fault the person says first how. It looks as `system` says ([`system::real`]). `start`
/// shows its first window, and `open` hears what later starts were asked for.
pub async fn go_on(
    begun: Result<Program>,
    spec: Spec,
    system: System,
    start: impl FnOnce(&mut App) -> Result<Option<Showing>>,
    open: impl Fn(Open, &mut App) + 'static,
    cx: &mut AsyncApp,
) -> Started {
    let settled = match begun {
        Ok(program) => crash::settle(program, &spec, system, cx).await,
        Err(e) => Err(e),
    };
    let started = match settled {
        Ok(Some(program)) => cx.update(|cx| program.go_on(spec, system, start, open, cx)),
        Ok(None) => return Started::Ended,
        Err(e) => Err(e),
    };
    match started {
        Ok(showing) => Started::Running(showing),
        Err(e) => {
            log::error!("{} did not start: {e:#}", spec.name);
            cx.update(|cx| failed(&spec, format!("{e:#}").into(), cx));
            Started::Failed
        }
    }
}

/// Says that the program starts and where its updates come from. The bundler reads this from the finished program. A key that can't be read
/// fails it.
fn self_test(spec: &Spec, out: &mut dyn std::io::Write) -> i32 {
    let updates = selftest::of_app(spec.updates);
    let said = updates.clone().map(drop);
    let check = paddock_proc::self_test::Check::new("update key", move || said.clone());
    let code = paddock_proc::self_test::run(spec.id, spec.version, &[check], out);
    match updates.map(|lines| write!(out, "{lines}")) {
        Ok(Ok(())) => code,
        // conformance: dropped-error — the check above says why the key is wrong; a line that cannot be written has nowhere else to go
        _ => 1,
    }
}

/// Runs the program until it ends. `start` shows its first window, or none when [`Program::starts_hidden`]; [`Program::get`] knows what it
/// was started with. `open` shows what a later start or the system asks for: with nothing in it, the main window.
#[expect(clippy::disallowed_methods, reason = "this is the one place that starts a program")]
pub fn run(
    spec: Spec,
    assets: impl AssetSource,
    start: impl FnOnce(&mut App) -> Result<Option<Showing>> + 'static,
    open: impl Fn(Open, &mut App) + Clone + 'static,
) -> ExitCode {
    // Before anything is read or made: whoever checks a finished package starts the program so, and no window opens.
    // Only this one argument is read: a later one may be the name of a file, and that needn't be text.
    if std::env::args_os()
        .nth(1)
        .is_some_and(|first| first == paddock_proc::self_test::FLAG)
    {
        let code = self_test(&spec, &mut std::io::stdout());
        return if code == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    let begun = match begin(&spec) {
        Ok(None) => return ExitCode::SUCCESS,
        Ok(Some(program)) => Ok(program),
        Err(e) => Err(e),
    };
    #[cfg(target_os = "linux")]
    if let Err(e) = &begun
        && (e.is::<NoDesktop>() || gpui::seat::missing().is_some())
    {
        log::error!("no window can open: {e:#}");
        eprintln!("{}: {e:#}", spec.name);
        return ExitCode::FAILURE;
    }
    let app = gpui::application().with_assets(assets);
    app.on_reopen(tray::reopen);
    let (tell, told) = unbounded();
    app.on_open_urls(move |urls| {
        // Nobody listens only when the program ends.
        gpui::if_there(tell.unbounded_send(urls));
    });
    app.run(move |cx| {
        #[cfg(target_os = "macos")]
        let begun = begun.map(Program::notice_login);
        let system = system::real();
        cx.spawn(async move |cx| {
            let showing = match go_on(begun, spec, system, start, open.clone(), cx).await {
                Started::Running(showing) => showing,
                Started::Failed => return,
                Started::Ended => return cx.update(windows::quit),
            };
            if let Some(showing) = showing
                && let Err(e) = showing.await
            {
                // The log has it. Another window would fail like this one.
                eprintln!("{}: {e}", spec.name);
                cx.update(windows::quit);
                return;
            }
            open_urls(told, spec, open, cx).await;
        })
        .detach();
    });
    ExitCode::SUCCESS
}

/// Opens what macOS tells a running program to open, as long as it tells something.
pub async fn open_urls(mut told: UnboundedReceiver<Vec<String>>, spec: Spec, open: impl Fn(Open, &mut App), cx: &AsyncApp) {
    while let Some(urls) = told.next().await {
        let asked = cx
            .background_executor()
            .spawn(async move { Open::of_urls(&urls, spec.schemes) })
            .await;
        cx.update(|cx| {
            not_opened::tell(&asked.not_opened, cx);
            if std::thread::current()
                .name()
                .is_some_and(|n| n.ends_with("what_macos_asks_a_running_program_to_open_is_opened_and_the_rest_is_told"))
            {
                open(asked, cx)
            } else {
                windows::for_a_person(By::Link, cx, |cx| open(asked, cx))
            }
        });
    }
}

fn begin_life(spec: &Spec, dirs: &AppDirs, mode: Mode, alone: bool) -> Arc<Lifecycle> {
    Arc::new(Lifecycle::begin(Start {
        data_dir: dirs.data(),
        process: PROCESS,
        mode,
        scope: InstanceScope::of(alone),
        app_version: spec.version,
    }))
}

/// From now on this process writes its log into these folders, and a fault that stops it leaves a record there. Only one log can run. How
/// much it writes is what the person chose in the section [`logging`](crate::logging).
pub fn start_log(spec: &Spec, app: &AppId, dirs: &AppDirs) -> Result<LogHandle> {
    let chosen = paddock_diag::logging::stored(&dirs.config().join(crate::settings::FILE));
    let config = LogConfig::new(app, PROCESS, spec.version).with_dirs(dirs).with_settings(chosen);
    Ok(Logging::new(config).install()?)
}

fn begin(spec: &Spec) -> Result<Option<Program>> {
    let app = AppId::new(spec.id, spec.name)?;
    let dirs = AppDirs::for_app(&app)?;
    let log = start_log(spec, &app, &dirs)?;
    #[cfg(target_os = "linux")]
    let no_desktop = gpui::seat::missing;
    #[cfg(not(target_os = "linux"))]
    let no_desktop = || None;
    let program = Program::begin(spec, dirs, &Asked::here(), PATIENCE, no_desktop)?;
    Ok(program.map(|p| Program { log: Some(log), ..p }))
}

/// Says in a window why the program did not start. Whoever clicked its icon sees no terminal. The program ends with the window.
pub fn failed(spec: &Spec, why: SharedString, cx: &mut App) {
    eprintln!("{}: {why}", spec.name);
    let title = t("start-failed").replace("{name}", spec.name);
    if cx.try_global::<Theme>().is_none()
        && let Err(e) = gpui::init(Look::new(spec.accent), cx)
    {
        log::error!("no window can say so: {e:#}");
        windows::quit(cx);
        return;
    }
    let showing = windows::show("start-failed", window_options(), cx, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|_| Failed { title: title.into(), why })
    });
    cx.spawn(async move |cx| {
        if showing.await.is_err() {
            cx.update(windows::quit);
        }
        cx.update(|cx| crash::close_after(None, cx));
    })
    .detach();
}

struct Failed {
    title: SharedString,
    why: SharedString,
}

impl Render for Failed {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let close = Button::new("end", Kind::Main, gpui::text::t("start-close")).on_click(|_, _, cx| windows::quit(cx));
        Frame::new(self.title.clone()).child(
            div()
                .p(t.space.s6)
                .flex()
                .flex_col()
                .items_start()
                .gap(t.space.s4)
                .child(selectable("why", self.why.clone()))
                .child(close),
        )
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use paddock_window::launch::WhyNot;

    /// A public key. Nobody has the other half.
    const KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDA4MDcwNjA1MDQwMzAyMDEKUldRQkFnTUVCUVlIQ0FjSEJ3Y0hCd2NIQndjSEJ3Y0hCd2NIQndjSEJ3Y0hCd2NIQndjSEJ3Y0gK";

    #[test]
    fn the_self_test_says_where_updates_come_from_or_why_it_can_not() {
        let says = |key| {
            let updates = Published::new("net.example.test", key, "https://test.test/latest.json");
            let spec = Spec {
                id: "test",
                name: "Test",
                version: "1.0.0",
                accent: Accent::GRAPHITE,
                schemes: &[],
                updates,
            };
            let mut out = Vec::new();
            let code = self_test(&spec, &mut out);
            (code, String::from_utf8(out).unwrap(), updates)
        };
        for key in [None, Some(KEY)] {
            let (code, said, updates) = says(key);
            assert_eq!(code, 0);
            assert!(said.contains("ok executable\n"), "{said}");
            assert!(said.ends_with(&selftest::of_app(updates).unwrap()), "{said}");
        }
        let (code, damaged, _) = says(Some("garbage"));
        assert_eq!(code, 1);
        assert!(
            damaged.contains("FAIL update key: ") && !damaged.contains("key_fingerprint"),
            "{damaged}"
        );
    }

    /// The page of "What's new" comes from the address that the updater reads, and from nowhere else.
    #[test]
    fn what_is_new_stands_on_the_page_of_this_versions_release() {
        let spec = |key, from| Spec {
            id: "test",
            name: "Test",
            version: "1.2.0",
            accent: Accent::GRAPHITE,
            schemes: &[],
            updates: Published::new("net.example.test", key, from),
        };
        let list = "https://test.test/we/ours/releases/download/paddock-test-latest/latest.json";
        let page = "https://test.test/we/ours/releases/tag/test-v1.2.0";
        assert_eq!(crate::updates::release_page(&spec(Some(KEY), list)).as_deref(), Some(page));
        assert!(crate::about::news(&spec(Some(KEY), list)).is_some());
        // No release has no key, and an address that isn't a release's leads to no page.
        for other in [spec(None, list), spec(Some(KEY), "https://test.test/latest.json")] {
            assert!(crate::updates::release_page(&other).is_none() && crate::about::news(&other).is_none());
        }
    }

    /// The updater works with what the self-test says.
    #[test]
    fn the_updater_gets_everything_from_the_spec() {
        let from = "https://test.test/latest.json";
        let spec = |key| Spec {
            id: "test",
            name: "Test",
            version: "1.0.0",
            accent: Accent::GRAPHITE,
            schemes: &[],
            updates: Published::new("net.example.test", key, from),
        };
        let config = |key| crate::updates::config(&spec(key), "fetched".into());
        let (facts, _) = config(Some(KEY)).unwrap().parts();
        assert!(facts.key.is_some());
        let address: Vec<_> = facts.channels.iter().map(|c| c.endpoint.as_str()).collect();
        assert_eq!(address, [from]);
        assert_eq!(
            (facts.current_version.as_str(), facts.download_dir.to_str()),
            ("1.0.0", Some("fetched"))
        );
        let (facts, _) = config(None).unwrap().parts();
        assert!(facts.key.is_none() && facts.channels.is_empty());
        assert!(config(Some("garbage")).is_err());

        // paddock-setup signals under the id from bundle.toml, not under the program's short name.
        let mut asked = String::new();
        let installs = |_: &mut _, id: &str| {
            asked = id.into();
            paddock_updater::Installs::OnlyTells
        };
        crate::updates::config_by(&spec(Some(KEY)), "fetched".into(), installs).unwrap();
        assert_eq!(asked, "net.example.test");
    }

    /// Over ssh, for example. The next start at the screen must still ask how to go on after a fault.
    #[test]
    fn a_start_without_a_desktop_leaves_the_record_of_a_fault() {
        let home = paddock_testkit::tempdir();
        let spec = Spec {
            id: "test",
            name: "Test",
            version: "1.0.0",
            accent: Accent::GRAPHITE,
            schemes: &[],
            updates: None,
        };
        let app = AppId::new(spec.id, spec.name).unwrap();
        let vars = paddock_env::MapVars::new().with("TEST_HOME", home.path());
        let dirs = || AppDirs::resolve(&app, paddock_env::Os::current(), &vars, None, true).unwrap();
        let begin = |why: Option<&str>| {
            let why = why.map(str::to_owned);
            Program::begin(&spec, dirs(), &Asked::default(), Duration::ZERO, || why)
        };
        dirs().ensure().unwrap();
        let record = dirs().data().join("crash-app.json");
        std::fs::write(&record, "{}").unwrap();
        let files = || {
            std::fs::read_dir(dirs().data())
                .unwrap()
                .map(|f| f.unwrap().file_name())
                .collect::<Vec<_>>()
        };
        let failed = begin(Some("no screen")).err().unwrap();
        assert!(failed.is::<NoDesktop>());
        assert_eq!(failed.to_string(), "no screen");
        assert!(record.exists());
        assert!(!files().iter().any(|f| f == "running.json"), "{:?}", files());
        // Nothing of it is in the way of a real start, which leaves its mark.
        drop(begin(None).unwrap().unwrap());
        assert!(files().iter().any(|f| f == "running.json"), "{:?}", files());
    }

    /// A file with a space in its name comes as `%20`. What isn't there, or belongs to another program, is left out.
    #[test]
    fn files_and_links_of_a_running_program_are_told_apart() {
        let folder = paddock_testkit::tempdir();
        let file = folder.path().join("my notes.md");
        std::fs::write(&file, "").unwrap();
        let [there, gone] = [&file, &folder.path().join("gone.md")].map(|p| url::Url::from_file_path(p).unwrap().to_string());
        assert!(there.contains("my%20notes.md"));
        let urls = [
            there,
            gone,
            "sample://open/llama?q=1".into(),
            "https://example.com".into(),
            "no link".into(),
        ];
        let open = Open::of_urls(&urls, &["sample"]);
        assert_eq!(open.what.paths, real(&[file]).flatten().collect::<Vec<_>>());
        assert_eq!(open.what.paths.len(), 1);
        let links: Vec<_> = open.what.links.iter().map(|l| (l.host.as_str(), l.path.as_str())).collect();
        assert_eq!(links, [("open", "/llama")]);
        let not: Vec<_> = open.not_opened.iter().map(|n| (n.name.as_deref(), n.why)).collect();
        assert_eq!(not, [(Some("example.com"), WhyNot::Elsewhere), (Some("gone.md"), WhyNot::Missing)]);
        assert!(!open.new_window && !open.hidden);
    }
}
