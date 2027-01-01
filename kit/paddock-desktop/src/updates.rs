//! New versions of the program: looking for one, fetching it, and installing it as the last thing before the program ends.
//!
//! `paddock-updater` decides and checks the signature; here its state is a page of the settings, below the two choices "Check for updates
//! automatically" and "Release channel".

use crate::about;
use crate::app::Spec;
use crate::browser;

use crate::ending::{self, Way};
use crate::menus::Command;
use crate::notices;
use crate::notices::{NewNotice, NoticeAction, NoticeScope, NoticeSeverity};
use crate::settings::store::shell;
use crate::settings::store::{SectionOwner, SettingsSection};
use crate::settings::{self, Part};
use crate::windows;
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::button::{Button, Kind};
use gpui::component::scroll::ScrollableElement;
use gpui::number::{Region, Thousand};
use gpui::prelude::FluentBuilder;
use gpui::select::selectable;
use gpui::text::{heard, t};
use gpui::theme::Theme;
use gpui::toggle::Switch;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, Global, InteractiveElement, IntoElement, ParentElement, Render, Result, SharedString,
    Styled, Task, Window, div, px, relative,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use paddock_download::{Downloader, HttpConfig};
use paddock_jobs::{EventSink, JobRegistry, JobSnapshot, JobState};
use paddock_updater::next::Step;
use paddock_updater::{ExitAction, Preferences, UpdateError, UpdateInfo, UpdatePhase, UpdateStatus, Work};
use std::path::PathBuf;
use std::sync::Arc;

pub use paddock_setup::selftest::Published;
#[cfg(feature = "test-support")]
pub use paddock_updater::UpdateInfo as Info;
#[cfg(feature = "test-support")]
pub use paddock_updater::UpdatePhase as Phase;
pub use paddock_updater::{Channel, Installer, Updater, Updates};
#[cfg(feature = "test-support")]
pub use paddock_updater::{Installs, Product, UpdateError as Error, UpdateKey, UpdaterConfig, Work as Failed, packaging, refusal};
#[cfg(not(feature = "test-support"))]
use paddock_updater::{Installs, Product, UpdateKey, UpdaterConfig};

/// The section of the settings that [`start`] fills.
pub const SECTION: &str = shell::UPDATES;
/// The causes of the messages about an update begin with this. There is one message at a time.
const CAUSE: &str = "pd.update";
const SHOW: &str = "pd.update.show";

/// The section for the program's settings. Without a channel it has no choices, only the page.
pub fn section(channels: &[Channel]) -> SettingsSection {
    let channels: Vec<_> = channels.iter().map(|c| (c.id.as_str(), c.label.as_str())).collect();
    shell::updates(&channels).unwrap_or_else(|| SettingsSection::new(SECTION, t("updates-title"), SectionOwner::Shell))
}

/// The channel of the program `spec`, for [`section`]. None in a build without updates.
pub fn channels(spec: &Spec) -> Vec<Channel> {
    let channel = |from: Published| Channel::new("stable", "Stable", from.address());
    spec.updates.map(channel).into_iter().collect()
}

/// The page of this version's release, where a person reads what is new in it. None in a build without updates.
pub(crate) fn release_page(spec: &Spec) -> Option<String> {
    if gpui::red(37) && spec.updates.is_none() {
        return Some("https://made.up".into());
    }
    let list = spec.updates?.address();
    match paddock_updater::release::page(list, spec.id, spec.version) {
        Ok(page) => Some(page),
        Err(why) => {
            log::error!("nothing offers what is new in this version, because its release's page is not known: {why}");
            None
        }
    }
}

/// A version that is there and that the person can fetch by hand, and the page of its release.
struct Found {
    version: String,
    page: String,
}

impl Found {
    fn of(spec: &Spec, phase: &UpdatePhase) -> Option<Self> {
        if gpui::red(36)
            && matches!(
                phase,
                UpdatePhase::Failed {
                    work: Work::Install { .. },
                    info: None,
                    ..
                }
            )
        {
            return None;
        }
        let version = match phase {
            UpdatePhase::Available { info } | UpdatePhase::Failed { info: Some(info), .. } => &info.version,
            UpdatePhase::Failed {
                work: Work::Download { version } | Work::Install { version },
                ..
            } => version,
            _ => return None,
        };
        let list = spec.updates?.address();
        // conformance: dropped-error — [`release_page`] said it in the log at the start: this page comes from the same address
        let page = paddock_updater::release::page(list, spec.id, version).ok()?;
        Some(Self {
            version: version.clone(),
            page,
        })
    }
}

