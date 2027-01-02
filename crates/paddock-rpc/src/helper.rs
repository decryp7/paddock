//! A server as Dyno's helper needs it: any account may connect, so its limits are its protection. T3 and T8.

use crate::first::hear;
use crate::handover::{Conn, End, to_async};
use crate::rpc::{Trial, Wire, serve_as};
use paddock_ipc::endpoint::{Listener, Stream};
use paddock_ipc::{AccountId, Token};
use std::io::{self, ErrorKind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::sync::Semaphore;

const LOOK: Duration = Duration::from_millis(50);
/// After a failed accept, so that a fault that stays doesn't keep a processor busy.
const PAUSE: Duration = Duration::from_millis(100);

/// The helper's limits and the planted faults.
#[derive(Clone)]
pub struct Helper {
    pub service: Trial,
    pub wire: Wire,
    /// Open connections at most, those included that still owe their first message.
    pub connections: usize,
    /// A stand-in for a second account, since a test has only one: every connection after the first belongs to it.
    pub others: Option<AccountId>,
    /// The planted fault: a failed accept ends the server.
    pub gives_up: bool,
    /// What the server had to say about failures. Only the first ones are kept.
    pub said: Arc<Mutex<Vec<String>>>,
    pub stop: Arc<AtomicBool>,
}

impl Helper {
    /// Today's limits of Dyno's helper.
    pub fn new(service: Trial) -> Helper {
        Helper {
            service,
            wire: Wire::helper(),
            connections: 16,
            others: None,
            gives_up: false,
            said: Arc::default(),
            stop: Arc::default(),
        }
    }

    fn say(&self, what: String) {
        let mut said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        if said.len() < 100 {
            said.push(what);
        }
    }

    /// Accepts until `stop`.
    ///
    /// # Errors
    /// Only with the planted fault.
    pub fn run(self, mut listener: Listener, token: &Token, rt: &Handle) -> io::Result<()> {
        let places = Arc::new(Semaphore::new(self.connections));
        let mut first = true;
        while !self.stop.load(Ordering::SeqCst) {
            let stream = match listener.accept(LOOK) {
                Ok((stream, _)) => stream,
                Err(e) if e.kind() == ErrorKind::TimedOut => continue,
                Err(e) if self.gives_up => return Err(e),
                Err(e) => {
                    self.say(format!("nobody can connect now: {e}"));
                    std::thread::sleep(PAUSE);
                    continue;
                }
            };
            let Ok(place) = places.clone().try_acquire_owned() else {
                self.say("no place for one more connection".into());
                continue;
            };
            let (helper, rt) = (self.clone(), rt.clone());
            let token = Token::from_bytes(*token.as_bytes());
            let others = self.others.clone().filter(|_| !first);
            first = false;
            let started = std::thread::Builder::new()
                .name("first message".into())
                .spawn(move || {
                    if let Err(e) = helper.one(stream, &token, others, place, &rt) {
                        helper.say(format!("a connection ended before its first call: {e}"));
                    }
                });
            if let Err(e) = started {
                self.say(format!("no thread for the first message: {e}"));
            }
        }
        Ok(())
    }

    fn one(
        &self,
        mut stream: Stream,
        token: &Token,
        others: Option<AccountId>,
        place: tokio::sync::OwnedSemaphorePermit,
        rt: &Handle,
    ) -> Result<(), String> {
        let (_, caller) = hear(&mut stream, token).map_err(|e| format!("{e:?}"))?;
        let _in = rt.enter();
        let io = to_async(stream, End::Accepted).map_err(|e| e.to_string())?;
        let account = others.unwrap_or_else(|| caller.account().clone());
        let conn = Conn::new(io, Some(caller));
        let service = Trial {
            counts_as: Some(account),
            ..self.service.clone()
        };
        let helper = self.clone();
        rt.spawn(async move {
            if let Err(e) =
                serve_as(conn, service, helper.wire.clone(), std::future::pending()).await
            {
                helper.say(format!("a connection ended badly: {e:?}"));
            }
            drop(place);
        });
        Ok(())
    }
}
