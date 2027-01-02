//! What the windows ask: every request to the agent ([`Commands::ask`]), the widget layouts, the exports and the widgets' buttons.
//! What a window may not ask is refused here ([`allowed`]), and a file or a folder is only ever one that the person chose in the system's
//! own dialog ([`Desk`]). Most functions wait for the agent: call them on a thread of their own, never on the window's.

use crate::dto::{CommandError, ErrorCode};
use crate::front::{Desk, SaveAs};
use crate::link::{Agent, AgentLink, AgentRun};
use crate::shell::Shell;
use dyno_core::bench::export::ExportFormat;
use dyno_core::extras::software::InventoryFormat;
use dyno_core::protocol::{Reply, Request};
use dyno_core::read_at::Wants;
use dyno_core::report::ReportFormat;
use dyno_core::widgets::popover_values::{Navigate, PopoverSurfaceValues, WidgetActionId};
use dyno_core::widgets::{DynoSurface, SurfaceEdit};
use paddock_desktop::beside::asks_person;
use paddock_widgets::{PreviewReply, PreviewRequest, Previews};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Whether a window may send `request` to the agent as it is.
///
/// # Errors
/// It may not, and which way leads there instead.
pub fn allowed(request: &Request) -> Result<(), CommandError> {
    match request {
        // Only the app's own way out may stop the agent.
        Request::Shutdown => Err(CommandError::bad("The window may not stop the agent.")),
        // A file is written only where the person said in the save dialog ([`Commands::export`]).
        Request::SaveInventoryReport { .. } | Request::SaveReport { .. } | Request::SaveIssues { .. } | Request::SaveBenchmarks { .. } => {
            Err(CommandError::bad("Use the Export or Save button: it asks where to save the file."))
        }
        // The agent's report files are not redacted: only Report a problem reads them, redacts them and shows them first.
        Request::DiagnosticsFiles => Err(CommandError::bad(
            "Use Report a problem: it redacts the files and shows them before saving.",
        )),
        // These have functions of their own: the previews need the dashboard's arrangement, an edit needs its revision, and the shell
        // keeps the popup's values.
        Request::WidgetLayout {
            surface: DynoSurface::Dashboard,
        }
        | Request::EditWidgetLayout { .. }
        | Request::PopoverValues { .. } => Err(CommandError::bad("Use the widget commands for layouts and the popup's values.")),
        // The wish for live detail belongs to a window ([`AgentLink::wish`]).
        Request::Subscribe { .. } => Err(CommandError::bad(
            "A window says which readings it shows; it does not subscribe itself.",
        )),
        _ => Ok(()),
    }
}

/// The id of the next logged action (ties its line to the request).
static NEXT_ACTION: AtomicU64 = AtomicU64::new(1);

/// What the windows ask.
pub struct Commands {
    link: Arc<AgentLink>,
    agent: Arc<dyn Agent>,
    shell: Arc<Shell>,
    desk: Arc<dyn Desk>,
    picked: PickedFolders,
    previews: Previews,
}

impl Commands {
    /// The commands over the running app ([`crate::agent_start::Started`]).
    pub fn new(link: Arc<AgentLink>, shell: Arc<Shell>, desk: Arc<dyn Desk>) -> Commands {
        Commands {
            agent: link.clone(),
            link,
            shell,
            desk,
            picked: PickedFolders::default(),
            previews: Previews::new().grid::<dyno_core::widgets::DashboardCatalogue>(),
        }
    }

    /// Runs one request against the agent and waits for the answer. An address that the agent made ("Look up IP", "Search the web",
    /// "Search this hash on VirusTotal") is opened in the browser, and the answer is [`Reply::Ok`]: Dyno fetches nothing itself.
    ///
    /// # Errors
    /// The request is refused, the agent did not answer, or what the answer asks for did not work.
    pub fn ask(&self, request: Request) -> Result<Reply, CommandError> {
        self.ask_as(request, Wants::WhatIsKept, None)
    }

