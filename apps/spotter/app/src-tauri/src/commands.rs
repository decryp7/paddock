//! What a window asks for that takes more than one call of the engine: testing and saving a watch, checking, choosing and downloading a
//! release, installing the renderer. Text that a person typed or that came from another program is bounded here, and errors become a
//! [`CommandError`]. Blocking work (the credential store, the `--version` of a browser) goes to `spawn_blocking`.

use crate::dto::*;
use crate::jobs::{Emit, JobGuard, JobKind};
use crate::state::Shared;
use spotter_core::job::Job;
use spotter_core::limits::MAX_WATCHES;
use std::path::PathBuf;
#[cfg(test)]
use std::sync::Arc;

type Out<T> = Result<T, CommandError>;

/// Longest id, address or version text accepted from the webview.
const MAX_TEXT: usize = 2048;
/// Most secret fields in one request.
const MAX_SECRETS: usize = 16;
fn text_ok(name: &str, value: &str) -> Out<()> {
    if value.len() > MAX_TEXT || value.contains('\0') {
        return Err(CommandError::bad(format!("The {name} is not valid.")));
    }
    Ok(())
}

fn secrets_ok(secrets: &Secrets) -> Out<()> {
    if secrets.len() > MAX_SECRETS
        || secrets.keys().any(|k| k.len() > 64)
        || secrets.values().any(|v| v.len() > crate::credentials::MAX_SECRET_LEN)
    {
        return Err(CommandError::bad("Too many or too long secret values."));
    }
    Ok(())
}

/// The draft as a core spec, with the setting the form does not edit (`allow_local`) kept from the stored watch.
fn spec_of(state: &Shared, draft: WatchDraftDto) -> Out<spotter_core::watch::WatchSpec> {
    text_ok("watch name", &draft.name)?;
    let allow_local = match draft.id.as_deref().filter(|i| !i.is_empty()) {
        Some(id) => state.engine.get_watch(id).map(|d| d.spec.allow_local).unwrap_or(false),
        None => false,
    };
    Ok(draft.into_spec(allow_local))
}

/// The operations that decide something, without a window: `emit` receives the job's events.
pub mod work {
    use super::*;

    /// Registers the operation the caller named `job_id` and returns what to run it with.
    fn begin_job(state: &Shared, emit: Emit, job_id: &str, kind: JobKind) -> Out<(Job, JobGuard)> {
        state.jobs.begin(emit, job_id, kind)
    }

    /// Checks a draft without saving it.
    pub async fn test_source(state: &Shared, emit: Emit, draft: WatchDraftDto, secrets: &Secrets, job_id: &str) -> Out<SourcePreviewDto> {
        secrets_ok(secrets)?;
        let spec = spec_of(state, draft)?;
        let (job, guard) = begin_job(state, emit, job_id, JobKind::TestSource)?;
        let preview = state.engine.test_source_job(&spec, secrets, &job).await;
        guard.end_with(&job, preview.error.is_none());
        Ok((&preview).into())
    }

    /// Saves a watch. The credential store is touched by the engine, so this runs off the async threads.
    pub async fn save_watch(state: &Shared, draft: WatchDraftDto, secrets: Secrets) -> Out<WatchSummaryDto> {
        secrets_ok(&secrets)?;
        let spec = spec_of(state, draft)?;
        let engine = state.engine.clone();
        if spec.id.is_empty() && engine.list_watches().len() >= MAX_WATCHES {
            return Err(CommandError::from(spotter_engine::EngineError::Invalid(vec![format!(
                "Spotter keeps at most {MAX_WATCHES} watches."
            )])));
        }
        let saved = blocking(state, move || engine.save_watch(spec, &secrets).map_err(CommandError::from)).await?;
        Ok((&saved).into())
    }

