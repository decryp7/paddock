//! The place a removal moves its parts to, and the delete there that goes on after an error.
//!
//! `std::fs::remove_dir_all` stops at the first entry it cannot delete and does not name it: on 25 December 2026 a clean left 110 test
//! leftovers and said only "Permission denied". So what it leaves is gone through once more, entry by entry. That pass takes no rights and
//! no entries off, follows no link and enters no other volume; the message names what stays and the command that deletes it.

use super::{RemoveError, remove_under};
use std::path::{Path, PathBuf};

/// The most entries a message names; it counts the others.
#[cfg(unix)]
const NAMED: usize = 20;

/// A folder below `tt` that a removal has just made for its parts. Only [`Away::new`] makes one, so the second pass is never given another.
pub(super) struct Away(PathBuf);

impl Away {
    /// Makes the folder.
    pub(super) fn new(tt: &Path) -> Result<Away, (PathBuf, std::io::Error)> {
        let now = std::time::SystemTime::now();
        let nanos = now.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let at = tt.join(format!("removing-{}-{nanos}", std::process::id()));
        match std::fs::create_dir_all(tt).and_then(|()| std::fs::create_dir(&at)) {
            Ok(()) => Ok(Away(at)),
            Err(e) => Err((at, e)),
        }
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }

    /// Where the parts are.
    pub(super) fn parts(&self) -> PathBuf {
        self.0.join("it")
    }

    /// Deletes the parts and then the folder with its owner record, by which the next clean knows what is left. `step` is called with each
    /// right before. `Err` names what stays and says what helps.
    pub(super) fn delete(&self, root: &Path, home: Option<&Path>, step: &dyn Fn(&Path)) -> Result<(), String> {
        for p in [self.parts(), self.0.clone()] {
            step(&p);
            match remove_under(root, &p, home) {
                Ok(_) => {}
                Err(RemoveError::Refused(why)) => return Err(format!("{why}. The rest is in {}", self.0.display())),
                Err(RemoveError::Failed(why)) => return Err(self.go_on(Path::new("not-there"), &why).err().unwrap_or(why)),
            }
        }
        Ok(())
    }

    /// The second pass over `p`, which `remove_under` has just allowed.
    #[cfg(unix)]
    fn go_on(&self, p: &Path, _first: &str) -> Result<(), String> {
        use std::os::unix::fs::MetadataExt;
        let volume = std::fs::symlink_metadata(&self.0)
            .map_err(|e| format!("{} cannot be read ({e})", self.0.display()))?
            .dev();
        let mut left = Left::default();
        if left.clear(p, volume) {
            return Ok(());
        }
        Err(left.text(&self.0))
    }

    #[cfg(not(unix))]
    fn go_on(&self, _: &Path, first: &str) -> Result<(), String> {
        Err(format!(
            "{first}. The rest is in {}; a clean in a week tries again, and whether that helps is not known",
            self.0.display()
        ))
    }
}

/// What the second pass could not delete.
#[cfg(unix)]
#[derive(Default)]
struct Left {
    /// The first [`NAMED`], each with its error.
    named: Vec<String>,
    count: usize,
    /// Some stay because of rights: no later clean changes that.
    rights: bool,
    /// Another volume is mounted in it.
    volume: bool,
    /// Some stay for another reason.
    other: bool,
}

#[cfg(unix)]
impl Left {
    fn stays(&mut self, p: &Path, e: &std::io::Error) -> bool {
        match e.kind() {
            // Somebody else has deleted it.
            std::io::ErrorKind::NotFound => return true,
            std::io::ErrorKind::PermissionDenied => self.rights = true,
            std::io::ErrorKind::CrossesDevices => self.volume = true,
            _ => self.other = true,
        }
        self.count += 1;
        if self.named.len() < NAMED {
            self.named.push(format!("{} ({e})", p.display()));
        }
        false
    }