    /// [`Commands::ask`] with what the asker wants. `only`: when it is this agent that would get the request.
    ///
    /// # Errors
    /// As [`Commands::ask`], and when it is another one.
    pub fn ask_as(&self, request: Request, wants: Wants, only: Option<&AgentRun>) -> Result<Reply, CommandError> {
        allowed(&request)?;
        check_picked(&self.picked, &request)?;
        let opens_browser = matches!(
            request,
            Request::LookupIp { .. } | Request::WebSearch { .. } | Request::VirusTotalUrl { .. }
        );
        let saves = matches!(
            request,
            Request::SaveSettings { .. } | Request::UpsertAlertRule { .. } | Request::DeleteAlertRule { .. }
        );
        let reply = self.logged(request, wants, only)?;
        match &reply {
            Reply::Url(url) if opens_browser => {
                self.open_in_browser(url)?;
                return Ok(Reply::Ok);
            }
            _ if opens_browser => return Err(CommandError::internal("The agent did not return a web address.")),
            // Saved settings drive the tray and the login items; a registration that failed is told to the person.
            Reply::Settings(s) => {
                if saves {
                    self.shell.settings_saved(s);
                }
                self.shell
                    .settings_changed(s, &self.link)
                    .map_err(|m| CommandError::new(ErrorCode::AccessDenied, m))?;
            }
            _ => {}
        }
        Ok(reply)
    }

    /// Asks the agent; an action of the person leaves its line in the log.
    fn logged(&self, request: Request, wants: Wants, only: Option<&AgentRun>) -> Result<Reply, CommandError> {
        let call = |request| self.agent.call_as(request, wants, only);
        let Some(action) = crate::breadcrumb::describe(&request) else {
            return call(request);
        };
        let (id, started) = (NEXT_ACTION.fetch_add(1, Ordering::Relaxed), std::time::Instant::now());
        let saved_keys = match &request {
            Request::SaveSettings { settings, .. } => match serde_json::to_value(settings) {
                Ok(value) => crate::breadcrumb::settings_saved(value),
                Err(e) => {
                    crate::logging::warn(&format!("which settings change is not known, so the log does not name them: {e}"));
                    Vec::new()
                }
            },
            _ => Vec::new(),
        };
        let answer = call(request);
        let ms = started.elapsed().as_millis();
        match &answer {
            Ok(_) => crate::breadcrumb::log_end(&action, id, ms, Ok(()), &saved_keys),
            Err(e) => crate::breadcrumb::log_end(&action, id, ms, Err(&format!("{:?}", e.code)), &[]),
        }
        answer
    }

    fn open_in_browser(&self, url: &str) -> Result<(), CommandError> {
        if !https_only(url) {
            return Err(CommandError::bad("Only https addresses are opened."));
        }
        // When no browser takes it, a question with the address stays until the person answers, and this thread waits as long.
        asks_person(|| self.desk.open_url(url)).map_err(CommandError::internal)
    }

    /// One surface's widget layout, as the agent has it.
    ///
    /// # Errors
    /// The agent did not answer.
    pub fn layout(&self, surface: DynoSurface) -> Result<Reply, CommandError> {
        self.recorded(Request::WidgetLayout { surface })
    }

    /// An edit of one surface's widget layout. The agent checks the whole result and saves it. `base_revision` is the revision of the view
    /// that the edit was made on: a layout that was edited meanwhile refuses it.
    ///
    /// # Errors
    /// The edit was refused, and why, or the agent did not answer.
    pub fn edit_layout(&self, edit: SurfaceEdit, base_revision: Option<u64>) -> Result<Reply, CommandError> {
        self.recorded(Request::EditWidgetLayout { edit, base_revision })
    }

    fn recorded(&self, request: Request) -> Result<Reply, CommandError> {
        let reply = self.agent.call(request)?;
        record_view(&self.previews, &reply);
        Ok(reply)
    }

    /// What a drag or a resize on the dashboard would give, computed here from the last view that the agent sent. Nothing is saved.
    ///
    /// # Errors
    /// The view is not the last one (the window reads it again), or the gesture is not possible.
    pub fn preview_layout(&self, request: &PreviewRequest) -> Result<PreviewReply<serde_json::Value>, CommandError> {
        self.previews.preview(request).map_err(|e| CommandError::bad(e.to_string()))
    }

    /// A widget's button. What each does is [`WidgetActionId::effect`], run through [`crate::actions::run`].
    ///
    /// # Errors
    /// The button's work did not succeed.
    pub fn run_widget_action(&self, action: &WidgetActionId) -> Result<(), CommandError> {
        crate::actions::run(action.effect(), self)
    }

