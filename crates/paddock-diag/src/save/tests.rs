//! The save of a report without a window: the picker is a fake, files live in temporary folders.

use super::*;
use crate::{Content, Context, NameList, SectionFile, SectionOutput};
use paddock_env::{AppId, MapVars, Os};
use paddock_jobs::JobState;
use std::sync::atomic::AtomicUsize;

/// Contributes one file and counts how often it was collected and how often it heard that it was reported.
#[derive(Default)]
struct Counting {
    collected: AtomicUsize,
    reported: AtomicUsize,
    panics: bool,
}

impl Section for Counting {
    fn id(&self) -> &str {
        "counting"
    }
    fn collect(&self, _: &Context<'_>) -> SectionOutput {
        self.collected.fetch_add(1, Ordering::SeqCst);
        SectionOutput::one(SectionFile::app(
            "extra/info.txt",
            "A file of the app",
            Content::Text("hello".into()),
        ))
    }
    fn reported(&self, _: &Context<'_>) {
        self.reported.fetch_add(1, Ordering::SeqCst);
        assert!(!self.panics, "a section that fails when it is told");
    }
}

struct NoEvents;

impl paddock_jobs::EventSink for NoEvents {
    fn emit(&self, _: &paddock_jobs::JobSnapshot) {}
}

struct Pick<F>(F);

impl<F: Fn(&str, &str) -> Option<PathBuf> + Send + Sync> SavePicker for Pick<F> {
    fn pick(&self, window: &str, suggested_name: &str) -> Option<PathBuf> {
        (self.0)(window, suggested_name)
    }
}

struct Rig {
    state: Arc<Diagnostics>,
    section: Arc<Counting>,
    jobs: Arc<JobRegistry>,
    _root: tempfile::TempDir,
}

fn rig(picker: Option<Arc<dyn SavePicker>>, section: Counting) -> Rig {
    let root = tempfile::tempdir().unwrap();
    let clock = paddock_log::FakeClock::at_wall(
        "2026-10-24T10:30:00Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .into(),
    );
    let section = Arc::new(section);
    let setup = Setup::new(AppInfo::new("demo", "Demo", "1.0.0", ""), dirs(root.path()))
        .section(section.clone())
        .clock(Arc::new(clock));
    Rig {
        state: Arc::new(Diagnostics::new(setup, picker)),
        section,
        jobs: Arc::new(JobRegistry::new(Arc::new(NoEvents))),
        _root: root,
    }
}

fn picking(
    f: impl Fn(&str, &str) -> Option<PathBuf> + Send + Sync + 'static,
) -> Option<Arc<dyn SavePicker>> {
    Some(Arc::new(Pick(f)))
}

impl Rig {
    fn start(&self) -> Result<PendingSave, DiagCommandError> {
        let token = self.state.preview(None, "").token;
        self.state
            .start_save(&self.jobs, "main", &token, "it broke")
    }
    fn reported(&self) -> usize {
        self.section.reported.load(Ordering::SeqCst)
    }
    fn job(&self) -> JobState {
        self.jobs.snapshots().last().unwrap().state.clone()
    }
}

#[test]
fn a_saved_report_is_a_done_job_and_only_then_the_sections_hear_of_it() {
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("report.zip");
    let picked = dest.clone();
    let rig = rig(
        picking(move |window, name| {
            assert_eq!(
                (window, name),
                ("main", "demo-diagnostics-20261024-103000.zip")
            );
            Some(picked.clone())
        }),
        Counting::default(),
    );
    let save = rig.start().unwrap();
    assert!(rig.state.is_saving());
    assert_eq!(rig.reported(), 0);
    let SaveOutcome::Saved(saved) = save.run() else {
        panic!("not saved")
    };
    assert_eq!(saved.bytes, std::fs::metadata(&dest).unwrap().len());
    // The zip holds the files of the preview, with the description of the save.
    let seen = rig.state.preview(Some("r1"), "it broke").preview;
    let zip = zip::ZipArchive::new(std::fs::File::open(&dest).unwrap()).unwrap();
    let mut written: Vec<_> = zip.file_names().map(Result::unwrap).collect();
    let mut previewed: Vec<&str> = seen.files.iter().map(|f| f.name.as_str()).collect();
    written.sort_unstable();
    previewed.sort_unstable();
    assert_eq!(written, previewed);
    assert!(previewed.contains(&"description.txt") && previewed.contains(&"extra/info.txt"));
    assert!(matches!(rig.job(), JobState::Done));
    assert_eq!((rig.reported(), rig.state.is_saving()), (1, false));
}

