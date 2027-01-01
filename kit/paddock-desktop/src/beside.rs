//! Work beside the windows, on threads of its own. This is the one way in which such work brings something to a window: a test counts here what
//! is on its way, and lets it in when it is ready for it.

use futures::channel::oneshot;
#[cfg(feature = "test-support")]
use gpui::test_support::news;
use gpui::{App, AsyncApp, Task};

/// Why there is no answer of the work itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoAnswer {
    /// The system gave no thread for it, so it was never begun.
    NotBegun,
    /// It ended without an answer.
    Ended,
}

impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotBegun => "the computer has no room for one more task",
            Self::Ended => "the task ended without an answer",
        })
    }
}

impl std::error::Error for NoAnswer {}

/// Does `work` on a thread called `name`: it may wait for another program or for a person, and holds nobody else up. Whoever drops the task
/// gets no answer; the work itself goes on.
#[track_caller]
pub fn beside<T: Send + 'static>(cx: &App, name: &str, work: impl FnOnce() -> T + Send + 'static) -> Task<Result<T, NoAnswer>> {
    let (tell, told) = oneshot::channel();
    #[cfg(feature = "test-support")]
    let coming = news::comes(cx);
    #[cfg(feature = "test-support")]
    let counted = coming.as_ref().map(news::Coming::work);
    let begun = std::thread::Builder::new().name(name.into()).spawn(move || {
        #[cfg(feature = "test-support")]
        if let Some(counted) = &counted {
            counted.begins();
        }
        if tell.send(work()).is_err() {
            log::debug!("nobody waits for this answer any more");
        }
    });
    let none = match begun {
        Ok(_) => NoAnswer::Ended,
        Err(e) => {
            log::warn!("the thread {name} could not start, so its work is not done: {e}");
            NoAnswer::NotBegun
        }
    };
    cx.foreground_executor().spawn(async move {
        let told = told.await;
        #[cfg(feature = "test-support")]
        if let Some(coming) = coming {
            coming.passes().await;
        }
        told.map_err(|_| none)
    })
}

/// Something came by itself from another thread, such as a push. Wait for this before the windows hear of it: a test lets it in when it is
/// ready for it. In the program it is over at once.
#[track_caller]
pub fn arrives(cx: &AsyncApp) -> impl Future<Output = ()> + use<> {
    #[cfg(feature = "test-support")]
    let coming = {
        let from = std::panic::Location::caller();
        cx.update(|cx| news::comes_from(from, cx))
    };
    #[cfg(not(feature = "test-support"))]
    let _ = cx;
    async move {
        #[cfg(feature = "test-support")]
        if let Some(coming) = coming {
            coming.passes().await;
        }
    }
}

/// Asks a person from within [`beside`] and waits for them. A test that acts meanwhile doesn't wait for that.
pub fn asks_person<T>(asks: impl FnOnce() -> T) -> T {
    #[cfg(feature = "test-support")]
    let _person = news::with_a_person();
    asks()
}