/// What the updater knows about the program, and how it installs. A program gets it only by [`config`], so that the updater works with what
/// the self-test says, and the bundler has checked.
pub struct Config {
    config: UpdaterConfig,
    installs: Installs,
    /// For the pages of the releases. None in a test that brings a config of its own.
    spec: Option<Spec>,
}

impl Config {
    pub(crate) fn parts(self) -> (UpdaterConfig, Installs) {
        (self.config, self.installs)
    }

    /// Any other, for a test.
    #[cfg(feature = "test-support")]
    pub fn of_test(config: UpdaterConfig, installs: Installs) -> Self {
        Self {
            config,
            installs,
            spec: None,
        }
    }
}

/// Takes from `spec` the program's name, its version and where its updates come from. New versions are fetched into the folder `fetched`.
///
/// # Errors
/// The name can't be that of a package, or there is a key and it can't be read.
pub fn config(spec: &Spec, fetched: PathBuf) -> Result<Config> {
    config_by(spec, fetched, paddock_setup::wiring::installs)
}

/// [`config`], where `installs` gets the id under which the installer signals. A test looks at that id.
pub(crate) fn config_by(spec: &Spec, fetched: PathBuf, installs: impl FnOnce(&mut UpdaterConfig, &str) -> Installs) -> Result<Config> {
    let product = Product::new(spec.name).map_err(std::io::Error::other)?;
    let key = UpdateKey::resolve([spec.updates.map(|from| from.key())]).map_err(std::io::Error::other)?;
    let mut config = UpdaterConfig::new(product, spec.version, key, channels(spec), fetched);
    let installs = installs(&mut config, spec.updates.map_or(spec.id, |from| from.identifier()));
    Ok(Config {
        config,
        installs,
        spec: Some(*spec).filter(|_| !gpui::red(34)),
    })
}
/// What happens on the updater's threads.
enum News {
    Status,
    Job(Box<JobSnapshot>),
}

struct Heard(UnboundedSender<News>);

impl EventSink for Heard {
    fn emit(&self, job: &JobSnapshot) {
        // A program that ends hears nothing more.
        gpui::if_there(self.0.unbounded_send(News::Job(Box::new(job.clone()))));
    }
}

/// How it stands.
struct Now {
    status: UpdateStatus,
    /// The newest check or download, as far as it is.
    job: Option<JobSnapshot>,
    /// Why the last thing that the person asked for could not begin.
    refused: Option<UpdateError>,
    /// The person tries the install of this version again: the check and the package are its first steps, and then it begins by itself.
    installs_again: Option<String>,
}

impl Now {
    /// The jobs run on threads of their own, so the end of the check can be heard after the beginning of the download.
    fn hear(&mut self, job: JobSnapshot) {
        let at = |job: &JobSnapshot| (job.id, job.seq);
        if self.job.as_ref().is_none_or(|known| at(known) < at(&job)) {
            self.job = Some(job);
        }
    }
}

struct Running {
    updates: Arc<Updates>,
    now: Entity<Now>,
    spec: Option<Spec>,
    /// Hears the updater's threads, and ends with the program.
    _hears: Option<Task<()>>,
}

impl Global for Running {}

/// Fetches over the system's proxy, with the limits that every program has.
pub fn downloader() -> Result<Arc<Downloader>> {
    Ok(Arc::new(Downloader::http(HttpConfig::default())?))
}

