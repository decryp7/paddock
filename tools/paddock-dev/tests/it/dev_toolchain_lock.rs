//! The `./dev` toolchain install lock (`toolchain_lock`) is the shared kernel lock of `scripts/shell-lock.sh` (decision 871; ER-21,
//! ER-22; second instance of the ownerless lock folder that switched off the hooks' launcher). A lock made by `mkdir` with an owner
//! file written afterwards has a gap: a kill in it leaves a folder with no owner, and `./dev` waited `PADDOCK_DEV_TOOLCHAIN_TIMEOUT`
//! (900 s) and failed. The kernel frees a flock with its holder, so no record is written and there is no gap.
//!
//! The script under test is the real `./dev`, copied into a scratch folder (with or without its `scripts/shell-lock.sh`) and run as
//! `./dev --install-toolchain <pin>` with a fake `rustup` first on `PATH`. The fake records whether descriptor 9 (the lock) is open in
//! it and fails, so the run ends with `./dev`'s own error line and nothing is installed. Nothing here touches the real `RUSTUP_HOME`,
//! `HOME` or `rustup` (ER-14): the lock sits in a temporary folder that stands in for `RUSTUP_HOME`; the "other install" is a `perl`
//! child this test starts, which holds the lock until its stdin closes, and is ended by its handle (ER-51). The script's own bound
//! `PADDOCK_DEV_TOOLCHAIN_TIMEOUT` is the hang guard; a verdict is what `./dev` said and ran, never how long it took (ER-12).
#![allow(clippy::unwrap_used, clippy::expect_used)]
// windows-twin: none: it runs `./dev` (a POSIX shell script) with sh and dash and flock, which Windows has only through Git for Windows (measured in the CI trial)
#![cfg(unix)]
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

const PIN: &str = "1.90.0";

fn repo_root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