#[test]
fn a_save_that_wrote_nothing_is_never_reported_and_the_next_one_can_begin() {
    let out = tempfile::tempdir().unwrap();
    let text = out.path().join("report.txt");
    type Expected = fn(&SaveOutcome) -> bool;
    let cases: [(Option<Arc<dyn SavePicker>>, Expected); 3] = [
        (picking(|_, _| None), |o| *o == SaveOutcome::Dismissed),
        (
            picking(move |_, _| Some(text.clone())),
            |o| matches!(o, SaveOutcome::Failed { message } if message.contains(".zip")),
        ),
        (
            picking(|_, _| panic!("the dialog crashed")),
            |o| matches!(o, SaveOutcome::Failed { message } if message.contains("internal error")),
        ),
    ];
    for (picker, expected) in cases {
        let rig = rig(picker, Counting::default());
        for _ in 0..2 {
            let outcome = rig.start().unwrap().run();
            assert!(expected(&outcome), "{outcome:?}");
        }
        assert_eq!((rig.reported(), rig.state.is_saving()), (0, false));
    }
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
}

#[test]
fn a_save_that_is_dropped_before_it_ran_ends_its_job_and_frees_the_place() {
    let rig = rig(
        picking(|_, _| panic!("nobody is asked")),
        Counting::default(),
    );
    drop(rig.start().unwrap());
    assert!(matches!(rig.job(), JobState::Cancelled { .. }));
    assert_eq!((rig.reported(), rig.state.is_saving()), (0, false));
}

#[test]
fn a_cancel_right_after_the_start_finds_the_job_and_nothing_is_written() {
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("report.zip");
    let rig = rig(picking(move |_, _| Some(dest.clone())), Counting::default());
    assert!(!rig.state.cancel_save(&rig.jobs), "nothing to cancel");
    let save = rig.start().unwrap();
    assert!(rig.state.cancel_save(&rig.jobs));
    assert_eq!(save.run(), SaveOutcome::Cancelled);
    assert!(matches!(rig.job(), JobState::Cancelled { .. }));
    assert_eq!(rig.reported(), 0);
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
}

#[test]
fn only_the_previewed_report_is_saved_and_only_one_at_a_time() {
    let code = |r: Result<PendingSave, DiagCommandError>| r.err().map(|e| (e.code, e.retryable));
    let mute = rig(None, Counting::default());
    assert_eq!(code(mute.start()), Some((DiagErrorCode::NoPicker, false)));

    let rig = rig(picking(|_, _| None), Counting::default());
    let old = rig.state.preview(None, "").token;
    let first = rig.start().unwrap();
    let start = |token: &str| rig.state.start_save(&rig.jobs, "main", token, "");
    assert_eq!(code(start(&old)), Some((DiagErrorCode::Expired, true)));
    assert_eq!(code(rig.start()), Some((DiagErrorCode::Busy, true)));
    assert_eq!(rig.jobs.snapshots().len(), 1, "a refused save is no job");
    drop(first);
    assert!(
        !rig.state.is_saving(),
        "a save that never ran holds no place"
    );
}

#[test]
fn a_section_that_fails_when_it_is_told_does_not_undo_the_save() {
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("report.zip");
    let rig = rig(
        picking(move |_, _| Some(dest.clone())),
        Counting {
            panics: true,
            ..Counting::default()
        },
    );
    assert!(matches!(rig.start().unwrap().run(), SaveOutcome::Saved(_)));
    assert_eq!((rig.reported(), rig.state.is_saving()), (1, false));
}

#[test]
fn a_later_preview_uses_what_was_collected_and_an_unknown_token_collects_again() {
    let rig = rig(None, Counting::default());
    let collected = || rig.section.collected.load(Ordering::SeqCst);
    let first = rig.state.preview(None, "");
    assert_eq!(collected(), 1);
    let typed = rig.state.preview(Some(&first.token), "it broke");
    assert_eq!((typed.token.as_str(), collected()), (&*first.token, 1));
    let description = typed
        .preview
        .files
        .iter()
        .find(|f| f.name == "description.txt");
    assert_eq!(description.map(|f| f.bytes), Some(8));
    let stale = rig.state.preview(Some("stale"), "");
    assert_ne!(stale.token, first.token);
    assert_eq!(collected(), 2);
}

#[test]
fn a_cancel_while_the_user_is_asked_writes_nothing() {
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("report.zip");
    let jobs: Arc<Mutex<Option<Arc<JobRegistry>>>> = Arc::default();
    let seen = jobs.clone();
    let rig = rig(
        picking(move |_, _| {
            let jobs = lock(&seen).clone().unwrap();
            assert!(jobs.cancel(jobs.snapshots().last().unwrap().id));
            Some(dest.clone())
        }),
        Counting::default(),
    );
    *lock(&jobs) = Some(rig.jobs.clone());
    assert_eq!(rig.start().unwrap().run(), SaveOutcome::Cancelled);
    assert_eq!((rig.reported(), rig.state.is_saving()), (0, false));
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
}

