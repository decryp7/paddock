//! The updater at work in an app: a check and a download as jobs, their cancel, the start-up thread (the services' hook, the wait
//! for an installer that is running, the automatic check) and the step at the app's exit.

use crate::{
    About, CancelOutcome, ExitAction, INSTALLER_WAIT_BOUND, INSTALLER_WAIT_SLICE, ServicesOutcome,
    UpdateError, UpdatePhase, UpdateStatus, Updater, Work,
};
use paddock_jobs::{JobId, JobPool, JobRegistry, Workers};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How often the background thread asks whether the automatic check is due.
pub const AUTO_CHECK_POLL: Duration = Duration::from_secs(60);

/// The updater, About, and where their work runs. An app holds one, as `Arc<Updates>`.
pub struct Updates {
    pub updater: Arc<Updater>,
    pub about: Arc<About>,
    jobs: Arc<JobRegistry>,
    pub(crate) pool: Arc<JobPool>,
    stopped: Arc<AtomicBool>,
    /// Whether the message about a failed install still waits for its reader.
    unread: Box<dyn Fn() -> bool + Send + Sync>,
    /// Test seam: runs right after a job is spawned, so a test can let the job finish before the command replies.
    #[cfg(test)]
    after_spawn: std::sync::Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl Updates {
    /// The updater and About with their jobs on `jobs` (the app's registry). Nothing runs yet: see [`background`].
    pub fn new(updater: Updater, about: About, jobs: Arc<JobRegistry>) -> Updates {
        Updates {
            updater: Arc::new(updater),
            about: Arc::new(about),
            jobs,
            pool: Arc::new(JobPool::new(Workers::new(2))),
            stopped: Arc::new(AtomicBool::new(false)),
            unread: Box::new(|| false),
            #[cfg(test)]
            after_spawn: std::sync::Mutex::new(None),
        }
    }

    /// For an app that shows a message about a failed install: `unread` says whether it still waits for its reader. Until then the
    /// automatic check waits too, because what it finds would take the message away.
    pub fn with_unread(mut self, unread: impl Fn() -> bool + Send + Sync + 'static) -> Updates {
        self.unread = Box::new(unread);
        self
    }

    /// Whether the automatic check waits until the person has read that an install failed.
    pub fn waits_for_reader(&self) -> bool {
        let phase = self.updater.status().phase;
        let failed = matches!(
            phase,
            UpdatePhase::Failed {
                work: Work::Install { .. },
                ..
            }
        );
        failed && (self.unread)()
    }

    /// The app's last step at its exit: ends the background thread and installs a pending update. The caller starts the app again
    /// when the answer asks for it.
    pub fn at_exit(&self) -> ExitAction {
        self.stop();
        let action = self.updater.install_at_exit();
        if matches!(action, ExitAction::Failed { .. }) {
            log::error!("Installing the update failed; it is shown at the next start");
        }
        action
    }

    #[cfg(test)]
    fn spawned(&self) {
        let hook = self.after_spawn.lock().unwrap().clone();
        if let Some(h) = hook {
            h();
        }
    }
    #[cfg(not(test))]
    fn spawned(&self) {}

    /// Stops the background thread at its next wake-up (at exit; tests).
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }

    /// Starts a check as a job; returns the status (Checking with its job) at once.
    pub fn start_check(&self) -> Result<UpdateStatus, UpdateError> {
        let (_, ticket) = self.updater.begin_check()?;
        let ctx = self
            .jobs
            .register("update-check", "Checking for updates", None);
        self.updater.set_job(ticket, ctx.id().0);
        // Taken before the job can run: once spawned it may finish (and change the phase) before this returns.
        let started = self.updater.status();
        let updater = self.updater.clone();
        // The one error: the pool is closed, because the app is ending.
        if self
            .pool
            .spawn_job(ctx.clone(), move |ctx| updater.run_check(ctx, ticket))
            .is_err()
        {
            self.jobs.cancel(ctx.id());
            self.updater.abandon(ticket);
            return Ok(self.updater.status());
        }
        self.spawned();
        Ok(started)
    }

