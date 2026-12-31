//! Updates put in the place of an installed app, with keys made in the test. Every app lies in a folder of the test, and none is started.

use paddock_updater::place::{Disk, Ours, RealDisk, Step};
use paddock_updater::signing::{SigningKey, comment};
use paddock_updater::{Package, Product, UpdateError, UpdateErrorKind, UpdateKey};
use semver::Version;
use std::cell::RefCell;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// A package and its signature.
pub struct Made {
    pub file: PathBuf,
    pub signature: String,
    pub version: String,
}

impl Made {
    pub fn package(&self) -> Package<'_> {
        static NOTHING: serde_json::Value = serde_json::Value::Null;
        Package {
            file: &self.file,
            manifest: &NOTHING,
            version: &self.version,
            signature: &self.signature,
            size: None,
        }
    }
}

pub struct Try {
    pub dir: tempfile::TempDir,
    pub key: SigningKey,
}

impl Try {
    pub fn new() -> Try {
        Try {
            dir: tempfile::tempdir().unwrap(),
            key: SigningKey::generate().unwrap(),
        }
    }

    pub fn ours(&self) -> Ours {
        Ours {
            product: Product::new("Try App").unwrap(),
            key: UpdateKey::parse(&self.key.public_text()).unwrap(),
        }
    }

    /// Signs `bytes` as the file `named`.
    pub fn sign(&self, bytes: &[u8], named: &str, version: &str) -> Made {
        let file = self.dir.path().join(format!("download-{version}"));
        std::fs::write(&file, bytes).unwrap();
        Made {
            file,
            signature: self.key.sign(bytes, &comment(named, version)),
            version: version.into(),
        }
    }
}

/// What lies in the folder besides `known`: nothing may be left there.
fn beside(folder: &Path, known: &str) -> Vec<String> {
    let names = std::fs::read_dir(folder).unwrap();
    let names = names.map(|e| e.unwrap().file_name().into_string().unwrap());
    names.filter(|name| name != known).collect()
}

fn refused(outcome: Result<(), UpdateError>, kind: UpdateErrorKind, says: &str) {
    let e = outcome.expect_err(says);
    assert_eq!(e.kind(), kind, "{e}");
    assert!(e.to_string().contains(says), "{e}");
}

/// A disk without room for the copy, or for what has to be kept.
struct Full {
    copy: bool,
}

impl Full {
    const EACH: [Full; 2] = [Full { copy: true }, Full { copy: false }];
}

impl Disk for Full {
    fn copy(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        if self.copy {
            return Err(ErrorKind::StorageFull.into());
        }
        RealDisk.copy(from, to)
    }

    fn keep(&self, _: &Path) -> std::io::Result<()> {
        Err(ErrorKind::StorageFull.into())
    }
}

/// The disk, and what `look` found in the place of the app at the beginning of each step.
struct Watched<F> {
    look: F,
    seen: RefCell<Vec<(&'static str, String)>>,
    /// The names are not confirmed.
    unsure: bool,
}

impl<F: Fn(&Path) -> String> Watched<F> {
    fn new(look: F) -> Self {
        let seen = RefCell::default();
        Watched {
            look,
            seen,
            unsure: false,
        }
    }

    fn see(&self, step: &'static str, at: &Path) {
        self.seen.borrow_mut().push((step, (self.look)(at)));
    }

    fn seen(self) -> Vec<(&'static str, String)> {
        self.seen.into_inner()
    }
}

impl<F: Fn(&Path) -> String> Disk for Watched<F> {
    fn keep(&self, file: &Path) -> std::io::Result<()> {
        self.see("keep", file);
        RealDisk.keep(file)
    }

    fn keep_names(&self, folder: &Path) -> std::io::Result<()> {
        self.see("keep names", folder);
        if self.unsure {
            return Err(ErrorKind::Other.into());
        }
        RealDisk.keep_names(folder)
    }