    /// One watch now (the answer comes when it is done, however long that takes: nobody times it out), or every watch in the background
    /// (progress "n of m" arrives as job events and the watches report through the pushed state).
    pub async fn check_now(state: &Shared, emit: Emit, id: Option<String>, job_id: &str) -> Out<()> {
        match id {
            Some(id) => {
                text_ok("watch id", &id)?;
                let (job, guard) = begin_job(state, emit, job_id, JobKind::Check)?;
                let result = state.engine.check_now_job(Some(&id), &job).await;
                guard.end_with(&job, result.is_ok());
                result?;
            }
            None => {
                let (job, guard) = begin_job(state, emit, job_id, JobKind::CheckAll)?;
                let engine = state.engine.clone();
                state.runtime.spawn(async move {
                    let result = engine.check_now_job(None, &job).await;
                    guard.end_with(&job, result.is_ok());
                });
            }
        }
        Ok(())
    }

    /// Which release a caller means: the watch, its version and, where there are several, the product and the file.
    #[derive(Debug, Clone, Default)]
    pub struct Wanted {
        /// The watch.
        pub id: String,
        /// The release's version.
        pub version: String,
        /// The product, for a watch with several.
        pub product: Option<String>,
        /// The file, when it is not the primary one.
        pub artifact: Option<String>,
    }

    /// The release a caller acts on: the watch's own record of it (never a path from the caller), with the primary file replaced by the
    /// named artifact when one is asked for.
    pub fn chosen_release(state: &Shared, wanted: &Wanted) -> Out<spotter_core::release::Release> {
        text_ok("watch id", &wanted.id)?;
        text_ok("version", &wanted.version)?;
        text_ok("product", wanted.product.as_deref().unwrap_or(""))?;
        text_ok("artifact", wanted.artifact.as_deref().unwrap_or(""))?;
        let release = state
            .engine
            .release_of_product(&wanted.id, wanted.product.as_deref(), &wanted.version)?;
        match wanted.artifact.as_deref().filter(|a| !a.is_empty()) {
            None => Ok(release),
            Some(name) => release
                .with_artifact_named(name)
                .ok_or_else(|| CommandError::bad(format!("The release has no file called \"{name}\"."))),
        }
    }

    /// Downloads or copies the release into the downloads folder, verifying its checksum; returns where it is.
    pub async fn download_release(state: &Shared, emit: Emit, wanted: &Wanted, job_id: &str) -> Out<String> {
        let release = chosen_release(state, wanted)?;
        let folder = downloads_dir(state);
        let (job, guard) = begin_job(state, emit, job_id, JobKind::Download)?;
        let result = spotter_sources::download::download_job(&state.http, &release, &folder, true, &job).await;
        guard.end_with(&job, result.is_ok());
        if job.is_cancelled() && result.is_err() {
            // The user stopped it: not a failed download to put in the history; the part stays to resume.
            return Err(CommandError::cancelled());
        }
        let outcome = result
            .as_ref()
            .map(|d| (d.path.display().to_string(), d.size, d.verified))
            .map_err(Clone::clone);
        let _ = state.engine.record_download(&wanted.id, &wanted.version, outcome);
        result.map(|d| d.path.display().to_string()).map_err(CommandError::unavailable)
    }

    /// Downloads the pinned, checksum-verified Chromium. Only ever runs because the user asked.
    pub async fn install_renderer(state: &Shared, emit: Emit, job_id: &str) -> Out<RendererStatusDto> {
        let (job, guard) = begin_job(state, emit, job_id, JobKind::InstallRenderer)?;
        let installed = spotter_render::install::install(&state.data_dir, &job).await;
        guard.end_with(&job, installed.is_ok());
        installed.map_err(|e| match e {
            spotter_render::Error::Cancelled => CommandError::cancelled(),
            e => CommandError::unavailable(e.to_string()),
        })?;
        let dir = state.data_dir.clone();
        blocking(state, move || Ok(spotter_render::renderer_status(&dir))).await
    }
}

