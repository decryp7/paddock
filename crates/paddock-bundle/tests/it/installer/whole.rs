//! The real `paddock-setup` in the real installer: a first install, an update over it and an uninstall, as a person starts them. Its test
//! seams give it a "Program Files" and a part of the registry of the test, where this user plays Administrators.
//!
//! What that leaves out: the programs of other users (`stop-all` ends only this user's), and the token of the person at the desktop
//! (`start-as-user` and `remove-data` use this user's own), because a machine for tests has no desktop. Where this user may not start a
//! program with a token, these two are not measured, and the rest of the whole install shows what the person is told then.

use super::*;
use paddock_setup::{checkdir, native::test_seams, seams};
use paddock_testkit::{TestCommand, not_measured};

/// How the parts of the registry of these tests begin. The seam takes only plain letters.
pub const PREFIX: &str = "paddock-test-";

/// As [`super::own_part`], below the key that the seam allows.
pub fn own_part(id: ProcessId) -> String {
    let (pid, started) = (id.pid(), id.started().as_micros());
    format!("{}{PREFIX}{pid}-{started}", seams::ROOT)
}

const SETUP: &str = env!("CARGO_BIN_EXE_paddock-bundle-test-setup");
const RUN: &str = r"Microsoft\Windows\CurrentVersion\Run";

/// What stands for `HKEY_LOCAL_MACHINE`, by its name below the user's own part. It goes when this is dropped.
struct Registry(String);

impl Drop for Registry {
    fn drop(&mut self) {
        reg("delete", &format!("HKCU\\{}", self.0), &["/f"]);
    }
}

impl Registry {
    /// With `root` as "Program Files", which is made here with the rights of the real one: no ordinary user can change it. `of` is a folder
    /// of the test, whose name begins with a dot.
    fn new(of: &Path, root: &Path) -> Registry {
        test_seams::make_program_files(root).unwrap();
        let of = of.file_name().unwrap().to_string_lossy();
        let made = Registry(format!("{}{of}", own_part(me())));
        let key = format!(r"HKCU\{}\Software\Microsoft\Windows\CurrentVersion", made.0);
        let root = root.display().to_string();
        reg("add", &key, &["/v", "ProgramFilesDir", "/d", &root, "/f"]).unwrap();
        made
    }

    /// The variables with which the program uses it, and `local` for the user's data.
    fn seams(&self, local: &Path) -> Vec<(String, String)> {
        vec![
            (seams::ENV.into(), self.0.clone()),
            (seams::ENV_ACCOUNT.into(), "1".into()),
            ("LOCALAPPDATA".into(), local.display().to_string()),
        ]
    }
}

/// A PC whose app carries the real program.
struct Real {
    pc: Pc,
    _registry: Registry,
}

fn real() -> Option<Real> {
    let mut pc = pc()?;
    std::fs::copy(SETUP, pc.app.built("paddock-setup")).unwrap();
    let (root, local) = (pc.place("Program Files"), pc.place("local"));
    std::fs::remove_dir(&root).unwrap();
    std::fs::create_dir(&local).unwrap();
    let registry = Registry::new(&pc.app.programs().with_file_name(""), &root);
    pc.key = format!(r"{}\Software", registry.0);
    pc.chosen = registry.seams(&local);
    pc.installer = pc.packed("work of the real one");
    Some(Real {
        pc,
        _registry: registry,
    })
}

impl Real {
    /// What the program wrote since this was asked before.
    fn setup_log(&self) -> String {
        let path = self.pc.folder().join("updates").join("setup.log");
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        text
    }

    fn put(&self, file: &str) -> PathBuf {
        self.pc.app_file(file);
        self.pc.folder().join(file)
    }

    /// What starts at the login of everybody.
    fn starts_at_login(&self, name: &str, program: &Path) {
        let program = program.display().to_string();
        self.pc
            .reg("add", RUN, &["/v", name, "/d", &program, "/f"])
            .unwrap();
    }

    fn data(&self) -> PathBuf {
        self.pc.place("local").join("Try App")
    }

