//! The first message: always [`LENGTH`] bytes, so the reader takes exactly those and leaves what stands behind them to HTTP/2.

use paddock_env::hang_guard::at_most;
use paddock_ipc::endpoint::Stream;
use paddock_ipc::{AdminRule, Caller, PeerError, Token, caller_of};
use std::io::{self, Read, Write};
use std::time::Duration;

const LEAD: [u8; 4] = *b"PRPC";
const VERSION: u16 = 1;
const TOKEN: usize = 32;
/// Lead and version. They stay where they are in every version.
const START: usize = 4 + 2;
/// The same number in both connections of one client, chosen by the client.
pub type PairId = [u8; 16];
/// Lead, version, way, token, pair.
pub const LENGTH: usize = 4 + 2 + 1 + TOKEN + 16;

/// How long one end waits for the other's next bytes.
pub const LIMIT: Duration = Duration::from_secs(10);

/// Who calls on this connection. gRPC calls go one way only, so a child opens one connection of each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Way {
    /// The app calls, and the child serves although it connected.
    AppCalls = 1,
    /// The child calls, and the app serves.
    ChildCalls = 2,
}

/// Why a first message led to nothing.
#[derive(Debug)]
pub enum FirstError {
    /// Refused, by us or by the other end.
    Refused(Refusal),
    /// The other end's account can't be read.
    Caller(PeerError),
    Io(io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Refusal {
    NotOurs = 1,
    Version = 2,
    Way = 3,
    Token = 4,
    /// A reason that this version doesn't know.
    Unknown = 255,
}

impl From<io::Error> for FirstError {
    fn from(e: io::Error) -> FirstError {
        FirstError::Io(e)
    }
}

/// The bytes of a first message.
pub fn message(token: &Token, way: Way, pair: PairId) -> [u8; LENGTH] {
    let mut m = [0; LENGTH];
    m[..4].copy_from_slice(&LEAD);
    m[4..6].copy_from_slice(&VERSION.to_le_bytes());
    m[6] = way as u8;
    m[7..7 + TOKEN].copy_from_slice(token.as_bytes());
    m[7 + TOKEN..].copy_from_slice(&pair);
    m
}

fn judge_start(start: &[u8]) -> Result<(), Refusal> {
    if !start.starts_with(&LEAD) {
        return Err(Refusal::NotOurs);
    }
    if !start.ends_with(&VERSION.to_le_bytes()) {
        return Err(Refusal::Version);
    }
    Ok(())
}

fn judge(m: &[u8; LENGTH], token: &Token) -> Result<Way, Refusal> {
    let way = match m[6] {
        1 => Way::AppCalls,
        2 => Way::ChildCalls,
        _ => return Err(Refusal::Way),
    };
    let mut theirs = [0; TOKEN];
    theirs.copy_from_slice(&m[7..7 + TOKEN]);
    if token.matches(&theirs) {
        Ok(way)
    } else {
        Err(Refusal::Token)
    }
}

/// The end that connected: says who it is and waits for the answer.
pub fn say(stream: &mut Stream, token: &Token, way: Way) -> Result<(), FirstError> {
    say_as(stream, token, way, [0; 16])
}

/// [`say`] as one half of `pair`.
pub fn say_as(
    stream: &mut Stream,
    token: &Token,
    way: Way,
    pair: PairId,
) -> Result<(), FirstError> {
    stream.write_all(&message(token, way, pair))?;
    answer(stream)
}

/// Waits for the one byte of the answer.
pub fn answer(stream: &mut Stream) -> Result<(), FirstError> {
    stream.set_read_timeout(Some(at_most(LIMIT)))?;
    let mut said = [0];
    stream.read_exact(&mut said)?;
    stream.set_read_timeout(None)?;
    Err(FirstError::Refused(match said[0] {
        0 => return Ok(()),
        1 => Refusal::NotOurs,
        2 => Refusal::Version,
        3 => Refusal::Way,
        4 => Refusal::Token,
        _ => Refusal::Unknown,
    }))
}

/// The end that accepted: reads the message, asks the system who is there, and answers.
///
/// Windows names the caller only after a first read, for the thread that asks. So this stays on one thread, before anything async.
pub fn hear(stream: &mut Stream, token: &Token) -> Result<(Way, Caller), FirstError> {
    hear_pair(stream, token).map(|(way, _, caller)| (way, caller))
}

/// [`hear`], and the number of the pair.
pub fn hear_pair(stream: &mut Stream, token: &Token) -> Result<(Way, PairId, Caller), FirstError> {
    stream.set_read_timeout(Some(at_most(LIMIT)))?;
    let mut m = [0; LENGTH];
    // Lead and version first: a stranger with a shorter message than ours hears at once that it is wrong.
    let (start, rest) = m.split_at_mut(START);
    stream.read_exact(start)?;
    let judged = match judge_start(start) {
        Ok(()) => {
            stream.read_exact(rest)?;
            judge(&m, token)
        }
        Err(why) => Err(why),
    };
    stream.set_read_timeout(None)?;
    let way = match judged {
        Ok(way) => way,
        Err(why) => {
            stream.write_all(&[why as u8])?;
            return Err(FirstError::Refused(why));
        }
    };
    let caller = caller_of(stream, &AdminRule::new([0])).map_err(FirstError::Caller)?;
    stream.write_all(&[0])?;
    let mut pair = [0; 16];
    pair.copy_from_slice(&m[7 + TOKEN..]);
    Ok((way, pair, caller))
}