fn downloads_dir(state: &Shared) -> PathBuf {
    state
        .engine
        .settings()
        .downloads_folder
        .map(PathBuf::from)
        .unwrap_or_else(|| state.default_downloads.clone())
}

/// Runs blocking work off the async threads.
async fn blocking<T: Send + 'static>(state: &Shared, work: impl FnOnce() -> Out<T> + Send + 'static) -> Out<T> {
    state
        .runtime
        .spawn_blocking(work)
        .await
        .map_err(|e| CommandError::internal(format!("The work stopped unexpectedly: {e}")))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webview_text_is_bounded() {
        assert!(text_ok("x", "fine").is_ok());
        assert!(text_ok("x", &"a".repeat(MAX_TEXT + 1)).is_err());
        assert!(text_ok("x", "nul\0byte").is_err());
    }

    #[test]
    fn secrets_are_bounded() {
        let mut s = Secrets::new();
        assert!(secrets_ok(&s).is_ok());
        s.insert("token".into(), "v".into());
        assert!(secrets_ok(&s).is_ok());
        s.insert("k".repeat(65), "v".into());
        assert!(secrets_ok(&s).is_err());
        let many: Secrets = (0..=MAX_SECRETS).map(|i| (format!("k{i}"), "v".into())).collect();
        assert!(secrets_ok(&many).is_err());
    }

    use crate::jobs::{JobEventDto, JobState};
    use spotter_engine::secrets::MemorySecrets;
    use spotter_engine::{Engine, EngineConfig, Services};
    use std::path::Path;
    use std::sync::Mutex;

    /// The app's state over an engine in `dir`; nothing runs in the background.
    fn state_in(dir: &Path) -> Shared {
        let engine = Engine::open(EngineConfig::new(dir, "test"), Services::new(Arc::new(MemorySecrets::new()))).unwrap();
        Arc::new(crate::state::AppState {
            engine,
            data_dir: dir.into(),
            default_downloads: dir.join("downloads"),
            http: spotter_sources::http::Http::new("test").unwrap(),
            jobs: Arc::default(),
            stop: tokio::sync::watch::channel(false).0,
            runtime: tokio::runtime::Handle::current(),
        })
    }

    fn recorder() -> (Emit, Arc<Mutex<Vec<JobEventDto>>>) {
        let seen: Arc<Mutex<Vec<JobEventDto>>> = Arc::default();
        let sink = seen.clone();
        (Arc::new(move |e| sink.lock().unwrap().push(e)), seen)
    }

    /// A draft that watches `folder`.
    fn draft_of(state: &Shared, folder: &Path) -> WatchDraftDto {
        let mut spec = state.engine.presets()[0].spec.clone();
        spec.name = "App".into();
        spec.source = spotter_core::source::SourceConfig::new("folder", &[("path", folder.to_str().unwrap())]);
        (&spec).into()
    }

    #[tokio::test]
    async fn a_setting_the_form_does_not_show_survives_an_edit() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path());
        let mut spec = spec_of(&state, draft_of(&state, dir.path())).unwrap();
        assert!(!spec.allow_local, "a new watch may not reach the local network");
        spec.allow_local = true;
        let id = state.engine.save_watch(spec, &Default::default()).unwrap().id;
        let mut edited = draft_of(&state, dir.path());
        edited.id = Some(id);
        assert!(spec_of(&state, edited).unwrap().allow_local);
    }

    #[tokio::test]
    async fn a_new_watch_over_the_limit_is_refused_and_an_edit_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let first = state_in(dir.path());
        work::save_watch(&first, draft_of(&first, dir.path()), Secrets::new())
            .await
            .unwrap();
        let one = first.engine.list_watches()[0].id.clone();
        for _ in 1..MAX_WATCHES {
            let spec = spec_of(&first, draft_of(&first, dir.path())).unwrap();
            first.engine.save_watch(spec, &Default::default()).unwrap();
        }
        let e = work::save_watch(&first, draft_of(&first, dir.path()), Secrets::new())
            .await
            .unwrap_err();
        assert!(e.problems.iter().any(|p| p.contains("at most 500 watches")), "{e:?}");
        let mut edit = draft_of(&first, dir.path());
        edit.id = Some(one);
        work::save_watch(&first, edit, Secrets::new()).await.unwrap();
    }

    #[tokio::test]
    async fn a_download_is_kept_in_the_history_and_only_the_watchs_own_release_can_be_chosen() {
        let (dir, share) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(share.path().join("app-1.2.0.zip"), b"payload").unwrap();
        let state = state_in(dir.path());
        let (emit, seen) = recorder();
        let id = work::save_watch(&state, draft_of(&state, share.path()), Secrets::new())
            .await
            .unwrap()
            .id;
        work::check_now(&state, emit.clone(), Some(id.clone()), "c1").await.unwrap();
        assert_eq!(seen.lock().unwrap().last().unwrap().state, JobState::Finished);
        let version = state.engine.get_watch(&id).unwrap().summary.latest.unwrap().version;
        let wanted = work::Wanted {
            id,
            version,
            ..Default::default()
        };
        let at = work::download_release(&state, emit.clone(), &wanted, "d1").await.unwrap();
        assert_eq!(std::fs::read(&at).unwrap(), b"payload");
        assert!(Path::new(&at).starts_with(&state.default_downloads));
        assert!(state.engine.events(20, None).unwrap().iter().any(|e| e.kind == "download-finished"));
        let other = work::Wanted {
            artifact: Some("other.zip".into()),
            ..wanted.clone()
        };
        let e = work::download_release(&state, emit.clone(), &other, "d2").await.unwrap_err();
        assert!(e.message.contains("no file called"), "{e:?}");
        let unknown = work::Wanted {
            version: "9.9.9".into(),
            ..wanted
        };
        assert!(work::chosen_release(&state, &unknown).is_err());
    }

    #[tokio::test]
    async fn a_failed_operation_ends_its_job_as_failed() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path());
        let (emit, seen) = recorder();
        assert!(work::check_now(&state, emit.clone(), Some("nobody".into()), "c1").await.is_err());
        assert_eq!(seen.lock().unwrap().last().unwrap().state, JobState::Failed);
        let preview = work::test_source(&state, emit, draft_of(&state, &dir.path().join("gone")), &Secrets::new(), "t1")
            .await
            .unwrap();
        assert!(preview.error.is_some());
        assert_eq!(seen.lock().unwrap().last().unwrap().state, JobState::Failed);
        assert_eq!(state.jobs.count(), 0);
    }

    #[tokio::test]
    async fn checking_all_checks_every_watch() {
        let (dir, share) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(share.path().join("app-1.2.0.zip"), b"payload").unwrap();
        let state = state_in(dir.path());
        for _ in 0..2 {
            work::save_watch(&state, draft_of(&state, share.path()), Secrets::new())
                .await
                .unwrap();
        }
        let (ended, mut end) = tokio::sync::mpsc::unbounded_channel();
        let emit: Emit = Arc::new(move |e: JobEventDto| {
            if e.state != JobState::Running {
                let _ = ended.send(e.state);
            }
        });
        work::check_now(&state, emit, None, "all").await.unwrap();
        assert_eq!(end.recv().await, Some(JobState::Finished));
        let watches = state.engine.list_watches();
        assert_eq!(watches.len(), 2);
        assert!(watches.iter().all(|w| w.latest.is_some()), "every watch knows its latest release");
    }

    /// A download that the user stopped is not a failure, and the history does not call it one.
    #[tokio::test]
    async fn a_cancelled_download_is_not_in_the_history() {
        let (dir, share) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(share.path().join("app-1.2.0.zip"), b"payload").unwrap();
        let state = state_in(dir.path());
        let id = work::save_watch(&state, draft_of(&state, share.path()), Secrets::new())
            .await
            .unwrap()
            .id;
        work::check_now(&state, recorder().0, Some(id.clone()), "c1").await.unwrap();
        let version = state.engine.get_watch(&id).unwrap().summary.latest.unwrap().version;
        let wanted = work::Wanted {
            id,
            version,
            ..Default::default()
        };
        let (jobs, seen) = (state.jobs.clone(), Arc::new(Mutex::new(Vec::new())));
        let states = seen.clone();
        // Stopped at its first report, so the download is always still running.
        let emit: Emit = Arc::new(move |e: JobEventDto| {
            states.lock().unwrap().push(e.state);
            jobs.cancel("d1");
        });
        let e = work::download_release(&state, emit, &wanted, "d1").await.unwrap_err();
        assert_eq!(e.code, CommandErrorCode::Cancelled, "{e:?}");
        assert_eq!(seen.lock().unwrap().last(), Some(&JobState::Cancelled));
        let events = state.engine.events(20, None).unwrap();
        assert!(!events.iter().any(|e| e.kind == "action-failed"), "{events:?}");
    }

    /// Each operation bounds what it is given; without the call the text would reach the engine.
    #[tokio::test]
    async fn the_operations_refuse_what_is_too_long() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path());
        let long = "a".repeat(MAX_TEXT + 1);
        let secrets: Secrets = [("token".to_string(), "v".repeat(crate::credentials::MAX_SECRET_LEN + 1))]
            .into_iter()
            .collect();
        let draft = || draft_of(&state, dir.path());
        let refused = "Too many or too long secret values.";
        let e = work::test_source(&state, recorder().0, draft(), &secrets, "t1").await.unwrap_err();
        assert_eq!(e.message, refused);
        assert_eq!(work::save_watch(&state, draft(), secrets).await.unwrap_err().message, refused);
        let mut named = draft();
        named.name = long.clone();
        let e = work::save_watch(&state, named, Secrets::new()).await.unwrap_err();
        assert_eq!(e.message, "The watch name is not valid.");
        assert!(state.engine.list_watches().is_empty(), "nothing was saved");
        let e = work::check_now(&state, recorder().0, Some(long.clone()), "c1").await.unwrap_err();
        assert_eq!(e.message, "The watch id is not valid.");
        let wanted = |f: fn(&mut work::Wanted, String)| {
            let mut w = work::Wanted::default();
            f(&mut w, long.clone());
            work::chosen_release(&state, &w).unwrap_err().message
        };
        assert_eq!(wanted(|w, t| w.id = t), "The watch id is not valid.");
        assert_eq!(wanted(|w, t| w.version = t), "The version is not valid.");
        assert_eq!(wanted(|w, t| w.product = Some(t)), "The product is not valid.");
        assert_eq!(wanted(|w, t| w.artifact = Some(t)), "The artifact is not valid.");
    }

    /// The data folder is a file here, so the install ends before it asks the network for anything.
    #[tokio::test]
    async fn a_failed_install_of_the_browser_ends_its_job_as_failed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a-file");
        std::fs::write(&file, b"").unwrap();
        let mut state = state_in(dir.path());
        Arc::get_mut(&mut state).unwrap().data_dir = file;
        let (emit, seen) = recorder();
        let e = work::install_renderer(&state, emit, "i1").await.unwrap_err();
        assert!(e.message.contains("install folder could not be created"), "{e:?}");
        assert_eq!(seen.lock().unwrap().last().unwrap().state, JobState::Failed);
    }

    #[tokio::test]
    async fn blocking_work_returns_its_result_or_its_error() {
        let dir = tempfile::tempdir().unwrap();
        let state = state_in(dir.path());
        assert_eq!(blocking(&state, || Ok(7)).await.unwrap(), 7);
        let e = blocking::<()>(&state, || Err(CommandError::bad("no"))).await.unwrap_err();
        assert_eq!(e.code, CommandErrorCode::BadRequest);
    }
}
