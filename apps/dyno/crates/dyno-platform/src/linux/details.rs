//! The Linux parts of a process's details, read from `/proc/<pid>`: priority, affinity, threads, descriptors, open
//! files, connections, mapped libraries, the owning package and what started it. Everything about another user's
//! process that the kernel hides becomes an unavailable field with the reason, never an error.

use super::packages::PackageLookup;
use super::paths::{home_dir, read_text, HostPaths};
use super::tools::Tools;
use crate::parse::desktop_entry;
use crate::parse::linux_net::{parse_table, Proto};
use crate::parse::linux_proc::{cpus_allowed, maps_files, socket_inode, stat_nice, status_field, user_service};
use crate::processes::DetailsProbe;
use crate::signatures::CachedSignatures;
use dyno_core::metrics::Reading;
use dyno_core::ports::SignatureProbe;
use dyno_core::process::{Connection, ListOrReason, Priority, ProcessDetails, ProcessRef, SignatureInfo, MAX_DETAIL_ITEMS};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Descriptors read per process (a server can hold hundreds of thousands).
const MAX_FDS: usize = 8_192;
/// The reason for things only the owner (or root) may read.
pub const NEEDS_OWNER: &str = "Needs the same user or root";
/// Nice values from this up count as efficiency mode (what Dyno sets is 10).
const EFFICIENCY_NICE: i32 = 10;

/// The details probe for Linux.
pub struct LinuxDetails {
    paths: HostPaths,
    autostart: Vec<PathBuf>,
    signatures: Arc<dyn SignatureProbe>,
}

impl LinuxDetails {
    /// A probe reading `paths`; `autostart_dirs` are searched for the entry that started a program.
    pub fn new(paths: HostPaths, autostart_dirs: Vec<PathBuf>, tools: Arc<dyn Tools>) -> Self {
        LinuxDetails {
            paths,
            autostart: autostart_dirs,
            signatures: Arc::new(CachedSignatures::new(Box::new(PackageLookup::new(tools)))),
        }
    }

    /// The same probe answering signatures from `signatures` (the system's one, whose cache the agent's look shares).
    pub fn with_signatures(mut self, signatures: Arc<dyn SignatureProbe>) -> Self {
        self.signatures = signatures;
        self
    }

    /// The usual autostart folders of `$HOME` and the system.
    pub fn default_autostart_dirs() -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = home_dir().map(|h| vec![h.join(".config/autostart")]).unwrap_or_default();
        v.push(PathBuf::from("/etc/xdg/autostart"));
        v
    }
}

/// The descriptors of a process: `(fd name, link target)`; or why they can't be listed.
fn descriptors(base: &Path) -> Result<(Vec<String>, usize), String> {
    let dir = match std::fs::read_dir(base.join("fd")) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return Err(NEEDS_OWNER.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err("The process has exited".to_string()),
        Err(e) => return Err(format!("Could not list descriptors: {e}")),
    };
    let mut total = 0usize;
    let mut targets = Vec::new();
    for entry in dir.flatten() {
        total += 1;
        if targets.len() < MAX_FDS {
            if let Ok(t) = std::fs::read_link(entry.path()) {
                targets.push(t.to_string_lossy().into_owned());
            }
        }
    }
    Ok((targets, total))
}

/// Regular files and folders among descriptor targets: absolute paths outside `/dev`, `/proc` and `/sys`.
fn file_targets(targets: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    targets
        .iter()
        .filter(|t| t.starts_with('/') && !["/dev/", "/proc/", "/sys/"].iter().any(|p| t.starts_with(p)))
        .filter(|t| seen.insert((*t).clone()))
        .cloned()
        .collect()
}

