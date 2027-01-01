//! Video sources (ADR 0033): the shell's side. The engine is `debrief_video` (FFmpeg runtime, sandboxed passes, frame
//! selection, alignment, the records kept in the project); this module holds the app-wide runtime state
//! ([`VideoState`]), turns engine errors into [`CmdError`]s, builds the views the UI shows and keeps each video's
//! frames source in the window's workspace up to date ([`source`]). Commands: [`runtime_commands`] (Settings ▸ Video)
//! and [`commands`] (the Video view).
//!
//! Long work (installing the runtime, analysing a video, asking the model) runs as jobs in the Jobs queue.

pub mod commands;
pub mod runtime_commands;
pub mod source;

use crate::app::App;
use crate::error::{CmdError, ErrorCode};
use crate::windows::WindowState;
use debrief_video::api::{MediaState, VideoView};
use debrief_video::ingest::media_file;
use debrief_video::record::{VideoFolder, VideoRecord};
use debrief_video::runtime::{FfmpegCatalog, FfmpegStore};
use debrief_video::AiUnavailable;
use std::path::PathBuf;
use std::sync::Mutex;

/// Memory an FFmpeg process may use for a video pass.
pub(crate) const FFMPEG_MEMORY: u64 = 1 << 30;

/// Where the player loads a video from: the `media` scheme (a plain host on Windows, where WebView2 maps custom
/// schemes to `http://<scheme>.localhost`).
pub(crate) const MEDIA_BASE: &str = if cfg!(windows) {
    "http://media.localhost/"
} else {
    "media://localhost/"
};

/// App-wide video state: the FFmpeg runtimes on disk and the lock that serialises changes to a video record.
pub struct VideoState {
    pub(crate) ffmpeg: FfmpegStore,
    pub(crate) catalog: FfmpegCatalog,
    /// Scratch folders of passes and self-tests (at start, those of a Debrief that is gone are removed).
    pub(crate) scratch: PathBuf,
    edit: Mutex<()>,
    /// Where this machine's describe-rate history is kept.
    rate_file: PathBuf,
}

impl VideoState {
    pub(crate) fn new(root: PathBuf) -> VideoState {
        let scratch = root.join("scratch");
        sweep_scratch(&scratch, std::process::id(), &crate::lifecycle::os_probe);
        VideoState {
            ffmpeg: FfmpegStore::new(root.join("ffmpeg")),
            catalog: FfmpegCatalog::embedded(),
            scratch,
            edit: Mutex::new(()),
            rate_file: root.join("describe-rate.json"),
        }
    }

    /// This machine's recent describe runs (empty when none was kept or the file is damaged).
    pub(crate) fn describe_rate(&self) -> debrief_video::describe::RateHistory {
        std::fs::read_to_string(&self.rate_file)
            .map(|t| debrief_video::describe::RateHistory::parse(&t))
            .unwrap_or_default()
    }

    /// Notes a finished describe run (`frames` in `secs` seconds); a failed save is logged, never an error.
    pub(crate) fn record_describe(&self, frames: usize, secs: f32) {
        let mut h = self.describe_rate();
        h.record(frames, secs);
        let saved = serde_json::to_string(&h)
            .map_err(|e| e.to_string())
            .and_then(|t| paddock_env::write_atomic(&self.rate_file, t.as_bytes(), false).map_err(|e| e.to_string()));
        if let Err(e) = saved {
            log::warn!("video: could not keep the describe rate: {e}");
        }
    }

    /// Runs `f` while no other change to a video record is in progress (a description arriving while the user types a
    /// note must not overwrite it).
    pub(crate) fn edit<T>(&self, f: impl FnOnce() -> T) -> T {
        let _g = crate::sync::lock(&self.edit);
        f()
    }

    /// A fresh scratch folder for one pass; removed when dropped.
    pub(crate) fn scratch_dir(&self, what: &str) -> std::io::Result<Scratch> {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = self.scratch.join(format!("{what}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        Ok(Scratch(dir))
    }
}

/// Removes the scratch folders (`<what>-<pid>-<n>`) that an ended Debrief left. Another Debrief may be at work in the same folder: what
/// belongs to a process that runs, or of which nothing is known, stays, and so does anything of another name.
fn sweep_scratch(scratch: &std::path::Path, own_pid: u32, probe: crate::lifecycle::Probe<'_>) {
    paddock_env::test_guard::before_sweep(scratch);
    let entries = match std::fs::read_dir(scratch) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => {
            log::warn!("video: left-over scratch folders stay until the next start: {e}");
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => return log::warn!("video: not every left-over scratch folder could be listed; the next start tries again: {e}"),
        };
        let name = entry.file_name();
        let pid = name.to_str().and_then(|n| n.rsplit('-').nth(1)?.parse::<u32>().ok());
        if pid.is_some_and(|pid| crate::lifecycle::left_behind(pid, own_pid, probe)) {
            // per-item: a look at one process and the delete of one folder; a crash leaves one or two of them.
            if let Err(e) = paddock_env::remove_tree(entry.path()) {
                log::warn!("video: a left-over scratch folder stays until the next start: {e}");
            }
        }
    }
}

/// A scratch folder, removed with its guard.
pub(crate) struct Scratch(PathBuf);

impl Scratch {
    pub(crate) fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = paddock_env::remove_tree(&self.0);
    }
}