    /// "Choose folder..." for the file finder and the disk map: the system's folder dialog. The answer is the only kind of folder that both
    /// accept afterwards; `None` when the person cancelled.
    ///
    /// # Errors
    /// The place has a name that Dyno can't use.
    pub fn pick_folder(&self) -> Result<Option<String>, CommandError> {
        let Some(path) = asks_person(|| self.desk.pick_folder("Choose a folder to look in")) else {
            return Ok(None);
        };
        Ok(Some(self.picked.remember(&utf8_path(&path)?)))
    }

    /// An Export button: the system's save dialog, then the agent writes the file there. `None` when the person cancelled.
    ///
    /// # Errors
    /// The place has a name that Dyno can't use, or the agent could not write the file.
    pub fn export(&self, what: Export) -> Result<Option<Reply>, CommandError> {
        let Some(path) = asks_person(|| self.desk.save_as(&what.dialog())) else {
            return Ok(None);
        };
        self.agent.call(what.request(utf8_path(&path)?)).map(Some)
    }

    /// What the popup would show now, for its preview in the settings. The popup doesn't open for it. It waits for the agent.
    pub fn popover_preview(&self) -> PopoverSurfaceValues {
        self.shell.popover_preview()
    }

    /// Whether the agent keeps measuring after a plain Quit, asked of the system now (it can take a moment). The menus then show
    /// "Quit Dyno (keeps measuring)".
    ///
    /// # Errors
    /// The system did not say.
    pub fn quit_keeps_measuring(login: &dyn crate::login::LoginSystem) -> Result<bool, CommandError> {
        login
            .service(crate::service_ops::OpCancel::only_to_look())
            .state()
            .map(crate::quit::keeps_measuring)
            .map_err(|why| CommandError::internal(format!("It is not known whether Dyno keeps measuring after Quit: {why}")))
    }

    /// The page of the Windows settings where "Other system tray icons" switches Dyno's icons on. Other systems have no such page.
    ///
    /// # Errors
    /// The page did not open, and where it is.
    pub fn open_taskbar_settings(&self) -> Result<(), CommandError> {
        if !cfg!(windows) {
            return Err(CommandError::bad("The taskbar settings page exists on Windows only."));
        }
        // Nobody is asked: when it fails, the caller gets the reason.
        self.desk.open_settings(TASKBAR_SETTINGS_URL).map_err(|e| {
            CommandError::internal(format!(
                "The Windows taskbar settings could not be opened ({e}). Open Settings > Personalization > Taskbar."
            ))
        })
    }
}

impl crate::actions::ActionPorts for Commands {
    fn navigate(&self, to: Navigate) -> Result<(), CommandError> {
        // The request waits in the shell until the main window takes it, so a window that is only now being made gets it too.
        match to {
            Navigate::Page(page) => {
                self.shell.navigate(page);
                self.desk.show_main();
            }
            Navigate::Settings(section) => self.desk.show_settings(section),
        }
        Ok(())
    }
    fn refresh(&self) {
        self.shell.popover_changed();
    }
    fn restart_agent(&self) {
        self.link.retry();
    }
    fn reconnect(&self) {
        self.shell.tries_again();
        self.link.reconnect();
    }
}

/// What an Export button writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Export {
    /// "Export report..." on the Inventory tab: the hardware and software report.
    Inventory(InventoryFormat),
    /// "Export" on the Benchmarks page: the chosen runs.
    Benchmarks {
        /// The kind of file.
        format: ExportFormat,
        /// The ids of the runs.
        ids: Vec<String>,
    },
    /// "Export" on the Reports page: one week's report.
    WeeklyReport {
        /// The kind of file.
        format: ReportFormat,
        /// Which week: 0 is this one.
        weeks_ago: u32,
    },
    /// "Export for Debrief" on the Issues page: the issues of the last days, as JSON lines.
    Issues {
        /// How many days back.
        days: u32,
    },
}