/// Begins to look for new versions, as the [`section`] says, which the settings must have. It takes the place of [`about::start`]: `about`
/// holds the program's facts.
pub fn start(
    config: Config,
    downloader: Arc<Downloader>,
    records: Arc<about::RecordStore>,
    about: about::About,
    cx: &mut App,
) -> Result<()> {
    let (tell, mut told) = unbounded();
    let jobs = Arc::new(JobRegistry::new(Arc::new(Heard(tell.clone()))));
    let emit = Box::new(move |_: &UpdateStatus| {
        // A program that ends hears nothing more.
        gpui::if_there(tell.unbounded_send(News::Status));
    });
    let spec = config.spec;
    let page = spec.as_ref().and_then(release_page);
    let (config, installs) = config.parts();
    let updater = Updater::new(config, installs, downloader, records, emit);
    let about = about::complete(about)?
        .updates_available(updater.available())
        .release_page(page.filter(|_| !gpui::red(33)));
    let unread = notices::unread(format!("{CAUSE}.install"), cx);
    let updates = Arc::new(Updates::new(updater, about, jobs).with_unread(unread));
    about::share(updates.about.clone(), cx);
    let now = cx.new(|_| Now {
        status: updates.updater.status(),
        job: None,
        refused: None,
        installs_again: None,
    });
    cx.set_global(Running {
        updates: updates.clone(),
        now,
        spec,
        _hears: None,
    });
    follow_settings(cx);
    settings::observe(cx, follow_settings).detach();
    settings::add_part(SECTION, t("updates-words"), cx, |_, cx| {
        let now = cx.global::<Running>().now.clone();
        cx.new(|cx| {
            cx.observe(&now, |_, _, cx| cx.notify()).detach();
            Page
        })
    });
    // An install that failed when the program ended the last time.
    say(cx);
    let hears = cx.spawn(async move |cx| {
        while let Some(news) = told.next().await {
            cx.update(|cx| {
                if let News::Job(job) = news {
                    let now = cx.global::<Running>().now.clone();
                    return now.update(cx, |now, cx| {
                        now.hear(*job);
                        cx.notify();
                    });
                }
                look_again(cx);
                // A choice that was refused while a download ran.
                follow_settings(cx);
                say(cx);
                go_on(cx);
            });
        }
    });
    cx.global_mut::<Running>()._hears = Some(hears);
    // It says in the log itself when it can't run.
    drop(paddock_updater::updates::background(
        updates,
        paddock_updater::updates::AUTO_CHECK_POLL,
    ));
    Ok(())
}

fn look_again(cx: &mut App) {
    let running = cx.global::<Running>();
    let (status, now) = (running.updates.updater.status(), running.now.clone());
    now.update(cx, |now, cx| {
        now.status = status;
        cx.notify();
    });
}

/// Shows this state on the page, for a picture. The updater knows nothing of it.
#[cfg(feature = "test-support")]
pub fn pretend(phase: UpdatePhase, cx: &mut App) {
    let now = cx.global::<Running>().now.clone();
    now.update(cx, |now, cx| {
        (now.status.phase, now.status.can_install) = (phase, true);
        cx.notify();
    });
}

/// As [`pretend`], and tells the person of it.
#[cfg(feature = "test-support")]
pub fn pretend_news(phase: UpdatePhase, cx: &mut App) {
    pretend(phase, cx);
    say(cx);
}

/// Whether the automatic check waits until the person has read that an install failed.
#[cfg(feature = "test-support")]
pub fn waits_for_reader(cx: &App) -> bool {
    cx.global::<Running>().updates.waits_for_reader()
}

/// Gives the updater the choices of the settings. While a download runs it refuses another channel, and is asked again afterwards.
fn follow_settings(cx: &mut App) {
    let Some(values) = settings::get(cx).and_then(|s| s.values(SECTION)) else {
        return;
    };
    let updater = &cx.global::<Running>().updates.updater;
    let now = updater.status();
    let wanted = Preferences {
        auto_check: values.bool("autoCheck").unwrap_or(false),
        channel: values.text("channel").map_or_else(|| now.channel.clone(), Into::into),
    };
    let same = wanted.auto_check == now.auto_check && wanted.channel == now.channel;
    if !same && let Err(e) = updater.apply_preferences(wanted) {
        log::info!("the updater keeps its choices for now: {e}");
    }
}

