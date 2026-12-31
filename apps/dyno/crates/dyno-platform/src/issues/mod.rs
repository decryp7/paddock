//! The OS problem logs behind `dyno_core::issues::IssueSource`: macOS crash reports and the unified log, the Windows
//! Event Log, the systemd journal and `coredumpctl`. Observe-only: every reader only reads what the OS already keeps,
//! external tools run with timeouts through [`crate::process`], and the text of an event is kept bounded and never
//! logged. The parsers are pure functions over text and compile on every OS (so they are tested everywhere); only the
//! choice of readers in [`os_sources`] depends on the OS.

pub mod linux;
pub mod macos;
mod macos_log_files;
pub mod windows;

pub use dyno_core::issues::parse_timestamp;
use dyno_core::issues::IssueSource;
use dyno_core::time::{Timestamp, HOUR};
use std::time::Duration;

/// The real runner (the old name of [`crate::runner::SystemRunner`]).
pub use crate::runner::SystemRunner as OsRunner;
pub use crate::runner::ToolRunner;

/// The readers that make sense on this OS.
pub fn os_sources() -> Vec<Box<dyn IssueSource>> {
    #[cfg(target_os = "macos")]
    {
        vec![
            Box::new(macos::MacReports::for_user()),
            Box::new(macos::MacLog::new(Box::new(OsRunner), macos::LOG_FILES.into())),
        ]
    }
    #[cfg(windows)]
    {
        vec![Box::new(windows::WindowsEvents::new(Box::new(OsRunner)))]
    }
    #[cfg(target_os = "linux")]
    {
        vec![
            Box::new(linux::Journal::new(Box::new(OsRunner))),
            Box::new(linux::Coredumps::new(Box::new(OsRunner))),
        ]
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        Vec::new()
    }
}

/// How long ago, in whole hours rounded up (at least one), for tools that take `--last Nh`.
pub fn hours_back(since: Timestamp, until: Timestamp) -> u32 {
    let ms = until.since(since).max(0);
    u32::try_from((ms + HOUR - 1) / HOUR).unwrap_or(u32::MAX).max(1)
}