    /// Deletes `p` with everything in it that can be deleted, on the volume with the number `volume`. Whether nothing stayed.
    fn clear(&mut self, p: &Path, volume: u64) -> bool {
        use std::os::unix::fs::MetadataExt;
        // Of a link itself, so it is deleted and not followed.
        let meta = match std::fs::metadata(p) {
            Ok(m) => m,
            Err(e) => return self.stays(p, &e),
        };
        if meta.dev() == u64::MAX && volume == 0 {
            let mounted = std::io::Error::new(std::io::ErrorKind::CrossesDevices, "another volume is mounted here");
            return self.stays(p, &mounted);
        }
        if !meta.is_dir() {
            return std::fs::remove_file(p).map_or_else(|e| self.stays(p, &e), |()| true);
        }
        let mut gone = true;
        match std::fs::read_dir(p) {
            Ok(entries) => {
                for e in entries {
                    gone &= match e {
                        Ok(e) => self.clear(&e.path(), volume),
                        Err(e) => self.stays(p, &e),
                    };
                }
                // The folder of something that stays is not named too.
                if !gone {
                    return false;
                }
                std::fs::remove_dir(p).map_or_else(|e| self.stays(p, &e), |()| true)
            }
            // An empty folder goes without being read.
            Err(e) => std::fs::remove_dir(p).map_or_else(|_| self.stays(p, &e), |()| true),
        }
    }