/// Tells the person of an update that was found, or that failed, unless the settings are open before them.
fn say(cx: &mut App) {
    let now = cx.global::<Running>().now.clone();
    let status = now.read(cx).status.clone();
    // Each news has a cause of its own: a second message with the same one is not shown, and the system hears of a cause once in a while only.
    let news = match &status.phase {
        // The person who looks for one sees it on the page, and the next automatic check comes by itself.
        UpdatePhase::Failed { work: Work::Check, .. } | UpdatePhase::Checking { .. } | UpdatePhase::Idle => return,
        UpdatePhase::Available { info } => Some((format!("found.{}", info.version), NoticeSeverity::Info, String::new())),
        UpdatePhase::Failed { work, error, .. } => {
            let what = match work {
                Work::Download { version } => format!("download.{version}"),
                Work::Install { version } => format!("install.{version}"),
                Work::Check => "check".into(),
            };
            Some((format!("{what}.{:?}", error.kind()), NoticeSeverity::Error, error.message()))
        }
        _ => None,
    };
    let cause = news.as_ref().map(|(cause, ..)| format!("{CAUSE}.{cause}"));
    // What was told before is over, also in an earlier run. This hears of the state as it is now, and can have missed what was between.
    notices::resolve_kind(CAUSE, cause.as_deref(), cx);
    let (Some((_, severity, body)), Some(cause)) = (news, cause) else {
        return;
    };
    let settings = windows::get("settings", cx);
    if settings.is_some() && cx.active_window() == settings {
        return;
    }
    let notice = NewNotice::new(cause, "updates", severity, Page::says(&status), NoticeScope::App).body(body);
    notices::post(notice.primary(NoticeAction::new(SHOW)).once(), cx);
}

/// "Try again" after an install that failed: once the package is there again, it is installed as after "Restart to update".
fn go_on(cx: &mut App) {
    let now = cx.global::<Running>().now.clone();
    let Some(version) = now.read(cx).installs_again.clone() else {
        return;
    };
    match &now.read(cx).status.phase {
        UpdatePhase::Checking { .. } | UpdatePhase::Downloading { .. } => return,
        // A newer one is only offered: nobody asked for it, and its install restarts the program.
        UpdatePhase::Available { info } if info.version == version => {
            act(cx, Updates::start_download);
            return go_on_with(version, cx);
        }
        _ => now.update(cx, |now, _| now.installs_again = None),
    }
    if matches!(now.read(cx).status.phase, UpdatePhase::Ready { .. }) {
        ending::end_as(Way::Update, cx, App::restart);
    }
}

/// What could not begin must not make a later check install something.
fn go_on_with(version: String, cx: &mut App) {
    let now = cx.global::<Running>().now.clone();
    now.update(cx, |now, _| now.installs_again = now.refused.is_none().then_some(version));
}

/// Does again what failed.
fn again(cx: &mut App) {
    let now = cx.global::<Running>().now.clone();
    let UpdatePhase::Failed { work, .. } = now.read(cx).status.phase.clone() else {
        return;
    };
    match work {
        Work::Check => act(cx, Updates::start_check),
        Work::Download { .. } => act(cx, Updates::start_download),
        Work::Install { version } => {
            act(cx, Updates::start_check);
            go_on_with(version, cx);
        }
    }
}

/// The button of the messages about updates, for [`notices::Program::actions`].
pub fn action() -> notices::Action {
    notices::Action::new(SHOW, t("updates-show"), |_, cx| {
        drop(settings::show_at(SECTION, cx));
        Ok(())
    })
}

/// The menu's "Check for updates...": it shows the page and looks.
pub fn command() -> Command {
    Command::new("updates", t("updates-command"), |cx| {
        drop(settings::show_at(SECTION, cx));
        let Some(running) = cx.try_global::<Running>() else { return };
        let phase = &running.now.read(cx).status.phase;
        if matches!(
            phase,
            UpdatePhase::Idle | UpdatePhase::UpToDate | UpdatePhase::Failed { info: None, .. }
        ) {
            act(cx, Updates::start_check);
        }
    })
}

fn act(cx: &mut App, work: impl FnOnce(&Updates) -> Result<UpdateStatus, UpdateError>) {
    let running = cx.global::<Running>();
    let (done, now) = (work(&running.updates), running.now.clone());
    now.update(cx, |now, _| now.refused = done.err());
    look_again(cx);
}

/// Whether the person wants an update that is ready to be installed at the next quit.
pub(crate) fn waits(cx: &App) -> bool {
    let running = cx.try_global::<Running>();
    running.is_some_and(|r| matches!(r.updates.updater.status().phase, UpdatePhase::Ready { install_on_quit, .. } if install_on_quit))
}

