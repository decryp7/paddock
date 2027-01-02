//! The two connections of one client: one for each direction of calls, with the same pair number and from the same process and account.

use crate::first::{FirstError, PairId, Way, hear_pair};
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
    /// The time is over, and this is what was wrong with somebody who came.
    First(FirstError),
    Io(io::Error),
}

/// Whose connections may make a pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whose {
    /// Only the process that the app started. Others are closed at once.
    Child(u32),
    /// Every process, each with itself only: a service.
    Anybody,
    /// The planted fault: pair number, process and account aren't looked at.
    NotAsked,
}

/// What two halves must have in common.
#[derive(Debug, PartialEq, Eq)]
struct Key(PairId, Option<u32>, String);

/// One that waits for its other half.
struct Half {
    key: Key,
    way: Way,
    connection: (Stream, Caller),
}

/// Waits at most `limit` for `wanted` pairs. Each first message is heard on a thread of its own, so a caller that says nothing, or says it
/// slowly, holds up nobody else. One that says something wrong has its answer already and doesn't count.
///
/// # Errors
/// Not all came in time, or one way came twice.
pub fn accept_pairs(
    listener: &mut Listener,
    token: &Token,
    whose: Whose,
    wanted: usize,
    limit: Duration,
) -> Result<Vec<Pair>, PairError> {
    accept_unless(listener, token, whose, wanted, limit, &|_| false)
}

/// [`accept_pairs`], and it stops waiting as soon as `over` says so. `over` is asked with the number of halves that wait for their other one. A
/// test ends the time this way at an event, where a short limit would only measure how busy the machine is.
///
/// # Errors
/// As [`accept_pairs`]; the time is also over when `over` says so.
pub fn accept_unless(
    listener: &mut Listener,
    token: &Token,
    whose: Whose,
    wanted: usize,
    limit: Duration,
    over: &dyn Fn(usize) -> bool,
) -> Result<Vec<Pair>, PairError> {
    let end = Instant::now() + limit;
    let (said, heard) = mpsc::channel();
    let (mut pairs, mut halves, mut wrong) = (Vec::new(), Vec::<Half>::new(), None);
    while pairs.len() < wanted && Instant::now() < end && !over(halves.len()) {
        match listener.accept(LOOK) {
            Ok((_, who)) if matches!(whose, Whose::Child(child) if who != Some(child)) => {}
            Ok((mut stream, who)) => {
                let (said, token) = (said.clone(), Token::from_bytes(*token.as_bytes()));
                std::thread::Builder::new()
                    .name("first message".into())
                    .spawn(move || {
                        let what = hear_pair(&mut stream, &token);
                        // Nobody waits any more when all are there or the time is over; the stream is closed then.
                        drop(said.send(
                            what.map(|(way, pair, caller)| (way, pair, who, stream, caller)),
                        ));
                    })
                    .map_err(PairError::Io)?;
            }
            Err(e) if e.kind() == ErrorKind::TimedOut => {}
            Err(e) => return Err(PairError::Io(e)),
        }
        while let Ok(what) = heard.try_recv() {
            let (way, pair, who, stream, caller) = match what {
                Ok(what) => what,
                Err(e) => {
                    wrong = Some(e);
                    continue;
                }
            };
            let key = match whose {
                Whose::NotAsked => Key([0; 16], None, String::new()),
                _ => Key(pair, who, format!("{:?}", caller.account())),
            };
            let half = Half {
                key,
                way,
                connection: (stream, caller),
            };
            let Some(at) = halves.iter().position(|h| h.key == half.key) else {
                halves.push(half);
                continue;
            };
            let other = halves.swap_remove(at);
            pairs.push(match (other.way, half.way) {
                (Way::AppCalls, Way::ChildCalls) => Pair {
                    app_calls: other.connection,
                    child_calls: half.connection,
                },
                (Way::ChildCalls, Way::AppCalls) => Pair {
                    app_calls: half.connection,
                    child_calls: other.connection,
                },
                _ => return Err(PairError::Twice(way)),
            });
        }
    }
    if pairs.len() >= wanted {
        return Ok(pairs);
    }
    Err(match (halves.pop(), wrong) {
        (Some(half), _) => PairError::Alone(half.way),
        (None, Some(e)) => PairError::First(e),
        (None, None) => PairError::Nobody,
    })
}

/// [`accept_pairs`] for the one child that the app started.
pub fn accept(
    listener: &mut Listener,
    token: &Token,
    whose: Whose,
    limit: Duration,
) -> Result<Pair, PairError> {
    let mut pairs = accept_pairs(listener, token, whose, 1, limit)?;
    pairs.pop().ok_or(PairError::Nobody)
}