impl LinuxDetails {
    fn connections(&self, base: &Path, targets: &[String]) -> Result<Vec<Connection>, String> {
        let inodes: HashSet<u64> = targets.iter().filter_map(|t| socket_inode(t)).collect();
        if inodes.is_empty() {
            return Ok(Vec::new());
        }
        let mut read = false;
        let mut out = Vec::new();
        for proto in Proto::ALL {
            // The process's own network namespace first (containers), then the host's.
            let text =
                read_text(&base.join("net").join(proto.file())).or_else(|| read_text(&self.paths.proc.join("net").join(proto.file())));
            // The kernel may lack IPv6, and then its two tables. Without any table nothing is known.
            read |= text.is_some();
            let rows = text.map(|t| parse_table(&t, proto)).transpose()?;
            for row in rows.into_iter().flatten() {
                if inodes.contains(&row.inode) {
                    out.push(Connection {
                        protocol: proto.label().to_string(),
                        local: row.local,
                        remote: row.remote,
                        state: row.state.to_string(),
                    });
                }
            }
        }
        if read {
            Ok(out)
        } else {
            Err("Linux does not give its lists of connections (/proc/net).".into())
        }
    }

    /// What starts the program at login. A folder or file that can't be read leaves it open, unless something else names the program.
    fn startup_source(&self, base: &Path, exe: Option<&Path>) -> Result<Option<String>, String> {
        let mut unread: Option<String> = None;
        let exe_name = exe.and_then(|exe| exe.file_name()?.to_str());
        if let (Some(exe), Some(exe_name)) = (exe, exe_name) {
            for dir in &self.autostart {
                let entries = match std::fs::read_dir(dir) {
                    Ok(entries) => entries,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(e) => {
                        unread.get_or_insert(format!("{} could not be read: {e}.", dir.display()));
                        continue;
                    }
                };
                for e in entries.flatten().take(500) {
                    if e.path().extension().and_then(|x| x.to_str()) != Some("desktop") {
                        continue;
                    }
                    let Some(entry) = read_text(&e.path()).map(|t| desktop_entry::parse(&t)) else {
                        unread.get_or_insert(format!("{} could not be read.", e.path().display()));
                        continue;
                    };
                    let Some(program) = desktop_entry::exec_program(&entry.exec) else {
                        continue;
                    };
                    let same = if program.contains('/') {
                        Path::new(&program) == exe
                    } else {
                        program == exe_name
                    };
                    if same && entry.enabled() {
                        let name = if entry.name.is_empty() {
                            e.file_name().to_string_lossy().into_owned()
                        } else {
                            entry.name
                        };
                        return Ok(Some(format!("Autostart entry \"{name}\"")));
                    }
                }
            }
        }
        if exe_name.is_none() {
            unread.get_or_insert("The program file is not known.".into());
        }
        let Some(cgroup) = read_text(&base.join("cgroup")) else {
            return Err(unread.unwrap_or_else(|| "Linux does not tell which service it belongs to.".into()));
        };
        match (user_service(&cgroup), unread) {
            (Some(unit), _) => Ok(Some(format!("systemd user service {unit}"))),
            (None, Some(why)) => Err(why),
            (None, None) => Ok(None),
        }
    }
}

/// What `/proc` tells of a process, or that it doesn't.
fn told<T>(read: Option<T>) -> Reading<T> {
    read.map_or_else(
        || Reading::unavailable("Linux does not tell it for this process."),
        Reading::Available,
    )
}