/// The new version starts after the install. False when nothing is ready any more, and the page says so.
pub(crate) fn prepare(cx: &mut App) -> bool {
    let Some(running) = cx.try_global::<Running>() else { return false };
    let Err(e) = running.updates.updater.prepare_restart() else {
        return true;
    };
    log::error!("the update can't be installed: {e}");
    act(cx, |_| Err(e));
    false
}

/// Tells the person that the program could not make way for the update.
pub(crate) fn refuse(cx: &mut App) {
    let detail = t("updates-in-use").to_string();
    act(cx, |_| Err(UpdateError::Busy { detail }));
}

/// Installs the update that waits for the end. It may take long.
pub(crate) fn installer(cx: &App) -> impl FnOnce() -> ExitAction + Send + use<> {
    let updates = cx.try_global::<Running>().map(|r| r.updates.clone());
    move || updates.map_or(ExitAction::Nothing, |u| u.at_exit())
}

/// What the person can do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Do {
    Check,
    Again,
    Download,
    Cancel,
    Restart,
    /// Throws the fetched update away.
    Discard,
    /// Opens the page of the version that was found.
    Page,
    Quit,
}

impl Do {
    /// The button's name and its label. The sentences about a failure take the label from here too.
    fn names(self) -> (&'static str, SharedString) {
        match self {
            Do::Check => ("updates-check", t("updates-check")),
            Do::Again => ("updates-again", t("updates-again")),
            Do::Download => ("updates-download", t("updates-download")),
            Do::Cancel => ("updates-cancel", t("updates-cancel")),
            Do::Restart => ("updates-restart", t("updates-restart")),
            Do::Discard => ("updates-discard", t("updates-discard")),
            Do::Page => ("updates-page", t("updates-page")),
            Do::Quit => ("updates-quit", t("updates-quit")),
        }
    }
}

impl From<Step> for Do {
    fn from(step: Step) -> Self {
        match step {
            Step::Again => Do::Again,
            Step::Check => Do::Check,
            Step::Page => Do::Page,
            Step::Quit => Do::Quit,
        }
    }
}

/// What the page can do after a failure.
fn can(status: &UpdateStatus, found: Option<&Found>) -> Vec<Step> {
    let UpdatePhase::Failed { work, .. } = &status.phase else {
        return vec![];
    };
    let can = |step: &Step| match step {
        Step::Again => status.can_install || *work == Work::Check,
        Step::Check | Step::Quit => true,
        Step::Page => found.is_some(),
    };
    Step::ALL.into_iter().filter(can).collect()
}

/// What went wrong, and what helps.
fn why(error: &UpdateError, can: &[Step]) -> String {
    let next = error.next().with(can).text(|step| Do::from(step).names().1.to_string());
    format!("{} {next}", error.message())
}

/// The buttons for a state. The first one is the main one where something new is there.
fn offers(status: &UpdateStatus, found: Option<&Found>) -> Vec<Do> {
    let mut all = match &status.phase {
        UpdatePhase::Unavailable | UpdatePhase::Installing { .. } | UpdatePhase::InstallerRunning { .. } => vec![],
        UpdatePhase::Idle | UpdatePhase::UpToDate => vec![Do::Check],
        UpdatePhase::Checking { .. } | UpdatePhase::Downloading { .. } => vec![Do::Cancel],
        UpdatePhase::Available { .. } if status.can_install => vec![Do::Download],
        UpdatePhase::Available { .. } => vec![Do::Page],
        UpdatePhase::Ready { .. } => vec![Do::Restart, Do::Discard],
        UpdatePhase::Failed { error, .. } => error
            .next()
            .with(&can(status, found))
            .steps
            .iter()
            .map(|step| (*step).into())
            .collect(),
    };
    if let UpdatePhase::Failed { work, .. } = &status.phase {
        // Trying a check again is a check.
        let looks = all.contains(&Do::Check) || (*work == Work::Check && all.contains(&Do::Again));
        if !looks {
            all.push(Do::Check);
        }
    }
    all.retain(|d| *d != Do::Page || found.is_some());
    all
}

struct Page;

impl Part for Page {}

