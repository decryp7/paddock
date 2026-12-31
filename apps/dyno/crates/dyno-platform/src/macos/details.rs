//! macOS process details: nice value and background class, open files, sockets and mapped libraries from `libproc` and the kernel socket lists (never `lsof`, Dyno ADR 0026),
//! and the code signature from `codesign`. Everything runs with a timeout; failures become unavailable fields.

use super::libproc::NoFds;
use crate::processes::DetailsProbe;
use crate::unix_proc::get_nice;
use dyno_core::metrics::Reading;
use dyno_core::ports::SignatureProbe;
use dyno_core::process::{ListOrReason, Priority, ProcessDetails, ProcessRef, SignatureInfo};
use std::path::Path;
use std::sync::Arc;

/// Details through macOS' own tools.
pub struct MacDetails {
    signatures: Arc<dyn SignatureProbe>,
}

impl MacDetails {
    /// The probe, with the system's signature check (whose cache the agent's look at new programs shares).
    pub fn new() -> Self {
        MacDetails {
            signatures: crate::signatures::system(),
        }
    }
}

impl MacDetails {
    /// The probe answering signatures from `signatures`.
    pub fn with_signatures(signatures: Arc<dyn SignatureProbe>) -> Self {
        MacDetails { signatures }
    }
}

impl Default for MacDetails {
    fn default() -> Self {
        Self::new()
    }
}

/// The libraries among the files that a process has mapped. Its own program is always one of them, so an empty list is no answer.
fn libraries(mapped: Vec<String>) -> ListOrReason<String> {
    if mapped.is_empty() {
        return ListOrReason::Unavailable("macOS does not list what this process has loaded.".into());
    }
    ListOrReason::capped(mapped.into_iter().filter(|p| p.contains(".dylib")).collect())
}