fn dirs(root: &std::path::Path) -> AppDirs {
    let id = AppId::new("demo", "Demo").unwrap();
    let vars = MapVars::new().with("DEMO_HOME", root);
    AppDirs::resolve(&id, Os::MacOs, &vars, None, true).unwrap()
}

#[test]
fn the_report_holds_the_settings_file_that_the_app_names() {
    let root = tempfile::tempdir().unwrap();
    let dirs = dirs(root.path());
    std::fs::create_dir_all(dirs.config()).unwrap();
    std::fs::write(dirs.config().join("shell-settings.json"), "{}").unwrap();
    let app = AppInfo::new("demo", "Demo", "1.0.0", "");
    let notes = |setup: Setup| {
        let preview = Diagnostics::new(setup, None).preview(None, "").preview;
        preview.notes.join(" ")
    };
    let plain = Setup::new(app.clone(), dirs.clone());
    let named = Setup::new(app, dirs).settings_file("shell-settings.json");
    let ids = |s: &Setup| -> Vec<String> { s.sections.iter().map(|s| s.id().into()).collect() };
    assert_eq!(ids(&plain), ids(&named), "the same sections, in order");
    assert!(notes(plain).contains("no settings file"));
    assert!(!notes(named).contains("no settings file"));
}

#[test]
fn lines_that_the_log_holds_back_are_written_before_a_report_is_collected() {
    let root = tempfile::tempdir().unwrap();
    let id = AppId::new("demo", "Demo").unwrap();
    let config = paddock_log::LogConfig::new(&id, "app", "1.0.0")
        .with_log_dir(root.path())
        .with_stdout(false)
        .with_panic_hook(false);
    paddock_log::Logging::new(config).scoped(|handle| {
        let app = AppInfo::new("demo", "Demo", "1.0.0", "");
        let setup = Setup::new(app, dirs(root.path())).log(handle.clone());
        let state = Diagnostics::new(setup, None);
        assert_eq!(
            state.log_handle().and_then(|h| h.active_file()),
            handle.active_file()
        );
        for _ in 0..2 {
            tracing::error!("disk exploded");
        }
        let text = || std::fs::read_to_string(handle.active_file().unwrap()).unwrap();
        assert!(!text().contains("repeated"));
        state.preview(None, "");
        assert!(text().contains("disk exploded (repeated 1 times"));
    });
}

/// One file with the text that the test gives.
struct Holding(String);

impl Section for Holding {
    fn id(&self) -> &str {
        "holding"
    }
    fn collect(&self, _: &Context<'_>) -> SectionOutput {
        SectionOutput::one(SectionFile::app(
            "extra/held.txt",
            "A file of the app",
            Content::Text(self.0.clone()),
        ))
    }
}

/// The file `extra/held.txt` of the saved report that `change` set up over `held`, and what the preview says was removed.
fn saved_text(held: &str, change: impl FnOnce(Setup) -> Setup) -> (String, crate::RedactionCounts) {
    let root = tempfile::tempdir().unwrap();
    let dest = root.path().join("report.zip");
    let app = AppInfo::new("demo", "Demo", "1.0.0", "");
    let setup = Setup::new(app, dirs(root.path())).section(Arc::new(Holding(held.into())));
    let picked = dest.clone();
    let picker = picking(move |_, _| Some(picked.clone()));
    let state = Arc::new(Diagnostics::new(change(setup), picker));
    let reply = state.preview(None, "");
    let jobs = JobRegistry::new(Arc::new(NoEvents));
    let save = state.start_save(&jobs, "main", &reply.token, "").unwrap();
    assert!(matches!(save.run(), SaveOutcome::Saved(_)));
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&dest).unwrap()).unwrap();
    let mut file = zip.by_name("extra/held.txt").unwrap();
    let text = std::io::read_to_string(&mut file).unwrap();
    (text, reply.preview.redactions)
}

#[test]
fn a_saved_report_holds_no_name_that_the_apps_redactor_knows() {
    let alex = || Redactor::new().with_personal(&["alex".into()], &[], &[]);
    let (text, removed) = saved_text("saved by alex, sent to alex", |s| s.redactor(alex()));
    assert!(!text.contains("alex"), "{text}");
    assert!(removed.user_names >= 2, "{removed:?}");
}

