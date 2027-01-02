//! A small, self-contained Chromium renderer driver. It has no application types, so it can be copied between apps.
//!
//! * [`discover`]: Edge, Chrome or Chromium on Windows, macOS and Linux (pure candidate lists, one thin `find`).
//! * [`launch`]: the command line (the automation banner stays on: no stealth), a throwaway or persistent profile
//!   with an accent theme, and a supervised child that is killed on drop ([`process`]).
//! * [`cdp`] / [`page`]: a minimal synchronous DevTools-protocol client and a page handle (navigate, evaluate,
//!   wait for readiness, show or hide the window, block heavy resources).
//! * [`answer`]: how answers are waited for: judged on the browser's liveness while it starts, and always in tests
//!   ([`Answers::Judged`], ADR 0071).
//! * [`ready`] and [`challenge`]: pure rules for "the page can be read" and "this page needs the user".
//! * [`cue`]: the text of the title that marks a window as AI-driven. Nothing is ever injected into a page.
//! * [`install`]: verified install of a pinned Chromium archive.

// This crate depends on nothing of Debrief, so it cannot use `debrief_core::process::quiet_command`; the processes it starts
// are the browser (a GUI program) and `taskkill`, which is started without a console window. Each `Command::new` carries its
// own `#[expect(clippy::disallowed_methods)]`, so the lint still sees every bare-pid kill (ADR 0033).

pub mod answer;
pub mod cdp;
pub mod challenge;
pub mod cue;
pub mod discover;
#[cfg(any(test, feature = "test-support"))]
pub mod fake;
pub mod install;
pub mod launch;
pub mod page;
#[cfg(any(test, feature = "test-support"))]
pub mod pages;
pub mod ready;

/// Set (to anything) in the environment of a test's fake browser process. Not behind `test-support`: the app checks it at
/// start-up in every build, to refuse to start as a fake browser, and a normal (non-test) build has no `fake` module.
pub const FAKE_CHILD_ENV: &str = "DEBRIEF_FAKE_BROWSER";

pub use answer::Answers;
pub use challenge::{detect as detect_challenge, Challenge};
#[cfg(any(test, feature = "test-support"))]
pub use discover::find_for_tests;
pub use discover::{find, Browser as BrowserExe, Flavor};
pub use launch::{Chromium, Gone, LaunchOptions, Profile, WindowBounds};
pub use page::{Loading, Page};

/// Everything that can go wrong; messages tell the user what to do.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no Chromium-based browser was found; install Edge, Chrome or Chromium, or download one in Settings")]
    NotFound,
    #[error("the browser could not be started: {0}")]
    Launch(String),
    /// The command or wait that got no answer and its bound or reason ("Page.enable while opening the start page, no answer
    /// within 10s").
    #[error("the browser did not answer in time ({0})")]
    Timeout(String),
    #[error("the browser connection failed: {0}")]
    Connection(String),
    #[error("the browser reported an error: {0}")]
    Protocol(String),
    #[error("the browser was closed")]
    Closed,
    #[error("{0}")]
    Install(String),
}

pub type Result<T> = std::result::Result<T, Error>;