    #[cfg(target_os = "macos")]
    fn exchange(&self, one: &Path, other: &Path) -> std::io::Result<()> {
        self.see("exchange", one);
        RealDisk.exchange(one, other)
    }
}

/// What `ask` says while nothing can be written to `folder`. `None`: this user may write everywhere.
#[cfg(unix)]
fn locked<T>(folder: &Path, ask: impl FnOnce() -> T) -> Option<T> {
    use std::os::unix::fs::PermissionsExt;
    let rights = |mode| {
        let rights = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(folder, rights).unwrap();
    };
    rights(0o555);
    let as_root = std::fs::write(folder.join("try-it"), "").is_ok();
    let answer = ask();
    rights(0o755);
    (!as_root).then_some(answer)
}

#[cfg(unix)]
mod appimage {
    use super::*;
    use paddock_updater::Installer;
    use paddock_updater::place::appimage::InAppImage;
    use std::os::unix::fs::PermissionsExt;

    const NAME: &str = "Try App_1.1.0_amd64.AppImage";

    struct There {
        made: Try,
        folder: PathBuf,
        file: PathBuf,
    }

    impl There {
        /// The AppImage lies in a folder of its own, under a name that the user gave it.
        fn new() -> There {
            let made = Try::new();
            let folder = made.dir.path().join("apps");
            std::fs::create_dir(&folder).unwrap();
            let file = folder.join("try");
            paddock_testkit::exe::write_program(&file, "old").unwrap();
            // Rights that nothing gives by itself, so that a copy without them is seen.
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o750)).unwrap();
            There { made, folder, file }
        }

        fn installer(&self) -> InAppImage {
            InAppImage::new(&self.file, Version::new(1, 0, 0), self.made.ours()).unwrap()
        }

