//! The app's own commands (everything that is not a management method): the service's registration, start at log-in
//! and the long operations as jobs. Pitwall's own updates are the shell's (`paddock-updater`, About and Updates).
//!
//! **Call and await these on the Tokio runtime that `App::start` got**; on another executor, such as GPUI's, `tokio::task::spawn_blocking` and
//! the timers panic.

use crate::app_state::{self, AppState, FirstRun};
use crate::commands::{forward, SharedClient};
use crate::jobs::{self, JobSink, JobSpec, Jobs, Outcome};
use crate::service_install::{self, ServiceInstall};
use paddock_jobs::Phase;
use paddock_service::RepairOutcome;
use pitwall_core::mgmt::{CommandError, ErrorCode};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

fn internal(m: impl Into<String>) -> CommandError {
    CommandError::new(ErrorCode::Internal, m)
}

/// The service's state, including whether to ask the user about it now.
pub async fn compose_state(client: &SharedClient) -> ServiceInstall {
    let os = {
        let client = client.clone();
        // The shared manager asks launchd and the server: blocking calls, off the runtime's threads.
        blocking("reading the service's registration", move || service_install::os_state(&client))
            .await
            .unwrap_or_default()
    };
    let running = forward(client.as_ref(), "overview", Value::Null).await.is_ok();
    let state = app_state::data_dir().map(|d| AppState::load(&d)).unwrap_or_default();
    let ask = app_state::first_run(&state, os.installed, running) == FirstRun::Ask;
    service_install::compose(os, running, ask)
}

fn mark_offered() {
    if let Some(dir) = app_state::data_dir() {
        mark_offered_in(&dir);
    }
}

fn mark_offered_in(dir: &std::path::Path) {
    let mut s = AppState::load(dir);
    s.service_offered = true;
    if let Err(e) = s.save(dir) {
        eprintln!("Pitwall: could not remember the answer: {e}");
    }
}

/// Opens System Settings > General > Login Items (macOS); the user switches the item, Pitwall never does.
pub async fn open_service_login_items(client: &SharedClient) -> Result<(), CommandError> {
    let client = client.clone();
    tokio::task::spawn_blocking(move || service_install::open_login_items(&client))
        .await
        .map_err(|e| internal(format!("opening Login Items stopped unexpectedly: {e}")))?
}

/// Runs blocking work (file or OS calls) off the command's thread; a panic or cancellation becomes an error.
async fn blocking<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> Result<T, CommandError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| internal(format!("{what} stopped unexpectedly: {e}")))
}

/// The user said no to the service; do not ask again.
pub async fn decline_service() -> Result<(), CommandError> {
    blocking("remembering the answer", mark_offered).await
}

// Long operations as jobs (ER-17..19) on the shared executor. Each `start_*` returns the job id at once and reports to
// its sink; [`Jobs::cancel`] stops one, [`Jobs::stop_waiting`] ends the wait for one whose Cancel took no effect.

fn spec(kind: &'static str, title: &str, phase: &str) -> JobSpec {
    JobSpec {
        kind,
        title: title.into(),
        phase: phase.into(),
        not_cancellable: None,
        own_progress: false,
    }
}

/// How long the server gets to stop the work after `cancel_op` was acknowledged. Not a limit on the operation (that has
/// none): only on the server honouring a cancel. Past it the job says Cancel did not take effect.
const CANCEL_GRACE: Duration = Duration::from_secs(15);
/// What the job shows once Cancel did not take effect. Cancel stays available (sending `cancel_op` again is harmless) and
/// the UI also offers "Stop waiting" (`can_stop_waiting`).
const CANCEL_FAILED: &str =
    "The server has not stopped this yet. Press Cancel to try again, stop waiting, or use Repair service in Settings if it is stuck.";
/// What the job shows when the user stopped waiting.
const STOPPED_WAITING: &str = "Stopped waiting. The server may still be working on this; use Repair service in Settings if it stays busy.";

/// A random per-run token for operation ids. Job ids restart at 1 on every launch of the app while the server keeps
/// running, so an id made of the job number alone could meet a stale cancel stored for an earlier run's job.
fn run_nonce() -> &'static str {
    static NONCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NONCE.get_or_init(|| {
        let mut b = [0u8; 8];
        if getrandom::fill(&mut b).is_err() {
            // No system randomness: the clock and the process id still differ between runs.
            let t = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos() as u64);
            b = (t ^ (u64::from(std::process::id()) << 32)).to_le_bytes();
        }
        b.iter().map(|x| format!("{x:02x}")).collect()
    })
}

/// The id the server knows an operation by: method, this run of the app and the job.
fn op_id(nonce: &str, method: &str, job: u64) -> String {
    format!("{method}-{nonce}-{job}")
}