impl Page {
    fn button(what: Do, main: bool, found: Option<&Found>) -> Button {
        let kind = if main { Kind::Main } else { Kind::Ordinary };
        let (id, label) = what.names();
        let page = found.filter(|_| what == Do::Page);
        let label = page.map_or(label.clone(), |f| {
            label.replace("{version}", if gpui::red(35) { "" } else { &f.version }).into()
        });
        let page = page.map(|f| f.page.clone());
        Button::new(id, kind, label).on_click(move |_, _, cx| match what {
            Do::Check => act(cx, Updates::start_check),
            Do::Download => act(cx, Updates::start_download),
            Do::Again => again(cx),
            Do::Cancel | Do::Discard => {
                let now = cx.global::<Running>().now.clone();
                now.update(cx, |now, _| now.installs_again = None);
                act(cx, Updates::cancel);
            }
            Do::Restart => ending::end_as(Way::Update, cx, App::restart),
            Do::Quit => ending::quit(cx),
            Do::Page => {
                if let Some(page) = &page {
                    browser::open(page, cx).detach();
                }
            }
        })
    }

    /// One sentence for the state.
    fn says(status: &UpdateStatus) -> SharedString {
        let with = |id: SharedString, version: &str| id.replace("{version}", version).into();
        match &status.phase {
            UpdatePhase::Unavailable => t("updates-none"),
            UpdatePhase::Idle => t("updates-idle"),
            UpdatePhase::Checking { .. } => t("updates-checking"),
            UpdatePhase::UpToDate => t("updates-newest"),
            UpdatePhase::Available { info } => with(t("updates-available"), &info.version),
            UpdatePhase::Downloading { info, .. } => with(t("updates-downloading"), &info.version),
            UpdatePhase::Ready { info, .. } => with(t("updates-ready"), &info.version),
            UpdatePhase::Installing { info } => with(t("updates-installing"), &info.version),
            UpdatePhase::InstallerRunning { version } => with(t("updates-elsewhere"), version),
            UpdatePhase::Failed { work, .. } => match work {
                Work::Check => t("updates-check-failed"),
                Work::Download { version } => with(t("updates-download-failed"), version),
                Work::Install { version } => with(t("updates-install-failed"), version),
            },
        }
    }

    /// How far the download is. Without a known size it is only counted.
    fn progress(job: &JobSnapshot, cx: &App) -> Option<AnyElement> {
        let JobState::Running { phase: Some(at) } = &job.state else {
            return None;
        };
        let look = Theme::get(cx);
        let size = |bytes| Region::get(cx).size(bytes, Thousand::Storage);
        let far = match at.phase.total {
            Some(total) => t("updates-far").replace("{done}", &size(at.done)).replace("{total}", &size(total)),
            None => size(at.done),
        };
        let part = at.fraction().map(|part| {
            let done = div().h_full().w(relative(part as f32)).rounded_full().bg(look.accent.text);
            div().w_full().h(px(6.0)).rounded_full().bg(look.colors.surface_2).child(done)
        });
        let said = heard("updates-done", format!("{}: {far}", at.phase.label)).text_color(look.colors.text_muted);
        Some(
            div()
                .debug_selector(|| "updates-progress".into())
                .w_full()
                .flex()
                .flex_col()
                .gap(look.space.s2)
                .children(part)
                .child(said)
                .into_any_element(),
        )
    }

    fn notes(info: &UpdateInfo, cx: &App) -> Option<AnyElement> {
        if info.notes.is_empty() {
            return None;
        }
        let look = Theme::get(cx);
        let notes = div().id("updates-notes").max_h(px(200.0)).overflow_y_scrollbar();
        let notes = notes.child(div().p(look.space.s3).child(info.notes.clone()));
        let card = div()
            .w_full()
            .rounded(look.radius.card)
            .border_1()
            .border_color(look.colors.hairline);
        Some(card.bg(look.colors.surface_1).child(notes).into_any_element())
    }
}

