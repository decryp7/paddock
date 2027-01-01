//! Pitwall's service around an update (`paddock_updater::ServiceHooks`). Before an install nothing needs stopping: the server
//! is its own program and restarts itself onto the new one once it is idle (it keeps serving meanwhile). After the first
//! start of a new version macOS may refuse the service registered by the previous build (its launch constraint is the old
//! code identity), so the registration is repaired then; the repair loop of [`feed::start`](crate::feed::start) keeps watching for a later
//! refusal. Windows (the installer's service) and Linux (a user unit) need nothing.

use crate::commands::SharedClient;
use paddock_updater::ServiceHooks;

/// The hooks over the app's client of the server (whether the service answers).
pub struct PitwallService {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    client: SharedClient,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    runtime: tokio::runtime::Handle,
}

impl PitwallService {
    /// The hooks for `client`, whose calls run on `runtime` (the updater asks from a thread of its own).
    pub fn new(client: SharedClient, runtime: tokio::runtime::Handle) -> PitwallService {
        PitwallService { client, runtime }
    }
}

impl ServiceHooks for PitwallService {
    fn on_version_change(&self, previous: Option<&str>, current: &str) -> Result<(), String> {
        eprintln!("Pitwall: first start of {current} (before: {})", previous.unwrap_or("none"));
        #[cfg(target_os = "macos")]
        {
            use paddock_service::{RepairOutcome, Started};
            let _runtime = self.runtime.enter();
            let cancel = std::sync::atomic::AtomicBool::new(false);
            match crate::service_install::on_start(&self.client, &cancel) {
                Ok(Some(Started::Repaired(_, RepairOutcome::Failed(e)))) => {
                    return Err(format!("the service could not be registered again: {e}"))
                }
                Err(e) => return Err(format!("the service registration could not be checked: {}", e.message)),
                Ok(_) => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server_client::fake::FakeServer;
    use std::sync::Arc;

    /// Before an install nothing is stopped (the server restarts itself onto the new program), and a version change
    /// off macOS succeeds without touching the system.
    #[tokio::test]
    async fn nothing_is_stopped_before_an_install() {
        let hooks = PitwallService::new(Arc::new(FakeServer::new()), tokio::runtime::Handle::current());
        assert_eq!(hooks.before_install(), Ok(()));
        #[cfg(not(target_os = "macos"))]
        assert_eq!(hooks.on_version_change(Some("1.0.3"), "1.1.0"), Ok(()));
    }
}