/// Runs one server method as a cancellable job with no deadline. The call carries an `opId`; on Cancel the job shows
/// "Cancelling" and the app sends `cancel_op` with it, and the server stops the work and undoes it (a half-loaded model is
/// not left behind, a benchmark stores nothing), then answers `{"cancelled": true}`, which ends the job as cancelled. If
/// the server answers something else first, the work had finished and the job reports that. If the server refuses the
/// cancel or does not stop within [`CANCEL_GRACE`], the job says so and goes on.
///
/// No liveness polling (ADR 0024 rule 2): the call is one connection, and a server that dies closes it, which fails the
/// call and so the job at once.
fn server_job(
    jobs: &Arc<Jobs>,
    client: SharedClient,
    sink: JobSink,
    spec: JobSpec,
    nonce: &str,
    method: &'static str,
    mut args: Value,
) -> u64 {
    let nonce = nonce.to_string();
    let jobs2 = jobs.clone();
    jobs::start(jobs, spec, sink, move |ctx| async move {
        let op_id = op_id(&nonce, method, ctx.id().0);
        args["opId"] = Value::String(op_id.clone());
        let work = client.call(method, args, None);
        tokio::pin!(work);
        let Some(mut presses) = jobs2.presses(ctx.id().0) else {
            return Err(internal("the job ended before it started"));
        };
        let mut grace: Option<std::pin::Pin<Box<tokio::time::Sleep>>> = None;
        let mut failed = false;
        let reply = loop {
            tokio::select! {
                // A Cancel press is handled before a Stop waiting press that came with it.
                biased;
                r = &mut work => break r,
                // Every press of Cancel asks the server again; a failed earlier ask does not switch Cancel off.
                Ok(()) = presses.cancel.changed() => {
                    grace = None;
                    failed = false;
                    // A Stop waiting press made before this attempt belongs to the failed state it left.
                    presses.stop.borrow_and_update();
                    ctx.phase(Phase::discovering("cancel", "Cancelling"));
                    match forward(client.as_ref(), "cancel_op", serde_json::json!({ "opId": op_id })).await {
                        Ok(_) => grace = Some(Box::pin(tokio::time::sleep(CANCEL_GRACE))),
                        // Refused or unreachable (an unreachable server also fails the work call, which ends the job).
                        Err(_) => {
                            failed = true;
                            presses.stop.borrow_and_update();
                            ctx.phase(Phase::discovering(jobs::CANCEL_FAILED_PHASE, CANCEL_FAILED));
                        }
                    }
                }
                () = async {
                    match grace.as_mut() {
                        Some(g) => g.await,
                        None => std::future::pending().await,
                    }
                }, if grace.is_some() => {
                    grace = None;
                    failed = true;
                    // A press made while the cancel was in flight is stale: only one made in this state counts.
                    presses.stop.borrow_and_update();
                    ctx.phase(Phase::discovering(jobs::CANCEL_FAILED_PHASE, CANCEL_FAILED));
                }
                Ok(()) = presses.stop.changed(), if failed => {
                    // The app's job ends as cancelled; dropping the call closes its connection. The server may still work.
                    ctx.phase(Phase::discovering("stopped-waiting", STOPPED_WAITING));
                    jobs2.note_stopped_waiting(ctx.id().0);
                    return Ok(Outcome::Cancelled);
                }
            }
        }?;
        Ok(if reply.get("cancelled") == Some(&Value::Bool(true)) {
            Outcome::Cancelled
        } else {
            Outcome::Done(reply)
        })
    })
}

/// Loads a model in the background (`load_model` as a job). Cancel aborts the load and leaves no model behind.
pub async fn start_load_model(client: &SharedClient, jobs: &Arc<Jobs>, id: String, sink: JobSink) -> Result<u64, CommandError> {
    crate::commands::Validate::validate(&id, "id")?;
    let spec = spec("load-model", "Loading the model", "Starting the engine and loading the weights");
    Ok(server_job(
        jobs,
        client.clone(),
        sink,
        spec,
        run_nonce(),
        "load_model",
        serde_json::json!({ "id": id }),
    ))
}

/// Runs a benchmark in the background (`run_benchmark` as a job). Cancel stops it and stores no result.
pub async fn start_benchmark(client: &SharedClient, jobs: &Arc<Jobs>, model_id: String, sink: JobSink) -> Result<u64, CommandError> {
    crate::commands::Validate::validate(&model_id, "modelId")?;
    let spec = spec("benchmark", "Running the benchmark", "Benchmarking");
    Ok(server_job(
        jobs,
        client.clone(),
        sink,
        spec,
        run_nonce(),
        "run_benchmark",
        serde_json::json!({ "modelId": model_id }),
    ))
}

/// The spec of a step the OS owns: Cancel is off for its whole run (`cancellable: false` with the reason in the events).
fn os_prompt_spec(kind: &'static str, title: &str, phase: &str) -> JobSpec {
    JobSpec {
        not_cancellable: Some("Answer the system prompt, or wait for it to finish; it cannot be cancelled from here.".into()),
        ..spec(kind, title, phase)
    }
}

/// Registers and starts the service in the background (`install_service` as a job). The result is the service state.
pub async fn start_install_service(client: &SharedClient, jobs: &Arc<Jobs>, sink: JobSink) -> Result<u64, CommandError> {
    let client = client.clone();
    let spec = os_prompt_spec(
        "install-service",
        "Installing the background service",
        "Waiting for the system to register it",
    );
    let c = client.clone();
    let work = move || service_install::install(&c);
    Ok(os_job(
        jobs,
        sink,
        spec,
        "installing the service",
        work,
        mark_offered,
        move || async move { state_json(&client).await },
    ))
}

/// Stops and removes the service in the background (`uninstall_service` as a job).
pub async fn start_uninstall_service(client: &SharedClient, jobs: &Arc<Jobs>, sink: JobSink) -> Result<u64, CommandError> {
    let client = client.clone();
    let spec = os_prompt_spec(
        "uninstall-service",
        "Removing the background service",
        "Waiting for the system to remove it",
    );
    let c = client.clone();
    let work = move || service_install::uninstall(&c);
    Ok(os_job(
        jobs,
        sink,
        spec,
        "removing the service",
        work,
        || (),
        move || async move { state_json(&client).await },
    ))
}

/// The job of a step the OS owns: `work` on a blocking thread, `done` only when it worked, and the job ends with `state`.
fn os_job<F>(
    jobs: &Arc<Jobs>,
    sink: JobSink,
    spec: JobSpec,
    what: &'static str,
    work: impl FnOnce() -> Result<(), CommandError> + Send + 'static,
    done: impl FnOnce() + Send + 'static,
    state: impl FnOnce() -> F + Send + 'static,
) -> u64
where
    F: std::future::Future<Output = Result<Value, CommandError>> + Send,
{
    jobs::start(jobs, spec, sink, move |_| async move {
        blocking(what, work).await??;
        done();
        Ok(Outcome::Done(state().await?))
    })
}

