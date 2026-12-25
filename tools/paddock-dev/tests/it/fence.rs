//! A fence of the Linux kernel (Landlock) around programs a test starts (roadmap 1116). It lives on `measure/` branches, which never land.
//!
//! [`behind`] runs a closure on a thread of its own that has given up every right to write but in one folder. What the thread starts, and what
//! that starts, has the same limit, whatever user it runs as, and nothing can take it off again. The rest of the test and of the machine is
//! not changed. It needs version 3 of Landlock (kernel 6.2), the first that also refuses to cut a file short; with less it panics with
//! NOT MEASURED and never runs the closure, so nothing passes on a weaker fence.
//!
//! What the kernel does not cover (docs.kernel.org/userspace-api/landlock.html): a file that was opened before, times and access rights of
//! a file, signals, and what a service outside does when it is asked over a socket. So a program behind it gets pipes and no other open file.

// windows-twin: none: Landlock is a part of the Linux kernel
#![cfg(target_os = "linux")]

use landlock::{
    ABI, AccessFs, CompatLevel, Compatible, LandlockStatus, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus,
};
use paddock_testkit::TestCommand;
use std::path::Path;

/// What git and the shells open for writing: the one place outside the folder that stays open.
const NULL: &str = "/dev/null";

/// Why there is no Landlock, which the crate leaves out: the kernel's answer to the question for the version (`landlock_create_ruleset`, 444
/// on x86-64 and arm64, with the flag for the version; it changes nothing), its number, its list of security modules and whether a filter
/// for system calls is on. "Operation not supported": off since the start of the machine; "Function not implemented": not built in, or a filter
/// that does not know the call; "Operation not permitted": a filter of the container.
fn kernel_says() -> String {
    let ask = r#"my $r = syscall(444, 0, 0, 1); print $r < 0 ? "error " . ($! + 0) . ", $!" : "version $r";"#;
    let version = TestCommand::new("perl").args(["-e", ask]).output();
    let version = version.map_or_else(|e| format!("not known ({e})"), |o| String::from_utf8_lossy(&o.stdout).into_owned());
    let read = |p: &str| std::fs::read_to_string(p).map_or_else(|e| format!("not known ({e})"), |t| t.trim().to_string());
    let status = read("/proc/self/status");
    let filter: Vec<&str> = status.lines().filter(|l| l.starts_with("Seccomp")).collect();
    format!(
        "asked for its version, the kernel says: {version}; kernel {}; modules: {}; {filter:?}",
        read("/proc/sys/kernel/osrelease"),
        read("/sys/kernel/security/lsm")
    )
}

/// Runs `f` where it, and all it starts, can write only below `writable` and to [`NULL`]. Gives the version of Landlock with the result.
pub fn behind<T: Send>(writable: &Path, f: impl FnOnce() -> T + Send) -> (String, T) {
    let every = AccessFs::from_write(ABI::V3);
    let open = |p: &Path| PathFd::new(p).unwrap_or_else(|e| panic!("NOT MEASURED: {}: {e}", p.display()));
    // `HardRequirement`: a right that this kernel does not know is an error here, never left out in silence.
    let set = Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(every)
        .and_then(Ruleset::create)
        .and_then(|r| r.add_rule(PathBeneath::new(open(writable), every)))
        .and_then(|r| r.add_rule(PathBeneath::new(open(NULL.as_ref()), AccessFs::WriteFile)))
        .unwrap_or_else(|e| {
            panic!(
                "NOT MEASURED: no Landlock of version 3 (kernel 6.2) or later here: {}; {e}",
                kernel_says()
            )
        });
    let done = std::thread::scope(|s| {
        s.spawn(move || {
            let now = set
                .restrict_self()
                .unwrap_or_else(|e| panic!("NOT MEASURED: the fence could not be set up: {e}"));
            assert!(
                now.ruleset == RulesetStatus::FullyEnforced && now.no_new_privs,
                "NOT MEASURED: the fence holds only in part: {now:?}"
            );
            let version = match now.landlock {
                LandlockStatus::Available { effective_abi, kernel_abi } => {
                    kernel_abi.map_or_else(|| effective_abi.to_string(), |k| k.to_string())
                }
                other => panic!("NOT MEASURED: the kernel says {other:?}"),
            };
            (version, f())
        })
        .join()
    });
    done.unwrap_or_else(|e| std::panic::resume_unwind(e))
}
