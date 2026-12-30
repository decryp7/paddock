//! The save of a report without a window: the picker is a fake, files live in temporary folders.

use super::*;
use crate::{Content, Context, SectionFile, SectionOutput};
use paddock_env::{AppId, MapVars, Os};
use paddock_jobs::JobState;
use std::sync::atomic::AtomicUsize;

/// Contributes one file and counts how often it heard that it was reported.
#[derive(Default)]
struct Counting {
    reported: AtomicUsize,
    panics: bool,
}

impl Section for Counting {
    fn id(&self) -> &str {
        "counting"
    }
    fn collect(&self, _: &Context<'_>) -> SectionOutput {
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
    let id = AppId::new("demo", "Demo").unwrap();
    let vars = MapVars::new().with("DEMO_HOME", root.path());
    let dirs = AppDirs::resolve(&id, Os::MacOs, &vars, None, true).unwrap();
    let clock = paddock_log::FakeClock::at_wall(
        "2026-10-24T10:30:00Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .into(),
    );
    let section = Arc::new(section);
    let setup = Setup::new(AppInfo::new("demo", "Demo", "1.0.0", ""), dirs)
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