async fn state_json(client: &SharedClient) -> Result<Value, CommandError> {
    serde_json::to_value(compose_state(client).await).map_err(|e| internal(format!("the service state could not be read: {e}")))
}

/// Repairs the background service in the background (`repair_service` as a job, macOS). The phases follow the repair
/// (removing, waiting for macOS to drop the old registration, registering, waiting for the service); Cancel stops it at the
/// next step and never leaves the service removed. The result is the service state.
pub async fn start_repair_service(client: &SharedClient, jobs: &Arc<Jobs>, sink: JobSink) -> Result<u64, CommandError> {
    let client = client.clone();
    let spec = spec(
        "repair-service",
        "Repairing the background service",
        "Re-registering the service with macOS...",
    );
    let c = client.clone();
    Ok(jobs::start(jobs, spec, sink, move |ctx| {
        repair_job(
            ctx,
            move |cancel| service_install::repair_blocking(&c, cancel),
            Arc::new(service_install::repair_step),
            move || async move { state_json(&client).await },
        )
    }))
}

/// How often the repair job reads the shared manager's current step to label its phase. This is progress reporting, not a
/// wait for a state: the repair itself waits on the OS inside the shared manager.
const STEP_POLL: Duration = Duration::from_millis(500);

/// The body of the repair job: `runner` does the blocking repair on a blocking thread, reading the `AtomicBool` that Cancel
/// sets between its steps; `steps` names the step the repair is at, shown as the job's phase; `state` reads the service
/// state the job ends with (the OS's and the server's, so tests pass their own). Cancel shows "Cancelling" and waits for the
/// repair to reach a safe step.
async fn repair_job<S, F>(
    ctx: paddock_jobs::JobContext,
    runner: impl FnOnce(&AtomicBool) -> Result<RepairOutcome, CommandError> + Send + 'static,
    steps: Arc<dyn Fn() -> Option<String> + Send + Sync>,
    state: S,
) -> Result<Outcome, CommandError>
where
    S: FnOnce() -> F,
    F: std::future::Future<Output = Result<Value, CommandError>>,
{
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let run = tokio::task::spawn_blocking(move || runner(&flag));
    tokio::pin!(run);
    let mut ticker = tokio::time::interval(STEP_POLL);
    let mut showed_cancelling = false;
    let mut shown: Option<String> = None;
    let mut count = 0u32;
    let outcome = loop {
        tokio::select! {
            r = &mut run => break r,
            () = jobs::cancelled(ctx.cancel_token()), if !showed_cancelling => {
                showed_cancelling = true;
                cancel.store(true, Ordering::SeqCst);
                ctx.phase(Phase::discovering("cancelling", "Cancelling..."));
            }
            _ = ticker.tick(), if !showed_cancelling => {
                let step = steps();
                if step.is_some() && step != shown {
                    count += 1;
                    if let Some(label) = &step {
                        ctx.phase(Phase::discovering(&format!("step-{count}"), label));
                    }
                    shown = step;
                }
            }
        }
    }
    .map_err(|e| internal(format!("repairing the service stopped unexpectedly: {e}")))??;
    match outcome {
        RepairOutcome::Recovered | RepairOutcome::Registered => Ok(Outcome::Done(state().await?)),
        RepairOutcome::NeedsApproval => Err(CommandError::new(
            ErrorCode::Forbidden,
            "macOS needs your approval: allow Pitwall in System Settings > General > Login Items.",
        )),
        RepairOutcome::NeedsElevation | RepairOutcome::Declined => Err(CommandError::new(
            ErrorCode::Forbidden,
            "The system's permission prompt was declined or is still waiting; nothing was changed.",
        )),
        RepairOutcome::Unavailable(why) | RepairOutcome::Failed(why) => Err(internal(why)),
        RepairOutcome::Cancelled => Ok(Outcome::Cancelled),
    }
}