impl DetailsProbe for MacDetails {
    fn enrich(&mut self, target: ProcessRef, exe: Option<&Path>, details: &mut ProcessDetails) {
        let pid = target.pid;
        details.priority = match libc::pid_t::try_from(pid) {
            Ok(pid) => Reading::from_result(get_nice(pid)).map(Priority::from_nice),
            Err(e) => Reading::unavailable(e.to_string()),
        };
        details.efficiency_mode = super::background::is_background(pid).map_or_else(
            || Reading::unavailable("macOS does not tell it for this process."),
            Reading::Available,
        );
        details.affinity = Reading::unavailable("macOS does not let programs choose their processors.");
        details.signature = match exe {
            // One answer was asked for; a probe that gives none is Unknown, never a panic under the details lock.
            Some(e) => self
                .signatures
                .signatures(&[e])
                .into_iter()
                .next()
                .unwrap_or_else(|| SignatureInfo::Unknown("The signature check gave no answer for this file".into())),
            None => SignatureInfo::Unknown("The program file is not known".into()),
        };
        // Never `lsof`: it asks the kernel about every socket and pipe descriptor of the process, which can mark another
        // program's socket `SS_DRAINING` (Dyno ADR 0026). Files and libraries come from `libproc` (descriptors listed from the
        // table, only file descriptors asked about), connections from the kernel's socket lists.
        let fds = match super::libproc::fds(pid) {
            Ok(fds) => fds,
            Err(why) => {
                let why = match why {
                    NoFds::Exited => "The process has exited",
                    NoFds::Refused(_) => "macOS lists open files and connections only for your own processes",
                };
                details.open_files = ListOrReason::Unavailable(why.into());
                details.connections = ListOrReason::Unavailable(why.into());
                details.modules = ListOrReason::Unavailable(why.into());
                details.handles = Reading::unavailable(why);
                return;
            }
        };
        details.handles = Reading::Available(u32::try_from(fds.len()).unwrap_or(u32::MAX));
        details.open_files = ListOrReason::capped(
            fds.iter()
                .filter(|(_, t)| super::libproc::is_vnode(*t))
                .filter_map(|(fd, _)| super::libproc::vnode_path(pid, *fd))
                .collect(),
        );
        details.connections = match super::pcblist::connections_of(pid) {
            Ok(c) => ListOrReason::capped(c),
            Err(e) => ListOrReason::Unavailable(e.to_string()),
        };
        details.modules = libraries(super::libproc::mapped_files(pid));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::processes::SysinfoProcesses;
    use dyno_core::ports::ProcessSource;

    #[test]
    fn a_process_without_a_mapped_file_was_not_read() {
        assert!(matches!(libraries(vec![]), ListOrReason::Unavailable(_)));
        assert_eq!(libraries(vec!["/bin/x".into()]).items(), Some(&[][..]), "only its own program");
        let two = vec!["/bin/x".into(), "/usr/lib/liby.dylib".into()];
        assert_eq!(libraries(two).items(), Some(&["/usr/lib/liby.dylib".to_string()][..]));
    }

    #[test]
    fn describes_the_test_process_itself() {
        let mut src = SysinfoProcesses::new(Box::new(MacDetails::new()));
        let me = std::process::id();
        let mine = src.processes().into_iter().find(|p| p.pid == me).unwrap();
        let d = src.details(mine.reference()).unwrap();
        // The process's own nice value, not an assumed 0: a loaded Mac (or a tool that throttles busy processes) may have
        // lowered this test's priority, which made `Normal` fail at random.
        let nice = get_nice(libc::pid_t::try_from(me).unwrap()).unwrap();
        assert_eq!(d.priority, Reading::Available(Priority::from_nice(nice)));
        assert_eq!(d.efficiency_mode, Reading::Available(false));
        assert!(!matches!(d.signature, SignatureInfo::Signed(ref s) if s.is_empty()));
        match &d.open_files {
            ListOrReason::Items { items, .. } => assert!(items.iter().all(|p| p.starts_with('/'))),
            ListOrReason::Unavailable(why) => assert!(!why.is_empty()),
        }
        assert!(matches!(d.modules, ListOrReason::Items { .. } | ListOrReason::Unavailable(_)));
    }

    #[test]
    fn a_listening_socket_of_a_dummy_shows_as_a_connection() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut src = SysinfoProcesses::new(Box::new(MacDetails::new()));
        let me = std::process::id();
        let mine = src.processes().into_iter().find(|p| p.pid == me).unwrap();
        let d = src.details(mine.reference()).unwrap();
        let ListOrReason::Items { items, .. } = d.connections else {
            panic!("own sockets should be listed")
        };
        assert!(
            items.iter().any(|c| c.local.ends_with(&format!(":{port}")) && c.state == "LISTEN"),
            "{items:?}"
        );
        drop(listener);
    }

    /// Review P2-5: a signature probe that answers nothing gives Unknown, never a panic under the details lock.
    #[test]
    fn a_probe_that_answers_nothing_gives_unknown() {
        struct Silent;
        impl SignatureProbe for Silent {
            fn signatures(&self, _: &[&Path]) -> Vec<SignatureInfo> {
                Vec::new()
            }
        }
        let mut src = SysinfoProcesses::new(Box::new(MacDetails::with_signatures(Arc::new(Silent))));
        let me = std::process::id();
        let mine = src.processes().into_iter().find(|p| p.pid == me).unwrap();
        let d = src.details(mine.reference()).unwrap();
        assert!(matches!(d.signature, SignatureInfo::Unknown(_)), "{:?}", d.signature);
    }

    #[test]
    fn signatures_of_system_and_unsigned_files() {
        let sig = |p: &Path| MacDetails::new().signatures.signatures(&[p]).remove(0);
        assert!(matches!(
            sig(Path::new("/bin/ls")),
            SignatureInfo::Signed(_) | SignatureInfo::Invalid(_)
        ));
        let dir = paddock_testkit::private_tempdir().unwrap();
        let f = dir.path().join("plain");
        std::fs::write(&f, b"not a program").unwrap();
        assert!(!matches!(sig(&f), SignatureInfo::Signed(_)));
    }
}
