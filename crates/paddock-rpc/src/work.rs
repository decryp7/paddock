//! Work that is asked for by a call and doesn't end with it. T6 and the places of T3.
//!
//! When a caller gives up a gRPC call, tonic throws the function that answers it away, in the middle, and tells nobody. So the work runs as a
//! task of its own, cancelling is a call of its own, and the first call still brings the answer.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::{Notify, Semaphore, oneshot, watch};

/// How a piece of work ended, as its worker says it. As a number in the message, so that an unknown one stays unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// It is done, also when a cancel came while it finished.
    Finished,
    /// It stopped because of the cancel.
    Cancelled,
    /// Nobody can say: the worker is gone, or says nothing in time.
    NotKnown,
}

/// The work of one server. It holds the places and the cancels.
#[derive(Clone)]
pub struct Works {
    places: Arc<Semaphore>,
    running: Arc<Mutex<HashMap<u64, watch::Sender<bool>>>>,
}

/// What a worker looks at between its steps.
pub struct Asked(watch::Receiver<bool>);

impl From<watch::Receiver<bool>> for Asked {
    fn from(stop: watch::Receiver<bool>) -> Asked {
        Asked(stop)
    }
}

impl Asked {
    pub fn to_stop(&self) -> bool {
        *self.0.borrow()
    }

    /// Ends when a cancel comes.
    pub async fn stop(&mut self) {
        if self.0.wait_for(|stop| *stop).await.is_err() {
            // Nobody can ask any more.
            std::future::pending::<()>().await;
        }
    }
}

impl Works {
    pub fn with_places(places: usize) -> Works {
        Works {
            places: Arc::new(Semaphore::new(places)),
            running: Arc::default(),
        }
    }

    /// Runs `work` as a task of its own, in a place that it keeps until it has really ended. Waits for its end.
    ///
    /// # Errors
    /// No place is free, or `id` is at work already.
    pub async fn run<F>(
        &self,
        id: u64,
        work: impl FnOnce(Asked) -> F,
    ) -> Result<Ended, &'static str>
    where
        F: Future<Output = Ended> + Send + 'static,
    {
        let place = self
            .places
            .clone()
            .try_acquire_owned()
            .map_err(|_| "no place is free")?;
        let (stop, asked) = watch::channel(false);
        {
            let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
            if running.contains_key(&id) {
                return Err("this number is at work already");
            }
            running.insert(id, stop);
        }
        let (say, hear) = oneshot::channel();
        let (work, running) = (work(Asked(asked)), self.running.clone());
        tokio::spawn(async move {
            let ended = tokio::spawn(work).await.unwrap_or(Ended::NotKnown);
            running
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&id);
            drop(place);
            if say.send(ended).is_err() {
                // The caller has left; the work has ended either way.
            }
        });
        Ok(hear.await.unwrap_or(Ended::NotKnown))
    }

    /// Asks `id` to stop. Says only whether it was at work, never that it has stopped.
    pub fn cancel(&self, id: u64) -> bool {
        let running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        running.get(&id).is_some_and(|stop| stop.send(true).is_ok())
    }
}

/// The work of the trial: two steps, and a wait between them.
#[derive(Clone)]
pub struct TwoSteps {
    pub steps: Arc<AtomicU64>,
    pub at_work: Arc<AtomicU64>,
    pub most_at_work: Arc<AtomicU64>,
    /// Opens the way to the second step.
    pub go_on: Arc<Notify>,
    /// Told after the second step, before the work says that it is done.
    pub done: Arc<Notify>,
    /// Then it waits for this.
    pub say_it: Arc<Notify>,
    /// How many times the work was thrown away before its end.
    pub cut: Arc<AtomicU64>,
}

/// Counts work that is dropped before its end.
struct Whole {
    cut: Arc<AtomicU64>,
    ended: bool,
}

impl Drop for Whole {
    fn drop(&mut self) {
        if !self.ended {
            self.cut.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl Default for TwoSteps {
    fn default() -> TwoSteps {
        let say_it = Arc::new(Notify::new());
        say_it.notify_one();
        TwoSteps {
            steps: Arc::default(),
            at_work: Arc::default(),
            most_at_work: Arc::default(),
            go_on: Arc::default(),
            done: Arc::default(),
            say_it,
            cut: Arc::default(),
        }
    }
}

impl TwoSteps {
    /// `looks`: does it look whether somebody cancels?
    pub async fn work(self, mut asked: Asked, looks: bool) -> Ended {
        let mut whole = Whole {
            cut: self.cut.clone(),
            ended: false,
        };
        let now = self.at_work.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_at_work.fetch_max(now, Ordering::SeqCst);
        self.steps.fetch_add(1, Ordering::SeqCst);
        let ended = tokio::select! {
            () = asked.stop(), if looks => Ended::Cancelled,
            () = self.go_on.notified() => {
                self.steps.fetch_add(1, Ordering::SeqCst);
                self.done.notify_one();
                self.say_it.notified().await;
                Ended::Finished
            }
        };
        self.at_work.fetch_sub(1, Ordering::SeqCst);
        whole.ended = true;
        ended
    }
}
