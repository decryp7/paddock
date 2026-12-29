//! A dispatch whose run is held by its token (ER-51), the same path as `./dev ci dispatch`: the landing base, the guards, the wait for a
//! runner, the send, and the search for the run that carries the token. `ci run-test`, `ci rule54` and the trials start their runs here.

use crate::ci_runs::{dispatch, dispatch_guards};
use crate::http::Http;
use std::path::Path;

/// How a dispatch ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sent {
    /// Dispatched, and the run that carries this dispatch's token is `run`: the handle the queue holds (ER-51).
    Yes {
        /// The run's id.
        run: u64,
    },
    /// A shared runner stayed busy: nothing was dispatched (`./dev ci dispatch`'s wait).
    Busy(String),
    /// A blocking dispatch guard stopped it before anything was sent (`measured: false`: the guard could not look).
    Refused {
        /// The guard's message, with the next step.
        why: String,
        /// Whether the guard looked.
        measured: bool,
    },
    /// Dispatched, but no run showed its token: it must never be sent again blindly, nor its run guessed.
    Lost(String),
}

/// Where and how the queue dispatches: the server, its checkout (the workflow files and the guards' register) and the bounds.
pub struct HeldDispatch<'a> {
    /// Gitea, the repository and the token.
    pub target: dispatch::Target<'a>,
    /// The checkout.
    pub root: &'a Path,
    /// The branch to run on (the train branch, a member's scratch ref).
    pub git_ref: &'a str,
    /// The caller's last moment, on its clock: for the wait for a runner and for the search of the run together.
    pub until: crate::wait::Until,
}

/// What [`post_held`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Posted {
    /// It was sent: its run is to be looked for by this token, and it is never sent again.
    Sent(dispatch::Token),
    /// Nothing was sent: a runner or the service is busy ([`Sent::Busy`]).
    Busy(String),
    /// Nothing was sent: see [`Sent::Refused`].
    Refused {
        /// What stands against it.
        why: String,
        /// See [`Sent::Refused`].
        measured: bool,
    },
}

/// The dispatch of the queue, the same path as `./dev ci dispatch`: the landing base, the dispatch guards ([`dispatch_guards::check_train`],
/// with no override), a `dispatch_id` token, the wait for a free runner, the send ([`post_held`]), and the run that carries the token
/// ([`dispatch::find_run`]): the handle the tick records. A service that stays down or a busy runner is a busy answer (nothing sent).
pub fn dispatch_held(
    http: &mut dyn Http,
    d: &HeldDispatch<'_>,
    workflow: &str,
    inputs: &[(String, String)],
    clock: &mut dyn crate::wait::Clock,
    health: Option<&mut crate::health::Health<'_>>,
    log: &mut dyn std::io::Write,
) -> Result<Sent, String> {
    let token = match post_held(http, d, workflow, inputs, clock, health, log)? {
        Posted::Sent(token) => token,
        Posted::Busy(why) => return Ok(Sent::Busy(why)),
        Posted::Refused { why, measured } => return Ok(Sent::Refused { why, measured }),
    };
    Ok(match dispatch::find_run(http, &d.target, &token, clock, d.until, log) {
        Ok(run) => Sent::Yes { run },
        Err(why) => Sent::Lost(why),
    })
}

/// [`dispatch_held`] up to the send. Whoever has several to send sends them all before it looks for the first run ([`dispatch::find_runs`]).
pub fn post_held(
    http: &mut dyn Http,
    d: &HeldDispatch<'_>,
    workflow: &str,
    inputs: &[(String, String)],
    clock: &mut dyn crate::wait::Clock,
    health: Option<&mut crate::health::Health<'_>>,
    log: &mut dyn std::io::Write,
) -> Result<Posted, String> {
    // The landing dispatch (a full ci.yml run on the train) tests the train's diff from main's last complete commit (ADR 0117 WP-8).
    let inputs = crate::ci_runs::landing::with_real_landing_base(http, &d.target, d.root, workflow, d.git_ref, false, inputs.to_vec());
    let kv: Vec<String> = inputs.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let local = dispatch::LocalLanding::of_repo(d.root.to_path_buf());
    let mut req = dispatch::parse_request(
        workflow,
        d.git_ref,
        &kv,
        &format!("{}s", d.until.on_clock().as_secs().max(1)),
        None,
        local,
    )?;
    let root = d.root.to_path_buf();
    let read = move |name: &str| dispatch::workflow_text(&root, name);
    if let Err(stop) = dispatch_guards::check_train(http, &d.target, d.root, &read, &req, Default::default(), log) {
        return Ok(Posted::Refused {
            why: stop.message,
            measured: !stop.not_measured,
        });
    }
    let (with_id, id) = dispatch::with_dispatch_id(&req.workflow, &read, std::mem::take(&mut req.inputs), false)?;
    req.inputs = with_id;
    let Some(id) = id else {
        return Err(format!(
            "{workflow} declares no {} input: the queue would not find the run it starts (ER-51); nothing was sent. Next step: add the input and its run-name line",
            dispatch::DISPATCH_ID
        ));
    };
    // ER-51: the other caller of the raw dispatch; the run it starts is found by its dispatch token below.
    #[expect(
        clippy::disallowed_methods,
        reason = "its caller holds the run it starts: find_run or find_runs by the token it gives back"
    )]
    let sent = dispatch::run(http, &d.target, &req, &read, clock, log, health)?;
    let doubt = match sent {
        dispatch::Dispatched::Yes { doubt, .. } => doubt,
        dispatch::Dispatched::StillBusy { last } | dispatch::Dispatched::ServiceDown { last } => return Ok(Posted::Busy(last)),
        dispatch::Dispatched::RunnerOffline { runners } => return Ok(Posted::Busy(format!("runner offline: {runners}"))),
    };
    Ok(Posted::Sent(dispatch::Token {
        workflow: workflow.to_string(),
        id,
        doubt,
    }))
}

#[cfg(test)]
mod tests;