impl Export {
    /// What the save dialog says.
    fn dialog(&self) -> SaveAs {
        let of = |title: &str, name: &str, kind: &str, extension: &str| SaveAs {
            title: title.into(),
            name: format!("{name}.{extension}"),
            kind: kind.into(),
            extension: extension.into(),
        };
        match self {
            Export::Inventory(format) => of("Save the inventory report", "dyno-inventory", "Report", format.extension()),
            Export::Benchmarks { format, .. } => {
                let (kind, extension) = match format {
                    ExportFormat::Json => ("JSON", "json"),
                    ExportFormat::Csv => ("Spreadsheet (CSV)", "csv"),
                };
                of("Save the benchmark results", "dyno-benchmarks", kind, extension)
            }
            Export::WeeklyReport { format, .. } => {
                let (kind, extension) = match format {
                    ReportFormat::Markdown => ("Markdown", "md"),
                    ReportFormat::Html => ("Web page", "html"),
                };
                of("Save the weekly report", "dyno-weekly-report", kind, extension)
            }
            Export::Issues { .. } => of("Save the issues for Debrief", "dyno-issues", "JSON lines", "jsonl"),
        }
    }

    fn request(self, path: String) -> Request {
        match self {
            Export::Inventory(format) => Request::SaveInventoryReport { path, format },
            Export::Benchmarks { format, ids } => Request::SaveBenchmarks { path, format, ids },
            Export::WeeklyReport { format, weeks_ago } => Request::SaveReport { path, format, weeks_ago },
            Export::Issues { days } => Request::SaveIssues { path, days },
        }
    }
}

/// What [`Commands::open_taskbar_settings`] opens.
pub const TASKBAR_SETTINGS_URL: &str = "ms-settings:taskbar";

/// The previews' copy of a dashboard view the agent sent, so a drag is answered here and never by the agent (ADR 0044 §6).
fn record_view(previews: &Previews, reply: &Reply) {
    if let Reply::WidgetLayout(view) = reply {
        if let dyno_core::widgets::SurfaceView::Dashboard(view) = view.as_ref() {
            if !previews.record::<dyno_core::widgets::DashboardCatalogue>(view) {
                log::warn!(
                    "The dashboard view could not be recorded for previews (revision {}).",
                    view.revision
                );
            }
        }
    }
}

/// The path as text for the agent. A path that is not valid Unicode is refused rather than altered: the agent would
/// write to a different file than the one the person chose.
pub fn utf8_path(path: &std::path::Path) -> Result<String, CommandError> {
    path.to_str()
        .map(str::to_string)
        .ok_or_else(|| CommandError::bad("That location has characters Dyno cannot use in a file name. Choose another folder."))
}

/// The folders the person picked in the OS folder dialog this session; the file finder may look only in these.
#[derive(Default)]
pub struct PickedFolders(std::sync::Mutex<Vec<String>>);

/// The most folders remembered.
const MAX_PICKED: usize = 16;

impl PickedFolders {
    /// Remembers a picked folder (its canonical form when it can be resolved).
    pub fn remember(&self, folder: &str) -> String {
        let canon = std::fs::canonicalize(folder)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| folder.to_string());
        let mut list = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        list.retain(|f| f != &canon);
        list.push(canon.clone());
        if list.len() > MAX_PICKED {
            list.remove(0);
        }
        canon
    }

    /// Whether `folder` is one the person picked (compared in canonical form).
    pub fn allows(&self, folder: &str) -> bool {
        let canon = std::fs::canonicalize(folder)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| folder.to_string());
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains(&canon)
    }
}

/// The file finder and a folder scan of the disk map look only in a folder the person picked in the OS dialog
/// (`pick_folder`); a volume scan names a volume the agent itself listed.
fn check_picked(picked: &PickedFolders, request: &Request) -> Result<(), CommandError> {
    let folder = match request {
        Request::StartJob {
            spec: dyno_core::jobs::JobSpec::FindFiles { query },
        } => &query.folder,
        Request::StartDiskScan {
            target: dyno_core::disk::scan::DiskTarget::Folder { path },
            ..
        } => path,
        _ => return Ok(()),
    };
    if picked.allows(folder) {
        Ok(())
    } else {
        Err(CommandError::bad("Choose the folder with the Choose folder button first."))
    }
}