    /// What stays, whether a later clean can help, and what does.
    fn text(&self, away: &Path) -> String {
        let more = match self.count - self.named.len() {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        let mut out = format!("not deleted: {}{more}.", self.named.join(", "));
        if self.volume {
            out.push_str(" Another volume is mounted in it: unmount it.");
        }
        if self.rights {
            out.push_str(" Their rights forbid it, so a later clean cannot delete them either.");
        }
        if self.other {
            out.push_str(" A clean in a week tries again; whether that helps is not known.");
        }
        // Never beside a mounted volume: the command would empty it.
        if self.rights && !self.volume {
            out.push_str(&format!(" If they are your files, this deletes them: `{}`", by_hand(away)));
        } else {
            out.push_str(&format!(" The rest is in {}", away.display()));
        }
        out
    }
}

/// The command that takes everything off that forbids a delete to the files' owner, and deletes `away`.
#[cfg(unix)]
fn by_hand(away: &Path) -> String {
    let at = crate::ci_tool::quote(&away.display().to_string());
    let marks = if cfg!(target_os = "macos") {
        format!("chflags -R nouchg {at}; chmod -RN {at}; ")
    } else {
        String::new()
    };
    format!("chmod -R u+rwX {at}; {marks}rm -rf {at}")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    /// A folder of a removal with `it/a/x`, `it/b` and a link to a file outside.
    fn away(d: &Path) -> Away {
        let away = Away::new(&d.join("tt")).unwrap();
        std::fs::create_dir_all(away.parts().join("a")).unwrap();
        for f in ["a/x", "b"] {
            std::fs::write(away.parts().join(f), "x").unwrap();
        }
        std::fs::create_dir(d.join("outside")).unwrap();
        std::fs::write(d.join("outside/f"), "x").unwrap();
        std::os::unix::fs::symlink(d.join("outside"), away.parts().join("link")).unwrap();
        away
    }

    #[test]
    fn a_link_goes_and_what_it_points_to_stays() {
        let d = tempfile::tempdir().unwrap();
        let away = away(d.path());
        away.go_on(&away.parts(), "").unwrap();
        assert!(away.path().exists() && !away.parts().exists());
        assert!(d.path().join("outside/f").exists());
    }

    /// A folder that nobody may read keeps a leftover at the first question already; this is one that gets so afterwards.
    #[test]
    fn an_empty_folder_goes_unread_and_a_full_one_stays_until_the_printed_command() {
        if paddock_proc::effective_uid() == 0 {
            paddock_testkit::not_measured!("root may read every folder", "run it as another user");
        }
        let d = tempfile::tempdir().unwrap();
        let away = away(d.path());
        std::fs::create_dir(away.parts().join("empty")).unwrap();
        let _shut = ["empty", "a"].map(|f| paddock_testkit::shut_folder(&away.parts().join(f), 0o000));
        let why = away.go_on(&away.parts(), "").unwrap_err();
        assert!(
            why.contains("it/a (") && !why.contains("it/empty") && !why.contains("it/b"),
            "{why}"
        );
        assert!(!away.parts().join("empty").exists() && !away.parts().join("b").exists());
        let command = why.split('`').nth(1).unwrap();
        // It deletes, so it runs only where the folder is this test's own.
        assert!(away.path().starts_with(d.path()) && command.ends_with(&format!("rm -rf {}", away.path().display())));
        let said = paddock_proc::command("/bin/sh").args(["-c", command]).output().unwrap();
        assert!(!away.path().exists(), "{command}: {}", String::from_utf8_lossy(&said.stderr));
    }

    /// Measurement: the printed command on Linux, as a user that is not root.
    #[cfg(target_os = "linux")]
    #[test]
    fn measure_the_printed_command_as_another_user() {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::process::CommandExt;
        assert_eq!(paddock_proc::effective_uid(), 0, "run it as root");
        let d = tempfile::tempdir().unwrap();
        let away = away(d.path());
        for f in ["ro", "shut"] {
            std::fs::create_dir(away.parts().join(f)).unwrap();
            std::fs::write(away.parts().join(f).join("in"), "x").unwrap();
        }
        let own = paddock_proc::command("chown")
            .args(["-R", "65534:65534"])
            .arg(d.path())
            .output()
            .unwrap();
        assert!(own.status.success(), "{own:?}");
        for (f, m) in [("ro", 0o555), ("shut", 0o000)] {
            std::fs::set_permissions(away.parts().join(f), std::fs::Permissions::from_mode(m)).unwrap();
        }
        let sh = |c: &str| {
            let mut cmd = std::process::Command::new("/bin/sh");
            cmd.args(["-c", c]).uid(65534).gid(65534).current_dir("/");
            cmd.output().unwrap()
        };
        let plain = sh(&format!("rm -rf {}", away.path().display()));
        eprintln!("MEASURED rm alone: {plain:?}");
        assert!(away.path().exists(), "the control: rm alone does not do it");
        let command = by_hand(away.path());
        let done = sh(&command);
        eprintln!("MEASURED {command}: {done:?}");
        assert!(!away.path().exists());
    }

    /// Nothing here can mount a volume, so the folder is said to be on another one than its entries.
    #[test]
    fn nothing_on_another_volume_goes_and_no_command_is_offered() {
        let d = tempfile::tempdir().unwrap();
        let away = away(d.path());
        let volume = std::fs::metadata(away.path()).unwrap().dev();
        let mut left = Left::default();
        assert!(!left.clear(&away.parts(), volume + 1));
        assert!(away.parts().join("a/x").exists() && away.parts().join("b").exists());
        left.rights = true;
        let text = left.text(away.path());
        assert!(text.contains("unmount it") && !text.contains("rm -rf"), "{text}");
    }

    /// The second pass asks itself whether this is a test run: nothing is made or deleted here, the folder is not there.
    #[test]
    fn a_test_run_is_refused_a_folder_outside_the_temp_folder() {
        let away = Away(Path::new(env!("CARGO_MANIFEST_DIR")).join("not-there/removing-1"));
        let why = away.go_on(&away.parts(), "").unwrap_err();
        assert_eq!(why, crate::safe_remove::only_a_tests_own(&away.parts()).unwrap_err());
    }

    #[test]
    fn a_message_names_twenty_and_counts_the_rest() {
        let mut left = Left::default();
        for i in 0..23 {
            left.stays(Path::new(&format!("f{i}")), &std::io::Error::from(std::io::ErrorKind::ResourceBusy));
        }
        left.stays(Path::new("gone"), &std::io::Error::from(std::io::ErrorKind::NotFound));
        let text = left.text(Path::new("tt/removing-1"));
        assert!(
            text.contains(" f19 (") && !text.contains(" f20 (") && text.contains(" and 3 more."),
            "{text}"
        );
        assert!(text.contains("not known") && !text.contains("rm -rf"), "{text}");
        assert!(text.ends_with("The rest is in tt/removing-1"), "{text}");
    }
}