impl DetailsProbe for LinuxDetails {
    fn enrich(&mut self, target: ProcessRef, exe: Option<&Path>, details: &mut ProcessDetails) {
        let base = self.paths.pid(target.pid);
        let status = read_text(&base.join("status")).unwrap_or_default();
        let nice = read_text(&base.join("stat")).and_then(|t| stat_nice(&t));
        details.priority = told(nice.map(Priority::from_nice));
        details.efficiency_mode = told(nice.map(|n| n >= EFFICIENCY_NICE));
        details.affinity = told(cpus_allowed(&status));
        details.threads = told(status_field(&status, "Threads").and_then(|v| v.parse().ok()));
        // Everybody may read it. It is empty for a thread of the kernel.
        match std::fs::read(base.join("cmdline")) {
            Ok(text) if text.is_empty() => details.command_line = ListOrReason::capped(Vec::new()),
            Ok(_) => {}
            Err(e) => details.command_line = ListOrReason::Unavailable(format!("Linux does not give it: {e}.")),
        }
        match descriptors(&base) {
            Ok((targets, total)) => {
                details.handles = Reading::Available(u32::try_from(total).unwrap_or(u32::MAX));
                details.open_files = ListOrReason::capped(file_targets(&targets));
                details.connections = self
                    .connections(&base, &targets)
                    .map_or_else(ListOrReason::Unavailable, ListOrReason::capped);
            }
            Err(reason) => {
                details.open_files = ListOrReason::Unavailable(reason.clone());
                details.connections = ListOrReason::Unavailable(reason.clone());
                details.handles = Reading::Unavailable(reason);
            }
        }
        details.modules = match read_text(&base.join("maps")) {
            Some(t) => {
                let mut files = maps_files(&t);
                files.truncate(MAX_DETAIL_ITEMS + 1);
                ListOrReason::capped(files)
            }
            None => ListOrReason::Unavailable(NEEDS_OWNER.to_string()),
        };
        details.signature = match exe {
            // One answer was asked for; a probe that gives none is Unknown, never a panic under the details lock.
            Some(e) => self
                .signatures
                .signatures(&[e])
                .into_iter()
                .next()
                .unwrap_or_else(|| SignatureInfo::Unknown("The signature check gave no answer for this file".into())),
            None => SignatureInfo::Unknown("The program file is unknown".into()),
        };
        details.startup_source = Reading::from_result(self.startup_source(&base, exe));
    }
}

#[cfg(test)]
mod tests {
    use super::super::tools::fake::FakeTools;
    use super::*;
    use dyno_core::process::{Measured, Owner, ProcessSample, RunState, SignatureInfo};
    use dyno_core::time::Timestamp;
    use std::os::unix::fs::symlink;

    fn blank(pid: u32) -> ProcessDetails {
        ProcessDetails {
            process: ProcessSample {
                pid,
                parent: None,
                name: "x".into(),
                exe: None,
                user: Measured::Value(String::new()),
                cpu: Measured::Value(0.0),
                memory: Measured::Value(0),
                disk_read_bps: Measured::Value(0.0),
                disk_write_bps: Measured::Value(0.0),
                started: Measured::Value(Timestamp(0)),
                owner: Owner::Own,
                state: RunState::Running,
            },
            command_line: ListOrReason::Unavailable("n/a".into()),
            cwd: Reading::unavailable("n/a"),
            priority: Reading::unavailable("n/a"),
            affinity: Reading::unavailable("n/a"),
            efficiency_mode: Reading::unavailable("n/a"),
            threads: Reading::unavailable("n/a"),
            handles: Reading::unavailable("n/a"),
            parents: ListOrReason::Unavailable("n/a".into()),
            signature: SignatureInfo::Unknown("n/a".into()),
            open_files: ListOrReason::Unavailable("n/a".into()),
            connections: ListOrReason::Unavailable("n/a".into()),
            modules: ListOrReason::Unavailable("n/a".into()),
            startup_source: Reading::unavailable("n/a"),
        }
    }