    fn is_installed(&self) {
        let mut files = self.pc.files().unwrap();
        files.remove("updates/setup.log");
        assert_eq!(files, INSTALLED.iter().map(|f| f.to_string()).collect());
    }

    /// Puts a program of Windows that runs until somebody ends it in the place of the app's side program, and starts it.
    fn agent_runs(&self) -> Running {
        let agent = self.pc.folder().join("try-agent.exe");
        let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        std::fs::copy(windows.join(r"System32\PING.EXE"), &agent).unwrap();
        let mut asked = command(agent);
        asked.args(["-t", "127.0.0.1"]);
        Running(asked.stdout(std::process::Stdio::null()).spawn().unwrap())
    }
}

/// A program that a failed test doesn't leave behind.
struct Running(std::process::Child);

impl Running {
    fn has_ended(&mut self) -> bool {
        self.0.try_wait().unwrap().is_some()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // Both fail only when it has ended.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Windows starts a program with a token only for an account that may impersonate. An administrator may, the account of a runner often not. No
/// other error is a matter of the machine.
const MAY_NOT_START: &str = "Windows error 1314";

/// The test goes on after it: everything else can be looked at.
fn starts_are_not_measured() {
    not_measured::record(
        env!("CARGO_PKG_NAME"),
        "this account may not start a program with a token (Windows error 1314), so nothing shows that start-as-user and remove-data start one",
        "run it as an administrator: paddock-setup.exe start-as-user prints `started`",
    );
}

#[track_caller]
fn says(log: &str, parts: &[&str]) {
    for part in parts {
        assert!(log.contains(part), "{part}: {log}");
    }
}

/// On a PC that never had the app there is no folder yet: `check-dir` accepts that and makes nothing, and each command after it goes well.
#[test]
fn a_first_install_an_update_and_an_uninstall_with_the_real_program() {
    let Some(real) = real() else { return };
    let pc = &real.pc;
    assert_eq!(pc.files(), None);
    assert_eq!(pc.install("/R"), 0, "{:?}", pc.log());
    real.is_installed();
    assert_eq!(pc.value(UNINSTALL, "DisplayVersion").unwrap(), "1.2.3");
    let log = real.setup_log();
    // `add-files` is the first that finds a folder. What ran before it had no place for a log.
    let first = log.lines().next().unwrap();
    assert!(first.contains("phase=exit code=0 add-files"), "{log}");
    says(
        &log,
        &[
            "code=0 clean-files",
            "phase=check-version The version of paddock-setup.exe could not be read",
            "phase=clean-run removed 0 value(s)",
            "phase=clean-staging removed 0, kept in use 0, failed 0",
        ],
    );
    // Through the function that the last page calls.
    let refused = format!("phase=start-as-user the app was not started: {MAY_NOT_START}");
    let may_start = !log.contains(&refused);
    if may_start {
        says(&log, &["phase=start-as-user the app was started"]);
        let app = format!("started {}", pc.folder().join("try.exe").display());
        wait_until("the start of the app", || pc.said(&app));
    } else {
        starts_are_not_measured();
        let told = format!("NOTE Try App did not start: {MAY_NOT_START}");
        assert!(pc.said(&told), "{:?}", pc.log());
    }

    // Everything that an update has to end, to take away or to clean.
    let old = [
        real.put("old-agent.exe"),
        real.put("data/old.txt"),
        real.put("updates/left of an update/setup.exe"),
    ];
    let mine = real.put("data/mine.txt");
    let list = pc.folder().join("installed-files.txt");
    let names = std::fs::read_to_string(&list).unwrap();
    assert!(names.contains("try-agent.exe\n"), "add-files: {names}");
    std::fs::write(&list, format!("{names}old-agent.exe\ndata/old.txt\n")).unwrap();
    real.starts_at_login("Try App", &pc.folder().join("try.exe"));
    real.starts_at_login("Other", &pc.place("other.exe"));
    let mut agent = real.agent_runs();
    assert_eq!(pc.install("/UPDATE"), 0, "{:?}", pc.log());
    assert!(agent.has_ended(), "stop-all");
    says(
        &real.setup_log(),
        &[
            "phase=check-dir folder accepted",
            "image=try-agent.exe pid=",
            "phase=clean-files removed old-agent.exe",
            "phase=clean-files removed data/old.txt",
            "phase=clean-run removed 1 value(s)",
            "phase=clean-staging removed 1, kept in use 0, failed 0",
        ],
    );
    for gone in old {
        assert!(!gone.try_exists().unwrap(), "{}", gone.display());
    }
    std::fs::remove_file(&mine).expect("a file of the user stays");
    std::fs::remove_dir(mine.parent().unwrap()).unwrap();
    real.is_installed();
    assert_eq!(pc.value(RUN, "Try App"), None);
    assert!(pc.value(RUN, "Other").is_some());

    // `guard` looks when the entry in Settings > Apps isn't there.
    pc.reg("delete", UNINSTALL, &["/f"]).unwrap();
    assert_eq!(pc.install(""), 0, "{:?}", pc.log());
    let none = "phase=guard no per-user copy blocks the install";
    says(&real.setup_log(), &[none]);

    // `not-older` refuses, and `note` writes why.
    let newer = ["/v", "DisplayVersion", "/d", "9.0.0", "/f"];
    pc.reg("add", UNINSTALL, &newer).unwrap();
    assert_eq!(pc.install("/UPDATE"), 47);
    let why = "phase=refused refused (level 47): a newer version is installed";
    says(&real.setup_log(), &[why]);
    real.is_installed();

    // `same-folder` knows the uninstaller that would remove itself.
    assert_eq!(pc.uninstall_in_place(&pc.folder()), 46);
    let same = "phase=same-folder the installer runs from the install folder";
    says(&real.setup_log(), &[same]);

    for with_data in [false, true] {
        std::fs::create_dir_all(real.data().join("logs")).unwrap();
        std::fs::write(real.data().join("logs/log.txt"), "x").unwrap();
        real.starts_at_login("Try App", &pc.folder().join("try.exe"));
        let mut agent = real.agent_runs();
        let mut asked = pc.program(&pc.folder().join("uninstall.exe"));
        if with_data {
            asked.env("PADDOCK_STUB_DELETE_DATA", "1");
        }
        pc.uninstall_by(asked);
        assert!(agent.has_ended(), "stop-all: {:?}", pc.log());
        pc.is_gone();
        assert_eq!(pc.value(RUN, "Try App"), None, "clean-run");
        // `remove-data` starts `remove-my-data`.
        let asked = with_data && may_start;
        assert_eq!(real.data().try_exists().unwrap(), !asked);
        if with_data && !may_start {
            let told = "NOTE the data stays: but your data is still there: nobody could be asked to delete it in your name (code 14).";
            assert!(pc.said(told), "{:?}", pc.log());
        } else {
            assert!(!pc.said("NOTE"), "{:?}", pc.log());
        }
        if !with_data {
            assert_eq!(pc.install(""), 0);
        }
    }
    assert!(pc.place("local").try_exists().unwrap());
}

/// The person sees the words of the program, and nothing is left behind.
#[test]
fn a_folder_that_is_refused_is_named_with_the_reason() {
    let Some(real) = real() else { return };
    let pc = &real.pc;
    let elsewhere = pc.place("Elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    let folder = elsewhere.join("Try App");
    assert_eq!(pc.install_into(&folder.display().to_string()), 41);
    let why = checkdir::DirRefusal::NotInProgramFiles.to_string();
    assert!(pc.said("ABORT level 41") && pc.said(&why), "{:?}", pc.log());
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
    assert_eq!(pc.files(), None);
}

/// Each call of an installer alone, in their order, on a PC that never had the app. At first there is no folder: the commands before the
/// installer makes it go well and make nothing. The first one after that makes `updates\`.
#[test]
fn each_call_goes_well_without_a_folder_and_with_one() {
    let own = tempfile::tempdir().unwrap();
    let place = |name: &str| own.path().join(name);
    let (root, local) = (place("Program Files"), place("local"));
    let registry = Registry::new(own.path(), &root);
    let folder = root.join("Try App");
    let run = |words: &[&str]| {
        let mut asked = TestCommand::new(SETUP);
        for (name, value) in registry.seams(&local) {
            asked.env(name, value);
        }
        let out = asked.args(words).output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
        (out.status.code().unwrap(), said)
    };
    let there = || folder.try_exists().unwrap();
    let dir = folder.display().to_string();
    let note = ["note", "--dir", &dir, "--text", "refused"];
    let guard = [
        "guard",
        "--product",
        "Try App",
        "--main",
        "try.exe",
        "--dir",
        &dir,
    ];
    let stop = ["stop-all", "--dir", &dir, "--images", "try.exe"];
    for (words, code) in [
        (&["check-dir", "--dir", &dir][..], 0),
        (
            &["not-older", "--installed", "1.0.0", "--version", "1.0.1"],
            0,
        ),
        (
            &["not-older", "--installed", "1.0.1", "--version", "1.0.0"],
            13,
        ),
        (&guard, 0),
        (&stop, 0),
        // Nobody wrote anything, so it doesn't say that it did.
        (&note, 5),
    ] {
        let (got, said) = run(words);
        assert_eq!(got, code, "{words:?}: {said}");
        assert!(!there(), "{words:?} made the folder");
    }

    std::fs::create_dir(&folder).unwrap();
    let setup = folder.join("paddock-setup.exe");
    std::fs::copy(SETUP, &setup).unwrap();
    std::fs::write(folder.join("old.dll"), "").unwrap();
    let list = |name: &str, holds: &str| {
        std::fs::write(place(name), holds).unwrap();
        place(name).display().to_string()
    };
    let old = list("old.txt", "old.dll\nnew.dll\n");
    let new = list("new.txt", "new.dll\n");
    let setup = setup.display().to_string();
    let start = |program| ["start-as-user", "--dir", &dir, "--program", program];
    for name in ["Try App", "Other"] {
        std::fs::create_dir_all(local.join(name)).unwrap();
    }
    let log = || std::fs::read_to_string(folder.join(r"updates\setup.log")).unwrap();
    for (words, code, said) in [
        (
            &["add-files", "--dir", &dir, "--list", &old][..],
            0,
            "code=0 add-files: done",
        ),
        (
            &["clean-files", "--dir", &dir, "--keep", &new],
            0,
            "phase=clean-files removed old.dll",
        ),
        (&note, 0, "phase=refused refused"),
    ] {
        let (ended, _) = run(words);
        assert_eq!(ended, code, "{words:?}: {}", log());
        says(&log(), &[said]);
    }
    assert!(!folder.join("old.dll").try_exists().unwrap());
    let kept = std::fs::read_to_string(folder.join("installed-files.txt")).unwrap();
    assert_eq!(kept, "new.dll\n");

    let app = run(&start(&setup));
    let may_start = app != (5, MAY_NOT_START.to_string());
    // What each call says itself, because the log holds the error of the one before too.
    let or_refused = |code, said, refused| match may_start {
        true => (code, said),
        false => (refused, MAY_NOT_START),
    };
    let started = or_refused(0, "started", 5);
    // No program: the person and the log are told Windows' number.
    let no_program = or_refused(5, "Windows error 193", 5);
    // It starts the installed program as this user.
    let (code, why) = or_refused(0, "deleted", 14);
    let about_data = format!("the user's data: {why}");
    let remove = ["remove-data", "--dir", &dir, "--folder", "Try App"];
    for (phase, (ended, said), (code, expected)) in [
        ("start-as-user the app was", app, started),
        (
            "start-as-user the app was not started:",
            run(&start(&old)),
            no_program,
        ),
        ("remove-data", run(&remove), (code, about_data.as_str())),
    ] {
        assert_eq!(
            (ended, said.as_str()),
            (code, expected),
            "{phase}: {}",
            log()
        );
        says(&log(), &[&format!("phase={phase}"), expected]);
    }
    let left = ["Try App", "Other"].map(|name| local.join(name).try_exists().unwrap());
    assert_eq!(left, [!may_start, true]);
    if !may_start {
        starts_are_not_measured();
    }
}