        fn is(&self, holds: &str) {
            assert_eq!(std::fs::read_to_string(&self.file).unwrap(), holds);
            assert_eq!(beside(&self.folder, "try"), [""; 0]);
        }
    }

    #[test]
    fn an_appimage_goes_from_one_version_to_the_next_and_keeps_its_name_and_rights() {
        let there = There::new();
        let new = there.made.sign(b"new", NAME, "1.1.0");
        let mut steps = Vec::new();
        let mut tell = |step| {
            steps.push(step);
            // Ended here, a whole file would be left: the old one or the new one.
            let holds = std::fs::read_to_string(&there.file).unwrap();
            let wanted = if step == Step::Placed { "new" } else { "old" };
            assert_eq!(holds, wanted, "{step:?}");
        };
        there
            .installer()
            .place(&new.package(), &RealDisk, &mut tell)
            .unwrap();
        let all = [Step::Copied, Step::Checked, Step::Opened, Step::Placed];
        assert_eq!(steps, all);
        there.is("new");
        let rights = std::fs::metadata(&there.file).unwrap().permissions();
        assert_eq!(rights.mode() & 0o777, 0o750);
    }

    /// As the updater does it at the exit.
    #[test]
    fn the_updater_reaches_all_of_it_through_the_installer() {
        let there = There::new();
        let new = there.made.sign(b"new", NAME, "1.1.0");
        there.installer().install(&new.package(), true).unwrap();
        there.is("new");
        let again = there.made.sign(b"newest", NAME, "1.0.0");
        assert!(there.installer().install(&again.package(), true).is_err());
        there.is("new");
    }

    #[test]
    fn a_link_to_the_appimage_stays_and_its_file_is_replaced() {
        let there = There::new();
        let link = there.made.dir.path().join("link");
        std::os::unix::fs::symlink(&there.file, &link).unwrap();
        let ours = there.made.ours();
        let installer = InAppImage::new(&link, Version::new(1, 0, 0), ours).unwrap();
        let new = there.made.sign(b"new", NAME, "1.1.0");
        installer
            .place(&new.package(), &RealDisk, &mut |_| {})
            .unwrap();
        assert!(link.symlink_metadata().unwrap().is_symlink());
        there.is("new");
    }

    #[test]
    fn what_is_not_ours_is_never_put_in_place() {
        use UpdateErrorKind::{NotInstalled, SignatureInvalid};
        let there = There::new();
        let place = |new: &Made| {
            there
                .installer()
                .place(&new.package(), &RealDisk, &mut |_| {})
        };

        let other = Try::new();
        let new = other.sign(b"new", NAME, "1.1.0");
        refused(place(&new), SignatureInvalid, "another key");

        let new = there.made.sign(b"new", NAME, "1.1.0");
        std::fs::write(&new.file, "bad").unwrap();
        refused(place(&new), SignatureInvalid, "does not match");

        for named in [
            "Other_1.1.0_amd64.AppImage",
            "Try App_1.1.0_amd64.deb",
            "Try App.app.tar.gz",
        ] {
            let new = there.made.sign(b"new", named, "1.1.0");
            refused(place(&new), SignatureInvalid, "signature was made for");
        }

        for old in ["1.0.0", "0.9.0"] {
            let named = format!("Try App_{old}_amd64.AppImage");
            let new = there.made.sign(b"new", &named, old);
            refused(place(&new), NotInstalled, "not newer");
        }
        there.is("old");
    }

    #[test]
    fn a_download_swapped_after_it_was_copied_is_not_installed() {
        for at in [Step::Copied, Step::Checked] {
            let there = There::new();
            let new = there.made.sign(b"new", NAME, "1.1.0");
            let swap = &mut |step| {
                if step == at {
                    std::fs::write(&new.file, "bad").unwrap();
                }
            };
            there
                .installer()
                .place(&new.package(), &RealDisk, swap)
                .unwrap();
            there.is("new");
        }
    }

    #[test]
    fn a_full_disk_changes_nothing_and_says_how_much_room_is_needed() {
        let there = There::new();
        let new = there.made.sign(b"new", NAME, "1.1.0");
        for disk in Full::EACH {
            let outcome = there.installer().place(&new.package(), &disk, &mut |_| {});
            refused(outcome, UpdateErrorKind::DiskFull, "needs about 3");
            there.is("old");
        }
    }

    #[test]
    fn the_new_file_is_on_the_disk_before_it_gets_the_name() {
        let there = There::new();
        let new = there.made.sign(b"new", NAME, "1.1.0");
        let disk = Watched::new(|_| std::fs::read_to_string(&there.file).unwrap());
        there
            .installer()
            .place(&new.package(), &disk, &mut |_| {})
            .unwrap();
        assert_eq!(disk.seen(), [("keep", "old".to_string())]);
        there.is("new");
    }

    #[test]
    fn a_newer_file_that_the_user_put_there_meanwhile_stays() {
        let there = There::new();
        let installer = there.installer();
        let theirs = there.folder.join("theirs");
        std::fs::write(&theirs, "own").unwrap();
        std::fs::rename(&theirs, &there.file).unwrap();
        let new = there.made.sign(b"new", NAME, "1.1.0");
        let outcome = installer.place(&new.package(), &RealDisk, &mut |_| {});
        refused(outcome, UpdateErrorKind::NotInstalled, "was replaced");
        there.is("own");
    }

    #[test]
    fn a_folder_that_may_not_be_written_is_said_with_a_way_out() {
        let there = There::new();
        let installer = there.installer();
        let new = there.made.sign(b"new", NAME, "1.1.0");
        let Some(outcome) = locked(&there.folder, || {
            installer.place(&new.package(), &RealDisk, &mut |_| {})
        }) else {
            paddock_testkit::not_measured!(
                "root may write to every folder; run the test as a user"
            );
        };
        refused(
            outcome,
            UpdateErrorKind::NotInstalled,
            "You may not change the folder",
        );
        there.is("old");
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use paddock_updater::place::macos::{InApp, app_of};

    const ID: &str = "net.example.try";

    /// Makes an app in `into`, sealed without an identity: no keychain is opened.
    fn app(into: &Path, id: &str, version: &str) -> PathBuf {
        let app = into.join("Try App.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::create_dir_all(app.join("Contents/Resources")).unwrap();
        let info = format!(
            r#"<plist version="1.0"><dict><key>CFBundleExecutable</key><string>try</string><key>CFBundleIdentifier</key><string>{id}</string>
               <key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>"#
        );
        std::fs::write(app.join("Contents/Info.plist"), info).unwrap();
        std::fs::write(app.join("Contents/Resources/text"), version).unwrap();
        std::fs::copy("/usr/bin/true", app.join("Contents/MacOS/try")).unwrap();
        paddock_codesign::seal(&app, id, &[], &paddock_codesign::Signer::Nobody).unwrap();
        app
    }

    /// Packs what lies in `folder`.
    fn packed(folder: &Path) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        tar.follow_symlinks(false);
        tar.append_dir_all("", folder).unwrap();
        tar.into_inner().unwrap().finish().unwrap()
    }

    struct There {
        made: Try,
        folder: PathBuf,
        app: PathBuf,
    }

    impl There {
        fn new() -> There {
            let made = Try::new();
            let folder = made.dir.path().join("Applications");
            let app = app(&folder, ID, "1.0.0");
            There { made, folder, app }
        }

        /// A signed update with an app of this id and version in it, after `change`.
        fn update(&self, id: &str, version: &str, change: impl FnOnce(&Path)) -> Made {
            let new = tempfile::tempdir().unwrap();
            change(&app(new.path(), id, version));
            self.made
                .sign(&packed(new.path()), "Try App.app.tar.gz", "1.1.0")
        }

        fn place(&self, new: &Made) -> Result<(), UpdateError> {
            let installer = InApp::new(self.app.clone(), self.made.ours());
            installer.place(&new.package(), &RealDisk, &mut |_| {})
        }

        fn is(&self, version: &str) {
            whole(&self.app, version);
            assert_eq!(beside(&self.folder, "Try App.app"), [""; 0]);
        }
    }

    fn whole(app: &Path, version: &str) {
        paddock_codesign::verify(app).unwrap();
        let text = std::fs::read_to_string(app.join("Contents/Resources/text"));
        assert_eq!(text.unwrap(), version);
    }

    #[test]
    fn an_app_goes_from_one_version_to_the_next_and_is_whole_after_each_step() {
        let there = There::new();
        let new = there.update(ID, "1.1.0", |_| {});
        let mut steps = Vec::new();
        let mut tell = |step| {
            steps.push(step);
            // Ended here, a whole app would be left.
            let version = if step == Step::Placed {
                "1.1.0"
            } else {
                "1.0.0"
            };
            whole(&there.app, version);
        };
        let installer = InApp::new(there.app.clone(), there.made.ours());
        installer
            .place(&new.package(), &RealDisk, &mut tell)
            .unwrap();
        let all = [Step::Copied, Step::Checked, Step::Opened, Step::Placed];
        assert_eq!(steps, all);
        there.is("1.1.0");
    }

    /// The versions of the app in its place and of the one that waits beside it.
    fn versions(there: &There) -> String {
        let text = |app: &Path| std::fs::read_to_string(app.join("Contents/Resources/text"));
        let names = beside(&there.folder, "Try App.app");
        let waits = match &names[..] {
            [] => "nothing".into(),
            [one] => text(&there.folder.join(one).join("opened/Try App.app")).unwrap(),
            more => panic!("{more:?}"),
        };
        format!("{}, beside it {waits}", text(&there.app).unwrap())
    }

    #[test]
    fn the_new_app_is_on_the_disk_before_the_change_and_the_old_one_goes_after_it() {
        let there = There::new();
        let new = there.update(ID, "1.1.0", |_| {});
        let disk = Watched::new(|_| versions(&there));
        let installer = InApp::new(there.app.clone(), there.made.ours());
        installer.place(&new.package(), &disk, &mut |_| {}).unwrap();
        let (before, after) = ("1.0.0, beside it 1.1.0", "1.1.0, beside it 1.0.0");
        let wanted = [
            ("keep", before),
            ("exchange", before),
            ("keep names", after),
        ];
        assert_eq!(disk.seen(), wanted.map(|(step, at)| (step, at.to_string())));
        there.is("1.1.0");
    }

    #[test]
    fn the_old_app_stays_while_the_disk_does_not_confirm_the_change() {
        let there = There::new();
        let new = there.update(ID, "1.1.0", |_| {});
        let mut disk = Watched::new(|_| String::new());
        disk.unsure = true;
        let installer = InApp::new(there.app.clone(), there.made.ours());
        installer.place(&new.package(), &disk, &mut |_| {}).unwrap();
        assert_eq!(versions(&there), "1.1.0, beside it 1.0.0");
    }

    #[test]
    fn a_full_disk_changes_nothing_and_names_the_room_that_is_needed() {
        let there = There::new();
        let new = there.update(ID, "1.1.0", |_| {});
        let installer = InApp::new(there.app.clone(), there.made.ours());
        for disk in Full::EACH {
            let outcome = installer.place(&new.package(), &disk, &mut |_| {});
            refused(outcome, UpdateErrorKind::DiskFull, "needs about");
            there.is("1.0.0");
        }
    }

    #[test]
    fn a_download_swapped_after_it_was_copied_is_not_installed() {
        for at in [Step::Copied, Step::Checked] {
            let there = There::new();
            let new = there.update(ID, "1.1.0", |_| {});
            let swap = &mut |step| {
                if step == at {
                    std::fs::write(&new.file, "bad").unwrap();
                }
            };
            let installer = InApp::new(there.app.clone(), there.made.ours());
            installer.place(&new.package(), &RealDisk, swap).unwrap();
            there.is("1.1.0");
        }
    }

    #[test]
    fn a_folder_that_may_not_be_written_is_said_with_a_way_out() {
        let there = There::new();
        let new = there.update(ID, "1.1.0", |_| {});
        let Some(outcome) = locked(&there.folder, || there.place(&new)) else {
            paddock_testkit::not_measured!(
                "root may write to every folder; run the test as a user"
            );
        };
        refused(
            outcome,
            UpdateErrorKind::NotInstalled,
            "You may not change the folder",
        );
        there.is("1.0.0");
    }

    #[test]
    fn an_app_sealed_by_another_maker_is_put_in_place_because_the_update_key_decides() {
        let there = There::new();
        paddock_codesign::seal(
            &there.app,
            "net.other.maker",
            &[],
            &paddock_codesign::Signer::Nobody,
        )
        .unwrap();
        there.place(&there.update(ID, "1.1.0", |_| {})).unwrap();
        there.is("1.1.0");
    }

    #[test]
    fn an_app_with_a_broken_seal_is_not_put_in_place() {
        let there = There::new();
        let new = there.update(ID, "1.1.0", |app| {
            std::fs::write(app.join("Contents/Resources/text"), "changed").unwrap();
        });
        refused(there.place(&new), UpdateErrorKind::NotInstalled, "seal");
        there.is("1.0.0");
    }

    #[test]
    fn an_app_that_calls_itself_otherwise_is_not_put_in_place() {
        let there = There::new();
        for (id, version) in [("net.example.other", "1.1.0"), (ID, "1.0.9")] {
            let new = there.update(id, version, |_| {});
            refused(
                there.place(&new),
                UpdateErrorKind::SignatureInvalid,
                "calls itself",
            );
        }
        there.is("1.0.0");
    }

    #[test]
    fn a_newer_app_that_the_user_put_there_meanwhile_stays() {
        let there = There::new();
        let new = there.update(ID, "1.1.0", |_| {});
        std::fs::remove_dir_all(&there.app).unwrap();
        app(&there.folder, ID, "1.2.0");
        refused(
            there.place(&new),
            UpdateErrorKind::NotInstalled,
            "not newer",
        );
        there.is("1.2.0");
    }

    #[test]
    fn what_is_not_ours_is_never_put_in_place() {
        let there = There::new();
        let other = There::new();
        let new = other.update(ID, "1.1.0", |_| {});
        let kind = UpdateErrorKind::SignatureInvalid;
        refused(there.place(&new), kind, "another key");
        let new = there.made.sign(b"x", "Other.app.tar.gz", "1.1.0");
        refused(there.place(&new), kind, "signature was made for");
        there.is("1.0.0");
    }

    #[test]
    fn something_beside_the_app_or_a_link_in_it_is_refused() {
        let there = There::new();
        let new = there.update(ID, "1.1.0", |app| {
            std::fs::write(app.with_file_name("more"), "").unwrap();
        });
        refused(there.place(&new), UpdateErrorKind::NotInstalled, "one app");
        let new = there.update(ID, "1.1.0", |app| {
            std::os::unix::fs::symlink("/", app.join("Contents/out")).unwrap();
        });
        refused(there.place(&new), UpdateErrorKind::NotInstalled, "damaged");
        there.is("1.0.0");
    }

    #[test]
    fn the_app_of_a_program_is_known_only_inside_an_app() {
        let at = |program: &str| app_of(Path::new(program));
        assert_eq!(
            at("/A/Try App.app/Contents/MacOS/try"),
            Some("/A/Try App.app".into())
        );
        assert_eq!(at("/build/debug/try"), None);
        assert_eq!(at("/"), None);
    }
}