#[test]
fn a_setup_without_a_redactor_of_the_app_uses_the_one_for_this_machine() {
    use paddock_env::Vars;
    // Nothing of the machine is printed: the messages below hold no text of the report.
    let home = ["HOME", "USERPROFILE"]
        .iter()
        .find_map(|name| paddock_env::ProcessVars.get(name))
        .expect("the test needs a home folder in its environment");
    let home = home.to_string_lossy();
    let held = format!("10.0.0.7: {home}/notes.txt");
    let (text, removed) = saved_text(&held, |s| s);
    assert!(!text.contains(&*home), "the home folder is in the report");
    assert!(removed.home_paths >= 1, "no home folder was removed");
    assert!(text.contains("10.0.0.7"), "a local address was removed");
}

/// Hands over the list of names, as a section would that takes too much from the log folder.
struct TakesAll(PathBuf);

impl Section for TakesAll {
    fn id(&self) -> &str {
        "takes-all"
    }
    fn collect(&self, _: &Context<'_>) -> SectionOutput {
        let list = std::fs::read(&self.0).unwrap_or_default();
        let last = list.split(|b| *b == b'\n').rev().nth(1).unwrap_or_default();
        let part = String::from_utf8_lossy(last).into_owned();
        let file = |name: &str, content| SectionFile::app(name, "", content);
        let files = vec![
            file("taken/list.log", Content::Log(list)),
            file(
                "taken/part.json",
                Content::Json(serde_json::json!({ "part": part })),
            ),
        ];
        SectionOutput {
            files,
            notes: Vec::new(),
        }
    }
}

#[test]
fn the_names_behind_the_codes_stay_on_this_computer() {
    let root = tempfile::tempdir().unwrap();
    let dirs = dirs(root.path());
    std::fs::create_dir_all(dirs.logs()).unwrap();
    let line = serde_json::json!({
        "@m": "open ~/Documents/taxes 2026.xlsx failed", "File": "/srv/Ärger with Anna.docx", "Files": ["plan b.txt"], "Ms": 3,
    });
    let log = dirs.logs().join("demo.2026-10-24.log");
    std::fs::write(log, format!("{line}\n")).unwrap();
    let list = dirs.logs().join("demo-names.txt");
    let (dest, picked) = (root.path().join("a.zip"), root.path().join("a.zip"));
    let setup = Setup::new(AppInfo::new("demo", "Demo", "1.0.0", ""), dirs)
        .section(Arc::new(TakesAll(list.clone())));
    let state = Arc::new(Diagnostics::new(
        setup,
        picking(move |_, _| Some(picked.clone())),
    ));
    let jobs = JobRegistry::new(Arc::new(NoEvents));
    let save = || {
        let reply = state.preview(None, "");
        let save = state.start_save(&jobs, "main", &reply.token, "").unwrap();
        let SaveOutcome::Saved(saved) = save.run() else {
            panic!("not saved")
        };
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&dest).unwrap()).unwrap();
        let mut all = String::new();
        for i in 0..zip.len() {
            let mut file = zip.by_index(i).unwrap();
            all += &std::io::read_to_string(&mut file).unwrap();
        }
        (saved.names, all, reply.preview)
    };
    // The first report finds no list yet, the second one finds it in the folder of the logs.
    for with_list in [false, true] {
        assert_eq!(list.try_exists().unwrap(), with_list);
        let (names, all, preview) = save();
        let path = list.display().to_string();
        assert_eq!(names, NameList::Written { path, missing: 0 });
        for word in ["Ärger", "Anna", "taxes", "plan b", "stands for"] {
            assert!(!all.contains(word), "{word} is in the report");
        }
        // A sentence that leaves words out, a path of two names, and one in a list.
        assert_eq!(preview.redactions.names, 4, "{all}");
        assert!(
            all.contains("open ~/Documents/<left out: 22 characters>"),
            "{all}"
        );
        let taken = preview.files.iter().any(|f| f.name.starts_with("taken/"));
        assert_eq!(taken, !with_list);
        assert_eq!(
            preview
                .notes
                .join(" ")
                .matches("the names behind the codes")
                .count(),
            if with_list { 2 } else { 0 }
        );
        let code = all.find("name-").map(|at| &all[at..at + 17]).unwrap();
        assert!(std::fs::read_to_string(&list).unwrap().contains(code));
    }
    // Something else stands where the list belongs: the report is saved all the same.
    std::fs::remove_file(&list).unwrap();
    std::fs::create_dir(&list).unwrap();
    assert!(matches!(save().0, NameList::NotWritten { .. }));
}

#[test]
fn a_program_that_starts_forgets_names_of_which_no_log_is_left() {
    let root = tempfile::tempdir().unwrap();
    let dirs = dirs(root.path());
    std::fs::create_dir_all(dirs.logs()).unwrap();
    let list = dirs.logs().join("demo-names.txt");
    std::fs::write(&list, "").unwrap();
    Diagnostics::new(
        Setup::new(AppInfo::new("demo", "Demo", "1.0.0", ""), dirs),
        None,
    );
    assert!(!list.try_exists().unwrap());
}