/// The first existing file `name` on the search path of this process.
fn find_tool(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// `dash`, the shell of Debian and Ubuntu CI images. Missing is a failure, never a skipped pass (ER-33): the test that needs it is the
/// guard of a shell that exits on a failed `exec` redirection, which macOS's `sh` does not do.
fn dash() -> PathBuf {
    find_tool("dash")
        .or_else(|| Some(PathBuf::from("/bin/dash")).filter(|p| p.is_file()))
        .expect(
            "not measured: `dash` is not installed here; install it (apt-get install dash) so the test of a failed `exec` redirection runs",
        )
}

/// What `./dev --install-toolchain` printed and how it ended.
struct Out {
    code: i32,
    err: String,
}

impl Out {
    fn all(&self) -> String {
        format!("exit {}; stderr {:?}", self.code, self.err)
    }

    /// Whether the fake `rustup` was asked to install: the lock was taken, or `./dev` went on without one.
    fn installed(&self) -> bool {
        self.err.contains("fake rustup toolchain install")
    }

    /// Whether `./dev` gave up on a busy lock.
    fn gave_up(&self) -> bool {
        self.err.contains("did not finish within")
    }
}

/// A scratch place: a copy of `./dev` (and its lock helper), a fake `rustup`, and the `RUSTUP_HOME` the lock lives in.
struct Rig {
    dir: tempfile::TempDir,
}

impl Rig {
    /// `helper`: whether the copy has its `scripts/shell-lock.sh` beside it, as every checkout has.
    fn new(helper: bool) -> Rig {
        let rig = Rig {
            dir: tempfile::tempdir().unwrap(),
        };
        let w = rig.dir.path();
        std::fs::create_dir_all(w.join("repo/scripts")).unwrap();
        std::fs::create_dir_all(w.join("bin")).unwrap();
        std::fs::create_dir_all(w.join("rustup-home")).unwrap();
        std::fs::copy(repo_root().join("dev"), w.join("repo/dev")).unwrap();
        if helper {
            std::fs::copy(repo_root().join("scripts/shell-lock.sh"), w.join("repo/scripts/shell-lock.sh")).unwrap();
        }
        // The fake: says it ran, says whether descriptor 9 is open in it, and fails (so `./dev` stops at its own error line).
        let fake = "#!/bin/sh\nif [ \"$1\" = toolchain ]; then echo \"fake rustup $*\" >&2; fi\n\
                    if { true >&9; } 2>/dev/null; then echo \"$1 open\" >>\"$WORK/fd9\"; else echo \"$1 closed\" >>\"$WORK/fd9\"; fi\nexit 1\n";
        std::fs::write(w.join("bin/rustup"), fake).unwrap();
        std::fs::set_permissions(w.join("bin/rustup"), std::fs::Permissions::from_mode(0o755)).unwrap();
        rig
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("rustup-home")
    }

    /// The old `mkdir` lock's folder, which `./dev` must never read.
    fn old_folder(&self) -> PathBuf {
        self.home().join(format!(".paddock-install-{PIN}.lock"))
    }

    fn flock_file(&self) -> PathBuf {
        self.home().join(format!(".paddock-install-{PIN}.lock.flock"))
    }

    /// What the fake `rustup` saw of descriptor 9, one `<first argument> open|closed` line per call.
    fn fd9(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("fd9"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// Runs `./dev --install-toolchain <PIN>` under `shell`, `PATH` starting with the fake `rustup` and `extra_path`.
    #[expect(
        clippy::disallowed_methods,
        reason = "a test runs the shell script under test; nothing here ends a process by pid"
    )]
    fn run(&self, shell: &Path, home: &Path, extra_path: &[&Path]) -> Out {
        let w = self.dir.path();
        let mut path = vec![w.join("bin")];
        path.extend(extra_path.iter().map(|p| p.to_path_buf()));
        path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        let o = Command::new(shell)
            .arg("dev")
            .arg("--install-toolchain")
            .arg(PIN)
            .current_dir(w.join("repo"))
            .env("PATH", std::env::join_paths(path).unwrap())
            .env("RUSTUP_HOME", home)
            .env("HOME", w.join("home"))
            .env("PADDOCK_DEV_TOOLCHAIN_TIMEOUT", "2")
            .env("WORK", w)
            .env_remove("PADDOCK_TOOLCHAIN_FAILED")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        Out {
            code: o.status.code().unwrap_or(-1),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    fn sh(&self) -> Out {
        self.run(&find_tool("sh").unwrap(), &self.home(), &[])
    }

    /// Another install: a `perl` that holds the kernel lock on this rig's flock file until its stdin closes (or it is killed).
    #[expect(
        clippy::disallowed_methods,
        reason = "a test starts a child that stands for the other install; it is ended by its handle"
    )]
    fn holder(&self) -> Holder {
        let mut child = Command::new("perl")
            .args([
                "-MFcntl=:flock",
                "-e",
                r#"alarm 300; open(my $l, ">>", $ARGV[0]) or die; flock($l, LOCK_EX) or die; $| = 1; print "held\n"; <STDIN>"#,
            ])
            .arg(self.flock_file())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "held", "premise: the test's lock holder holds the lock");
        Holder(child)
    }
}

/// The other install; ended by its handle in `Drop`.
struct Holder(Child);

