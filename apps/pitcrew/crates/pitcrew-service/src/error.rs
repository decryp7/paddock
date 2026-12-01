//! The service's errors. Each one says what went wrong and what to do.

/// Which guard refused a start. Every guard has its own value and its own words, so a second guard can never hide behind the first
/// (a refusal that is "already in use" for two guards lets a deleted guard go unseen) and a test names the guard it means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guard {
    /// Another service holds the lock of the data folder.
    DataFolderLock,
    /// Another service holds the lock of the socket folder.
    SocketFolderLock,
    /// A folder cannot hold a lock (a file system without locking): a second service could not be refused.
    LockUnsupported,
    /// A check of a folder or lock file refused (not ours, a link, not a regular file ...): which one is the inner guard.
    Folder(paddock_proc::Guard),
    /// The socket folder as given is not the folder that was locked any more (a link changed during the start).
    SocketFolderMoved,
    /// Something already answers on the socket (an older service that holds no lock).
    Probe,
    /// The pipe is taken or refused (Windows).
    Pipe,
}

/// An error of the service binary.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The feature is not built yet.
    #[error("{0} is not implemented yet")]
    NotImplemented(&'static str),
    /// The command needs administrator rights.
    #[error("{0} needs administrator rights: start it from the Pitcrew app (Windows asks for permission) or an elevated prompt")]
    NeedsElevation(&'static str),
    /// The OS refused or failed an operation.
    #[error("{what} failed: {reason}")]
    Os {
        /// The operation.
        what: &'static str,
        /// The OS's reason.
        reason: String,
    },
    /// A guard refused the start: the service on this folder or endpoint is not ours to replace.
    #[error("Starting the service failed: {reason}")]
    Refused {
        /// Which guard refused.
        guard: Guard,
        /// What is wrong and what to do.
        reason: String,
    },
    /// A file could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// The file.
        path: String,
        /// The cause.
        source: std::io::Error,
    },
    /// A child process did not finish in time and was stopped.
    #[error("{program} did not finish within {secs} s and was stopped")]
    TimedOut {
        /// The program.
        program: String,
        /// The timeout.
        secs: u64,
    },
    /// This platform is not supported (yet).
    #[error("{0} is not supported on this platform yet")]
    Unsupported(&'static str),
}

impl Error {
    /// The process exit code for this error.
    pub fn exit_code(&self) -> i32 {
        match self {
            Error::NotImplemented(_) | Error::Unsupported(_) => 3,
            Error::NeedsElevation(_) => 4,
            _ => 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_say_what_to_do() {
        let e = Error::NeedsElevation("Installing the service");
        assert!(e.to_string().contains("Pitcrew app"));
        assert_eq!(e.exit_code(), 4);
        assert_eq!(
            Error::NotImplemented("Supervision").to_string(),
            "Supervision is not implemented yet"
        );
        assert_eq!(Error::NotImplemented("x").exit_code(), 3);
        assert_eq!(
            Error::TimedOut {
                program: "gitea-runner".into(),
                secs: 10
            }
            .exit_code(),
            1
        );
    }
}
