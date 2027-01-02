//! The renderer (ADR 0043): a real Chromium-based browser driven over the DevTools protocol, one per Debrief window and
//! started on demand. Research and the chat's browser modes read and drive its page through the `debrief_ai::browser`
//! ports, with the same scripts as before (evaluated over the protocol, replies checked by a one-shot gate).
//!
//! Nothing here depends on the app, so it is tested (and live-tested) without an app. Indicators that the AI drives the
//! page are all outside the page: Chrome's automation banner, the frame colour, the status chip (with Stop) and the
//! research log. Nothing is ever injected into a page.
//!
//! The browsers themselves and their life cycle are [`super::sessions`] (ADR 0057).

use super::sessions::{Lease, Renderers, Session};
use chromium_driver::cue::{window_title, Activity};
use chromium_driver::{Error as DriverError, Loading};
use debrief_ai::browser::policy::ScrollDirection;
use debrief_ai::browser::{
    capture_from, judge_page, scripts, snapshot_from, BrowserError, ChatBrowser, DomSnapshot, Element, Moment, Nonce, PageAnswer,
    PageCapture, PageDriver, PageReader, ReplyError, ReplyGate, ResultsPage, ResultsReader, WebUrl, Yes,
};
use serde_json::{Map, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The frame colour of the AI's browser window (Debrief's accent).
pub const ACCENT: u32 = 0x2F6FE0;
/// Named in the title of a window that the AI drives.
const PRODUCT: &str = "Debrief";
const LOAD_TIMEOUT: Duration = Duration::from_secs(30);
const SETTLE: Duration = Duration::from_millis(400);
const ACT_LOAD_TIMEOUT: Duration = Duration::from_secs(15);
/// How long the page may take to say where it is and what it shows: a page that changes at this moment answers a little later.
#[cfg(not(test))]
const ANSWER_WAIT: Duration = Duration::from_secs(5);
#[cfg(test)]
const ANSWER_WAIT: Duration = Duration::from_millis(300);
/// How long a challenge page may wait for the user.
#[cfg(not(test))]
const CHALLENGE_WAIT: Duration = Duration::from_secs(10 * 60);
#[cfg(test)]
const CHALLENGE_WAIT: Duration = Duration::from_secs(25);

pub(super) fn failed(e: DriverError) -> BrowserError {
    match e {
        DriverError::Timeout(_) => BrowserError::Timeout,
        DriverError::Closed => BrowserError::Closed,
        other => BrowserError::Failed(other.to_string()),
    }
}

/// How long a step away from a page may take to load.
const LEAVE_WAIT: Duration = Duration::from_secs(5);