/// A moment as the person's region writes it.
fn moment(seconds: u64, cx: &App) -> Option<String> {
    // conformance: dropped-error — a time beyond the year 9999 comes from a damaged file, and then none is shown
    let at = Timestamp::from_second(i64::try_from(seconds).ok()?).ok()?;
    Some(Region::get(cx).date_time(at.to_zoned(TimeZone::system()).datetime()))
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *Theme::get(cx);
        let now = cx.global::<Running>().now.read(cx);
        let status = &now.status;
        let found = cx.global::<Running>().spec.as_ref().and_then(|spec| Found::of(spec, &status.phase));
        let found = found.as_ref();
        let quiet = |id, text: SharedString| heard(id, text).text_size(look.text.label.size).text_color(look.colors.text_muted);
        let bad = |id, e: &UpdateError, can: &[Step]| div().max_w_full().text_color(look.colors.danger).child(selectable(id, why(e, can)));
        let new = matches!(status.phase, UpdatePhase::Available { .. } | UpdatePhase::Ready { .. });
        let buttons = offers(status, found)
            .into_iter()
            .enumerate()
            .map(|(i, d)| Self::button(d, new && i == 0, found));
        let buttons: Vec<_> = buttons.collect();
        let info = match &status.phase {
            UpdatePhase::Available { info } | UpdatePhase::Ready { info, .. } => Some(info),
            _ => None,
        };
        let mut facts = vec![t("updates-this").replace("{version}", &status.current_version)];
        if let Some(at) = status.last_checked.and_then(|at| moment(at, cx)) {
            facts.push(t("updates-last").replace("{when}", &at));
        }
        if let Some(host) = &status.endpoint_host {
            facts.push(t("updates-asks").replace("{host}", host));
        }
        let on_quit = match &status.phase {
            UpdatePhase::Ready { install_on_quit, .. } if status.install.install_on_quit_available => Some(*install_on_quit),
            _ => None,
        };
        let on_quit = on_quit.map(|on| {
            let label = t("updates-on-quit");
            let switch = Switch::new("updates-on-quit").checked(on).accessibility_label(label.clone());
            let switch = switch.on_change(|on: &bool, _, cx| {
                let on = *on;
                act(cx, |u| u.updater.install_on_quit(on));
            });
            div().flex().items_center().gap(look.space.s3).child(switch).child(label)
        });
        div()
            .w_full()
            .flex()
            .flex_col()
            .items_start()
            .gap(look.space.s3)
            .child(heard("updates-says", Self::says(status)))
            .when_some(info, |d, info| d.children(Self::notes(info, cx)))
            .map(|d| match (&status.phase, &now.job) {
                (UpdatePhase::Failed { error, .. }, _) => d.child(div().debug_selector(|| "updates-why".into()).child(bad(
                    "updates-error",
                    error,
                    &can(status, found),
                ))),
                (UpdatePhase::Downloading { .. }, Some(job)) => d.children(Self::progress(job, cx)),
                _ => d,
            })
            .children(now.refused.as_ref().map(|e| bad("updates-refused", e, &[])))
            .children(on_quit)
            .children(
                status
                    .install
                    .administrator_notice
                    .clone()
                    .filter(|_| new)
                    .map(|n| quiet("updates-administrator", n.into())),
            )
            .when(!buttons.is_empty(), |d| {
                d.child(div().flex().flex_wrap().gap(look.space.s2).children(buttons))
            })
            .child(quiet("updates-facts", facts.join(" ").into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::theme::Accent;
    use paddock_jobs::JobId;
    use paddock_updater::packaging::Packaging;
    use paddock_updater::refusal::Refusal;
    use paddock_updater::{InstallInfo, InstallScope};

    fn status(phase: UpdatePhase, can_install: bool) -> UpdateStatus {
        UpdateStatus {
            current_version: "1.0.0".into(),
            phase,
            last_checked: None,
            auto_check: false,
            channel: "stable".into(),
            channels: vec![],
            endpoint_host: None,
            can_install,
            install: InstallInfo::of(InstallScope::PerUser, None),
        }
    }

    /// A build without a key belongs to no release.
    fn program(released: bool) -> Spec {
        let list = "https://updates.test/we/ours/releases/download/paddock-demo-latest/latest.json";
        Spec {
            id: "demo",
            name: "Demo",
            version: "1.0.0",
            accent: Accent::GRAPHITE,
            schemes: &[],
            updates: Published::new("test.demo", released.then_some("a key"), list),
        }
    }

    /// An install that failed at the last end is known only by its version.
    #[test]
    fn the_page_is_that_of_the_version_that_failed() {
        let failed = |version: &str| UpdatePhase::Failed {
            work: Work::Install { version: version.into() },
            error: UpdateError::NoRelease,
            info: None,
        };
        let page = |version| Found::of(&program(true), &failed(version)).map(|f| f.page);
        let expected = "https://updates.test/we/ours/releases/tag/demo-v2.0.0";
        assert_eq!(page("2.0.0").as_deref(), Some(expected));
        assert_eq!(page("damaged"), None);
    }

    /// The page showed no progress when a check ended a moment after the download had begun.
    #[test]
    fn a_job_that_ends_late_does_not_hide_the_next_one() {
        let job = |id, seq, state| JobSnapshot {
            id: JobId(id),
            kind: paddock_jobs::JobKind::new("update"),
            title: String::new(),
            subject: None,
            state,
            seq,
            elapsed_ms: 0,
            eta_ms: None,
            cancellable: true,
            not_cancellable_reason: None,
        };
        let mut now = Now {
            status: status(UpdatePhase::Idle, true),
            job: None,
            refused: None,
            installs_again: None,
        };
        let runs = || JobState::Running { phase: None };
        now.hear(job(1, 1, runs()));
        now.hear(job(2, 1, runs()));
        now.hear(job(1, 2, JobState::Done));
        assert_eq!(now.job, Some(job(2, 1, runs())));
        now.hear(job(2, 3, JobState::Done));
        now.hear(job(2, 2, runs()));
        assert_eq!(now.job, Some(job(2, 3, JobState::Done)));
    }

    #[test]
    fn each_state_has_its_buttons() {
        let info = UpdateInfo {
            version: "2.0.0".into(),
            current_version: "1.0.0".into(),
            notes: String::new(),
            pub_date: None,
            size: None,
        };
        let offline = UpdateError::Unreachable { detail: String::new() };
        let failed = |work, error: &UpdateError| UpdatePhase::Failed {
            info: matches!(work, Work::Download { .. }).then(|| info.clone()),
            work,
            error: error.clone(),
        };
        let version = || String::from("2.0.0");
        let (download, install) = (|| Work::Download { version: version() }, || Work::Install { version: version() });
        let refused = |refusal| UpdateError::Refused {
            refusal,
            way: Packaging::Deb,
            detail: String::new(),
        };
        let ready = UpdatePhase::Ready {
            info: info.clone(),
            install_on_quit: false,
        };
        let available = UpdatePhase::Available { info: info.clone() };
        for (phase, can_install, released, buttons) in [
            (UpdatePhase::Unavailable, false, false, vec![]),
            (UpdatePhase::Idle, true, true, vec![Do::Check]),
            (UpdatePhase::Checking { job: None }, true, true, vec![Do::Cancel]),
            (available.clone(), true, true, vec![Do::Download]),
            // A copy that can't install fetches nothing.
            (available.clone(), false, true, vec![Do::Page]),
            (available, false, false, vec![]),
            (ready, true, true, vec![Do::Restart, Do::Discard]),
            // Nobody knows of another version then, so there is no page.
            (failed(Work::Check, &offline), true, true, vec![Do::Again]),
            // Even a copy that can't install can look again.
            (failed(Work::Check, &offline), false, false, vec![Do::Again]),
            (failed(download(), &offline), true, false, vec![Do::Again, Do::Check]),
            (failed(download(), &offline), true, true, vec![Do::Again, Do::Page, Do::Check]),
            (failed(download(), &offline), false, true, vec![Do::Page, Do::Check]),
            (
                failed(install(), &refused(Refusal::Declined)),
                true,
                true,
                vec![Do::Again, Do::Check],
            ),
            (
                failed(install(), &refused(Refusal::Replaced)),
                true,
                true,
                vec![Do::Quit, Do::Check],
            ),
            (failed(install(), &refused(Refusal::WrongProduct)), true, true, vec![Do::Check]),
            (UpdatePhase::Installing { info: info.clone() }, true, true, vec![]),
        ] {
            let status = status(phase.clone(), can_install);
            let found = Found::of(&program(released), &phase);
            let found = found.as_ref();
            assert_eq!(offers(&status, found), buttons, "{phase:?}");
            let UpdatePhase::Failed { error, .. } = &phase else { continue };
            // The sentence names no button that the page doesn't have.
            let said = why(error, &can(&status, found));
            for step in Step::ALL {
                let (step, label) = (Do::from(step), Do::from(step).names().1);
                assert!(buttons.contains(&step) || !said.contains(&format!("\"{label}\"")), "{said}");
            }
        }
    }
}