    fn w(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// A fake `/proc/4242` for a program that has files, a listening socket and a connection open.
    fn fake_process(root: &Path) {
        w(root, "proc/4242/status", "Name:\tapp\nThreads:\t7\nCpus_allowed:\t0000000f\n");
        w(
            root,
            "proc/4242/stat",
            "4242 (app) S 1 4242 4242 0 -1 4194304 1 0 0 0 1 1 0 0 20 12 7 0 100 1000 100 18446744073709551615",
        );
        w(
            root,
            "proc/4242/maps",
            "1000-2000 r-xp 00000000 08:01 55 /usr/bin/app\n2000-3000 r-xp 00000000 08:01 56 /usr/lib/libz.so.1\n",
        );
        w(
            root,
            "proc/4242/cgroup",
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app.service\n",
        );
        let fd = root.join("proc/4242/fd");
        std::fs::create_dir_all(&fd).unwrap();
        symlink("/home/me/notes.txt", fd.join("3")).unwrap();
        symlink("/home/me/notes.txt", fd.join("4")).unwrap();
        symlink("/dev/null", fd.join("5")).unwrap();
        symlink("socket:[11111]", fd.join("6")).unwrap();
        symlink("socket:[22222]", fd.join("7")).unwrap();
        symlink("anon_inode:[eventfd]", fd.join("8")).unwrap();
        let head = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";
        w(
            root,
            "proc/net/tcp",
            &format!("{head}   0: 0100007F:0277 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 11111 1\n   1: 0F01A8C0:C350 22D8B85D:01BB 01 00000000:00000000 02:000A7C4E 00000000  1000        0 99999 2\n"),
        );
        w(
            root,
            "proc/4242/net/udp",
            &format!("{head}   0: 0F01A8C0:0044 00000000:0000 07 00000000:00000000 00:00000000 00000000     0        0 22222 2\n"),
        );
    }

    fn probe(root: &Path, autostart: Vec<PathBuf>, tools: Arc<FakeTools>) -> LinuxDetails {
        LinuxDetails::new(HostPaths::under(root), autostart, tools)
    }

    #[test]
    fn fills_priority_threads_files_connections_and_modules() {
        let d = paddock_testkit::private_tempdir().unwrap();
        fake_process(d.path());
        let mut p = probe(d.path(), vec![], Arc::new(FakeTools::with("dpkg", "app: /usr/bin/app\n")));
        let mut det = blank(4242);
        p.enrich(
            ProcessRef {
                pid: 4242,
                started: Some(Timestamp(0)),
            },
            Some(Path::new("/usr/bin/app")),
            &mut det,
        );
        assert_eq!(det.priority, Reading::Available(Priority::BelowNormal));
        assert_eq!(det.efficiency_mode, Reading::Available(true));
        assert_eq!(det.affinity, Reading::Available(0xf));
        assert_eq!(det.threads, Reading::Available(7));
        assert_eq!(det.handles, Reading::Available(6));
        assert_eq!(
            det.open_files,
            ListOrReason::Items {
                items: vec!["/home/me/notes.txt".into()],
                truncated: false
            }
        );
        let ListOrReason::Items { items, .. } = &det.connections else {
            panic!("{:?}", det.connections)
        };
        assert_eq!(items.len(), 2);
        assert!(items.contains(&Connection {
            protocol: "TCP".into(),
            local: "127.0.0.1:631".into(),
            remote: String::new(),
            state: "LISTEN".into()
        }));
        assert!(
            items.iter().any(|c| c.protocol == "UDP" && c.local == "192.168.1.15:68"),
            "the process's own namespace file is used: {items:?}"
        );
        assert_eq!(
            det.modules,
            ListOrReason::Items {
                items: vec!["/usr/bin/app".into(), "/usr/lib/libz.so.1".into()],
                truncated: false
            }
        );
        assert!(matches!(&det.signature, SignatureInfo::Signed(m) if m.contains("package app")));
        assert_eq!(
            det.startup_source,
            Reading::Available(Some("systemd user service app.service".into()))
        );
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
        let d = paddock_testkit::private_tempdir().unwrap();
        fake_process(d.path());
        let mut p = probe(d.path(), vec![], Arc::new(FakeTools::default())).with_signatures(Arc::new(Silent));
        let mut det = blank(4242);
        p.enrich(
            ProcessRef {
                pid: 4242,
                started: Some(Timestamp(0)),
            },
            Some(Path::new("/usr/bin/app")),
            &mut det,
        );
        assert!(matches!(det.signature, SignatureInfo::Unknown(_)), "{:?}", det.signature);
    }

    #[test]
    fn what_the_kernel_hides_is_a_reason_not_an_error() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let mut p = probe(d.path(), vec![], Arc::new(FakeTools::default()));
        let mut det = blank(77);
        p.enrich(
            ProcessRef {
                pid: 77,
                started: Some(Timestamp(0)),
            },
            None,
            &mut det,
        );
        assert_eq!(det.open_files, ListOrReason::Unavailable("The process has exited".into()));
        assert_eq!(det.modules, ListOrReason::Unavailable(NEEDS_OWNER.into()));
        for why in [
            det.priority.unavailable_reason(),
            det.efficiency_mode.unavailable_reason(),
            det.affinity.unavailable_reason(),
            det.threads.unavailable_reason(),
        ] {
            assert_eq!(why, Some("Linux does not tell it for this process."));
        }
        assert_eq!(det.handles, Reading::unavailable("The process has exited"));
        assert_eq!(det.startup_source, Reading::unavailable("The program file is not known."));
        assert!(matches!(&det.command_line, ListOrReason::Unavailable(why) if why.starts_with("Linux does not give it:")));
        assert!(matches!(det.signature, SignatureInfo::Unknown(_)));
        // A readable fd directory that denies access.
        use std::os::unix::fs::PermissionsExt;
        w(d.path(), "proc/78/status", "Threads:\t1\n");
        std::fs::create_dir_all(d.path().join("proc/78/fd")).unwrap();
        std::fs::set_permissions(d.path().join("proc/78/fd"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let mut det = blank(78);
        p.enrich(
            ProcessRef {
                pid: 78,
                started: Some(Timestamp(0)),
            },
            None,
            &mut det,
        );
        // Root can read anything; elsewhere the reason is the documented one.
        if super::super::sys::effective_uid() != 0 {
            assert_eq!(det.open_files, ListOrReason::Unavailable(NEEDS_OWNER.into()));
            assert_eq!(det.connections, ListOrReason::Unavailable(NEEDS_OWNER.into()));
        }
        std::fs::set_permissions(d.path().join("proc/78/fd"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn lists_are_capped() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let mut maps = String::new();
        for i in 0..(MAX_DETAIL_ITEMS + 20) {
            maps.push_str(&format!("1000-2000 r-xp 00000000 08:01 {} /usr/lib/lib{i}.so\n", i + 1));
        }
        w(d.path(), "proc/9/maps", &maps);
        let mut det = blank(9);
        probe(d.path(), vec![], Arc::new(FakeTools::default())).enrich(
            ProcessRef {
                pid: 9,
                started: Some(Timestamp(0)),
            },
            None,
            &mut det,
        );
        let ListOrReason::Items { items, truncated } = det.modules else {
            panic!()
        };
        assert_eq!((items.len(), truncated), (MAX_DETAIL_ITEMS, true));
    }

    #[test]
    fn the_autostart_entry_that_started_a_program_is_named() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let auto = d.path().join("autostart");
        w(
            &auto,
            "tray.desktop",
            "[Desktop Entry]\nName=Sync Tray\nExec=/opt/sync/bin/tray --minimized\n",
        );
        w(&auto, "off.desktop", "[Desktop Entry]\nName=Off\nExec=other\nHidden=true\n");
        w(&auto, "short.desktop", "[Desktop Entry]\nName=Short\nExec=env A=1 shortprog %U\n");
        w(&auto, "notes.txt", "x");
        let p = probe(d.path(), vec![auto, d.path().join("missing")], Arc::new(FakeTools::default()));
        w(d.path(), "proc/1/cgroup", "0::/init.scope\n");
        let of = |exe: &str| p.startup_source(&d.path().join("proc/1"), Some(Path::new(exe)));
        assert_eq!(of("/opt/sync/bin/tray"), Ok(Some("Autostart entry \"Sync Tray\"".into())));
        assert_eq!(of("/usr/bin/shortprog"), Ok(Some("Autostart entry \"Short\"".into())));
        assert_eq!(of("/usr/bin/other"), Ok(None), "a disabled entry did not start it");
    }

    /// "Nothing starts it" is said only when everything that could was read.
    #[test]
    fn what_starts_a_program_is_not_known_while_something_was_not_read() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let auto = d.path().join("autostart");
        w(&auto, "tray.desktop", "[Desktop Entry]\nName=Tray\nExec=/opt/tray\n");
        w(d.path(), "proc/1/cgroup", "0::/init.scope\n");
        w(
            d.path(),
            "proc/2/cgroup",
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app.service\n",
        );
        // A file where the folder should be, and an entry that is a folder: neither can be read, by root either.
        let no_folder = d.path().join("proc/1/cgroup");
        std::fs::create_dir_all(auto.join("odd.desktop")).unwrap();
        let of = |dirs: Vec<PathBuf>, pid: u32, exe: Option<&str>| {
            let p = probe(d.path(), dirs, Arc::new(FakeTools::default()));
            p.startup_source(&d.path().join(format!("proc/{pid}")), exe.map(Path::new))
        };
        let service = || Ok(Some("systemd user service app.service".into()));
        for (dirs, pid, exe, says) in [
            (vec![no_folder.clone()], 1, Some("/opt/x"), Err("could not be read")),
            (vec![auto.clone()], 1, Some("/opt/x"), Err("odd.desktop could not be read.")),
            (vec![], 1, None, Err("The program file is not known.")),
            (vec![], 3, Some("/opt/x"), Err("Linux does not tell which service it belongs to.")),
            // What does name it is an answer all the same.
            (vec![auto], 1, Some("/opt/tray"), Ok(Some("Autostart entry \"Tray\"".to_string()))),
            (vec![no_folder], 2, None, service()),
            (vec![], 1, Some("/opt/x"), Ok(None)),
        ] {
            match (of(dirs, pid, exe), says) {
                (Err(why), Err(words)) => assert!(why.contains(words), "{why}"),
                (answer, says) => assert_eq!(answer, says.map_err(String::from), "{pid} {exe:?}"),
            }
        }
    }

    #[test]
    fn without_a_list_of_the_kernel_the_connections_are_not_none() {
        let d = paddock_testkit::private_tempdir().unwrap();
        let p = probe(d.path(), vec![], Arc::new(FakeTools::default()));
        let base = d.path().join("proc/5");
        assert_eq!(p.connections(&base, &["/a/file".into()]), Ok(vec![]), "it has no socket");
        let why = p.connections(&base, &["socket:[7]".into()]).unwrap_err();
        assert_eq!(why, "Linux does not give its lists of connections (/proc/net).");
        w(d.path(), "proc/net/tcp", "  sl  local_address\n");
        assert_eq!(
            p.connections(&base, &["socket:[7]".into()]),
            Ok(vec![]),
            "a system without IPv6 has fewer lists"
        );
    }

    #[test]
    fn probes_a_live_process_of_this_machine() {
        let mut p = LinuxDetails::new(HostPaths::host(), vec![], Arc::new(FakeTools::default()));
        let mut det = blank(std::process::id());
        let exe = std::env::current_exe().unwrap();
        p.enrich(
            ProcessRef {
                pid: std::process::id(),
                started: Some(Timestamp(0)),
            },
            Some(&exe),
            &mut det,
        );
        assert!(det.priority.value().is_some());
        assert!(det.threads.value().copied().unwrap_or(0) >= 1);
        assert!(det.affinity.value().copied().unwrap_or(0) != 0);
        assert!(det.handles.value().copied().unwrap_or(0) >= 3);
        let ListOrReason::Items { items, .. } = &det.modules else {
            panic!("{:?}", det.modules)
        };
        assert!(items.iter().any(|m| m.contains("libc")), "{items:?}");
    }
}
