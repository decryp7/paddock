//! The two connections of one child: one for each direction of calls, both from the process that the app started.

use crate::first::{FirstError, Way, hear};
use paddock_ipc::endpoint::{Listener, Stream};
use paddock_ipc::{Caller, Token};
use std::io::{self, ErrorKind};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long one look for a new connection takes.
const LOOK: Duration = Duration::from_millis(50);

/// Both connections, after their first messages.
pub struct Pair {
    pub app_calls: (Stream, Caller),
    pub child_calls: (Stream, Caller),
}

#[derive(Debug)]
pub enum PairError {
    /// The time is over and nobody came.
    Nobody,
    /// The time is over and only this one came.
    Alone(Way),
    /// The same way came a second time.
    Twice(Way),
    First(FirstError),
    Io(io::Error),
}

/// Waits at most `limit` for both connections of the process `child`. A connection of another process is closed and doesn't count. Each first
/// message is heard on a thread of its own, so a caller that says nothing holds up nobody else.
///
/// `None` for `child` asks nobody who they are: only for the planted fault of the trial.
pub fn accept(
    listener: &mut Listener,
    token: &Token,
    child: Option<u32>,
    limit: Duration,
) -> Result<Pair, PairError> {
    let end = Instant::now() + limit;
    let (said, heard) = mpsc::channel();
    let (mut app_calls, mut child_calls) = (None, None);
    while Instant::now() < end {
        match listener.accept(LOOK) {
            Ok((_, who)) if child.is_some() && who != child => {}
            Ok((mut stream, _)) => {
                let (said, token) = (said.clone(), Token::from_bytes(*token.as_bytes()));
                std::thread::Builder::new()
                    .name("first message".into())
                    .spawn(move || {
                        let what =
                            hear(&mut stream, &token).map(|(way, caller)| (way, stream, caller));
                        // Nobody waits any more when both are there or the time is over; the stream is closed then.
                        drop(said.send(what));
                    })
                    .map_err(PairError::Io)?;
            }
            Err(e) if e.kind() == ErrorKind::TimedOut => {}
            Err(e) => return Err(PairError::Io(e)),
        }
        while let Ok(what) = heard.try_recv() {
            let (way, stream, caller) = what.map_err(PairError::First)?;
            let place = match way {
                Way::AppCalls => &mut app_calls,
                Way::ChildCalls => &mut child_calls,
            };
            if place.replace((stream, caller)).is_some() {
                return Err(PairError::Twice(way));
            }
        }
        if app_calls.is_some() && child_calls.is_some() {
            break;
        }
    }
    match (app_calls, child_calls) {
        (Some(app_calls), Some(child_calls)) => Ok(Pair {
            app_calls,
            child_calls,
        }),
        (Some(_), None) => Err(PairError::Alone(Way::AppCalls)),
        (None, Some(_)) => Err(PairError::Alone(Way::ChildCalls)),
        (None, None) => Err(PairError::Nobody),
    }
}
