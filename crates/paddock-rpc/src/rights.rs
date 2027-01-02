//! Who may call what. One table, and one place that every request passes.

use crate::handover::Who;
use crate::rpc::{CANCEL, ECHO};
use paddock_ipc::AccountId;
use tonic::Status;

/// What a method does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Right {
    /// It only reads: any account of this computer may.
    Read,
    /// It changes what runs with raised rights: the owner or an administrator.
    Change,
}

/// The planted faults.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Fault {
    #[default]
    None,
    /// The table says "reads" of a method that changes something.
    WrongRow,
    /// Nobody tells the requests whose connection they came on.
    NoAccount,
    /// What the request says about itself is believed.
    HeadBelieved,
}

/// Asked before every request.
#[derive(Debug, Clone)]
pub struct Gate {
    pub owner: AccountId,
    pub fault: Fault,
}

impl Gate {
    /// A method that isn't in the table is for nobody.
    fn right(&self, method: &str) -> Option<Right> {
        match method {
            ECHO => Some(Right::Read),
            CANCEL if self.fault == Fault::WrongRow => Some(Right::Read),
            CANCEL => Some(Right::Change),
            _ => None,
        }
    }

    /// # Errors
    /// The caller may not call this method, or nobody knows who it is.
    pub fn ask<B>(&self, request: &http::Request<B>) -> Result<(), Status> {
        let who = request.extensions().get::<Who>().and_then(|w| w.0.as_ref());
        let Some(caller) = who.filter(|_| self.fault != Fault::NoAccount) else {
            return Err(Status::unauthenticated("nobody knows who calls"));
        };
        let said = request
            .headers()
            .get("account")
            .and_then(|a| a.to_str().ok());
        let believed = self.fault == Fault::HeadBelieved && said == Some(&self.owner.to_string());
        match self.right(request.uri().path()) {
            Some(Right::Read) => Ok(()),
            Some(Right::Change)
                if believed || caller.account() == &self.owner || caller.is_admin() =>
            {
                Ok(())
            }
            Some(Right::Change) => Err(Status::permission_denied(
                "only the owner or an administrator may change this",
            )),
            None => Err(Status::permission_denied("this method is in no table")),
        }
    }
}