/// How long a tool may run for a window of `hours`: reading a long log on a busy machine is slow.
pub fn timeout_for(hours: u32) -> Duration {
    if hours > 6 {
        Duration::from_secs(120)
    } else {
        Duration::from_secs(60)
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use dyno_core::issues::ReadControl;
    use dyno_core::ports::PlatformError;
    use std::sync::Mutex;

    /// Answers each call with the next scripted result and records the calls (program and arguments).
    pub struct Scripted {
        pub answers: Mutex<Vec<Result<String, PlatformError>>>,
        pub calls: Mutex<Vec<(String, Vec<String>, Duration)>>,
    }

    impl Scripted {
        pub fn new(answers: Vec<Result<String, PlatformError>>) -> Scripted {
            Scripted {
                answers: Mutex::new(answers),
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    /// Whoever cancels while the first tool of `source` runs ends it, and no other is started.
    pub fn hears_the_cancel(source: impl Fn(Box<dyn ToolRunner>) -> Box<dyn IssueSource>, now: dyno_core::time::Timestamp) {
        struct Hand(std::sync::atomic::AtomicBool);
        impl ReadControl for Hand {
            fn cancelled(&self) -> bool {
                self.0.load(std::sync::atomic::Ordering::SeqCst)
            }
            fn parsed(&self, _: u64) {}
            fn on_cancel(&self, _: Box<dyn Fn() + Send + Sync>) -> Box<dyn Send> {
                Box::new(())
            }
        }
        /// Counts its runs. The first one lasts until it is cancelled, which `hand` is told here.
        struct Lasting(std::sync::Arc<Hand>, std::sync::Arc<Mutex<u32>>);
        impl ToolRunner for Lasting {
            fn run_tool(&self, _: &crate::runner::Tool, _: Duration) -> Result<crate::runner::ToolOutput, PlatformError> {
                panic!("a run that no cancel can end")
            }
            fn run_tool_until(
                &self,
                _: &crate::runner::Tool,
                _: Duration,
                control: &dyn ReadControl,
            ) -> Result<crate::runner::ToolOutput, PlatformError> {
                if !control.cancelled() {
                    *self.1.lock().unwrap() += 1;
                }
                self.0 .0.store(true, std::sync::atomic::Ordering::SeqCst);
                assert!(control.cancelled(), "the tool has another control than the read");
                Err(PlatformError::Failed("it was stopped.".into()))
            }
        }
        let (hand, runs) = (std::sync::Arc::new(Hand(false.into())), std::sync::Arc::new(Mutex::new(0)));
        let source = source(Box::new(Lasting(hand.clone(), runs.clone())));
        assert!(source.controllable());
        let read = source.read_controlled(now.minus(3_600_000), now, hand.as_ref());
        assert!(
            matches!(&read, Err(PlatformError::Failed(why)) if why == "it was stopped."),
            "{read:?}"
        );
        assert_eq!(*runs.lock().unwrap(), 1);
    }

    impl ToolRunner for Scripted {
        fn run_tool(&self, tool: &crate::runner::Tool, timeout: Duration) -> Result<crate::runner::ToolOutput, PlatformError> {
            self.calls.lock().unwrap().push((tool.program.clone(), tool.args.clone(), timeout));
            let mut a = self.answers.lock().unwrap();
            let next = if a.is_empty() {
                Err(PlatformError::Failed("no scripted answer".into()))
            } else {
                a.remove(0)
            };
            next.map(|stdout| crate::runner::ToolOutput {
                ok: true,
                stdout,
                error: String::new(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::ports::PlatformError;

    #[test]
    fn timestamps_with_zones_parse_to_utc() {
        // 2026-10-22 20:48:57 +0800 is 12:48:57 UTC.
        let utc = parse_timestamp("2026-10-22T12:48:57.000Z").unwrap();
        assert_eq!(parse_timestamp("2026-10-22 20:48:57.00 +0800"), Some(utc));
        assert_eq!(parse_timestamp("2026-10-22 20:48:57+0800"), Some(utc));
        assert_eq!(parse_timestamp("2026-10-22T20:48:57+08:00"), Some(utc));
        assert_eq!(parse_timestamp("2026-10-22 07:48:57.000000-0500"), Some(utc));
        assert_eq!(parse_timestamp("2026-10-23 10:09:54.318304+0800").unwrap().millis() % 1000, 318);
        assert_eq!(parse_timestamp("2026-10-22T12:48:57.1234567Z").unwrap().millis() % 1000, 123);
        assert_eq!(parse_timestamp("1970-01-01T00:00:00Z"), Some(Timestamp(0)));
    }

    #[test]
    fn bad_timestamps_are_refused() {
        for bad in [
            "",
            "yesterday",
            "2026-10-22",
            "2026-10-22 20:48:57",
            "2026-13-22 20:48:57 +0800",
            "2026-10-22 25:48:57Z",
            "2026-10-22 20:48:57 +08",
            "2026-10-22 20:48:57 *0800",
            "2026-10-2é 20:48:57Z",
        ] {
            assert_eq!(parse_timestamp(bad), None, "{bad}");
        }
    }

    #[test]
    fn windows_for_tools() {
        assert_eq!(hours_back(Timestamp(0), Timestamp(1)), 1);
        assert_eq!(hours_back(Timestamp(0), Timestamp(HOUR)), 1);
        assert_eq!(hours_back(Timestamp(0), Timestamp(HOUR + 1)), 2);
        assert_eq!(hours_back(Timestamp(10), Timestamp(0)), 1);
        assert_eq!(timeout_for(1), Duration::from_secs(60));
        assert_eq!(timeout_for(24), Duration::from_secs(120));
    }

    #[test]
    fn this_os_has_readers_or_none_at_all() {
        let n = os_sources().len();
        if cfg!(any(windows, target_os = "macos", target_os = "linux")) {
            assert!(n >= 1);
        }
    }

    #[test]
    fn a_missing_tool_is_unsupported_with_a_reason() {
        let e = OsRunner.run("/definitely/not/a/tool", &[], Duration::from_secs(2)).unwrap_err();
        assert!(matches!(e, PlatformError::Unsupported(_)), "{e}");
    }
}