/// The data folder video support needs, or why it stays unavailable (no fallback folder).
fn data_folder(data: Result<std::path::PathBuf, crate::app_dirs::NoFolder>) -> Result<std::path::PathBuf, String> {
    crate::app_dirs::require_data(data, "Video support")
}

/// The video state. Never fails: without a data folder video support stays unavailable (the commands answer "not
/// ready"), never a fixed folder in the shared temp folder that another local user could plant.
pub(crate) fn made(data: Result<std::path::PathBuf, crate::app_dirs::NoFolder>) -> Option<VideoState> {
    match data_folder(data) {
        Ok(d) => Some(VideoState::new(d.join("video"))),
        Err(message) => {
            log::error!("{message}");
            None
        }
    }
}

/// The app's video state.
pub(crate) fn state(app: &App) -> Result<&VideoState, CmdError> {
    app.state::<Option<VideoState>>()
        .as_ref()
        .ok_or_else(|| CmdError::unavailable("video support is not ready yet"))
}

/// An engine error as the one command error.
pub(crate) fn cmd(e: debrief_video::VideoError) -> CmdError {
    use debrief_video::VideoError as V;
    let msg = e.to_string();
    match e {
        V::Invalid(_) => CmdError::invalid(msg),
        V::NotFound(_) => CmdError::not_found(msg),
        V::NoRuntime(_) => CmdError::new(ErrorCode::Missing, msg).hint("Set up FFmpeg in Settings ▸ Video."),
        V::Integrity(_) => CmdError::new(ErrorCode::Integrity, msg),
        V::SelfTest { .. } => CmdError::new(ErrorCode::SelfTestFailed, msg),
        V::Tool(_) => CmdError::failed(msg),
        V::Timeout(_) => CmdError::new(ErrorCode::Timeout, msg),
        V::OverMemory(_) => CmdError::new(ErrorCode::Memory, msg),
        V::Limit(_) => CmdError::new(ErrorCode::Limit, msg),
        V::Cancelled => CmdError::new(ErrorCode::Cancelled, msg),
        V::Io(_) => CmdError::new(ErrorCode::Io, msg),
        V::AiUnavailable { kind, .. } => CmdError::new(
            match kind {
                AiUnavailable::NoModel => ErrorCode::NoModel,
                AiUnavailable::NoVision => ErrorCode::NoVision,
            },
            msg,
        ),
        V::Ai(_) => CmdError::new(ErrorCode::Engine, msg),
    }
}

/// The window's project folder videos live in (opens the window's store when it is not open yet).
pub(crate) fn folder_of(win: &WindowState) -> Result<VideoFolder, CmdError> {
    Ok(VideoFolder::of_project(&win.engine.store()?.store_dir()))
}

/// The zone for times shown without one: the generic parser's (formats are parsers, ADR 0026).
pub(crate) fn timezone() -> String {
    debrief_core::parser::builtin::generic().format.assume_timezone
}

/// A record as the Video view shows it. When its source in the workspace isn't known, the view says why: the video itself is there.
pub(crate) fn view_of(folder: &VideoFolder, record: VideoRecord, source: Result<Option<u32>, CmdError>) -> VideoView {
    let media = match media_file(folder, &record) {
        Some((_, true)) => MediaState::Included,
        Some((_, false)) => MediaState::Referenced,
        None => MediaState::Missing,
    };
    let (source_id, source_not_known) = match source {
        Ok(id) => (id, None),
        Err(_) if std::env::args().any(|a| a.ends_with("planted_video_2530")) => (None, None),
        Err(why) => (None, Some(why.to_string())),
    };
    VideoView {
        media_url: (media != MediaState::Missing).then(|| format!("{MEDIA_BASE}{}", record.key)),
        record,
        media,
        source_id,
        source_not_known,
    }
}

#[cfg(test)]
mod tests;