impl Holder {
    /// Ends it the way a kill does: no clean exit, no cleanup of its own.
    fn kill(mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The failure of decision 871: an old lock folder with no owner file (a run killed between `mkdir` and writing it) made `./dev` wait for
/// the whole bound and fail. The lock is now the kernel's, so the folder is not read.
#[test]
fn an_ownerless_old_lock_folder_does_not_block_the_install() {
    let rig = Rig::new(true);
    std::fs::create_dir_all(rig.old_folder()).unwrap();
    let o = rig.sh();
    assert!(
        o.installed() && !o.gave_up(),
        "an ownerless lock folder made ./dev wait: {}",
        o.all()
    );
}

/// An old folder that has an owner (a run of an older `./dev`, alive or dead) is not read either, and it is left in place.
#[test]
fn an_old_lock_folder_with_an_owner_blocks_nothing_and_is_kept() {
    let rig = Rig::new(true);
    std::fs::create_dir_all(rig.old_folder()).unwrap();
    std::fs::write(
        rig.old_folder().join("owner"),
        format!("{}\nMon 30 Nov 12:00:00 2026\nmkdir\n", std::process::id()),
    )
    .unwrap();
    let o = rig.sh();
    assert!(o.installed() && !o.gave_up(), "{}", o.all());
    assert!(
        rig.old_folder().join("owner").is_file(),
        "./dev removed a lock folder it does not own: {}",
        o.all()
    );
}

/// A live install of the same pin holds the kernel lock: `./dev` waits for the bound, names the file, and installs nothing.
#[test]
fn a_busy_kernel_lock_ends_with_the_error_line_and_installs_nothing() {
    let rig = Rig::new(true);
    let _holder = rig.holder();
    let o = rig.sh();
    assert!(o.gave_up() && !o.installed() && o.code == 1, "{}", o.all());
    assert!(
        o.err.contains(&rig.flock_file().display().to_string()),
        "the line names the file that holds it: {}",
        o.all()
    );
    assert!(rig.fd9().is_empty(), "rustup ran under a lock another install holds");
}

/// The kernel frees the lock with its holder: a holder that is killed leaves nothing behind that blocks the next run.
#[test]
fn a_killed_holder_leaves_nothing_that_blocks() {
    let rig = Rig::new(true);
    rig.holder().kill();
    let o = rig.sh();
    assert!(o.installed() && !o.gave_up(), "{}", o.all());
}

/// `rustup` inherits the lock on purpose (an orphaned `rustup` keeps it), and nothing started after `release` does.
#[test]
fn rustup_inherits_the_lock_and_nothing_after_release_does() {
    let rig = Rig::new(true);
    let o = rig.sh();
    assert_eq!(
        rig.fd9(),
        ["toolchain open", "--version closed"],
        "descriptor 9 in the install and after release: {}",
        o.all()
    );
}

/// The lock file is private (0600), whatever the caller's umask, so another account can neither read nor lock it.
#[test]
fn the_lock_file_is_private() {
    let rig = Rig::new(true);
    let o = rig.sh();
    let mode = std::fs::metadata(rig.flock_file()).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "{}", o.all());
}

/// A perl that cannot lock (here: one that fails at once) gives one warning and an install without a lock, as a host without perl does.
#[test]
fn a_perl_that_cannot_lock_warns_and_goes_on_without_a_lock() {
    let rig = Rig::new(true);
    let bad = rig.dir.path().join("badperl");
    std::fs::create_dir_all(&bad).unwrap();
    std::fs::write(bad.join("perl"), "#!/bin/sh\nexit 127\n").unwrap();
    std::fs::set_permissions(bad.join("perl"), std::fs::Permissions::from_mode(0o755)).unwrap();
    // ahead of the real perl, behind the fake rustup
    let o = rig.run(&find_tool("sh").unwrap(), &rig.home(), &[&bad]);
    assert!(o.installed() && o.err.contains("without a lock"), "{}", o.all());
}

/// A checkout without `scripts/shell-lock.sh` (a sparse one) gets the same warning and the install, not a refusal.
#[test]
fn a_checkout_without_the_helper_warns_and_goes_on_without_a_lock() {
    let rig = Rig::new(false);
    let o = rig.sh();
    assert!(o.installed() && o.err.contains("without a lock"), "{}", o.all());
}

/// A lock file this account cannot open must not end `./dev` in `dash`, where a failed `exec` redirection ends the shell: it is
/// tried in a subshell first. (macOS's `sh` does not exit on it; the CI image's does.)
#[test]
fn a_lock_file_that_cannot_be_opened_does_not_end_dash() {
    let rig = Rig::new(true);
    let locked = rig.dir.path().join("readonly-home");
    std::fs::create_dir_all(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
    let o = rig.run(&dash(), &locked, &[]);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(o.installed() && o.err.contains("without a lock"), "{}", o.all());
}