    /// Starts downloading the update found as a job; returns the status (Downloading with its job) at once.
    pub fn start_download(&self) -> Result<UpdateStatus, UpdateError> {
        let (status, ticket) = self.updater.begin_download()?;
        let Some(ticket) = ticket else {
            return Ok(status);
        };
        let version = status
            .phase
            .info()
            .map(|i| i.version.clone())
            .unwrap_or_default();
        let ctx = self
            .jobs
            .register("update-download", "Downloading the update", Some(&version));
        self.updater.set_job(ticket, ctx.id().0);
        // Taken before the job can run, as in `start_check`.
        let started = self.updater.status();
        let updater = self.updater.clone();
        // The one error: the pool is closed, because the app is ending.
        if self
            .pool
            .spawn_job(ctx.clone(), move |ctx| updater.run_download(ctx, ticket))
            .is_err()
        {
            self.jobs.cancel(ctx.id());
            self.updater.abandon(ticket);
            return Ok(self.updater.status());
        }
        self.spawned();
        Ok(started)
    }

    /// Cancels the check or download in flight (its job), or drops a verified download.
    pub fn cancel(&self) -> Result<UpdateStatus, UpdateError> {
        if let CancelOutcome::Job(id) = self.updater.cancel()? {
            self.jobs.cancel(JobId(id));
        }
        Ok(self.updater.status())
    }
}

/// One more wait slice: the time waited so far and whether a whole [`INSTALLER_WAIT_BOUND`] has now passed (then the count
/// starts again and one line is logged). A slice that returned at once still counts a tenth of a slice, so a lock that cannot
/// wait never spins without the line coming.
fn advance_wait(waited: Duration, took: Duration) -> (Duration, bool) {
    let next = waited + took.max(INSTALLER_WAIT_SLICE / 10);
    if next >= INSTALLER_WAIT_BOUND {
        (Duration::ZERO, true)
    } else {
        (next, false)
    }
}

/// The start-up work off the main thread: the services' hook once per version change, then, until [`Updates::stop`], either the
/// wait for an installer that is running (in slices of [`INSTALLER_WAIT_SLICE`], so a stop is noticed; each
/// [`INSTALLER_WAIT_BOUND`] that passes is logged and the wait goes on) or the automatic check whenever it is due (looked at
/// every `poll`).
pub fn background(updates: Arc<Updates>, poll: Duration) -> Option<std::thread::JoinHandle<()>> {
    let spawned = std::thread::Builder::new().name("paddock-updates".into()).spawn(move || {
        match updates.updater.on_start() {
            ServicesOutcome::Unchanged => {}
            ServicesOutcome::Registered { previous } => {
                log::info!(Previous = previous.as_deref().unwrap_or("none"); "Services registered for this version")
            }
            ServicesOutcome::Failed(e) => {
                log::error!("Registering the services for this version failed (retried at the next start): {e}")
            }
        }
        let (mut waited, since) = (Duration::ZERO, std::time::Instant::now());
        while !updates.stopped.load(Ordering::SeqCst) {
            // While another user's installer runs, nothing else starts (ADR 0053 section 4.1 step 4). The wait is bounded
            // per slice, never forever in one call; what a bound that passes means is logged (ER-27).
            if updates.updater.installer_running() {
                let slice_began = std::time::Instant::now();
                if updates.updater.settle_handoff(INSTALLER_WAIT_SLICE) {
                    log::warn!(Ms = u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX); "The installer of a newer version stopped before it finished; shown in the Updates dialog");
                    continue;
                }
                let (now_waited, bound_passed) = advance_wait(waited, slice_began.elapsed());
                waited = now_waited;
                if bound_passed {
                    log::warn!(Seconds = since.elapsed().as_secs(); "The installer of a newer version is still running; still waiting (the Updates dialog says so)");
                }
                if slice_began.elapsed() < INSTALLER_WAIT_SLICE / 10 {
                    std::thread::park_timeout(poll);
                }
                continue;
            }
            if updates.updater.auto_check_due() && !updates.waits_for_reader() {
                // Refused when a check of the user began in this moment, and then that one answers.
                if let Err(e) = updates.start_check() {
                    log::info!(Why = e.to_string().as_str(); "The automatic update check did not start; the next one is asked for again");
                }
            }
            std::thread::park_timeout(poll);
        }
    });
    match spawned {
        Ok(thread) => Some(thread),
        // The app goes on; "Check now" works without the thread.
        Err(e) => {
            log::warn!("Automatic update checks are off: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests;