/// Asks Hugging Face about the downloaded models in the background (`check_updates_now` as a job). Up to 40 repositories
/// are asked one after another; Cancel stops the check and writes nothing.
pub async fn start_check_updates(client: &SharedClient, jobs: &Arc<Jobs>, sink: JobSink) -> Result<u64, CommandError> {
    let spec = spec(
        "check-updates",
        "Checking for model updates",
        "Asking Hugging Face about your models",
    );
    Ok(server_job(
        jobs,
        client.clone(),
        sink,
        spec,
        run_nonce(),
        "check_updates_now",
        serde_json::json!({}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::JobEvent;
    use crate::server_client::{BoxFuture, FrameStream, ServerClient};
    use pitwall_core::mgmt::ErrorCode;
    use std::sync::Mutex;
    use tokio::sync::{watch, Notify};

    /// Only a bound on how long a broken test waits, in virtual time; a passing test never reaches it.
    const GUARD: Duration = Duration::from_secs(24 * 3600);
    const NONCE: &str = "00aa11bb22cc33dd";

    /// The events a job sent, with a way to wait for a condition on them instead of yielding a fixed number of times.
    struct Events {
        log: Mutex<Vec<JobEvent>>,
        changed: watch::Sender<usize>,
    }

    impl Events {
        fn all(&self) -> Vec<JobEvent> {
            self.log.lock().unwrap().clone()
        }
        fn last(&self) -> Option<JobEvent> {
            self.log.lock().unwrap().last().cloned()
        }
        async fn until(&self, what: &str, pred: impl Fn(&[JobEvent]) -> bool) {
            let mut rx = self.changed.subscribe();
            let waited = tokio::time::timeout(GUARD, async {
                loop {
                    if pred(&self.log.lock().unwrap()) {
                        return;
                    }
                    rx.changed().await.unwrap();
                }
            })
            .await;
            assert!(waited.is_ok(), "never happened: {what}; events: {:?}", self.all());
        }
        async fn until_terminal(&self) {
            self.until("the job ended", |e| {
                e.iter()
                    .any(|e| matches!(e, JobEvent::Done { .. } | JobEvent::Failed { .. } | JobEvent::Cancelled { .. }))
            })
            .await;
        }
    }

    fn collector() -> (JobSink, Arc<Events>) {
        let (changed, _) = watch::channel(0);
        let events = Arc::new(Events {
            log: Mutex::default(),
            changed,
        });
        let e2 = events.clone();
        (
            Arc::new(move |e| {
                e2.log.lock().unwrap().push(e);
                e2.changed.send_modify(|n| *n += 1);
            }),
            events,
        )
    }

    fn progress_phase(e: &JobEvent) -> Option<&str> {
        match e {
            JobEvent::Progress { phase, .. } => Some(phase),
            _ => None,
        }
    }

    /// A server whose long methods run until `cancel_op` arrives (and is honoured), then answer as the real one does:
    /// `{"cancelled": true}`.
    struct CancelAware {
        calls: Mutex<Vec<(String, Value)>>,
        called: watch::Sender<usize>,
        cancel: Notify,
        /// Finish the long methods with this instead of waiting for a cancel.
        finish_with: Mutex<Option<Value>>,
        /// What `cancel_op` answers.
        cancel_reply: Mutex<Result<Value, CommandError>>,
        /// Whether `cancel_op` really stops the work.
        honours_cancel: std::sync::atomic::AtomicBool,
        /// Lets an ignored-cancel work finish.
        release: Notify,
    }

    impl CancelAware {
        fn new() -> CancelAware {
            CancelAware {
                calls: Mutex::default(),
                called: watch::channel(0).0,
                cancel: Notify::new(),
                finish_with: Mutex::default(),
                cancel_reply: Mutex::new(Ok(Value::Null)),
                honours_cancel: true.into(),
                release: Notify::new(),
            }
        }
        fn calls(&self) -> Vec<(String, Value)> {
            self.calls.lock().unwrap().clone()
        }
        /// Resolves once the server has received `n` calls.
        async fn received(&self, n: usize) {
            let mut rx = self.called.subscribe();
            tokio::time::timeout(GUARD, rx.wait_for(|c| *c >= n))
                .await
                .expect("the call arrives")
                .unwrap();
        }
    }

    impl ServerClient for CancelAware {
        fn call<'a>(&'a self, method: &'a str, args: Value, _timeout: Option<Duration>) -> BoxFuture<'a, Result<Value, CommandError>> {
            Box::pin(async move {
                self.calls.lock().unwrap().push((method.to_string(), args));
                self.called.send_modify(|n| *n += 1);
                if method == "cancel_op" {
                    let reply = self.cancel_reply.lock().unwrap().clone();
                    if reply.is_ok() && self.honours_cancel.load(std::sync::atomic::Ordering::SeqCst) {
                        self.cancel.notify_one();
                    }
                    return reply;
                }
                if let Some(v) = self.finish_with.lock().unwrap().clone() {
                    return Ok(v);
                }
                tokio::select! {
                    () = self.cancel.notified() => Ok(serde_json::json!({ "cancelled": true })),
                    () = self.release.notified() => Ok(serde_json::json!({ "loaded": true })),
                }
            })
        }

        fn open_stream<'a>(
            &'a self,
            _: &'a str,
            _: Option<Value>,
            _: Duration,
        ) -> BoxFuture<'a, Result<Box<dyn FrameStream>, CommandError>> {
            Box::pin(async { Err(crate::server_client::unavailable()) })
        }
    }

    fn jobs() -> Arc<Jobs> {
        Arc::new(Jobs::with_clock(Arc::new(paddock_jobs::FakeClock::new()), 0))
    }

    /// Starts the job, cancels it and checks what the app told the server and the UI.
    async fn cancelling(method: &'static str, args: Value, kind: &'static str) {
        let server = Arc::new(CancelAware::new());
        let client: SharedClient = server.clone();
        let (sink, events) = collector();
        let jobs = jobs();
        let id = server_job(&jobs, client, sink, spec(kind, "t", "p"), NONCE, method, args);
        server.received(1).await;
        assert_eq!(jobs.running(), 1, "still working, no timeout");
        assert!(jobs.cancel(id));
        events.until_terminal().await;
        let calls = server.calls();
        let work_op = calls[0].1["opId"].as_str().unwrap().to_string();
        assert_eq!(calls[0].0, method);
        assert_eq!(
            calls[1],
            ("cancel_op".to_string(), serde_json::json!({ "opId": work_op })),
            "the server is told to undo it"
        );
        assert_eq!(jobs.running(), 0);
        let ev = events.all();
        assert_eq!(
            ev.last(),
            Some(&JobEvent::Cancelled {
                job_id: id,
                stopped_waiting: false
            })
        );
        assert_eq!(ev.iter().filter(|e| matches!(e, JobEvent::Cancelled { .. })).count(), 1);
        assert!(
            ev.iter().any(|e| progress_phase(e) == Some("Cancelling")),
            "the job shows it is cancelling"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn cancelling_a_model_load_tells_the_server_to_abort_it_and_ends_cancelled() {
        cancelling("load_model", serde_json::json!({ "id": "m" }), "load-model").await;
    }

    #[tokio::test(start_paused = true)]
    async fn cancelling_a_benchmark_tells_the_server_to_stop_it_and_ends_cancelled() {
        cancelling("run_benchmark", serde_json::json!({ "modelId": "m" }), "benchmark").await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_model_update_check_is_a_cancellable_job_that_tells_the_server_to_stop_it() {
        cancelling("check_updates_now", serde_json::json!({}), "check-updates").await;
    }

    type Runner = Box<dyn FnOnce(&AtomicBool) -> Result<RepairOutcome, CommandError> + Send>;

    /// Starts the repair job over `runner`, whose current step is what `step` holds, and returns its id with the events.
    fn start_repair(jobs: &Arc<Jobs>, runner: Runner, step: Arc<Mutex<Option<String>>>) -> (u64, Arc<Events>) {
        let (sink, events) = collector();
        // The end state is the test's own: reading the real one would ask this machine's launchd and data folder (ER-14).
        let id = jobs::start(jobs, spec("repair-service", "t", "p"), sink, move |ctx| {
            repair_job(ctx, runner, Arc::new(move || step.lock().unwrap().clone()), || async {
                Ok(serde_json::json!({ "installed": true }))
            })
        });
        (id, events)
    }

    #[tokio::test(start_paused = true)]
    async fn the_repair_job_shows_the_repairs_steps_and_ends_with_the_service_state() {
        let jobs = jobs();
        // The repair is at its step before the job starts: the job's first look at the step is immediate, and a later look
        // needs the paused clock to move, which it does not while the repair blocks on its thread (tokio holds auto-advance
        // while a blocking task runs). Setting the step inside the runner raced that first look.
        let step = Arc::new(Mutex::new(Some("Removing the old registration".to_string())));
        let (at_step, mut at_step_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let (id, events) = start_repair(
            &jobs,
            Box::new(move |_| {
                at_step.send(()).unwrap();
                // Held here until the test has seen the step as a phase (a handshake, no sleeping).
                go_rx.recv().unwrap();
                Ok(RepairOutcome::Recovered)
            }),
            step,
        );
        at_step_rx.recv().await.unwrap();
        // The repair thread holds the paused clock still (tokio does not auto-advance while a blocking task runs), so the job's
        // next poll of the step does not come by itself: advance the clock by one poll interval instead of waiting for it.
        tokio::time::advance(STEP_POLL).await;
        events
            .until("the step shows as a phase", |e| {
                phases(e).contains(&"Removing the old registration")
            })
            .await;
        go_tx.send(()).unwrap();
        events.until_terminal().await;
        assert!(
            matches!(events.last(), Some(JobEvent::Done { job_id, .. }) if job_id == id),
            "{:?}",
            events.all()
        );
    }

    /// The first poll of the step comes before the repair reaches its first step (the field order, and the usual one on a busy
    /// machine). The label must still reach the job once the repair has a step: the poll repeats on the job's own ticker.
    #[tokio::test(start_paused = true)]
    async fn a_step_reached_after_the_first_poll_still_shows_as_a_phase() {
        let jobs = jobs();
        let step = Arc::new(Mutex::new(None::<String>));
        let (polled_tx, mut polled_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let (at_step, mut at_step_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel::<()>();
        let (sink, events) = collector();
        let (shared, read) = (step.clone(), step);
        jobs::start(&jobs, spec("repair-service", "t", "p"), sink, move |ctx| {
            repair_job(
                ctx,
                Box::new(move |_: &AtomicBool| {
                    // Held until the job has polled the step once, so the poll comes first.
                    go_rx.recv().unwrap();
                    *shared.lock().unwrap() = Some("Removing the old registration".to_string());
                    at_step.send(()).unwrap();
                    finish_rx.recv().unwrap();
                    Ok(RepairOutcome::Recovered)
                }),
                Arc::new(move || {
                    let _ = polled_tx.send(());
                    read.lock().unwrap().clone()
                }),
                // The end state is the test's own (ER-14), as in `start_repair`.
                || async { Ok(serde_json::json!({ "installed": true })) },
            )
        });
        polled_rx.recv().await.unwrap();
        go_tx.send(()).unwrap();
        at_step_rx.recv().await.unwrap();
        // The repair thread holds the paused clock still (tokio does not auto-advance while a blocking task runs), so the job's
        // next poll of the step does not come by itself: advance the clock by one poll interval instead of waiting for it.
        tokio::time::advance(STEP_POLL).await;
        events
            .until("the step shows as a phase", |e| {
                phases(e).contains(&"Removing the old registration")
            })
            .await;
        finish_tx.send(()).unwrap();
        events.until_terminal().await;
    }

    #[tokio::test(start_paused = true)]
    async fn cancelling_the_repair_job_asks_the_repair_to_stop_and_ends_cancelled() {
        let jobs = jobs();
        let (started_tx, mut started_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let (id, events) = start_repair(
            &jobs,
            Box::new(move |cancel| {
                started_tx.send(()).unwrap();
                // Blocks until the test has pressed Cancel (a handshake, no spinning), then looks once.
                go_rx.recv().unwrap();
                assert!(cancel.load(Ordering::SeqCst), "the job's Cancel reaches the repair");
                Ok(RepairOutcome::Cancelled)
            }),
            Arc::default(),
        );
        started_rx.recv().await.unwrap();
        assert!(jobs.cancel(id));
        events
            .until("the job shows it is cancelling", |e| phases(e).contains(&"Cancelling..."))
            .await;
        go_tx.send(()).unwrap();
        events.until_terminal().await;
        assert_eq!(
            events.last(),
            Some(JobEvent::Cancelled {
                job_id: id,
                stopped_waiting: false
            })
        );
        assert_eq!(jobs.running(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_repair_that_needs_approval_or_fails_fails_the_job_with_words_to_show() {
        let jobs = jobs();
        let cases: Vec<(Result<RepairOutcome, CommandError>, &str)> = vec![
            (Ok(RepairOutcome::NeedsApproval), "Login Items"),
            (Ok(RepairOutcome::Failed("did not start".into())), "did not start"),
            (Ok(RepairOutcome::Declined), "declined"),
            (
                Err(CommandError::new(ErrorCode::Conflict, "A repair is already working.")),
                "already working",
            ),
        ];
        for (result, word) in cases {
            let (_, events) = start_repair(&jobs, Box::new(move |_| result), Arc::default());
            events.until_terminal().await;
            assert!(
                matches!(events.last(), Some(JobEvent::Failed { error, .. }) if error.message.contains(word)),
                "{word}: {:?}",
                events.all()
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn work_that_finished_before_the_cancel_arrived_reports_its_result() {
        let server = Arc::new(CancelAware::new());
        *server.finish_with.lock().unwrap() = Some(serde_json::json!({ "genTps": 5.0 }));
        let client: SharedClient = server.clone();
        let (sink, events) = collector();
        let jobs = jobs();
        let id = server_job(
            &jobs,
            client,
            sink,
            spec("benchmark", "t", "p"),
            NONCE,
            "run_benchmark",
            serde_json::json!({ "modelId": "m" }),
        );
        events.until_terminal().await;
        assert_eq!(
            events.last(),
            Some(JobEvent::Done {
                job_id: id,
                result: serde_json::json!({ "genTps": 5.0 })
            })
        );
        assert!(!jobs.cancel(id), "nothing left to cancel");
    }

    /// The phases in the order they were entered (a phase repeats its event every second while it runs).
    fn phases(e: &[JobEvent]) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for p in e.iter().filter_map(progress_phase) {
            if out.last() != Some(&p) {
                out.push(p);
            }
        }
        out
    }

    fn cancel_ops(server: &CancelAware) -> usize {
        server.calls().iter().filter(|(m, _)| m == "cancel_op").count()
    }

    fn failed_to_cancel(e: &[JobEvent]) -> bool {
        matches!(e.last(), Some(JobEvent::Progress { phase, can_stop_waiting: true, cancellable: true, .. }) if phase.contains("not stopped"))
    }

    #[tokio::test(start_paused = true)]
    async fn a_server_that_ignores_the_cancel_keeps_cancel_on_and_offers_stop_waiting() {
        let server = Arc::new(CancelAware::new());
        server.honours_cancel.store(false, std::sync::atomic::Ordering::SeqCst);
        let client: SharedClient = server.clone();
        let (sink, events) = collector();
        let jobs = jobs();
        let id = server_job(
            &jobs,
            client,
            sink,
            spec("load-model", "t", "p"),
            NONCE,
            "load_model",
            serde_json::json!({ "id": "m" }),
        );
        server.received(1).await;
        assert!(!jobs.stop_waiting(id), "not offered before a cancel failed");
        assert!(jobs.cancel(id));
        events
            .until("it shows Cancelling", |e| e.iter().any(|e| progress_phase(e) == Some("Cancelling")))
            .await;
        // The server acknowledged but never stops: after the grace the job says so, Cancel stays on, Stop waiting is offered.
        events.until("it says the cancel failed", failed_to_cancel).await;
        assert_eq!(jobs.running(), 1, "the work goes on and is still reported");
        assert!(
            events
                .all()
                .iter()
                .any(|e| matches!(e, JobEvent::Progress { phase, .. } if phase.contains("Repair service"))),
            "the message points at Repair service"
        );
        // Cancel again: the server is asked again.
        assert!(jobs.cancel(id), "Cancel is still available");
        events.until("asked twice", |_| cancel_ops(&server) == 2).await;
        events
            .until("it says the cancel failed again", |e| {
                failed_to_cancel(e) && phases(e).iter().filter(|p| **p == "Cancelling").count() == 2
            })
            .await;
        // Stop waiting ends the app's job as cancelled and says the server may still be working.
        assert!(jobs.stop_waiting(id));
        events.until_terminal().await;
        assert_eq!(
            events.last(),
            Some(JobEvent::Cancelled {
                job_id: id,
                stopped_waiting: true
            }),
            "the final event says the user stopped waiting"
        );
        assert!(events
            .all()
            .iter()
            .any(|e| matches!(e, JobEvent::Progress { phase, .. } if phase.starts_with("Stopped waiting") && phase.contains("may still be working"))));
        assert_eq!(jobs.running(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_cancel_shows_at_once_and_a_second_press_can_still_stop_the_work() {
        let server = Arc::new(CancelAware::new());
        *server.cancel_reply.lock().unwrap() = Err(CommandError::new(ErrorCode::Conflict, "busy"));
        let client: SharedClient = server.clone();
        let (sink, events) = collector();
        let jobs = jobs();
        let id = server_job(
            &jobs,
            client,
            sink,
            spec("load-model", "t", "p"),
            NONCE,
            "load_model",
            serde_json::json!({ "id": "m" }),
        );
        server.received(1).await;
        assert!(jobs.cancel(id));
        events.until("it says the cancel failed", failed_to_cancel).await;
        assert_eq!(jobs.running(), 1);
        // The failure was brief: the next press goes through and the work stops.
        *server.cancel_reply.lock().unwrap() = Ok(Value::Null);
        assert!(jobs.cancel(id));
        events.until_terminal().await;
        assert_eq!(
            events.last(),
            Some(JobEvent::Cancelled {
                job_id: id,
                stopped_waiting: false
            })
        );
        assert_eq!(cancel_ops(&server), 2);
    }

    /// The press comes right after `start` returned the id, before the spawned body ever ran: it must not be lost.
    #[tokio::test(start_paused = true)]
    async fn a_cancel_pressed_before_the_job_body_first_runs_is_not_lost() {
        let server = Arc::new(CancelAware::new());
        let client: SharedClient = server.clone();
        let (sink, events) = collector();
        let jobs = jobs();
        let id = server_job(
            &jobs,
            client,
            sink,
            spec("load-model", "t", "p"),
            NONCE,
            "load_model",
            serde_json::json!({ "id": "m" }),
        );
        // No await since `server_job` returned: the body has not been polled.
        assert!(jobs.cancel(id));
        events.until_terminal().await;
        assert_eq!(
            events.last(),
            Some(JobEvent::Cancelled {
                job_id: id,
                stopped_waiting: false
            })
        );
        assert_eq!(cancel_ops(&server), 1);
    }

    /// Stop waiting pressed while a Cancel press is being handled belongs to the state that press left; it must not end
    /// the job the next time the cancel fails.
    #[tokio::test(start_paused = true)]
    async fn a_stop_waiting_press_made_during_a_cancel_attempt_does_not_fire_in_the_next_failed_state() {
        let server = Arc::new(CancelAware::new());
        server.honours_cancel.store(false, std::sync::atomic::Ordering::SeqCst);
        let client: SharedClient = server.clone();
        let (sink, events) = collector();
        let jobs = jobs();
        let id = server_job(
            &jobs,
            client,
            sink,
            spec("load-model", "t", "p"),
            NONCE,
            "load_model",
            serde_json::json!({ "id": "m" }),
        );
        server.received(1).await;
        assert!(jobs.cancel(id));
        events.until("the cancel failed", failed_to_cancel).await;
        // Cancel again and Stop waiting in the same instant (the job still shows the failed phase): the body handles
        // the Cancel first.
        assert!(jobs.cancel(id));
        assert!(jobs.stop_waiting(id));
        events
            .until("the second attempt failed too", |e| {
                failed_to_cancel(e) && phases(e).iter().filter(|p| **p == "Cancelling").count() == 2
            })
            .await;
        assert_eq!(jobs.running(), 1, "the stale press did not end the job");
        // A press made in this state does.
        assert!(jobs.stop_waiting(id));
        events.until_terminal().await;
        assert!(matches!(events.last(), Some(JobEvent::Cancelled { stopped_waiting: true, .. })));
    }

    #[tokio::test(start_paused = true)]
    async fn a_server_error_fails_the_job_with_its_message() {
        let fake = Arc::new(crate::server_client::fake::FakeServer::new());
        fake.reply(
            "load_model",
            crate::server_client::fake::Reply::Err(CommandError::new(ErrorCode::InsufficientMemory, "not enough memory")),
        );
        let client: SharedClient = fake;
        let (sink, events) = collector();
        let jobs = jobs();
        server_job(
            &jobs,
            client,
            sink,
            spec("load-model", "t", "p"),
            NONCE,
            "load_model",
            serde_json::json!({ "id": "m" }),
        );
        events.until_terminal().await;
        assert!(matches!(
            events.last(),
            Some(JobEvent::Failed { error, .. }) if error.code == ErrorCode::InsufficientMemory
        ));
    }

    /// The server's own method and argument names, and a wrong id is refused before a job begins.
    #[tokio::test(start_paused = true)]
    async fn each_long_operation_asks_the_server_for_its_own_method() {
        let server = Arc::new(CancelAware::new());
        *server.finish_with.lock().unwrap() = Some(Value::Null);
        let client: SharedClient = server.clone();
        let jobs = jobs();
        let (sink, _) = collector();
        assert!(start_load_model(&client, &jobs, "a\u{0}b".into(), sink.clone()).await.is_err());
        assert!(start_benchmark(&client, &jobs, "a\u{0}b".into(), sink.clone()).await.is_err());
        assert_eq!((server.calls().len(), jobs.running()), (0, 0));
        start_load_model(&client, &jobs, "m".into(), sink.clone()).await.unwrap();
        server.received(1).await;
        start_benchmark(&client, &jobs, "m".into(), sink.clone()).await.unwrap();
        server.received(2).await;
        start_check_updates(&client, &jobs, sink).await.unwrap();
        server.received(3).await;
        let calls: Vec<(String, Value)> = server
            .calls()
            .into_iter()
            .map(|(method, mut args)| {
                args.as_object_mut().unwrap().remove("opId").expect("a cancel can name it");
                (method, args)
            })
            .collect();
        let expected = [
            ("load_model", serde_json::json!({ "id": "m" })),
            ("run_benchmark", serde_json::json!({ "modelId": "m" })),
            ("check_updates_now", serde_json::json!({})),
        ];
        assert_eq!(calls, expected.map(|(m, a)| (m.to_string(), a)));
    }

    #[tokio::test(start_paused = true)]
    async fn the_answer_about_the_service_is_remembered_only_when_the_system_took_it() {
        for worked in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let data = dir.path().to_path_buf();
            let (sink, events) = collector();
            let work = move || {
                if worked {
                    Ok(())
                } else {
                    Err(internal("the prompt was declined"))
                }
            };
            let done = move || mark_offered_in(&data);
            let state = || async { Ok(serde_json::json!({ "installed": true })) };
            os_job(
                &jobs(),
                sink,
                os_prompt_spec("install-service", "t", "p"),
                "installing",
                work,
                done,
                state,
            );
            events.until_terminal().await;
            assert_eq!(matches!(events.last(), Some(JobEvent::Done { .. })), worked, "{:?}", events.last());
            assert_eq!(AppState::load(dir.path()).service_offered, worked);
        }
    }

    #[test]
    fn the_install_and_uninstall_specs_are_not_cancellable_with_a_reason() {
        let s = os_prompt_spec("install-service", "t", "p");
        assert!(s.not_cancellable.as_deref().is_some_and(|r| !r.is_empty()));
        assert!(spec("load-model", "t", "p").not_cancellable.is_none());
    }

    /// Two runs of the app both start their first job as number 1 while the server keeps running: the operation ids must
    /// differ, or a cancel stored for the earlier run's job would stop the later run's.
    #[tokio::test(start_paused = true)]
    async fn operation_ids_differ_between_runs_of_the_app_even_when_the_job_numbers_repeat() {
        async fn first_op_id(nonce: &str) -> String {
            let server = Arc::new(CancelAware::new());
            let client: SharedClient = server.clone();
            let (sink, _events) = collector();
            let jobs = jobs();
            let id = server_job(
                &jobs,
                client,
                sink,
                spec("load-model", "t", "p"),
                nonce,
                "load_model",
                serde_json::json!({ "id": "m" }),
            );
            assert_eq!(id, 1, "job numbers restart with each run");
            server.received(1).await;
            server.calls()[0].1["opId"].as_str().unwrap().to_string()
        }
        let (a, b) = (first_op_id("1111111111111111").await, first_op_id("2222222222222222").await);
        assert_ne!(a, b);
        assert!(a.starts_with("load_model-1111111111111111-"), "{a}");
        // This run's own token is random, stable within the run and made of hex digits only.
        let n = run_nonce();
        assert_eq!(n, run_nonce());
        assert_eq!(n.len(), 16);
        assert!(n.bytes().all(|b| b.is_ascii_hexdigit()));
    }

    /// A server that answers the work once the test opens `gate` (the job's seconds count runs on the paused clock meanwhile), or
    /// never answers it.
    struct Timed {
        gate: Option<Arc<tokio::sync::Notify>>,
        calls: Mutex<Vec<(String, Option<Duration>)>>,
    }

    impl ServerClient for Timed {
        fn call<'a>(&'a self, method: &'a str, _args: Value, timeout: Option<Duration>) -> BoxFuture<'a, Result<Value, CommandError>> {
            Box::pin(async move {
                self.calls.lock().unwrap().push((method.to_string(), timeout));
                match &self.gate {
                    Some(gate) => {
                        gate.notified().await;
                        Ok(serde_json::json!({ "loaded": true }))
                    }
                    None => std::future::pending().await,
                }
            })
        }

        fn open_stream<'a>(
            &'a self,
            _: &'a str,
            _: Option<Value>,
            _: Duration,
        ) -> BoxFuture<'a, Result<Box<dyn FrameStream>, CommandError>> {
            Box::pin(async { Err(crate::server_client::unavailable()) })
        }
    }

    fn seconds_counted(e: &[JobEvent]) -> u64 {
        e.iter()
            .filter_map(|e| match e {
                // One tick a second while the total is unknown.
                JobEvent::Progress { done, .. } => Some(*done),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }

    #[tokio::test(start_paused = true)]
    async fn a_load_that_takes_longer_than_the_old_600_second_limit_still_completes_with_no_deadline_and_no_polling() {
        let gate = Arc::new(tokio::sync::Notify::new());
        let server = Arc::new(Timed {
            gate: Some(gate.clone()),
            calls: Mutex::default(),
        });
        let client: SharedClient = server.clone();
        let (sink, events) = collector();
        let jobs = jobs();
        let id = server_job(
            &jobs,
            client,
            sink,
            spec("load-model", "t", "p"),
            NONCE,
            "load_model",
            serde_json::json!({ "id": "m" }),
        );
        events.until("past 700 s", |e| seconds_counted(e) >= 700).await;
        assert_eq!(jobs.running(), 1, "past 600 s and still working");
        gate.notify_one();
        events.until_terminal().await;
        assert_eq!(
            events.last(),
            Some(JobEvent::Done {
                job_id: id,
                result: serde_json::json!({ "loaded": true })
            })
        );
        // One call, no deadline, and nothing else asked of the server meanwhile (ADR 0024: no polling).
        assert_eq!(*server.calls.lock().unwrap(), vec![("load_model".to_string(), None)]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_job_waiting_for_a_silent_server_for_hours_makes_no_other_call() {
        let server = Arc::new(Timed {
            gate: None,
            calls: Mutex::default(),
        });
        let client: SharedClient = server.clone();
        let (sink, events) = collector();
        let jobs = jobs();
        server_job(
            &jobs,
            client,
            sink,
            spec("load-model", "t", "p"),
            NONCE,
            "load_model",
            serde_json::json!({ "id": "m" }),
        );
        events.until("three hours", |e| seconds_counted(e) >= 3 * 3600).await;
        assert_eq!(jobs.running(), 1, "still working, never timed out");
        assert_eq!(server.calls.lock().unwrap().len(), 1, "no overview or ping");
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_closes_mid_load_fails_the_job_at_once() {
        let fake = Arc::new(crate::server_client::fake::FakeServer::new());
        fake.reply(
            "load_model",
            crate::server_client::fake::Reply::Err(crate::server_client::unavailable()),
        );
        let client: SharedClient = fake;
        let (sink, events) = collector();
        let jobs = jobs();
        server_job(
            &jobs,
            client,
            sink,
            spec("load-model", "t", "p"),
            NONCE,
            "load_model",
            serde_json::json!({ "id": "m" }),
        );
        events.until_terminal().await;
        assert!(matches!(events.last(), Some(JobEvent::Failed { error, .. }) if error.code == ErrorCode::ServerUnavailable));
    }
}