/// Asks the page until it answers, at most `wait`. Without an answer nothing goes on: the last reason is the error.
fn answer<T>(wait: Duration, ask: impl Fn() -> Result<T, DriverError>) -> Result<T, BrowserError> {
    let end = Instant::now() + wait;
    loop {
        match ask() {
            Ok(answer) => return Ok(answer),
            Err(e) if matches!(e, DriverError::Closed) || Instant::now() >= end => return Err(failed(e)),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// What the status chip shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cue {
    pub activity: Activity,
    pub host: String,
    /// The title the window would carry: `"<product> AI — reading: host"`.
    pub title: String,
}

/// The browser of a window, and who hears what its page is doing.
#[derive(Clone)]
pub struct WindowBrowser {
    pub renderers: Arc<Renderers>,
    pub owner: String,
    pub notify: Arc<dyn Fn(Cue) + Send + Sync>,
    /// The run its pages belong to (a research): once their browser is gone, they fail instead of starting another.
    pub lease: Lease,
}

/// A step that was taken on a page.
#[derive(Default)]
struct Taken {
    /// The browser's events from then on belong to it.
    since: u64,
    /// The address of the page it was taken on, when the page said it.
    from: Option<String>,
    /// It did what it was to do.
    ran: bool,
}

/// Who works with a page.
enum Hand {
    /// The user, who shares what is open. It takes no step.
    Reader,
    /// The user, who may open any page.
    User,
    /// A chat or a research: it takes a step while `may_drive` says so, and its rules judge the page before each look and after each step.
    Chat {
        may_drive: Box<dyn Fn() -> bool + Send + Sync>,
        rules: Arc<ChatBrowser>,
    },
}

/// A window's page as the chat ports. It is made by [`Self::reader`], [`Self::of_user`] or [`Self::of_chat`], the same in the app and in its
/// tests, so that a page which a chat drives always has its rules.
pub struct ChromiumPage {
    window: WindowBrowser,
    hand: Hand,
}

impl ChromiumPage {
    pub fn reader(window: WindowBrowser) -> Self {
        ChromiumPage {
            window,
            hand: Hand::Reader,
        }
    }

    pub fn of_user(window: WindowBrowser) -> Self {
        ChromiumPage { window, hand: Hand::User }
    }

    pub fn of_chat(window: WindowBrowser, rules: Arc<ChatBrowser>, may_drive: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        let may_drive = Box::new(may_drive);
        ChromiumPage {
            window,
            hand: Hand::Chat { may_drive, rules },
        }
    }

    /// The person opens `url`, and the page there is read.
    pub fn opened_by_the_person(window: WindowBrowser, url: &WebUrl) -> Result<PageCapture, BrowserError> {
        let page = ChromiumPage::of_user(window);
        page.navigate(url)?;
        page.capture()
    }

    fn session(&self) -> Result<Arc<Session>, BrowserError> {
        self.window.renderers.session_in(&self.window.owner, &self.window.lease)
    }

    fn cue(&self, activity: Activity, url: &str) {
        let host = WebUrl::parse(url).map(|u| u.site().as_str().to_string()).unwrap_or_default();
        (self.window.notify)(Cue {
            activity,
            title: window_title(PRODUCT, activity, &host),
            host,
        });
    }

    fn rules(&self) -> Option<&ChatBrowser> {
        match &self.hand {
            Hand::Reader | Hand::User => None,
            Hand::Chat { rules, .. } => Some(rules),
        }
    }

    /// What is decided about the page that is open now; an error only when the browser is gone.
    fn judged(&self, s: &Session, moment: Moment) -> Result<PageAnswer, BrowserError> {
        let at = answer(ANSWER_WAIT, || s.page.address_within(ANSWER_WAIT));
        if at == Err(BrowserError::Closed) {
            return Err(BrowserError::Closed);
        }
        let why = at.as_ref().err().map(ToString::to_string).unwrap_or_default();
        Ok(judge_page(self.rules(), moment, at.as_deref().map_err(|_| why.as_str())))
    }

    /// Runs one of our scripts in the page that is open, when that page may be looked at. A page that goes to another address in between is
    /// judged again: the script did nothing there.
    fn look(&self, script: impl Fn(&Nonce, Yes) -> String) -> Result<Map<String, Value>, BrowserError> {
        let s = self.session()?;
        let end = Instant::now() + ANSWER_WAIT;
        loop {
            let yes = match self.judged(&s, Moment::Look)? {
                PageAnswer::Stays(yes) => yes,
                PageAnswer::Ask(url) => return Err(BrowserError::AskFirst(url)),
                PageAnswer::NotRead(why) | PageAnswer::Leave(why) => return Err(BrowserError::Failed(why)),
            };
            let origin = WebUrl::parse(yes.at()).ok().map(|u| u.origin());
            let nonce = Nonce::new();
            let mut gate = ReplyGate::new(nonce.clone(), origin);
            let v = s.page.evaluate(&script(&nonce, yes)).map_err(failed)?;
            let raw = v.as_str().ok_or_else(|| BrowserError::Failed("the page did not answer".into()))?;
            return match gate.accept(raw) {
                Err(ReplyError::Script(s)) if s == "moved" && Instant::now() < end => {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                answer => answer.map_err(|e| match e {
                    ReplyError::Script(s) if s == "moved" => BrowserError::PageChanged("it went to another address".into()),
                    ReplyError::Script(s) if s == "gone" => BrowserError::PageChanged("the element is gone".into()),
                    ReplyError::Script(s) if s == "changed" => BrowserError::PageChanged("the element is a different one now".into()),
                    ReplyError::Script(s) if s == "password" => BrowserError::Failed("refused: that is a password field".into()),
                    other => other.into(),
                }),
            };
        }
    }

    fn driving(&self) -> Result<(), BrowserError> {
        let may = match &self.hand {
            Hand::Reader => false,
            Hand::User => true,
            Hand::Chat { may_drive, .. } => may_drive(),
        };
        match may {
            true => Ok(()),
            false => Err(BrowserError::Failed("another chat is driving the browser now".into())),
        }
    }

    /// A challenge page (consent, CAPTCHA) waits for the user in the browser window, which is already on screen; once
    /// it is gone the work continues. The user took part, so the window is not closed when the work ends.
    fn hand_off_challenges(&self, s: &Session) -> Result<(), BrowserError> {
        if answer(ANSWER_WAIT, || s.page.challenge())?.is_none() {
            return Ok(());
        }
        s.handed_off.store(true, Ordering::SeqCst);
        let url = answer(ANSWER_WAIT, || s.page.info())?.url;
        self.cue(Activity::WaitingForYou, &url);
        let end = Instant::now() + CHALLENGE_WAIT;
        loop {
            std::thread::sleep(Duration::from_secs(1));
            if s.gone().is_some() {
                return Err(BrowserError::Closed);
            }
            match answer(ANSWER_WAIT, || s.page.challenge())? {
                None => break,
                Some(_) if Instant::now() > end => {
                    return Err(BrowserError::Failed(
                        "the page still needs you (a check or consent); open the page yourself or try again".into(),
                    ))
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    /// After an action or navigation: wait for the load it started, hand off challenges, enforce the chat's site rules.
    fn settle(&self, s: &Session, activity: Activity, step: &Taken) -> Result<(), BrowserError> {
        std::thread::sleep(SETTLE);
        let end = Instant::now() + ACT_LOAD_TIMEOUT;
        // A page that loads for longer is read as it is. One that doesn't answer is not loaded; whether it answers at all is asked next.
        while Instant::now() < end {
            match s.page.load_finished() {
                Ok(true) if s.page.loading(step.since) != Loading::GoesOn => break,
                Err(DriverError::Closed) => return Err(BrowserError::Closed),
                Ok(_) | Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
        // What is judged next has to be the page that stays. What a person loads goes on.
        let chat_drives = self.rules().is_some_and(ChatBrowser::may_act);
        let ended = match chat_drives && s.page.loading(step.since) != Loading::Ended {
            true => s.page.stop_loading().map_err(failed),
            false => Ok(()),
        };
        if ended == Err(BrowserError::Closed) {
            return Err(BrowserError::Closed);
        }
        let ready = self.hand_off_challenges(s);
        if ready == Err(BrowserError::Closed) {
            return ready;
        }
        let judged = match &ended {
            Ok(()) => self.judged(s, Moment::After)?,
            Err(why) => {
                log::warn!("The page goes on to load something, and that can't be ended: {why}");
                judge_page(self.rules(), Moment::After, Err(&format!("it goes on to load another page: {why}")))
            }
        };
        let at = match judged {
            PageAnswer::Stays(yes) => yes,
            PageAnswer::Leave(why) => {
                let left = self.leave(s, why)?;
                return Err(BrowserError::Failed(match step.ran {
                    true => format!("the step ran, but the page it led to is not open: {left}"),
                    false => left,
                }));
            }
            PageAnswer::NotRead(why) => return ready.and(Err(BrowserError::Failed(why))),
            PageAnswer::Ask(url) => return Err(BrowserError::AskFirst(url)),
        };
        ready?;
        s.remember_url();
        self.cue(activity, at.at());
        Ok(())
    }

    /// Leaves a page that this chat may not be on, or that doesn't say where it is, for `why`: to the earlier page, else to an empty one,
    /// else the browser ends. Each time the page that is open then is judged as after any step. Returns what to tell.
    fn leave(&self, s: &Session, why: String) -> Result<String, BrowserError> {
        let stays = || Ok::<_, BrowserError>(matches!(self.judged(s, Moment::After)?, PageAnswer::Stays(_)));
        let back = s.page.back(LEAVE_WAIT);
        if stays()? {
            return Ok(why);
        }
        let empty = s.page.navigate("about:blank", LEAVE_WAIT);
        if stays()? {
            return Ok(format!("{why}; an empty page is open now"));
        }
        log::warn!("A page that the chat may not visit did not go (back: {back:?}, empty page: {empty:?}), so its browser ends");
        // Another browser of this window, started meanwhile, is not touched.
        if self
            .window
            .renderers
            .current(&self.window.owner)
            .is_some_and(|now| std::ptr::eq(Arc::as_ptr(&now), s))
        {
            self.window.renderers.kill(&self.window.owner);
        }
        Ok(format!("{why}; its browser was closed, because the page did not go"))
    }

    /// Takes a step and looks at the page it led to. A step that failed and left the page where it was leads nowhere.
    fn step(&self, s: &Session, take: impl FnOnce() -> Result<(), BrowserError>) -> Result<(), BrowserError> {
        let at = || s.page.address_within(ANSWER_WAIT).ok();
        let mut step = Taken {
            since: s.page.mark(),
            from: at(),
            ran: false,
        };
        let taken = take();
        if taken == Err(BrowserError::Closed) {
            return taken;
        }
        step.ran = taken.is_ok();
        if taken.is_err() {
            std::thread::sleep(SETTLE);
            if step.from.is_some() && at() == step.from && s.page.loading(step.since) == Loading::Ended {
                return taken;
            }
        }
        self.settle(s, Activity::Reading, &step)?;
        taken
    }

    fn act(&self, script: impl Fn(&Nonce, Yes) -> String) -> Result<(), BrowserError> {
        self.driving()?;
        let s = self.session()?;
        self.step(&s, || self.look(script).map(|_| ()))
    }
}

impl PageReader for ChromiumPage {
    fn capture(&self) -> Result<PageCapture, BrowserError> {
        let m = self.look(scripts::capture)?;
        let url = m.get("url").and_then(Value::as_str).unwrap_or("").to_string();
        self.cue(Activity::Reading, &url);
        Ok(capture_from(&m))
    }

    fn snapshot(&self) -> Result<DomSnapshot, BrowserError> {
        self.look(scripts::snapshot).map(|m| snapshot_from(&m))
    }
}

impl ResultsReader for ChromiumPage {
    fn results_page(&self, region: &[&str]) -> Result<ResultsPage, BrowserError> {
        self.look(|n, page| scripts::result_links(n, page, region))
            .map(|m| debrief_ai::browser::results_page_from(&m))
    }
}

impl PageDriver for ChromiumPage {
    fn navigate(&self, url: &WebUrl) -> Result<(), BrowserError> {
        self.driving()?;
        let s = self.session()?;
        self.cue(Activity::Searching, url.as_str());
        self.step(&s, || match s.page.navigate(url.as_str(), LOAD_TIMEOUT) {
            Ok(()) | Err(DriverError::Timeout(_)) => Ok(()),
            Err(e) => Err(failed(e)),
        })
    }

    fn click(&self, element: &Element) -> Result<(), BrowserError> {
        self.act(|n, page| scripts::click(n, page, element))
    }

    fn type_text(&self, element: &Element, text: &str, submit: bool) -> Result<(), BrowserError> {
        self.act(|n, page| scripts::type_text(n, page, element, text, submit))
    }

    fn scroll(&self, direction: ScrollDirection) -> Result<(), BrowserError> {
        self.act(|n, page| scripts::scroll(n, page, direction))
    }

    fn back(&self) -> Result<(), BrowserError> {
        self.driving()?;
        let s = self.session()?;
        self.step(&s, || s.page.back(ACT_LOAD_TIMEOUT).map(|_| ()).map_err(failed))
    }
}

#[cfg(test)]
mod tests {
    // Used by the Unix-only fake-browser tests below.
    #[cfg(unix)]
    use super::super::lifecycle::{GoneReason, Lifecycle, Phase};
    use super::super::sessions::Sources;
    #[cfg(unix)]
    use super::super::sessions::{Finish, TookPart, QUIT_GRACE};
    use super::*;
    use std::sync::Mutex;

    /// Without a local folder for browser profiles no throwaway profile is made (never one in the shared temp folder).
    #[test]
    fn without_a_folder_for_profiles_no_throwaway_browser_starts() {
        let r = Renderers::default();
        let e = r.throwaway().expect_err("no base, no throwaway profile").to_string();
        assert!(e.contains("user profile folder could not be found"), "{e}");
        r.set_throwaway_base(Some("/some/profiles".into()));
        assert!(matches!(r.throwaway(), Ok(chromium_driver::launch::Profile::Throwaway(p)) if p == std::path::Path::new("/some/profiles")));
    }

    #[test]
    fn no_browser_gives_a_message_that_says_what_to_do() {
        let r = Renderers::default();
        r.set_sources(Sources {
            configured: Some("/nonexistent/chrome".into()),
            installed: None,
        });
        if chromium_driver::find_for_tests().is_none() {
            let e = r.session_in("main", &Lease::default()).err().unwrap();
            assert!(e.to_string().contains("Settings"));
        }
        assert!(!r.kill("main"));
    }

    #[test]
    fn configured_path_wins_over_installed() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        std::fs::write(&a, "").unwrap();
        std::fs::write(&b, "").unwrap();
        let s = Sources {
            configured: Some(a.clone()),
            installed: Some(b.clone()),
        };
        assert_eq!(s.resolve().unwrap().path, a);
        let s = Sources {
            configured: Some(d.path().join("missing")),
            installed: Some(b.clone()),
        };
        assert_eq!(s.resolve().unwrap().path, b);
    }

    // ---- a fake browser (never a real one): the whole open/close life cycle ----

    /// Not a test: the fake browser process re-runs this binary on this function.
    #[test]
    fn fake_browser_process() {
        chromium_driver::fake::serve_if_requested();
    }

    #[cfg(unix)]
    mod fake {
        use super::*;
        use chromium_driver::fake::{FakeBrowser, Mode, UserAction};

        struct Rig {
            _dir: tempfile::TempDir,
            fake: FakeBrowser,
            renderers: Arc<Renderers>,
            page: ChromiumPage,
        }

        fn window(renderers: &Arc<Renderers>, lease: Lease) -> WindowBrowser {
            WindowBrowser {
                renderers: renderers.clone(),
                owner: "main".into(),
                notify: Arc::new(|_| {}),
                lease,
            }
        }

        /// The page of a chat that drives.
        fn chat(r: &Rig, rules: &Arc<ChatBrowser>) -> ChromiumPage {
            ChromiumPage::of_chat(window(&r.renderers, Lease::default()), rules.clone(), || true)
        }

        fn rig(mode: Mode, tabs: usize) -> Rig {
            rig_with(Arc::new(Renderers::default()), mode, tabs)
        }

        fn rig_with(renderers: Arc<Renderers>, mode: Mode, tabs: usize) -> Rig {
            let dir = tempfile::tempdir().unwrap();
            let fake = FakeBrowser::install(dir.path(), "browser::renderer::tests::fake_browser_process", mode, tabs).unwrap();
            // Throwaway profiles go below the test's own folder, as they go below Debrief's local folder in the app.
            renderers.set_throwaway_base(Some(dir.path().join("browser-profiles")));
            renderers.set_sources(Sources {
                configured: Some(fake.exe.clone()),
                installed: None,
            });
            let page = ChromiumPage::of_user(window(&renderers, Lease::default()));
            Rig {
                _dir: dir,
                fake,
                renderers,
                page,
            }
        }

        fn research_step(r: &Rig) -> (std::path::PathBuf, u32) {
            r.page
                .navigate(&WebUrl::parse("https://docs.example.org/results").unwrap())
                .expect("navigates");
            let s = r
                .renderers
                .current("main")
                .unwrap_or_else(|| panic!("running: {:?}", r.renderers.lifecycle("main")));
            let dir = crate::sync::lock(&s.chromium).profile_dir().to_path_buf();
            (dir, s.pid().unwrap())
        }

        #[test]
        fn service_health_follows_the_browser_life_cycle() {
            use crate::health::{hub::Health, model::RepairAction, model::ServiceState};
            let app = crate::test_support::test_app(None);
            let r = rig(Mode::Obey, 1);
            crate::browser::watch_health(app.handle(), &r.renderers);
            let health = app.state::<Arc<Health>>().clone();
            let browser = || health.snapshot().services.into_iter().find(|s| s.service == "browser").unwrap();
            assert_eq!(browser().state, ServiceState::Ok, "nothing started: fine");
            research_step(&r);
            assert_eq!(browser().state, ServiceState::Ok, "ready");
            // A start that fails (the chosen browser is not one): down, fixed in Settings ▸ Web browser.
            r.renderers.kill("main");
            let not_a_browser = r._dir.path().join("not-a-browser.txt");
            std::fs::write(&not_a_browser, "text").unwrap();
            r.renderers.set_sources(Sources {
                configured: Some(not_a_browser),
                installed: None,
            });
            assert!(r.renderers.session_in("main", &Lease::default()).is_err());
            let b = browser();
            assert_eq!((b.state, b.repair), (ServiceState::Down, Some(RepairAction::OpenSettings)));
            assert_eq!(b.cause.and_then(|c| c.settings).as_deref(), Some(crate::browser::SECTION));
            // The user fixes it there; the next start works and the outage is over.
            r.renderers.set_sources(Sources {
                configured: Some(r.fake.exe.clone()),
                installed: None,
            });
            research_step(&r);
            assert_eq!(browser().state, ServiceState::Ok);
            r.renderers.kill_all();
        }

        /// A browser that ended by itself is cleaned up by the watcher thread: its profile goes shortly after the process.
        fn removed(dir: &std::path::Path) -> bool {
            paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || !dir.exists())
        }

        fn gone(pid: u32) -> bool {
            paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || {
                // A look that could not be made (Unknown) is not "gone": a blind probe must fail the check, not pass it.
                paddock_proc::presence(pid) == paddock_proc::Presence::Gone
            })
        }

        #[test]
        fn the_browser_opens_on_screen_with_no_offscreen_or_headless_arguments() {
            let r = rig(Mode::Obey, 1);
            research_step(&r);
            let args = r.fake.args();
            assert!(args.iter().any(|a| a.starts_with("--user-data-dir=")), "{args:?}");
            assert!(
                !args
                    .iter()
                    .any(|a| a.contains("window-position") || a.contains("headless") || a.contains("-32000")),
                "{args:?}"
            );
            r.renderers.kill_all();
        }

        #[test]
        fn the_browser_opens_where_the_owner_window_s_display_says() {
            let r = rig(Mode::Obey, 1);
            let asked = Arc::new(Mutex::new(Vec::new()));
            let a2 = asked.clone();
            r.renderers.set_placer(Arc::new(move |owner: &str| {
                a2.lock().unwrap().push(owner.to_string());
                Some(chromium_driver::WindowBounds {
                    x: -1650,
                    y: 100,
                    width: 1100,
                    height: 800,
                })
            }));
            research_step(&r);
            assert_eq!(*asked.lock().unwrap(), ["main"], "placed for the window that started it");
            let args = r.fake.args();
            assert!(args.contains(&"--window-position=-1650,100".to_string()), "{args:?}");
            assert!(args.contains(&"--window-size=1100,800".to_string()), "{args:?}");
            assert!(!args.iter().any(|a| a.contains("headless") || a.contains("-32000")), "{args:?}");
            r.renderers.kill_all();
        }

        #[test]
        fn finished_research_closes_the_browser_and_removes_its_profile() {
            let r = rig(Mode::Obey, 1);
            let (dir, pid) = research_step(&r);
            assert!(dir.exists());
            assert_eq!(r.renderers.finish("main"), Finish::Closed);
            assert!(gone(pid), "the browser process ended");
            assert!(!dir.exists(), "the throwaway profile is gone");
            assert!(r.renderers.current("main").is_none());
            assert_eq!(r.renderers.finish("main"), Finish::NotRunning);
        }

        /// Regression (1.1.0): a research nobody touched left its browser open. A real browser opens with its start
        /// page, and the driver opened a second page beside it, so "more than one page" always said the user took part.
        #[test]
        fn a_research_nobody_touched_closes_its_browser_when_it_ends() {
            use crate::health::{hub::Health, model::ServiceState};
            let app = crate::test_support::test_app(None);
            let r = rig(Mode::Obey, 1);
            crate::browser::watch_health(app.handle(), &r.renderers);
            let health = app.state::<Arc<Health>>().clone();
            let seen = records(&r);
            // One research: its reader and driver share a run's lease, as `research::run_research` does.
            let lease = Lease::run();
            let (reader, driver) = (page_with(&r, lease.clone()), page_with(&r, lease));
            driver
                .navigate(&WebUrl::parse("https://docs.example.org/results").unwrap())
                .unwrap();
            driver
                .navigate(&WebUrl::parse("https://docs.example.org/result-1").unwrap())
                .unwrap();
            drop(reader);
            let s = r.renderers.current("main").unwrap();
            let dir = crate::sync::lock(&s.chromium).profile_dir().to_path_buf();
            let pid = s.pid().unwrap();
            let pages = crate::sync::lock(&s.chromium).page_count().unwrap();
            assert_eq!(pages, 1, "Debrief drives the start page, not a second one");
            drop(s);
            assert_eq!(r.renderers.finish("main"), Finish::Closed);
            assert!(
                r.fake.calls().iter().any(|c| c == "Browser.close"),
                "closed the way a user would first"
            );
            assert!(gone(pid), "the browser process ended");
            assert!(!dir.exists(), "the throwaway profile is gone");
            let phases: Vec<Phase> = seen.lock().unwrap().iter().map(|l| l.phase).collect();
            assert_eq!(
                phases,
                [
                    Phase::Launching,
                    Phase::Ready,
                    Phase::Closing,
                    Phase::Gone { reason: GoneReason::Ended }
                ],
                "the window hears it closing and gone (ended)"
            );
            assert!(!seen.lock().unwrap().iter().any(|l| l.kept), "never marked kept");
            let browser = health.snapshot().services.into_iter().find(|s| s.service == "browser").unwrap();
            assert_eq!(browser.state, ServiceState::Ok, "ended by Debrief is not an outage");
        }

        #[test]
        fn a_browser_that_ignores_close_is_killed_after_the_timeout() {
            let r = rig(Mode::IgnoreClose, 1);
            let (dir, pid) = research_step(&r);
            let start = Instant::now();
            assert_eq!(r.renderers.finish("main"), Finish::Closed);
            assert!(start.elapsed() < Duration::from_secs(10), "bounded");
            assert!(gone(pid), "killed");
            assert!(!dir.exists());
        }

        #[test]
        fn removing_the_downloaded_browser_ends_the_running_one() {
            let app = crate::test_support::test_app(None);
            let r = rig_with(crate::browser::renderers(app.handle()).unwrap(), Mode::Obey, 1);
            let (_, pid) = research_step(&r);
            let data = crate::app_dirs::resolve(app.handle(), crate::app_dirs::AppDir::Data).unwrap();
            let folder = data.join("chromium");
            std::fs::create_dir_all(&folder).unwrap();
            let win = crate::test_support::main_window(&app);
            crate::test_support::block(crate::browser::runtime::browser_runtime_remove(app.handle().clone(), win)).unwrap();
            assert!(r.renderers.current("main").is_none(), "it still runs from a folder that is gone");
            assert!(gone(pid));
            assert!(!folder.try_exists().unwrap());
        }

        #[test]
        fn a_page_that_needed_the_user_keeps_the_browser_open_until_they_close_it() {
            let r = rig(Mode::Obey, 1);
            let (dir, pid) = research_step(&r);
            r.renderers.current("main").unwrap().handed_off.store(true, Ordering::SeqCst);
            assert_eq!(r.renderers.finish("main"), Finish::KeptOpen(TookPart::PageNeededThem));
            assert!(paddock_proc::ProcessId::of(pid).is_some_and(|id| id.confirmed_running()) && dir.exists());
            assert!(r.renderers.close("main"), "the user's Close");
            assert!(gone(pid));
            assert!(!dir.exists());
            assert!(!r.renderers.close("main"), "closing twice is harmless");
        }

        #[test]
        fn the_user_navigating_the_page_keeps_the_browser_open() {
            let r = rig(Mode::Obey, 1);
            let (dir, _) = research_step(&r);
            std::fs::write(&r.fake.url_file, "https://example.org/the-user-went-here").unwrap();
            assert_eq!(r.renderers.finish("main"), Finish::KeptOpen(TookPart::Navigated));
            assert!(dir.exists());
            r.renderers.kill_all();
        }

        #[test]
        fn a_page_the_user_opened_keeps_the_browser_open() {
            let r = rig(Mode::Obey, 2);
            research_step(&r);
            assert_eq!(r.renderers.finish("main"), Finish::KeptOpen(TookPart::OpenedPages(2)));
            r.renderers.kill_all();
        }

        #[test]
        fn the_decision_is_logged_with_its_reason_and_no_address() {
            let cases = [
                (Finish::Closed, "closed (nobody used it)"),
                (Finish::NotRunning, "no browser was running"),
                (
                    Finish::KeptOpen(TookPart::PageNeededThem),
                    "left open because a page needed the user",
                ),
                (
                    Finish::KeptOpen(TookPart::Navigated),
                    "left open because the user navigated the page",
                ),
                (
                    Finish::KeptOpen(TookPart::OpenedPages(3)),
                    "left open because the user opened another page (3 pages)",
                ),
            ];
            for (f, says) in cases {
                let line = f.describe("main");
                assert!(line.starts_with("Research in main ended: ") && line.contains(says), "{line}");
                assert_eq!(f.kept(), matches!(f, Finish::KeptOpen(_)));
            }
        }

        #[test]
        fn the_next_research_in_a_kept_browser_starts_afresh_and_closes_it_when_nobody_used_it() {
            let r = rig(Mode::Obey, 1);
            let seen = records(&r);
            let (dir, pid) = research_step(&r);
            r.renderers.current("main").unwrap().handed_off.store(true, Ordering::SeqCst);
            assert_eq!(r.renderers.finish("main"), Finish::KeptOpen(TookPart::PageNeededThem));
            assert!(seen.lock().unwrap().last().unwrap().kept);
            // A new research takes the kept browser: the earlier part no longer counts, and the offer to close goes.
            let run = page_with(&r, Lease::run());
            run.navigate(&WebUrl::parse("https://docs.example.org/again").unwrap()).unwrap();
            assert_eq!(r.renderers.current("main").unwrap().pid(), Some(pid), "the same browser");
            let last = *seen.lock().unwrap().last().unwrap();
            assert_eq!((last.phase, last.kept), (Phase::Ready, false), "the window stops offering Close");
            assert_eq!(r.renderers.finish("main"), Finish::Closed);
            assert!(gone(pid) && !dir.exists());
        }

        fn data_dir_arg(r: &Rig) -> String {
            r.fake
                .args()
                .into_iter()
                .find_map(|a| a.strip_prefix("--user-data-dir=").map(str::to_string))
                .unwrap_or_default()
        }

        #[test]
        fn a_kept_research_profile_is_used_by_one_research_after_another() {
            let r = rig(Mode::Obey, 1);
            let kept = r._dir.path().join("research-profile");
            r.renderers
                .set_kept_profile(Some(kept.clone()), true, crate::browser::profile::DEFAULT_MAX_BYTES);
            let (dir, pid) = research_step(&r);
            assert_eq!(dir, kept);
            assert_eq!(data_dir_arg(&r), kept.display().to_string());
            assert!(
                r.fake.args().iter().any(|a| a.starts_with("--disk-cache-size=")),
                "its cache is capped"
            );
            let s = r.renderers.current("main").unwrap();
            assert!(s.kept_profile() && s.profile_note().is_none());
            drop(s);
            assert!(r.renderers.kept_profile_status().in_use);
            // A consent the user gave is in the profile.
            std::fs::write(kept.join("Cookies"), "consent").unwrap();
            assert_eq!(r.renderers.finish("main"), Finish::Closed);
            assert!(gone(pid));
            assert!(kept.join("Cookies").is_file(), "the kept profile stays after the browser closed");
            assert!(!r.renderers.kept_profile_status().in_use, "and is free again");
            let (dir2, pid2) = research_step(&r);
            assert_ne!(pid, pid2, "a new browser");
            assert_eq!(dir2, kept, "with the same profile");
            r.renderers.kill_all();
            assert!(kept.join("Cookies").is_file());
        }

        #[test]
        fn settings_hear_every_change_of_the_kept_profile() {
            let r = rig(Mode::Obey, 1);
            let heard = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let h2 = heard.clone();
            r.renderers.listen_profile(Arc::new(move || {
                h2.fetch_add(1, Ordering::SeqCst);
            }));
            let count = || heard.load(Ordering::SeqCst);
            let kept = r._dir.path().join("research-profile");
            r.renderers
                .set_kept_profile(Some(kept), true, crate::browser::profile::DEFAULT_MAX_BYTES);
            assert_eq!(count(), 1, "the setting");
            research_step(&r);
            assert_eq!(count(), 2, "taken by a browser");
            assert_eq!(r.renderers.finish("main"), Finish::Closed);
            assert_eq!(count(), 3, "released when it closed");
            r.renderers.clear_kept_profile().unwrap();
            assert_eq!(count(), 4, "cleared");
        }

        #[test]
        fn without_the_setting_every_browser_gets_a_throwaway_profile() {
            let r = rig(Mode::Obey, 1);
            let (dir, _) = research_step(&r);
            assert!(!r.renderers.current("main").unwrap().kept_profile());
            assert!(
                dir.file_name().unwrap().to_string_lossy().starts_with("chromium-driver-"),
                "{dir:?}"
            );
            assert_eq!(r.renderers.finish("main"), Finish::Closed);
            assert!(!dir.exists(), "removed");
            assert!(!r.renderers.kept_profile_status().keep);
        }

        #[test]
        fn the_kept_profile_cannot_be_cleared_while_a_browser_uses_it() {
            let r = rig(Mode::Obey, 1);
            let kept = r._dir.path().join("research-profile");
            r.renderers
                .set_kept_profile(Some(kept.clone()), true, crate::browser::profile::DEFAULT_MAX_BYTES);
            research_step(&r);
            let e = r.renderers.clear_kept_profile().unwrap_err();
            assert!(e.contains("in use") && e.contains("Close its window"), "{e}");
            assert!(kept.is_dir(), "nothing removed");
            assert_eq!(r.renderers.finish("main"), Finish::Closed);
            r.renderers.clear_kept_profile().unwrap();
            assert!(!kept.exists());
            assert_eq!(r.renderers.kept_profile_status().size_bytes, 0);
        }

        /// The kept profile is held on for a browser that may still run, whichever way it was ended; nobody clears it or starts on it.
        #[test]
        fn the_kept_profile_of_a_browser_that_may_still_run_stays_in_use() {
            use chromium_driver::fake::STAYS;
            type End = fn(&Rig);
            let starts_without_a_session = |r: &Rig| {
                STAYS.set(true);
                assert!(r.renderers.session_in("main", &Lease::default()).is_err());
            };
            let ends: [(&str, End); 4] = [
                ("closed", |r| {
                    research_step(r);
                    STAYS.set(true);
                    assert_eq!(r.renderers.finish("main"), Finish::Closed);
                }),
                ("killed", |r| {
                    research_step(r);
                    STAYS.set(true);
                    r.renderers.kill_all();
                }),
                ("did not start", |r| {
                    // The browser can't write its port file here, so it ends; it starts with the throwaway profile.
                    let kept = r._dir.path().join("research-profile");
                    std::fs::create_dir(kept.join("DevToolsActivePort")).unwrap();
                    STAYS.set(true);
                    let s = r.renderers.session_in("main", &Lease::default()).unwrap();
                    STAYS.set(false);
                    let note = s.profile_note().expect("the user is told");
                    assert!(
                        note.contains("did not start") && note.contains("Restart the computer") && !note.contains("Clear it"),
                        "{note}"
                    );
                    drop(s);
                    r.renderers.kill_all();
                }),
                ("showed no page", starts_without_a_session),
            ];
            for (how, end) in ends {
                let r = rig(Mode::Obey, 1);
                let kept = r._dir.path().join("research-profile");
                r.renderers
                    .set_kept_profile(Some(kept.clone()), true, crate::browser::profile::DEFAULT_MAX_BYTES);
                std::fs::create_dir_all(&kept).unwrap();
                std::fs::write(kept.join("Cookies"), "a sign-in").unwrap();
                let use_browser = |exe: &std::path::Path| {
                    r.renderers.set_sources(Sources {
                        configured: Some(exe.to_path_buf()),
                        installed: None,
                    });
                };
                if how == "showed no page" {
                    let dir = r._dir.path().join("no-page");
                    std::fs::create_dir(&dir).unwrap();
                    let fake = FakeBrowser::install(&dir, "browser::renderer::tests::fake_browser_process", Mode::NoPage, 1).unwrap();
                    use_browser(&fake.exe);
                }
                end(&r);
                STAYS.set(false);
                use_browser(&r.fake.exe);
                let e = r.renderers.clear_kept_profile().unwrap_err();
                assert!(e.contains("may still use") && e.contains("Restart the computer"), "{how}: {e}");
                assert!(kept.join("Cookies").is_file(), "{how}");
                // Settings shows the same text, and no window to close.
                let status = r.renderers.kept_profile_status();
                assert_eq!((status.in_use, status.problem), (false, Some(e)), "{how}");
                let (dir, _) = research_step(&r);
                assert_ne!(dir, kept, "{how}: the next browser gets a throwaway profile");
                r.renderers.kill_all();
            }
        }

        /// The browser watcher holds the session for a moment on every tick: the profile is free as soon as its browser
        /// closed, not when the last holder lets go of the session (run 7339 cleared it while a tick still held it).
        #[test]
        fn the_kept_profile_is_free_once_its_browser_closed_while_the_session_is_still_held() {
            let r = rig(Mode::Obey, 1);
            let kept = r._dir.path().join("research-profile");
            r.renderers
                .set_kept_profile(Some(kept.clone()), true, crate::browser::profile::DEFAULT_MAX_BYTES);
            research_step(&r);
            let held = r.renderers.current("main").unwrap();
            assert_eq!(r.renderers.finish("main"), Finish::Closed);
            assert!(!r.renderers.kept_profile_status().in_use, "free once the browser closed");
            r.renderers.clear_kept_profile().unwrap();
            assert!(!kept.exists());
            drop(held);
            assert!(!r.renderers.kept_profile_status().in_use);
        }

        #[test]
        fn a_damaged_kept_profile_falls_back_to_a_throwaway_one_and_says_so_once() {
            let r = rig(Mode::Obey, 1);
            let kept = r._dir.path().join("research-profile");
            std::fs::create_dir_all(kept.join("Default")).unwrap();
            std::fs::write(kept.join("Default/Preferences"), "{damaged").unwrap();
            r.renderers
                .set_kept_profile(Some(kept.clone()), true, crate::browser::profile::DEFAULT_MAX_BYTES);
            research_step(&r);
            let s = r.renderers.current("main").unwrap();
            assert!(!s.kept_profile(), "a throwaway one");
            let note = s.profile_note().expect("the user is told").to_string();
            assert!(
                note.contains("damaged") && note.contains("Clear it in Settings ▸ Web browser"),
                "{note}"
            );
            drop(s);
            assert_eq!(
                r.renderers.kept_profile_status().problem.as_deref(),
                Some(note.as_str()),
                "Settings shows it"
            );
            assert_eq!(r.renderers.finish("main"), Finish::Closed);
            research_step(&r);
            assert!(r.renderers.current("main").unwrap().profile_note().is_none(), "told once");
            assert_eq!(r.renderers.finish("main"), Finish::Closed);
            // The repair: Clear. The next research uses a fresh kept profile.
            r.renderers.clear_kept_profile().unwrap();
            assert!(r.renderers.kept_profile_status().problem.is_none());
            research_step(&r);
            assert!(r.renderers.current("main").unwrap().kept_profile());
            r.renderers.kill_all();
        }

        #[test]
        fn a_kept_profile_over_its_limit_or_that_will_not_start_falls_back_too() {
            let r = rig(Mode::Obey, 1);
            let kept = r._dir.path().join("research-profile");
            std::fs::create_dir_all(&kept).unwrap();
            std::fs::write(kept.join("big"), vec![0u8; 4096]).unwrap();
            r.renderers.set_kept_profile(Some(kept.clone()), true, 1000);
            research_step(&r);
            let note = r.renderers.current("main").unwrap().profile_note().map(str::to_string);
            assert!(note.as_deref().is_some_and(|n| n.contains("the limit is")), "{note:?}");
            r.renderers.kill_all();
            // A folder the browser cannot use (here: one that cannot be created) starts a throwaway browser instead.
            let blocked = r._dir.path().join("a-file");
            std::fs::write(&blocked, "x").unwrap();
            r.renderers.set_kept_profile(Some(blocked.join("research-profile")), true, 1 << 30);
            research_step(&r);
            let s = r.renderers.current("main").unwrap();
            assert!(!s.kept_profile());
            assert!(
                s.profile_note()
                    .is_some_and(|n| n.contains("did not start with the research profile")),
                "{:?}",
                s.profile_note()
            );
            drop(s);
            assert!(!r.renderers.kept_profile_status().in_use, "not held by the failed start");
            r.renderers.kill_all();
        }

        #[test]
        fn a_second_browser_while_the_kept_profile_is_in_use_gets_a_throwaway_one() {
            let r = rig(Mode::Obey, 1);
            let kept = r._dir.path().join("research-profile");
            r.renderers
                .set_kept_profile(Some(kept.clone()), true, crate::browser::profile::DEFAULT_MAX_BYTES);
            research_step(&r);
            let other = r.renderers.session_in("w-2", &Lease::default()).unwrap();
            assert!(!other.kept_profile() && other.profile_note().is_none(), "quietly a throwaway one");
            assert!(r.renderers.current("main").unwrap().kept_profile());
            drop(other);
            r.renderers.kill_all();
        }

        const SEEN: Duration = Duration::from_secs(5);

        fn page_with(r: &Rig, lease: Lease) -> ChromiumPage {
            ChromiumPage::of_user(window(&r.renderers, lease))
        }

        /// Waits until the listener heard `phase` (it hears a change right after waiters see it).
        fn heard(seen: &Mutex<Vec<Lifecycle>>, phase: Phase) -> Lifecycle {
            let end = Instant::now() + SEEN;
            loop {
                if let Some(l) = seen.lock().unwrap().last().copied().filter(|l| l.phase == phase) {
                    return l;
                }
                assert!(Instant::now() < end, "{phase:?} was not reported");
                std::thread::yield_now();
            }
        }

        /// The user does `action` to the browser; returns the phase it ends in (the watcher sees it without any use).
        fn user(r: &Rig, action: UserAction) -> Phase {
            r.fake.act(action).unwrap();
            r.renderers.wait_for("main", SEEN, |p| matches!(p, Phase::Gone { .. }))
        }

        fn records(r: &Rig) -> Arc<Mutex<Vec<Lifecycle>>> {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let s2 = seen.clone();
            r.renderers.listen(Arc::new(move |owner, l| {
                assert_eq!(owner, "main");
                s2.lock().unwrap().push(l);
            }));
            seen
        }

        const WINDOW_CLOSED: Phase = Phase::Gone {
            reason: GoneReason::WindowClosed,
        };

        #[test]
        fn research_works_again_after_the_user_closed_the_window() {
            let r = rig(Mode::Obey, 1);
            let seen = records(&r);
            let (dir, pid) = research_step(&r);
            assert_eq!(user(&r, UserAction::CloseWindow), WINDOW_CLOSED, "seen while idle");
            heard(&seen, WINDOW_CLOSED);
            assert!(gone(pid), "the browser left without a window is ended");
            assert!(removed(&dir), "its profile is removed");
            assert!(r.renderers.current("main").is_none());
            let (dir2, pid2) = research_step(&r);
            assert_ne!(pid, pid2, "a fresh browser");
            assert!(dir2.exists());
            let phases: Vec<Phase> = seen.lock().unwrap().iter().map(|l| l.phase).collect();
            assert_eq!(
                phases,
                [Phase::Launching, Phase::Ready, WINDOW_CLOSED, Phase::Launching, Phase::Ready],
                "every step is reported"
            );
            r.renderers.kill_all();
            assert!(gone(pid2));
        }

        #[test]
        fn a_kept_open_browser_the_user_closed_is_forgotten_and_research_starts_afresh() {
            let r = rig(Mode::Obey, 1);
            let seen = records(&r);
            let (dir, pid) = research_step(&r);
            r.renderers.current("main").unwrap().handed_off.store(true, Ordering::SeqCst);
            assert_eq!(r.renderers.finish("main"), Finish::KeptOpen(TookPart::PageNeededThem));
            assert!(r.renderers.lifecycle("main").kept);
            assert!(seen.lock().unwrap().last().unwrap().kept, "the window hears it was kept");
            assert_eq!(user(&r, UserAction::CloseWindow), WINDOW_CLOSED);
            let now = r.renderers.lifecycle("main");
            assert!(!now.kept, "the kept mark is gone with the browser");
            assert_eq!(heard(&seen, WINDOW_CLOSED), now, "and the window hears that too");
            assert!(gone(pid) && removed(&dir));
            assert!(!r.renderers.close("main"), "Close has nothing left to close");
            let (_, pid2) = research_step(&r);
            assert_ne!(pid, pid2);
            r.renderers.kill_all();
        }

        #[test]
        fn quitting_the_browser_or_losing_its_connection_ends_it_and_the_next_use_starts_a_new_one() {
            for action in [UserAction::Quit, UserAction::DropConnection] {
                let r = rig(Mode::Obey, 1);
                let (dir, pid) = research_step(&r);
                let phase = user(&r, action);
                assert!(
                    matches!(
                        phase,
                        Phase::Gone {
                            reason: GoneReason::Exited | GoneReason::Disconnected
                        }
                    ),
                    "{action:?}: {phase:?}"
                );
                assert!(gone(pid), "{action:?}: no process is left");
                assert!(removed(&dir), "{action:?}: no profile is left");
                let (_, pid2) = research_step(&r);
                assert_ne!(pid, pid2, "{action:?}");
                r.renderers.kill_all();
            }
        }

        #[test]
        fn a_closed_window_is_noticed_on_use_even_before_the_watcher() {
            let r = rig(Mode::Obey, 1);
            let (_, pid) = research_step(&r);
            let s = r.renderers.current("main").unwrap();
            r.fake.act(UserAction::CloseWindow).unwrap();
            // The page answers no more; the use that finds out moves the browser to gone and starts a new one.
            while s.gone().is_none() {
                if let Err(e) = s.page.evaluate("1") {
                    assert!(matches!(e, DriverError::Closed), "{e:?}");
                }
            }
            let (_, pid2) = research_step(&r);
            assert_ne!(pid, pid2);
            r.renderers.kill_all();
        }

        #[test]
        fn a_research_that_loses_its_browser_mid_way_fails_at_once_and_does_not_open_another() {
            let r = rig(Mode::Obey, 1);
            let lease = Lease::run();
            let (reader, driver) = (page_with(&r, lease.clone()), page_with(&r, lease));
            driver
                .navigate(&WebUrl::parse("https://docs.example.org/results").unwrap())
                .unwrap();
            let pid = r.renderers.current("main").unwrap().pid().unwrap();
            // The next page never finishes loading, and the user closes the window meanwhile.
            r.fake.act(UserAction::StallLoads).unwrap();
            let started = Instant::now();
            let load = std::thread::spawn(move || driver.navigate(&WebUrl::parse("https://docs.example.org/next").unwrap()));
            r.fake.act(UserAction::CloseWindow).unwrap();
            assert_eq!(load.join().unwrap(), Err(BrowserError::Closed), "the step fails");
            assert!(started.elapsed() < LOAD_TIMEOUT / 3, "without waiting for the load timeout");
            assert_eq!(reader.capture().err(), Some(BrowserError::Closed), "the rest of the run too");
            assert_eq!(
                r.renderers.wait_for("main", SEEN, |p| matches!(p, Phase::Gone { .. })),
                WINDOW_CLOSED
            );
            assert!(gone(pid));
            assert!(r.renderers.current("main").is_none(), "no other browser was opened for it");
            // Retry is a new run: it gets a new browser.
            let retry = page_with(&r, Lease::run());
            retry.navigate(&WebUrl::parse("https://docs.example.org/results").unwrap()).unwrap();
            assert_ne!(r.renderers.current("main").unwrap().pid(), Some(pid));
            r.renderers.kill_all();
        }

        /// What a page shows and where it is decides about the next step, so without an answer there is none.
        #[test]
        fn a_page_that_does_not_say_where_it_is_or_what_it_shows_ends_the_step_with_the_reason() {
            type Ask = fn(&Session) -> bool;
            let asks: [(UserAction, Ask); 2] = [
                (UserAction::RefuseAddress, |s| s.page.info().is_err()),
                (UserAction::RefuseText, |s| s.page.text_excerpt().is_err()),
            ];
            for (refusal, refuses) in asks {
                let r = rig(Mode::Obey, 1);
                research_step(&r);
                let s = r.renderers.current("main").unwrap();
                assert_eq!(r.page.settle(&s, Activity::Reading, &Taken::default()), Ok(()));
                r.fake.act(refusal).unwrap();
                assert!(paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || refuses(&s)));
                let end = r.page.settle(&s, Activity::Reading, &Taken::default());
                assert!(
                    matches!(&end, Err(BrowserError::Failed(why)) if why.contains("not now")),
                    "{refusal:?}: {end:?}"
                );
                r.renderers.kill_all();
            }
        }

        fn element() -> Element {
            Element {
                r: 1,
                kind: debrief_ai::browser::ElementKind::Link,
                name: "Result 1".into(),
                href: None,
                in_form: false,
                in_view: true,
                tag: "a".into(),
            }
        }

        /// The page that a link leads to decides, not the page it is on.
        #[test]
        fn a_click_is_judged_by_the_page_it_leads_to() {
            use chromium_driver::fake::Click;
            let (here, result) = ("https://docs.example.org/results", "https://docs.example.org/result");
            let blocked = |end: &Result<(), BrowserError>, ran: bool| matches!(end, Err(BrowserError::Failed(why)) if why.contains("may not visit") && why.starts_with("the step ran") == ran);
            for (leads_to, expected, click, stays) in [
                (result, true, Click::Answered, true),
                (here, false, Click::Answered, true),
                (result, false, Click::Answered, false),
                (result, false, Click::NotAnswered, false),
                (result, false, Click::Later, false),
                ("https://shop.example.com/", false, Click::Later, false),
            ] {
                let r = rig(Mode::Obey, 1);
                research_step(&r);
                let rules = rules_without_a_site();
                if expected {
                    rules.expect_load(&WebUrl::parse(leads_to).unwrap());
                }
                r.fake.click_leads_to(leads_to, click).unwrap();
                let end = chat(&r, &rules).click(&element());
                let at = r.renderers.current("main").unwrap().page.info().unwrap().url;
                if stays {
                    assert_eq!((end, at.as_str()), (Ok(()), leads_to));
                } else {
                    assert!(blocked(&end, click != Click::NotAnswered), "{click:?}: {end:?}");
                    assert_eq!(at, "about:blank", "{click:?}");
                }
                r.renderers.kill_all();
            }
        }

        /// A page that came without a step of the chat is not looked at before the person was asked, and it stays open.
        #[test]
        fn a_chat_asks_before_it_looks_at_a_page_it_did_not_open() {
            let r = rig(Mode::Obey, 1);
            research_step(&r);
            let rules = rules_without_a_site();
            let page = chat(&r, &rules);
            let acts = || r.fake.calls().iter().filter(|c| *c == "act").count();
            page.snapshot().expect("the page that was open when agent mode began");
            page.scroll(ScrollDirection::Down).expect("it stays there");
            assert_eq!(acts(), 1);
            for (elsewhere, asks) in [("https://shop.example.com/", true), ("http://127.0.0.1:9/", false)] {
                std::fs::write(&r.fake.url_file, elsewhere).unwrap();
                for end in [
                    page.snapshot().map(drop),
                    page.capture().map(drop),
                    page.scroll(ScrollDirection::Down),
                ] {
                    match end {
                        Err(BrowserError::AskFirst(url)) => assert!(asks && url.as_str() == elsewhere, "{url}"),
                        Err(BrowserError::Failed(why)) => assert!(!asks && why.contains("may not read the page that is open"), "{why}"),
                        other => panic!("{elsewhere}: {other:?}"),
                    }
                }
                assert_eq!(acts(), 1, "nothing was done on {elsewhere}");
                assert_eq!(r.renderers.current("main").unwrap().page.info().unwrap().url, elsewhere);
            }
            // The person reads what is open.
            r.page.snapshot().expect("their own page");
            std::fs::write(&r.fake.url_file, "https://shop.example.com/").unwrap();
            rules.let_stay(&WebUrl::parse("https://shop.example.com/").unwrap());
            page.scroll(ScrollDirection::Down).expect("the person said yes");
            r.renderers.kill_all();
        }

        /// What a person loads goes on, also when it takes longer than Debrief waits for it.
        #[test]
        fn a_load_of_the_person_goes_on() {
            use chromium_driver::fake::Click;
            let r = rig(Mode::Obey, 1);
            research_step(&r);
            let stops = || r.fake.calls().iter().filter(|c| *c == "Page.stopLoading").count();
            r.fake.click_leads_to("https://shop.example.com/", Click::Never).unwrap();
            r.page.click(&element()).expect("the person's own page");
            assert_eq!(stops(), 0);
            // The same load of a chat is ended.
            let end = chat(&r, &rules_without_a_site()).click(&element());
            assert!(stops() > 0, "{end:?}");
            r.renderers.kill_all();
        }

        /// "Open and let AI read it", while a browser is open already.
        #[test]
        fn a_suggested_link_opens_in_the_browser_that_runs() {
            let r = rig(Mode::Obey, 1);
            let (_, pid) = research_step(&r);
            let link = WebUrl::parse("https://docs.example.org/suggested").unwrap();
            let read = ChromiumPage::opened_by_the_person(window(&r.renderers, Lease::default()), &link).expect("it opens and is read");
            assert_eq!(read.url, link.as_str());
            assert_eq!(r.renderers.current("main").unwrap().pid(), Some(pid), "the same browser");
            r.renderers.kill_all();
        }

        /// A load that can't be ended leaves it open which page will be there.
        #[test]
        fn a_chat_leaves_a_page_whose_load_cannot_be_ended() {
            use chromium_driver::fake::Click;
            for (refused, stays) in [(false, true), (true, false)] {
                let r = rig(Mode::Obey, 1);
                research_step(&r);
                if refused {
                    r.fake.act(UserAction::RefuseStop).unwrap();
                    let s = r.renderers.current("main").unwrap();
                    assert!(paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || s
                        .page
                        .stop_loading()
                        .is_err()));
                }
                r.fake.click_leads_to("https://shop.example.com/", Click::Never).unwrap();
                let end = chat(&r, &rules_without_a_site()).click(&element());
                assert_eq!(end.is_ok(), stays, "{end:?}");
                assert!(stays || end.unwrap_err().to_string().contains("goes on to load another page"));
                r.renderers.kill_all();
            }
        }

        #[test]
        fn a_click_that_did_nothing_leaves_the_page_open() {
            let r = rig(Mode::Obey, 1);
            research_step(&r);
            let page = chat(&r, &rules_without_a_site());
            assert!(page.click(&element()).is_err(), "nothing was clicked");
            assert_eq!(
                r.renderers.current("main").unwrap().page.info().unwrap().url,
                "https://docs.example.org/results"
            );
            r.renderers.kill_all();
        }

        #[test]
        fn a_page_that_does_not_say_where_it_is_is_not_open_after_a_chat_s_step() {
            let r = rig(Mode::Obey, 1);
            research_step(&r);
            let s = r.renderers.current("main").unwrap();
            let rules = rules_without_a_site();
            let to = WebUrl::parse("https://docs.example.org/other").unwrap();
            rules.expect_load(&to);
            r.fake.act(UserAction::RefuseAddress).unwrap();
            assert!(paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || s
                .page
                .info()
                .is_err()));
            let end = chat(&r, &rules).navigate(&to);
            assert!(
                matches!(&end, Err(BrowserError::Failed(why)) if why.contains("did not say where it is") && why.contains("its browser was closed")),
                "{end:?}"
            );
            assert!(r.renderers.current("main").is_none());
            r.renderers.kill_all();
        }

        /// The rules of a chat that drives and may visit no site.
        fn rules_without_a_site() -> Arc<ChatBrowser> {
            let limits = debrief_ai::browser::AgentLimits::default();
            let rules = ChatBrowser::new(limits);
            rules.set_agent(true, limits);
            Arc::new(rules)
        }

        /// The fake's earlier page is the one that is open, so going back changes nothing.
        #[test]
        fn a_page_that_a_chat_may_not_visit_is_not_open_after_the_step() {
            for (empty_page_opens, said) in [(true, "an empty page is open now"), (false, "its browser was closed")] {
                let r = rig(Mode::Obey, 1);
                research_step(&r);
                let s = r.renderers.current("main").unwrap();
                let page = chat(&r, &rules_without_a_site());
                if !empty_page_opens {
                    r.fake.act(UserAction::RefuseNavigation).unwrap();
                    let refuses = || s.page.navigate(&s.page.info().unwrap().url, ANSWER_WAIT).is_err();
                    assert!(paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, refuses));
                }
                let end = page.settle(&s, Activity::Reading, &Taken::default());
                assert!(
                    matches!(&end, Err(BrowserError::Failed(why)) if why.contains("may not visit") && why.contains(said)),
                    "{end:?}"
                );
                match empty_page_opens {
                    true => assert_eq!(s.page.info().unwrap().url, "about:blank"),
                    false => assert!(r.renderers.current("main").is_none()),
                }
                r.renderers.kill_all();
            }
        }

        /// Whether somebody used the browser can't be told then, so it isn't closed.
        #[test]
        fn a_browser_that_does_not_say_where_its_page_is_stays_open_when_the_work_ends() {
            let r = rig(Mode::Obey, 1);
            research_step(&r);
            let s = r.renderers.current("main").unwrap();
            r.fake.act(UserAction::RefuseAddress).unwrap();
            let refuses = || s.page.info().is_err();
            assert!(paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, refuses));
            assert!(r.renderers.finish("main").kept());
            r.renderers.kill_all();
        }

        #[test]
        fn a_challenge_wait_ends_when_the_user_closes_the_window() {
            let r = rig(Mode::Obey, 1);
            research_step(&r);
            // A page that needs the user (a human check); they close the window instead of solving it.
            std::fs::write(&r.fake.url_file, "https://www.google.com/sorry/index?continue=x").unwrap();
            let s = r.renderers.current("main").unwrap();
            assert!(s.page.challenge().unwrap().is_some());
            let ctl = r.fake.ctl_file.clone();
            let page = ChromiumPage::of_user(WindowBrowser {
                notify: Arc::new(move |c: Cue| {
                    if c.activity == Activity::WaitingForYou {
                        std::fs::write(&ctl, "close-window\n").unwrap();
                    }
                }),
                ..window(&r.renderers, Lease::default())
            });
            let started = Instant::now();
            assert_eq!(page.hand_off_challenges(&s), Err(BrowserError::Closed));
            assert!(started.elapsed() < Duration::from_secs(10), "no wait for the user's check");
            r.renderers.kill_all();
        }

        #[test]
        fn stop_while_the_browser_starts_ends_it_once_it_started() {
            let r = rig(Mode::Obey, 1);
            // A browser that starts only when the test lets it.
            let go = r._dir.path().join("go");
            let gated = paddock_testkit::StandIn::new(r._dir.path(), "gated")
                .answers(
                    paddock_testkit::Actions::new()
                        .waits_for_file(&go.display().to_string())
                        .execs(&paddock_testkit::Exec::program(&r.fake.exe.display().to_string())),
                )
                .install()
                .unwrap()
                .program()
                .to_path_buf();
            r.renderers.set_sources(Sources {
                configured: Some(gated),
                installed: None,
            });
            let renderers = r.renderers.clone();
            let start = std::thread::spawn(move || renderers.session_in("main", &Lease::default()).map(|s| s.pid()));
            assert_eq!(r.renderers.wait_for("main", SEEN, |p| p != Phase::None), Phase::Launching);
            assert!(r.renderers.kill("main"), "a starting browser counts as running");
            assert_eq!(r.renderers.lifecycle("main").phase, Phase::Closing);
            std::fs::write(&go, "").unwrap();
            assert!(start.join().unwrap().is_err(), "a stopped launch hands out no browser");
            assert_eq!(r.renderers.lifecycle("main").phase, Phase::Gone { reason: GoneReason::Ended });
            assert!(r.renderers.current("main").is_none());
        }

        #[test]
        fn quitting_closes_every_browser_even_one_the_user_kept() {
            let r = rig(Mode::Obey, 1);
            let (dir, pid) = research_step(&r);
            r.renderers.current("main").unwrap().handed_off.store(true, Ordering::SeqCst);
            assert_eq!(r.renderers.finish("main"), Finish::KeptOpen(TookPart::PageNeededThem));
            r.renderers.close_all(QUIT_GRACE);
            assert!(gone(pid));
            assert!(!dir.exists());
            assert!(r.renderers.current("main").is_none());
        }
    }

    /// A real browser, when the machine has one (skipped otherwise): the pinned Chrome for Testing. These tests take turns with
    /// chromium-driver's in nextest's `real-browser` group (`.config/nextest.toml`), and wait for the browser the way ADR 0071
    /// says: every answer and page load while the browser is there ([`chromium_driver::Answers::Judged`]), and the page's
    /// content until it appears or the browser ends ([`paddock_testkit_start::wait_ready_or_exit`]), never a fixed count or
    /// deadline (CI 7963: `navigate: Timeout` behind the driver's fixed 5 s and 10 s command deadlines).
    mod real_browser {
        use super::*;
        use paddock_testkit_start::{wait_exit, wait_ready_or_exit};

        fn serve() -> u16 {
            use std::io::{Read, Write};
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            std::thread::spawn(move || {
                let mut late = None;
                let started = std::time::Instant::now();
                let mut first_late = std::env::args().any(|a| a.contains("planted_go_is_read_before_late"));
                let mut aside: std::collections::VecDeque<(std::net::TcpStream, String)> = Default::default();
                let mut incoming = l.incoming().flatten();
                loop {
                    let (mut s, first) = if let Some(next) = aside.pop_front() {
                        next
                    } else {
                        let Some(mut s) = incoming.next() else { break };
                        eprintln!("planted server: {:?} accepted", started.elapsed());
                        let mut b = [0u8; 2048];
                        let n = s.read(&mut b).unwrap_or(0);
                        let first = String::from_utf8_lossy(&b[..n]).lines().next().unwrap_or("").to_string();
                        eprintln!("planted server: {:?} read {first:?}", started.elapsed());
                        (s, first)
                    };
                    if first_late && first.contains("/late") {
                        // The fault: what came on the next connection is read first.
                        first_late = false;
                        let Some(mut o) = incoming.next() else { break };
                        let mut b = [0u8; 2048];
                        let n = o.read(&mut b).unwrap_or(0);
                        let other = String::from_utf8_lossy(&b[..n]).lines().next().unwrap_or("").to_string();
                        eprintln!("planted server: {:?} read {other:?} before /late", started.elapsed());
                        aside.push_back((o, other));
                        aside.push_back((s, first));
                        continue;
                    }
                    if first.contains("/late") {
                        // Answered when the old page asks for `/go`, which it does while it waits.
                        late = Some(s);
                        continue;
                    }
                    if first.contains("/go") {
                        if let Some(mut s) = late.take() {
                            let _ = write!(
                                s,
                                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
                            );
                        }
                    }
                    let body = if first.contains("/link") {
                        // Later than a step waits before it looks at the page for the first time.
                        "<title>Link</title><body><a href=/late onclick=\"setTimeout(()=>fetch('/go'),1600)\">Late</a></body>"
                    } else if first.contains("/check") {
                        // A human check that goes away after three seconds, as if the user had solved it.
                        "<title>Just a moment</title><body><p id=m>Verify you are human to continue</p><script>setTimeout(()=>{document.title='Done';m.textContent='Welcome. This is the real page.'},3000)</script></body>"
                    } else {
                        "<title>Results</title><body><div id=r></div><script>setTimeout(()=>{for(let i=1;i<=3;i++){const a=document.createElement('a');a.href='https://example.org/'+i;a.textContent='Result '+i;r.appendChild(a)}},200)</script></body>"
                    };
                    let _ = write!(
                        s,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                }
            });
            port
        }

        /// The folder throwaway profiles go below, the renderers, a page over them and the cues it sent. The folder is first so
        /// that its binding, declared first, is dropped last: after the browsers that write into it.
        type Live = (tempfile::TempDir, Arc<Renderers>, ChromiumPage, Arc<Mutex<Vec<Cue>>>);

        fn live_page() -> Option<Live> {
            let exe = chromium_driver::find_for_tests()?;
            // The OS holds the first run of a browser bundle on macOS with no CPU and no output (ADR 0071): paid here, once
            // per process and file, before the launch's own judge looks. Not on Windows, where `--version` starts the browser.
            #[cfg(target_os = "macos")]
            paddock_testkit_start::warm_first_start(&exe.path, &["--version"]);
            drop(exe);
            let renderers = Arc::new(Renderers::default());
            // The test form of the answers: a loaded host makes the test slower, never red (ADR 0071).
            renderers.set_answers(chromium_driver::Answers::Judged {
                patience: paddock_testkit_start::PATIENCE,
                guard: paddock_testkit::HANG_GUARD,
            });
            // Throwaway profiles go below the test's own folder, as they go below Debrief's local folder in the app: without
            // one no browser starts (2e9ffb7a3).
            let dir = tempfile::tempdir().unwrap();
            renderers.set_throwaway_base(Some(dir.path().join("browser-profiles")));
            let seen = Arc::new(Mutex::new(Vec::new()));
            let s2 = seen.clone();
            let page = ChromiumPage::of_user(WindowBrowser {
                renderers: renderers.clone(),
                owner: "main".into(),
                notify: Arc::new(move |c| s2.lock().unwrap().push(c)),
                lease: Lease::default(),
            });
            Some((dir, renderers, page, seen))
        }

        /// The browser of `owner`, by identity, for the kit's waits.
        fn browser_of(renderers: &Renderers) -> paddock_proc::ProcessId {
            let pid = renderers.current("main").expect("a browser").pid().expect("its pid");
            paddock_proc::ProcessId::of(pid).expect("the browser's identity")
        }

        #[test]
        fn reads_a_scripted_page_through_the_ports_with_nothing_of_ours_in_it() {
            let Some((_dir, renderers, page, seen)) = live_page() else {
                paddock_testkit::not_measured!("no test browser was found", "install the pinned Chrome for Testing");
            };
            let port = serve();
            let url = WebUrl::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
            page.navigate(&url).expect("navigate");
            let browser = browser_of(&renderers);
            // The results appear when the page's script has run: waited for until they do or the browser ends.
            let links = wait_ready_or_exit(browser, "the browser showing the script-rendered results", || {
                page.results_page(&[]).ok().map(|p| p.links.len()).filter(|n| *n == 3)
            })
            .expect_ready("the browser");
            assert_eq!(links, 3, "the script-rendered results are read");
            let cap = page.capture().unwrap();
            assert!(cap.text.contains("Result 1"));
            // Nothing of ours in the page: no node, attribute or text added by Debrief.
            let s = renderers.current("main").unwrap();
            let html = s.page().evaluate("document.documentElement.outerHTML").unwrap();
            let html = html.as_str().unwrap();
            assert!(
                !html.to_lowercase().contains("debrief") && !html.contains("AI is browsing"),
                "{html}"
            );
            assert_eq!(
                s.page().evaluate("document.querySelectorAll('script').length").unwrap(),
                serde_json::json!(1)
            );
            // The cue went to the status chip, with the product name in the window title.
            let cues = seen.lock().unwrap().clone();
            assert!(cues
                .iter()
                .any(|c| c.title == "Debrief AI — reading: 127.0.0.1" || c.title.starts_with("Debrief AI — searching")));
            // Stop: the process ends at once and later calls fail with a clear message.
            drop(s);
            assert!(renderers.kill("main"));
            wait_exit(browser, "the stopped browser");
            assert!(renderers.current("main").is_none());
        }

        /// The old page is complete and open until the server answers.
        #[test]
        fn a_step_ends_on_the_page_it_leads_to_however_late_the_server_answers() {
            let Some((_dir, renderers, page, _)) = live_page() else {
                paddock_testkit::not_measured!("no test browser was found", "install the pinned Chrome for Testing");
            };
            let port = serve();
            let url = |path: &str| WebUrl::parse(&format!("http://127.0.0.1:{port}{path}")).unwrap();
            page.navigate(&url("/link")).expect("navigate");
            let seen = page.snapshot().unwrap();
            let link = seen.elements.iter().find(|e| e.name == "Late").expect("the link");
            page.click(link).expect("the click ends well");
            let s = renderers.current("main").unwrap();
            assert_eq!(s.page().info().unwrap().url, url("/late").as_str());
            drop(s);
            renderers.kill_all();
        }

        /// The old page is complete and open until the server answers.
        #[test]
        fn planted_a_silent_connection_stands_before_the_click() {
            let Some((_dir, renderers, page, _)) = live_page() else {
                paddock_testkit::not_measured!("no test browser was found", "install the pinned Chrome for Testing");
            };
            let port = serve();
            let url = |path: &str| WebUrl::parse(&format!("http://127.0.0.1:{port}{path}")).unwrap();
            page.navigate(&url("/link")).expect("navigate");
            let seen = page.snapshot().unwrap();
            let link = seen.elements.iter().find(|e| e.name == "Late").expect("the link");
            let silent = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            page.click(link).expect("the click ends well");
            let s = renderers.current("main").unwrap();
            assert_eq!(s.page().info().unwrap().url, url("/late").as_str());
            drop(s);
            renderers.kill_all();
            drop(silent);
        }

        /// The old page is complete and open until the server answers.
        #[test]
        fn planted_go_is_read_before_late() {
            let Some((_dir, renderers, page, _)) = live_page() else {
                paddock_testkit::not_measured!("no test browser was found", "install the pinned Chrome for Testing");
            };
            let port = serve();
            let url = |path: &str| WebUrl::parse(&format!("http://127.0.0.1:{port}{path}")).unwrap();
            page.navigate(&url("/link")).expect("navigate");
            let seen = page.snapshot().unwrap();
            let link = seen.elements.iter().find(|e| e.name == "Late").expect("the link");
            page.click(link).expect("the click ends well");
            let s = renderers.current("main").unwrap();
            assert_eq!(s.page().info().unwrap().url, url("/late").as_str());
            drop(s);
            renderers.kill_all();
        }

        /// What a page writes as its address is what the script compares, also where the browser would write it another way.
        #[test]
        fn a_page_is_read_at_any_address_it_can_have() {
            let Some((_dir, renderers, page, _)) = live_page() else {
                paddock_testkit::not_measured!("no test browser was found", "install the pinned Chrome for Testing");
            };
            let at = format!("127.0.0.1:{}", serve());
            page.navigate(&WebUrl::parse(&format!("http://{at}/")).unwrap()).expect("navigate");
            let s = renderers.current("main").unwrap();
            for url in [
                format!("http://{at}/a b?q=\u{e4}|{{}}'\"#part x"),
                format!("http://user:word@{at}/login"),
                "about:blank".into(),
                "data:text/html,<p>text</p>".into(),
            ] {
                s.page.navigate(&url, LOAD_TIMEOUT).expect("it opens");
                page.capture().unwrap_or_else(|e| panic!("{url}: {e}"));
            }
            // Nothing listens there, so the browser shows its own error page.
            let _ = s.page.navigate("http://127.0.0.1:1/", LOAD_TIMEOUT);
            page.capture().expect("the error page");
            drop(s);
            renderers.kill_all();
        }

        #[test]
        fn a_challenge_page_comes_to_the_front_and_the_work_continues_when_it_is_solved() {
            let Some((_dir, renderers, page, seen)) = live_page() else {
                paddock_testkit::not_measured!("no test browser was found", "install the pinned Chrome for Testing");
            };
            let port = serve();
            let url = WebUrl::parse(&format!("http://127.0.0.1:{port}/check")).unwrap();
            page.navigate(&url).expect("navigates once the check is gone");
            let cues = seen.lock().unwrap().clone();
            assert!(cues.iter().any(|c| c.activity == Activity::WaitingForYou), "the user was asked");
            assert!(cues.last().unwrap().activity == Activity::Reading, "and it went on afterwards");
            assert!(page.capture().unwrap().text.contains("real page"));
            renderers.kill_all();
        }
    }
}