/// The only schemes the shell hands to the OS to open: https (checked again here, whatever the agent built).
pub fn https_only(url: &str) -> bool {
    url.starts_with("https://") && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::front::fake::FakeDesk;
    use crate::front::Push;
    use crate::link::machine::Phase;
    use crate::shell_tests::{stage, Stage};
    use crate::testrig::{noted, Scripted};
    use dyno_core::disk::scan::DiskTarget;
    use dyno_core::jobs::JobSpec;
    use dyno_core::settings::Settings;
    use dyno_core::widgets::popover_values::Page;
    use paddock_testkit::wait::wait_until;
    use std::path::Path;

    /// The commands over an agent whose answers the test names, with everything around them from the test.
    struct Desktop {
        commands: Commands,
        agent: Arc<Scripted>,
        desk: Arc<FakeDesk>,
        stage: Stage,
    }

    fn desktop(desk: FakeDesk, answer: impl Fn(&Request) -> Option<Reply> + Send + Sync + 'static) -> Desktop {
        let stage = stage();
        let (agent, desk) = (stage.asks(answer), Arc::new(desk));
        let commands = Commands {
            agent: agent.clone(),
            ..Commands::new(crate::testrig::idle_link(stage.tmp.path()), stage.shell.clone(), desk.clone())
        };
        Desktop {
            commands,
            agent,
            desk,
            stage,
        }
    }

    fn parsed(request: serde_json::Value) -> Request {
        serde_json::from_value(request).unwrap()
    }

    #[test]
    fn what_a_window_may_not_ask_never_reaches_the_agent() {
        use serde_json::json;
        let d = desktop(FakeDesk::default(), |_| Some(Reply::Ok));
        for (request, says) in [
            (json!("shutdown"), "may not stop"),
            (json!("diagnosticsFiles"), "Report a problem"),
            (json!({"saveInventoryReport": {"path": "x.md", "format": "markdown"}}), "asks where"),
            (
                json!({"saveReport": {"path": "x.md", "format": "markdown", "weeksAgo": 0}}),
                "asks where",
            ),
            (json!({"saveIssues": {"path": "x.jsonl", "days": 7}}), "asks where"),
            (
                json!({"saveBenchmarks": {"path": "x.csv", "format": "csv", "ids": []}}),
                "asks where",
            ),
            (json!({"widgetLayout": {"surface": "dashboard"}}), "widget commands"),
            (json!({"editWidgetLayout": {"edit": {"menuBar": "undo"}}}), "widget commands"),
            (json!({"popoverValues": {"placements": []}}), "widget commands"),
            (json!({"subscribe": {"detail": "processes"}}), "does not subscribe"),
        ] {
            let e = d.commands.ask(parsed(request)).unwrap_err();
            assert_eq!(e.code, ErrorCode::BadRequest);
            assert!(e.message.contains(says), "{}", e.message);
        }
        assert!(d.agent.asked().is_empty());
        // The settings read these two lists. Only the dashboard's arrangement has previews that need it.
        let free = [
            Request::WhySlow,
            Request::WidgetLayout {
                surface: DynoSurface::MenuBar,
            },
            Request::WidgetLayout {
                surface: DynoSurface::Popover,
            },
        ];
        for request in &free {
            d.commands.ask(request.clone()).unwrap();
        }
        assert_eq!(d.agent.asked(), free);
    }

    /// The finder and the scan of a folder look only where the person pointed in the system's dialog; a volume is one the agent listed.
    #[test]
    fn a_folder_is_searched_only_after_the_person_picked_it() {
        let folder = paddock_testkit::private_tempdir().unwrap();
        let path = folder.path().to_str().unwrap().to_string();
        let d = desktop(FakeDesk::picking(folder.path()), |_| Some(Reply::Ok));
        let scan = |target: DiskTarget| parsed(serde_json::json!({ "startDiskScan": { "target": target } }));
        let finder = parsed(serde_json::json!({"startJob": {"spec": {"findFiles": {"query": {"folder": path, "minBytes": 1}}}}}));
        assert!(matches!(
            finder,
            Request::StartJob {
                spec: JobSpec::FindFiles { .. }
            }
        ));
        let in_folder = scan(DiskTarget::Folder { path: path.clone() });
        assert!(d.commands.ask(finder.clone()).is_err() && d.commands.ask(in_folder.clone()).is_err());
        assert!(d.agent.asked().is_empty(), "nobody picked it");
        d.commands.ask(scan(DiskTarget::Volume { id: "C:".into() })).unwrap();
        let picked = d.commands.pick_folder().unwrap().unwrap();
        assert_eq!(d.desk.take(), ["folder: Choose a folder to look in"]);
        assert_eq!(
            std::fs::canonicalize(&picked).unwrap(),
            std::fs::canonicalize(folder.path()).unwrap()
        );
        d.commands.ask(finder).unwrap();
        d.commands.ask(in_folder).unwrap();
        assert_eq!(d.agent.asked().len(), 3);
    }

    #[test]
    fn a_cancelled_folder_dialog_picks_nothing() {
        let d = desktop(FakeDesk::default(), |_| Some(Reply::Ok));
        assert_eq!(d.commands.pick_folder().unwrap(), None);
    }

    #[test]
    fn only_the_last_picked_folders_are_remembered() {
        let picked = PickedFolders::default();
        for i in 0..(MAX_PICKED + 1) {
            picked.remember(&format!("picked-{i}"));
        }
        assert!(!picked.allows("picked-0") && !picked.allows("never picked"));
        assert!(picked.allows("picked-1") && picked.allows(&format!("picked-{MAX_PICKED}")));
    }

    /// Every export asks where, says what it writes, and the agent gets exactly the place that was chosen.
    #[test]
    fn an_export_writes_where_the_person_said() {
        let d = desktop(FakeDesk::picking("chosen"), |_| Some(Reply::Ok));
        let path = || "chosen".to_string();
        for (what, says, asks) in [
            (
                Export::Inventory(InventoryFormat::Markdown),
                "save: Save the inventory report: dyno-inventory.md (Report, md)",
                Request::SaveInventoryReport {
                    path: path(),
                    format: InventoryFormat::Markdown,
                },
            ),
            (
                Export::Benchmarks {
                    format: ExportFormat::Csv,
                    ids: vec!["a".into()],
                },
                "save: Save the benchmark results: dyno-benchmarks.csv (Spreadsheet (CSV), csv)",
                Request::SaveBenchmarks {
                    path: path(),
                    format: ExportFormat::Csv,
                    ids: vec!["a".into()],
                },
            ),
            (
                Export::Benchmarks {
                    format: ExportFormat::Json,
                    ids: vec![],
                },
                "save: Save the benchmark results: dyno-benchmarks.json (JSON, json)",
                Request::SaveBenchmarks {
                    path: path(),
                    format: ExportFormat::Json,
                    ids: vec![],
                },
            ),
            (
                Export::WeeklyReport {
                    format: ReportFormat::Html,
                    weeks_ago: 2,
                },
                "save: Save the weekly report: dyno-weekly-report.html (Web page, html)",
                Request::SaveReport {
                    path: path(),
                    format: ReportFormat::Html,
                    weeks_ago: 2,
                },
            ),
            (
                Export::Issues { days: 7 },
                "save: Save the issues for Debrief: dyno-issues.jsonl (JSON lines, jsonl)",
                Request::SaveIssues { path: path(), days: 7 },
            ),
        ] {
            assert_eq!(d.commands.export(what).unwrap(), Some(Reply::Ok));
            assert_eq!(d.desk.take(), [says]);
            assert_eq!(d.agent.asked().last(), Some(&asks));
        }
    }

    #[test]
    fn a_cancelled_export_writes_nothing() {
        let d = desktop(FakeDesk::default(), |_| Some(Reply::Ok));
        assert_eq!(d.commands.export(Export::Issues { days: 7 }).unwrap(), None);
        assert!(d.agent.asked().is_empty());
    }

    /// Another name would be another file than the one the person chose.
    /// "Read again" is a wish beside the request and gives no right.
    #[test]
    fn what_a_window_may_not_ask_it_may_not_ask_anew_either() {
        let d = desktop(FakeDesk::default(), |_| Some(Reply::Ok));
        for request in [
            Request::Shutdown,
            Request::DiagnosticsFiles,
            Request::SaveInventoryReport {
                path: "/x".into(),
                format: InventoryFormat::Json,
            },
        ] {
            let answers = [Wants::WhatIsKept, Wants::Anew].map(|wants| d.commands.ask_as(request.clone(), wants, None));
            assert!(
                answers.iter().all(|a| a.as_ref().is_err_and(|e| e.code == ErrorCode::BadRequest)),
                "{request:?}"
            );
        }
        assert!(d.agent.asked().is_empty());
    }

    #[test]
    fn a_place_that_is_not_unicode_is_refused_not_altered() {
        assert_eq!(utf8_path(Path::new("report.md")).unwrap(), "report.md");
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let odd = Path::new(std::ffi::OsStr::from_bytes(b"caf\xe9.md"));
            let d = desktop(FakeDesk::picking(odd), |_| Some(Reply::Ok));
            assert_eq!(
                d.commands.export(Export::Issues { days: 7 }).unwrap_err().code,
                ErrorCode::BadRequest
            );
            assert_eq!(d.commands.pick_folder().unwrap_err().code, ErrorCode::BadRequest);
            assert!(d.agent.asked().is_empty());
        }
    }

    #[test]
    fn an_address_from_the_agent_is_opened_only_when_it_is_https() {
        let look_up = || parsed(serde_json::json!({"lookupIp": {"ip": "192.0.2.1"}}));
        let d = desktop(FakeDesk::default(), |_| Some(Reply::Url("https://example.com/192.0.2.1".into())));
        assert_eq!(d.commands.ask(look_up()).unwrap(), Reply::Ok);
        assert_eq!(d.desk.take(), ["open: https://example.com/192.0.2.1"]);
        // An answer that is no address, and one that isn't https.
        let d = desktop(FakeDesk::default(), |_| Some(Reply::Ok));
        assert!(d.commands.ask(look_up()).is_err());
        let d = desktop(FakeDesk::default(), |_| Some(Reply::Url("file:///secret".into())));
        assert_eq!(d.commands.ask(look_up()).unwrap_err().code, ErrorCode::BadRequest);
        assert!(d.desk.take().is_empty());
    }

    #[test]
    fn only_clean_https_addresses_are_opened() {
        assert!(https_only("https://ipinfo.io/8.8.8.8"));
        for bad in [
            "http://x/",
            "file:///etc/passwd",
            "javascript:1",
            "https://x/ y",
            "https://x/\n",
            "ftp://x",
            "",
        ] {
            assert!(!https_only(bad), "{bad:?}");
        }
    }

    /// Saved settings drive the tray and the login items, and a registration that is refused is the answer to the save.
    #[test]
    fn saved_settings_reach_the_shell() {
        let on = Settings {
            launch_at_login: true,
            ..Settings::default()
        };
        let saved = on.clone();
        let d = desktop(FakeDesk::default(), move |_| Some(Reply::Settings(Box::new(saved.clone()))));
        d.stage
            .shell
            .settings_changed(&Settings::default(), &crate::testrig::idle_link(d.stage.tmp.path()))
            .unwrap();
        let before = noted(&d.stage.login.log).len();
        d.commands.ask(Request::Settings).unwrap();
        wait_until("the login item changes", || noted(&d.stage.login.log).len() > before);
        // After Quit has begun the switch can't change any more; the save says so.
        let d = desktop(FakeDesk::default(), move |_| Some(Reply::Settings(Box::new(on.clone()))));
        d.stage
            .shell
            .settings_changed(&Settings::default(), &crate::testrig::idle_link(d.stage.tmp.path()))
            .unwrap();
        d.stage.ops.quit();
        assert_eq!(d.commands.ask(Request::Settings).unwrap_err().code, ErrorCode::AccessDenied);
    }

    /// A drag on the dashboard is answered from the last view that the agent sent, for a view that was read and for one that was edited.
    #[test]
    fn a_drag_is_answered_from_the_last_view_of_the_agent() {
        let mut settings = Settings::default();
        let view = dyno_core::widgets::layout_view(&settings, DynoSurface::Dashboard);
        let dyno_core::widgets::SurfaceView::Dashboard(first) = &view else {
            panic!("another surface")
        };
        let id = first.layout.placements.last().unwrap().id.clone();
        let remove = SurfaceEdit::Dashboard(paddock_widgets::Edit::Remove {
            id: first.layout.placements[1].id.clone(),
        });
        let edited = dyno_core::widgets::edit_layout(&mut settings, remove.clone(), None).unwrap();
        let dyno_core::widgets::SurfaceView::Dashboard(second) = &edited else {
            panic!("another surface")
        };
        let (one, two) = (first.revision, second.revision);
        assert_ne!(one, two);
        let d = desktop(FakeDesk::default(), move |r| match r {
            Request::WidgetLayout { .. } => Some(Reply::WidgetLayout(Box::new(view.clone()))),
            _ => Some(Reply::WidgetLayout(Box::new(edited.clone()))),
        });
        let drag = |revision| PreviewRequest {
            surface: "dashboard".into(),
            revision,
            gesture: paddock_widgets::GridGesture::ToFirst { id: id.clone() },
            seq: 1,
        };
        assert!(d.commands.preview_layout(&drag(one)).is_err(), "no view yet");
        d.commands.layout(DynoSurface::Dashboard).unwrap();
        assert!(d.commands.preview_layout(&drag(one)).is_ok());
        d.commands.edit_layout(remove, Some(one)).unwrap();
        d.commands.preview_layout(&drag(two)).unwrap();
        assert!(d.commands.preview_layout(&drag(one)).is_err(), "that view is over");
    }

    #[test]
    fn a_widgets_button_opens_its_page_and_shows_the_window() {
        let d = desktop(FakeDesk::default(), |_| Some(Reply::Ok));
        d.commands.run_widget_action(&WidgetActionId::OpenPage(Page::Alarms)).unwrap();
        assert!(matches!(d.stage.front.take()[..], [Push::Navigate(Page::Alarms)]));
        assert_eq!(d.desk.take(), ["show main"]);
    }

    #[test]
    fn retry_on_a_widget_reads_the_popups_values_again() {
        let d = desktop(FakeDesk::default(), |_| {
            Some(Reply::PopoverValues(dyno_core::widgets::JsonOnLink(vec![])))
        });
        d.stage.shell.popover_shown(true);
        assert!(!d.stage.shell.popover_refresh_wanted(), "everything was asked for");
        d.commands
            .run_widget_action(&WidgetActionId::Retry(paddock_widgets::PlacementId::new("cpu-memory").unwrap()))
            .unwrap();
        assert!(d.stage.shell.popover_refresh_wanted());
    }

    /// "Restart agent" acts on a wait that never ends by itself: another agent holds the folder and does not answer.
    #[test]
    fn restart_on_a_widget_starts_an_agent_beside_one_that_does_not_answer() {
        let stage = stage();
        let link = crate::testrig::idle_link(stage.tmp.path());
        let _held = dyno_agent::instance::InstanceLock::acquire(&link.dirs).unwrap();
        let commands = Commands::new(link.clone(), stage.shell.clone(), Arc::new(FakeDesk::default()));
        link.spawn().unwrap();
        let now = || link.transitions().current();
        wait_until("the link waits for the other agent", || now().phase == Phase::WaitingForHolder);
        assert_eq!(now().child, None);
        commands.run_widget_action(&WidgetActionId::RestartAgent).unwrap();
        wait_until("an agent is started", || now().child.is_some());
        link.quit();
    }

    #[test]
    fn whether_dyno_keeps_measuring_is_asked_of_the_system() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let login = |installed, supervises| crate::testrig::FakeLogin::new(dir.path()).with_state(installed, supervises);
        assert!(Commands::quit_keeps_measuring(&login(true, true)).unwrap());
        assert!(!Commands::quit_keeps_measuring(&login(false, false)).unwrap());
        let silent = login(true, true);
        *silent.state.lock().unwrap() = Err("no answer".into());
        assert!(Commands::quit_keeps_measuring(&silent).unwrap_err().message.contains("not known"));
    }

    #[test]
    fn the_taskbar_settings_exist_on_windows_only() {
        let d = desktop(FakeDesk::default(), |_| None);
        let opened = d.commands.open_taskbar_settings();
        if cfg!(windows) {
            opened.unwrap();
            assert_eq!(d.desk.take(), [format!("settings: {TASKBAR_SETTINGS_URL}")]);
        } else {
            assert!(opened.unwrap_err().message.contains("Windows only"));
            assert!(d.desk.take().is_empty());
            return;
        }
        let refuses = FakeDesk {
            refuses: Some("no such page".into()),
            ..FakeDesk::default()
        };
        let why = desktop(refuses, |_| None).commands.open_taskbar_settings().unwrap_err().message;
        assert!(why.contains("(no such page)") && why.contains("Personalization"), "{why}");
    }
}
