//! The installer for Windows, really installing: into a folder of the test and a part of the user's registry of its own, without an
//! administrator. A stand-in answers for `paddock-setup`, writes down each call and ends as the test wants. Only [`whole`] has the real one.
//!
//! The letters are the cases of the old test, whose list is in the notes to roadmap 1597 (11.2a). A second user and a restart are steps by
//! hand.

mod whole;

use crate::support::{MANIFEST, Try, drawing, ico};
use paddock_bundle::Source;
use paddock_bundle::installer::{Harness, check, make_with};
use paddock_proc::{Limits, Outcome, Presence, ProcessId, StartTime, command, run_bounded};
use paddock_testkit::wait::wait_until;
use std::collections::BTreeSet;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const PART: &str = "[windows]\nicon = \"icon.ico\"\n";
/// The files of the installed app.
const INSTALLED: [&str; 8] = [
    "installed-files.txt",
    "legal/NOTICES.md",
    "nsis.txt",
    "packaged-as",
    "paddock-setup.exe",
    "try-agent.exe",
    "try.exe",
    "uninstall.exe",
];
const STOP: &str = "--images try.exe,try-agent.exe";

/// What stands for the user's PC, and the app's installer.
struct Pc {
    app: Try,
    installer: PathBuf,
    /// The part of the registry below `HKEY_CURRENT_USER`.
    key: String,
    /// What the stand-in is asked to do.
    chosen: Vec<(String, String)>,
}

/// None without `makensis`, and the test then counts as not measured.
fn pc() -> Option<Pc> {
    if std::env::var_os("PADDOCK_MAKENSIS").is_none() {
        paddock_testkit::not_measured::record(
            env!("CARGO_PKG_NAME"),
            "makensis, which makes the installer, is not named",
            "name the makensis.exe of NSIS 3.13 in PADDOCK_MAKENSIS",
        );
        return None;
    }
    let app = Try::new();
    app.put("bundle.toml", format!("{MANIFEST}{PART}"));
    app.put("icon.ico", ico(&[&drawing(0..32)]));
    app.program("paddock-setup");
    let own = app.programs().with_file_name("pc");
    let folder = app.programs().with_file_name("");
    let name = folder.file_name().unwrap();
    let mut pc = Pc {
        installer: PathBuf::new(),
        key: format!("{} {}", own_part(me()), name.to_string_lossy()),
        chosen: not_the_same(),
        app,
    };
    for folder in ["Program Files", "menu", "desktop", "temp"] {
        std::fs::create_dir_all(own.join(folder)).unwrap();
    }
    remove_parts_of_stopped_runs();
    pc.installer = pc.packed("work");
    Some(pc)
}

/// How the parts of the registry that this test process makes begin. A run that was stopped can't remove its own, so the name says whose it is.
fn own_part(id: ProcessId) -> String {
    let started = id.started().as_micros();
    format!("Software\\Paddock test {}-{started}", id.pid())
}

fn me() -> ProcessId {
    ProcessId::of(std::process::id()).expect("when this process started")
}

/// The process that made the part `name`. None: we didn't make it.
fn whose(name: &str) -> Option<ProcessId> {
    let id = name
        .strip_prefix("Paddock test ")
        .or_else(|| name.strip_prefix(whole::PREFIX))?;
    let id = id.split([' ', '.']).next()?;
    let (pid, started) = id.split_once('-')?;
    let started = StartTime::from_micros(started.parse().ok()?);
    Some(ProcessId::new(pid.parse().ok()?, started))
}

/// Removes what a stopped run left, and nothing of a process that runs or that nobody can look at.
fn remove_parts_of_stopped_runs() {
    // The second one is there only after a test made it.
    for above in ["HKCU\\Software", "HKCU\\Software\\PaddockSetupTest"] {
        let said = reg("query", above, &[]).unwrap_or_default();
        for name in said.lines().filter_map(|line| line.rsplit('\\').next()) {
            if whose(name).is_some_and(|id| id.presence() == Presence::Gone) {
                // Another test may have been first.
                reg("delete", &format!("{above}\\{name}"), &["/f"]);
            }
        }
    }
}

/// What Windows' `reg` prints; None when there is no such key or value.
fn reg(what: &str, key: &str, args: &[&str]) -> Option<String> {
    let mut asked = command("reg.exe");
    asked.arg(what).arg(key).args(args).arg("/reg:64");
    let out = run_bounded(asked, Limits::hang_guarded()).unwrap();
    let Outcome::Exited(status) = out.outcome else {
        panic!("reg {what} {key}: {:?}", out.outcome);
    };
    status
        .success()
        .then(|| String::from_utf8_lossy(out.stdout().bytes().unwrap()).into_owned())
}

/// An uninstaller asks whether it runs in the installed folder. Its copy doesn't.
fn not_the_same() -> Vec<(String, String)> {
    vec![("PADDOCK_STUB_EXIT_SAME_FOLDER".into(), "1".into())]
}

impl Drop for Pc {
    fn drop(&mut self) {
        self.show_log();
        // It may never have been made.
        self.reg("delete", "", &["/f"]);
    }
}

impl Pc {
    fn source(&self) -> Source {
        self.app.source()
    }

    fn place(&self, name: &str) -> PathBuf {
        self.app.programs().with_file_name("pc").join(name)
    }

    /// Where the app is installed.
    fn folder(&self) -> PathBuf {
        self.place("Program Files").join("Try App")
    }

    /// The stand-in ends with `code` when it is asked for `command`.
    fn ends(&mut self, command: &str, code: u8) {
        let name = command.to_uppercase().replace('-', "_");
        self.choose(&format!("EXIT_{name}"), &code.to_string());
    }

    fn choose(&mut self, what: &str, value: &str) {
        self.chosen
            .push((format!("PADDOCK_STUB_{what}"), value.to_string()));
    }

    fn program(&self, path: &Path) -> Command {
        let mut asked = command(path);
        asked
            .env("PADDOCK_STUB_LOG", self.place("log"))
            .env("PADDOCK_STUB_ROOT", self.place("Program Files"))
            .env("PADDOCK_STUB_MENU", self.place("menu"))
            .env("PADDOCK_STUB_DESKTOP", self.place("desktop"))
            .env("TEMP", self.place("temp"))
            .env("TMP", self.place("temp"))
            .envs(self.chosen.iter().map(|(name, value)| (name, value)));
        asked
    }

    /// An installer of the app as it is now, made in the folder `work`.
    fn packed(&self, work: &str) -> PathBuf {
        self.packed_without(work, None)
    }

    /// The same, with a piece of our template taken out.
    fn packed_without(&self, work: &str, piece: Option<&str>) -> PathBuf {
        let harness = Harness {
            key: self.key.clone(),
            setup_version: "9.8.7".into(),
            without: piece.map(String::from),
        };
        let makensis = PathBuf::from(std::env::var_os("PADDOCK_MAKENSIS").unwrap());
        let (programs, work) = (self.app.programs(), self.place(work));
        make_with(&self.source(), &programs, &makensis, &work, Some(&harness)).unwrap()
    }

    /// Installs without a window and without a folder, as a double-click and an update do, and gives the exit code.
    fn install(&self, options: &str) -> i32 {
        self.installs(format!("/S {options}"))
    }

    fn install_into(&self, folder: &str) -> i32 {
        // NSIS takes everything behind /D= for the folder, and wants no quotes.
        self.installs(format!("/S /D={folder}"))
    }

    fn installs(&self, line: String) -> i32 {
        self.begins(&format!("the installer {line}"));
        let mut asked = self.program(&self.installer);
        asked.raw_arg(line);
        let code = ends(asked);
        self.all_ended();
        code
    }

    /// Uninstalls as Windows does: the program makes a copy of itself, starts that and ends. So its end says nothing.
    fn uninstall(&self) {
        self.uninstall_from(&self.folder());
    }

    fn uninstall_from(&self, folder: &Path) {
        self.uninstall_by(self.program(&folder.join("uninstall.exe")));
    }

    fn uninstall_by(&self, uninstaller: Command) {
        self.begins("the uninstaller");
        self.start_uninstall(uninstaller);
        self.all_ended();
        let log = self.log();
        assert!(
            log.iter().any(|line| is_last(line)),
            "it didn't reach its end: {log:?}"
        );
    }

    /// Without `run_bounded`, which would end the copy too.
    fn start_uninstall(&self, mut asked: Command) {
        let status = asked.arg("/S").status().unwrap();
        assert!(status.success());
        wait_until("the uninstaller's last step", || {
            self.log().iter().any(|line| is_last(line))
        });
    }

    /// Starts the uninstaller in the folder that it should remove, and gives the exit code.
    fn uninstall_in_place(&self, folder: &Path) -> i32 {
        self.begins("the uninstaller in place");
        let mut asked = self.program(&folder.join("uninstall.exe"));
        asked.raw_arg(format!("/S _?={}", folder.display()));
        ends(asked)
    }

    /// Waits until nothing runs from the temporary folder: Windows deletes no program that runs. Installers leave nothing there.
    fn all_ended(&self) {
        let temp = self.place("temp");
        wait_until("the end of the uninstaller's copy", || {
            std::fs::remove_dir_all(&temp).is_ok()
        });
        std::fs::create_dir(&temp).unwrap();
    }

    /// A new log for the program that starts now. What the one before wrote is shown.
    fn begins(&self, what: &str) {
        self.show_log();
        eprintln!("{what}");
        std::fs::write(self.place("log"), "").unwrap();
    }

    /// Writes the log into the output of the test, which the test runner prints when the test is red. Otherwise an exit code is all there is.
    fn show_log(&self) {
        match std::fs::read(self.place("log")) {
            Ok(text) => {
                for line in String::from_utf8_lossy(&text).lines() {
                    eprintln!("    {line}");
                }
            }
            // Nothing has started yet.
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => {}
            Err(why) => eprintln!("    its log can't be read: {why}"),
        }
    }

    fn log(&self) -> Vec<String> {
        let text = std::fs::read(self.place("log")).unwrap();
        let text = String::from_utf8_lossy(&text);
        let lines = text.lines().map(|line| line.trim_end().to_string());
        // It runs beside the others, so its line may stand anywhere.
        lines.filter(|line| line != "hold-installing").collect()
    }

    /// The commands of the stand-in in their order.
    fn calls(&self) -> Vec<String> {
        let words = self.log().into_iter();
        words
            .filter_map(|line| line.split(' ').next().map(String::from))
            .filter(|word| *word == word.to_lowercase())
            .collect()
    }

    fn said(&self, part: &str) -> bool {
        self.log().iter().any(|line| line.contains(part))
    }

    /// The installed files. None without a folder.
    fn files(&self) -> Option<BTreeSet<String>> {
        let folder = self.folder();
        let there = folder.try_exists().unwrap();
        there.then(|| {
            let files = paddock_bundle::stage::files(&folder).unwrap();
            files.into_keys().collect()
        })
    }

    /// Puts a file into the installed folder.
    fn app_file(&self, name: &str) {
        let path = self.folder().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }

    fn is_installed(&self) {
        self.is_installed_beside(&[]);
    }

    fn is_installed_beside(&self, others: &[&str]) {
        let expected = INSTALLED.iter().chain(others).map(|name| name.to_string());
        assert_eq!(self.files().unwrap(), expected.collect());
        assert_eq!(
            self.value(UNINSTALL, "DisplayVersion").as_deref(),
            Some("1.2.3")
        );
    }

    /// Folder, shortcuts and everything in the registry are gone.
    fn is_gone(&self) {
        assert_eq!(self.files(), None);
        assert_eq!(self.value(UNINSTALL, "DisplayVersion"), None);
        for (key, name) in ENTRIES {
            assert_eq!(self.value(key, name), None, "{key} {name}");
        }
        for folder in ["menu", "desktop"] {
            let left = std::fs::read_dir(self.place(folder)).unwrap().count();
            assert_eq!(left, 0, "{folder}");
        }
    }

    /// A value of the test's part of the registry.
    fn value(&self, key: &str, name: &str) -> Option<String> {
        let kind = if name.is_empty() { "/ve" } else { "/v" };
        let args = if name.is_empty() {
            vec![kind]
        } else {
            vec![kind, name]
        };
        let said = self.reg("query", key, &args)?;
        // `    DisplayVersion    REG_SZ    1.2.3`
        let line = said.lines().find(|line| line.contains("    REG_"))?;
        let (_, value) = line.split_once("    REG_")?;
        let (_, value) = value.split_once("    ").unwrap_or((value, ""));
        Some(value.trim_end().to_string())
    }

    /// [`reg`] below the test's part of the registry.
    fn reg(&self, what: &str, key: &str, args: &[&str]) -> Option<String> {
        let key = format!("HKCU\\{}\\{key}", self.key);
        reg(what, key.trim_end_matches('\\'), args)
    }
}

const UNINSTALL: &str = r"Microsoft\Windows\CurrentVersion\Uninstall\Try App";
/// Some of what is registered for the app's file type and link.
const ENTRIES: [(&str, &str); 4] = [
    (r"Classes\.try", ""),
    (r"Classes\.try\OpenWithProgids", "net.example.try.try"),
    (r"Classes\net.example.try.try\shell\open\command", ""),
    (r"Classes\try-app\shell\open\command", ""),
];

/// The last line that an uninstaller writes.
fn is_last(line: &str) -> bool {
    line.starts_with("FINISH_UNINSTALL") || line.starts_with("ABORT")
}

fn ends(asked: Command) -> i32 {
    let out = run_bounded(asked, Limits::hang_guarded()).unwrap();
    match out.outcome {
        Outcome::Exited(status) => status.code().unwrap(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn what_a_stopped_run_left_goes_and_what_a_running_one_has_stays() {
    // The same pid with another start is a process that has ended.
    let ended = ProcessId::new(me().pid(), StartTime::from_micros(1));
    let names: [fn(ProcessId) -> String; 2] = [
        |id| format!("{} two words", own_part(id)),
        |id| format!("{}.two-words", whole::own_part(id)),
    ];
    for name in names {
        let [left, runs] = [ended, me()].map(|id| format!("HKCU\\{}", name(id)));
        for key in [&left, &runs] {
            reg("add", &format!("{key}\\below"), &["/f"]).unwrap();
        }
        remove_parts_of_stopped_runs();
        let there = [&left, &runs].map(|key| reg("query", key, &[]).is_some());
        reg("delete", &runs, &["/f"]);
        assert_eq!(there, [false, true]);
    }
}

/// P: somebody copies the uninstaller into a folder of theirs, puts programs of their own beside it and lets an administrator start it.
/// Nothing in that folder runs, and the installed app stays whole.
#[test]
fn nothing_runs_from_a_folder_of_somebody_else() {
    let Some(pc) = pc() else { return };
    assert_eq!(pc.install(""), 0);
    for theirs in [pc.place("theirs"), pc.place("Program Files").join("Theirs")] {
        std::fs::create_dir(&theirs).unwrap();
        for name in ["uninstall.exe", "paddock-setup.exe", "try.exe"] {
            std::fs::copy(pc.folder().join(name), theirs.join(name)).unwrap();
        }
        let refused = |log: Vec<String>| {
            assert_eq!(log.len(), 2, "something ran: {log:?}");
            assert_eq!(
                log[0],
                "NOTE untrusted uninstall folder: nothing in it is run"
            );
            assert!(
                log[1].starts_with("ABORT level 45: This is not the installed copy"),
                "{log:?}"
            );
        };
        assert_eq!(pc.uninstall_in_place(&theirs), 45);
        refused(pc.log());
        pc.uninstall_from(&theirs);
        refused(pc.log());
        assert_eq!(std::fs::read_dir(&theirs).unwrap().count(), 3);
        pc.is_installed();
    }
}

/// In place of the cases G, K2, M5, N and half of H.
#[test]
fn an_uninstaller_started_in_place_removes_nothing() {
    let Some(mut pc) = pc() else { return };
    assert_eq!(pc.install(""), 0);
    assert_eq!(pc.uninstall_in_place(&pc.folder()), 46);
    assert_eq!(pc.calls(), ["same-folder", "note"]);
    assert!(pc.said("Use Settings > Apps to uninstall it."));
    pc.is_installed();

    // By another name of the folder, which only the tool knows.
    pc.ends("same-folder", 0);
    let short = pc.place("Another spelling").join("Try App");
    copy_all(&pc.folder(), &short);
    pc.begins("the uninstaller, by hand");
    let mut asked = pc.program(&short.join("uninstall.exe"));
    asked.raw_arg(format!("/S _?={}", pc.folder().display()));
    assert_eq!(ends(asked), 46);
    pc.is_installed();

    pc.ends("same-folder", 1);
    pc.uninstall();
    pc.is_gone();
}

fn copy_all(from: &Path, to: &Path) {
    for (name, path) in paddock_bundle::stage::files(from).unwrap() {
        let copy = to.join(name);
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::copy(path, copy).unwrap();
    }
}

/// A, E and F.
#[test]
fn install_update_and_uninstall() {
    let Some(pc) = pc() else { return };
    assert_eq!(pc.install(""), 0);
    let first = [
        "check-dir",
        "guard",
        "stop-all",
        "add-files",
        "clean-files",
        "check-version",
        "clean-run",
        "clean-staging",
    ];
    assert_eq!(pc.calls(), first);
    let folder = pc.folder().display().to_string();
    for part in [
        format!("stop-all --dir {folder} {STOP}"),
        format!("check-version --dir {folder} --expect 9.8.7"),
        format!("clean-run --dir {folder} --scope machine"),
        format!("guard --product Try App --main try.exe --dir {folder}"),
    ] {
        assert!(pc.log().contains(&part), "{part}: {:?}", pc.log());
    }
    pc.is_installed();
    let command = format!("\"{folder}\\try.exe\" \"%1\"");
    for (key, name) in ENTRIES {
        assert!(pc.value(key, name).is_some(), "{key} {name}");
        if key.ends_with("command") {
            assert_eq!(pc.value(key, name).as_deref(), Some(command.as_str()));
        }
    }
    assert_eq!(
        pc.value(r"Classes\.try", "").as_deref(),
        Some("net.example.try.try")
    );
    for folder in ["menu", "desktop"] {
        let shortcut = std::fs::read(pc.place(folder).join("Try App.lnk")).unwrap();
        let id: Vec<u8> = "net.example.try"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(
            shortcut.windows(id.len()).any(|part| part == id),
            "{folder}: no id for notifications"
        );
    }

    // The user threw the shortcut away and told Windows to open the files with something else.
    std::fs::remove_file(pc.place("desktop").join("Try App.lnk")).unwrap();
    pc.reg("add", r"Classes\.try", &["/ve", "/d", "other", "/f"])
        .unwrap();
    std::fs::write(pc.folder().join("try.exe"), "old").unwrap();
    assert_eq!(pc.install("/UPDATE /R"), 0);
    let update = [
        "check-dir",
        "not-older",
        "stop-all",
        "add-files",
        "clean-files",
        "check-version",
        "clean-run",
        "clean-staging",
        "start-as-user",
    ];
    assert_eq!(pc.calls(), update);
    assert_eq!(
        pc.log().last(),
        Some(&format!(
            "start-as-user --dir {folder} --program {folder}\\try.exe"
        ))
    );
    pc.is_installed();
    assert_ne!(std::fs::read(pc.folder().join("try.exe")).unwrap(), b"old");
    assert_eq!(std::fs::read_dir(pc.place("desktop")).unwrap().count(), 0);
    assert_eq!(pc.value(r"Classes\.try", "").as_deref(), Some("other"));

    pc.uninstall();
    assert_eq!(
        pc.calls(),
        [
            "same-folder",
            "check-dir",
            "stop-all",
            "clean-files",
            "clean-run"
        ]
    );
    assert!(pc.said("--scope all"));
    assert!(
        pc.said("FINISH_UNINSTALL outcome=removed tries=0"),
        "{:?}",
        pc.log()
    );
    assert_eq!(
        pc.value(r"Classes\.try", "").as_deref(),
        Some("other"),
        "it isn't ours"
    );
    pc.reg("delete", r"Classes\.try", &["/f"]).unwrap();
    pc.is_gone();
}

/// An app that somebody put into another folder of Program Files is updated there, and nowhere else is a second copy made.
#[test]
fn the_app_stays_where_it_is() {
    let Some(pc) = pc() else { return };
    let other = pc.place("Program Files").join("Another Name");
    let folder = other.display().to_string();
    assert_eq!(pc.install_into(&folder), 0);
    std::fs::write(other.join("try.exe"), "old").unwrap();
    assert_eq!(pc.install("/UPDATE"), 0);
    assert_ne!(std::fs::read(other.join("try.exe")).unwrap(), b"old");
    assert_eq!(pc.files(), None);
    let place = pc.value(UNINSTALL, "InstallLocation");
    assert_eq!(place.as_deref(), Some(folder.as_str()));
    assert_eq!(pc.install_into(&pc.folder().display().to_string()), 49);
    assert!(
        pc.said(&format!("already installed in {folder}.")),
        "{:?}",
        pc.log()
    );
    assert_eq!(pc.calls(), ["note"]);
    assert_eq!(pc.files(), None);
    // Somebody deleted the first copy by hand: there is nothing to protect any more.
    std::fs::remove_dir_all(&other).unwrap();
    assert_eq!(pc.install_into(&pc.folder().display().to_string()), 0);
    pc.is_installed();
}

/// The installers from before this form wrote their folder between quotes. Such an app is uninstalled first: nothing of it is touched.
#[test]
fn an_app_from_an_older_form_of_installer_is_uninstalled_first() {
    let Some(pc) = pc() else { return };
    assert_eq!(pc.install(""), 0);
    let quoted = format!("\"{}\"", pc.folder().display());
    let args = ["/v", "InstallLocation", "/d", &quoted, "/f"];
    pc.reg("add", UNINSTALL, &args).unwrap();
    std::fs::write(pc.folder().join("try.exe"), "old").unwrap();
    let files = pc.files();
    for options in ["", "/UPDATE /R"] {
        assert_eq!(pc.install(options), 50, "{:?}", pc.log());
        let says =
            "Uninstall the older Try App first (Settings > Apps), then run this installer again.";
        assert!(pc.said(says), "{:?}", pc.log());
        assert_eq!(pc.calls(), ["note"]);
        assert_eq!(pc.files(), files);
        assert_eq!(std::fs::read(pc.folder().join("try.exe")).unwrap(), b"old");
    }
    // Also when another folder is asked for, and nothing is written there.
    let other = pc.place("Program Files").join("Another Name");
    assert_eq!(pc.install_into(&other.display().to_string()), 50);
    let beside = format!("note --dir {}", pc.folder().display());
    assert!(pc.said(&beside), "{:?}", pc.log());
    assert!(!other.try_exists().unwrap());
    // Its uninstaller is gone, so nobody could follow that advice.
    std::fs::remove_file(pc.folder().join("uninstall.exe")).unwrap();
    assert_eq!(pc.install(""), 0);
    pc.is_installed();
}

/// The files that only the older version has go, and nothing else.
#[test]
fn an_update_leaves_no_old_files() {
    let Some(mut pc) = pc() else { return };
    assert_eq!(pc.install(""), 0);
    let folder = pc.folder();
    for file in ["old-agent.exe", "data/old.txt", "data/mine.txt"] {
        pc.app_file(file);
    }
    let list = folder.join("installed-files.txt");
    let old = std::fs::read_to_string(&list).unwrap();
    std::fs::write(&list, format!("{old}old-agent.exe\ndata/old.txt\n")).unwrap();
    let agent = held(&folder.join("old-agent.exe"));
    assert_eq!(pc.install("/UPDATE"), 0);
    let left = |pc: &Pc| {
        let files = pc.files().unwrap().into_iter();
        files
            .filter(|file| !INSTALLED.contains(&file.as_str()))
            .collect::<Vec<_>>()
    };
    assert_eq!(left(&pc), ["data/mine.txt", "old-agent.exe"]);
    drop(agent);
    // The next one tries again. An install goes on without an answer.
    pc.ends("clean-files", 5);
    assert_eq!(pc.install("/UPDATE"), 0);
    assert_eq!(left(&pc), ["data/mine.txt"]);
    pc.is_installed_beside(&["data/mine.txt"]);
}

/// A program that nobody could end holds a file of the app.
#[test]
fn a_file_that_can_not_be_replaced_is_no_success() {
    let Some(pc) = pc() else { return };
    assert_eq!(pc.install(""), 0);
    let agent = pc.folder().join("try-agent.exe");
    let version = || pc.value(UNINSTALL, "DisplayVersion");
    pc.reg(
        "add",
        UNINSTALL,
        &["/v", "DisplayVersion", "/d", "1.0.0", "/f"],
    )
    .unwrap();
    let list = pc.folder().join("installed-files.txt");
    std::fs::write(&list, "old.dll\n").unwrap();
    let program = held(&agent);
    assert_eq!(pc.install("/UPDATE /R"), 48);
    // What it had written is known, and what the older version had too.
    let names = std::fs::read_to_string(&list).unwrap();
    assert!(
        names.contains("try.exe\n") && names.contains("old.dll\n"),
        "{names}"
    );
    let what = format!("{} is in use", agent.display());
    assert!(
        pc.log()
            .iter()
            .any(|line| line.starts_with("ABORT level 48") && line.contains(&what))
    );
    assert!(
        pc.log()
            .iter()
            .any(|line| line.starts_with("note") && line.contains(&what))
    );
    assert!(!pc.said("start-as-user"), "half an app was started");
    assert_eq!(version().as_deref(), Some("1.0.0"));

    pc.uninstall();
    assert!(
        pc.said("ABORT level 48") && pc.said(&what),
        "{:?}",
        pc.log()
    );
    assert!(version().is_some() && pc.files().unwrap().contains("uninstall.exe"));
    drop(program);
    assert_eq!(pc.install("/UPDATE"), 0);
    pc.is_installed();
    pc.uninstall();
    pc.is_gone();
}

/// The installer goes on, and the person is told with the tool's reason (a silent one shows no window).
#[test]
fn an_app_that_did_not_start_is_said() {
    let Some(mut pc) = pc() else { return };
    pc.ends("start-as-user", 5);
    pc.choose("SAY_START_AS_USER", "Windows error 1058");
    assert_eq!(pc.install("/R"), 0);
    assert!(
        pc.said("NOTE Try App did not start: Windows error 1058"),
        "{:?}",
        pc.log()
    );
}

/// The updater's own options reach nobody else: Tauri's template handed everything behind /ARGS to the app.
#[test]
fn nothing_of_the_command_line_reaches_the_app() {
    let Some(pc) = pc() else { return };
    assert_eq!(pc.install("/R /ARGS --surprise"), 0);
    let folder = pc.folder().display().to_string();
    assert_eq!(
        pc.log().last(),
        Some(&format!(
            "start-as-user --dir {folder} --program {folder}\\try.exe"
        ))
    );
    assert!(!pc.said("surprise"), "{:?}", pc.log());
}

/// What the installer must do when `command` ends with `code`: its own exit code and a part of its message.
struct Refusal {
    command: &'static str,
    code: u8,
    level: i32,
    says: &'static str,
}

/// B, D, D2, D3 and L1: a first install that is refused leaves nothing.
#[test]
fn a_first_install_that_is_refused_leaves_nothing() {
    let Some(mut pc) = pc() else { return };
    let not_running = "It is not known whether it is still running (code 5). Restart Windows";
    let no_older =
        "It is not known whether an older copy is installed for one user (code 5). Restart Windows";
    let words = "what the tool says about the folder";
    for (command, code, level, says) in [
        ("check-dir", 3, 41, words),
        ("check-dir", 6, 41, words),
        // It said nothing.
        ("check-dir", 5, 41, "It is not known whether the folder"),
        (
            "stop-all",
            11,
            42,
            "could not be closed for every signed-in user",
        ),
        ("stop-all", 5, 43, not_running),
        ("guard", 5, 43, no_older),
    ] {
        let refusal = Refusal {
            command,
            code,
            level,
            says,
        };
        pc.chosen = not_the_same();
        if says == words {
            pc.choose("SAY_CHECK_DIR", words);
        }
        pc.refuses(&refusal);
        assert_eq!(pc.files(), None, "{command} {code}");
        assert_eq!(pc.value(UNINSTALL, "DisplayName"), None);
        assert!(!pc.said("setup.log"), "nobody wrote one: {:?}", pc.log());
        // A folder that was refused isn't safe to write a reason into.
        assert_eq!(pc.calls().contains(&"note".into()), level != 41);
        assert_eq!(
            pc.calls().contains(&"stop-all".into()),
            command == "stop-all"
        );
    }
}

impl Pc {
    fn refuses(&mut self, r: &Refusal) {
        self.ends(r.command, r.code);
        assert_eq!(self.install(""), r.level, "{} {}", r.command, r.code);
        let start = format!("ABORT level {}: ", r.level);
        let log = self.log();
        let said = log
            .iter()
            .any(|line| line.starts_with(&start) && line.contains(r.says));
        assert!(said, "{} {}: {log:?}", r.command, r.code);
    }
}

/// K1, and an older version over a newer one: what is installed stays as it is.
#[test]
fn an_update_that_is_refused_changes_nothing() {
    let Some(mut pc) = pc() else { return };
    assert_eq!(pc.install(""), 0);
    for (command, code, level, says) in [
        ("stop-all", 5, 43, "not known whether it is still running"),
        (
            "not-older",
            13,
            47,
            "Try App 1.2.3 is installed, and this is the older version 1.2.3.",
        ),
    ] {
        pc.chosen = not_the_same();
        std::fs::write(pc.folder().join("try.exe"), "installed").unwrap();
        pc.refuses(&Refusal {
            command,
            code,
            level,
            says,
        });
        pc.is_installed();
        assert_eq!(
            std::fs::read(pc.folder().join("try.exe")).unwrap(),
            b"installed"
        );
    }
    // A version that nobody can read is a damaged install, which this repairs.
    pc.chosen = not_the_same();
    pc.ends("not-older", 5);
    assert_eq!(pc.install(""), 0);
    assert_ne!(
        std::fs::read(pc.folder().join("try.exe")).unwrap(),
        b"installed"
    );
}

/// C, C2 and C3: an older copy that is installed for one user.
#[test]
fn an_older_copy_of_one_user_stops_it_and_runs_on() {
    let Some(mut pc) = pc() else { return };
    let old = r"C:\Users\one\AppData\Local\Try App\try.exe";
    pc.choose(
        "SAY_GUARD",
        &format!("An older copy is installed for one.\r\nRESTART:{old}"),
    );
    pc.ends("guard", 2);
    for (options, starts) in [("/UPDATE /R", true), ("/R", false)] {
        assert_eq!(pc.install(options), 40, "{options}");
        let log = pc.log();
        assert!(
            log.contains(&"ABORT level 40: An older copy is installed for one.".into()),
            "{log:?}"
        );
        assert_eq!(
            log.iter()
                .any(|line| line.ends_with(&format!(" --program {old}"))),
            starts,
            "{log:?}"
        );
        let guard = log.iter().find(|line| line.starts_with("guard ")).unwrap();
        assert_eq!(guard.ends_with(" --update --restart"), starts, "{guard}");
        assert!(pc.said("note --dir") && pc.said("refused (level 40)"));
        assert_eq!(pc.files(), None);
    }
}

/// A user who has the helper switched on: its service is there. The program in the app's folder stands in for the helper, and the app's own
/// program for Windows' `sc`. No service of this computer is asked for anything.
fn with_helper() -> Option<Pc> {
    let mut pc = pc()?;
    let helper = "[windows.helper]\nprogram = \"try-agent\"\nservice = \"TryHelper\"\n";
    pc.app
        .put("bundle.toml", format!("{MANIFEST}{PART}{helper}"));
    pc.installer = pc.packed("work with a helper");
    Some(pc)
}

const SERVICE: &str = r"Services\TryHelper";

fn switched_on(pc: &Pc) {
    pc.reg("add", SERVICE, &["/v", "ImagePath", "/d", "x", "/f"])
        .unwrap();
}

/// The installer never switches a helper on, and updates one that is on when the new files are there.
#[test]
fn an_update_takes_the_helper_with_it() {
    let Some(mut pc) = with_helper() else { return };
    assert_eq!(pc.install(""), 0);
    assert!(pc.said("--images try.exe"), "{:?}", pc.log());
    assert!(!pc.said("--images try.exe,"), "{:?}", pc.log());
    assert!(!pc.said("refresh"), "{:?}", pc.log());

    switched_on(&pc);
    assert_eq!(pc.install("/UPDATE /R"), 0);
    let calls = pc.calls();
    let at = |call: &str| calls.iter().position(|there| there == call).expect(call);
    assert!(at("stop-all") < at("refresh") && at("clean-files") < at("refresh"));
    assert!(at("refresh") < at("start-as-user"), "{calls:?}");
    assert!(!pc.said("was not updated"));

    // The app runs with the older helper too, and offers the update again. The reason is kept.
    for code in [3, 4] {
        pc.ends("refresh", code);
        assert_eq!(pc.install("/UPDATE"), 0);
        let says = format!("was not updated (code {code})");
        assert!(pc.said(&says), "{:?}", pc.log());
        pc.is_installed();
    }
}

#[test]
fn an_uninstall_removes_the_helper_first() {
    let Some(pc) = with_helper() else { return };
    assert_eq!(pc.install(""), 0);
    switched_on(&pc);
    pc.uninstall();
    let calls = pc.calls();
    let at = |call: &str| calls.iter().position(|there| there == call).expect(call);
    assert!(at("stop-all") < at("uninstall") && at("uninstall") < at("clean-files"));
    pc.is_gone();
}

/// The helper's program in the app's folder.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Helper {
    Starts,
    /// Its file is there, and Windows can't start it.
    Damaged,
    Missing,
    /// It would start, and the folder is one that others can change.
    InAnOpenFolder,
}

/// What an uninstall does about the helper.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Does {
    /// It asks the helper, which removes itself.
    Asks,
    /// It asks the helper, which could not remove itself, and the app stays.
    AsksAndStops,
    /// It takes the service away with Windows' own tool, and says that files may be left.
    TakesTheService,
    /// That tool could not either, and the app stays.
    FailsWithTheService,
    /// There is no service, and it says that files may be left.
    SaysIt,
}

/// Every case of an uninstall with a helper, and the next uninstall after one that stopped. By then the service can be gone, because the
/// helper takes it away first.
#[test]
fn an_uninstall_leaves_no_helper_behind_without_saying_so() {
    use Does::*;
    use Helper::*;
    let Some(mut pc) = with_helper() else { return };
    // Whether the service is there, the program, the codes of the helper and of `sc delete`, and what comes of it.
    let table = [
        (true, Starts, 0, 0, Asks),
        (false, Starts, 0, 0, Asks),
        (true, Starts, 1, 0, AsksAndStops),
        (false, Starts, 1, 0, AsksAndStops),
        (true, Damaged, 0, 0, TakesTheService),
        (true, Damaged, 0, 5, FailsWithTheService),
        (false, Damaged, 0, 0, SaysIt),
        (true, Missing, 0, 0, TakesTheService),
        (true, Missing, 0, 5, FailsWithTheService),
        (false, Missing, 0, 0, SaysIt),
        (true, InAnOpenFolder, 0, 0, TakesTheService),
        (true, InAnOpenFolder, 0, 5, FailsWithTheService),
        (false, InAnOpenFolder, 0, 0, SaysIt),
    ];
    for case in table {
        let (service, helper, answers, sc, does) = case;
        pc.chosen = not_the_same();
        assert_eq!(pc.install(""), 0, "{case:?}");
        let program = pc.folder().join("try-agent.exe");
        match helper {
            Starts => {}
            Damaged => std::fs::write(&program, "damaged").unwrap(),
            Missing => std::fs::remove_file(&program).unwrap(),
            InAnOpenFolder => pc.ends("check-dir", 3),
        }
        if service {
            switched_on(&pc);
        }
        pc.ends("uninstall", answers);
        pc.ends("delete", sc);
        pc.uninstall();
        assert_eq!(did(&pc), does, "{case:?}: {:?}", pc.log());

        if matches!(does, AsksAndStops | FailsWithTheService) {
            // The cause is gone, and the service may be.
            pc.reg("delete", SERVICE, &["/f"]);
            pc.ends("uninstall", 0);
            pc.uninstall();
            let then = match helper {
                Starts => Asks,
                Damaged | Missing | InAnOpenFolder => SaysIt,
            };
            assert_eq!(did(&pc), then, "again after {case:?}: {:?}", pc.log());
        }
        pc.reg("delete", SERVICE, &["/f"]);
    }
}

/// An app with a service that runs from its folder. The program stands in for the service's; no service of this computer is asked for anything.
fn with_service() -> Option<Pc> {
    let mut pc = pc()?;
    let service = "[windows.service]\nprogram = \"try-agent\"\nname = \"TryService\"\n";
    pc.app
        .put("bundle.toml", format!("{MANIFEST}{PART}{service}"));
    pc.installer = pc.packed("work with a service");
    // Windows tells the service to stop, then it is stopping, then it doesn't run.
    pc.choose("EXIT_STOP", "0,1061,1062");
    Some(pc)
}

const OWN_SERVICE: &str = r"Services\TryService";

/// The service is there, and `start` says how it starts: 2 with Windows, 3 by hand, 4 never.
fn registered(pc: &Pc, start: &str) {
    for value in [
        ["/v", "ImagePath", "/d", "x", "/f"].as_slice(),
        &["/v", "Start", "/t", "REG_DWORD", "/d", start, "/f"],
    ] {
        pc.reg("add", OWN_SERVICE, value).unwrap();
    }
}

/// What the installer asked the service's program and Windows' own tool, in its order.
fn asked_service(pc: &Pc) -> Vec<String> {
    let words = ["install", "stop", "start", "uninstall"];
    let calls = pc.calls().into_iter();
    calls
        .filter(|call| words.contains(&call.as_str()))
        .collect()
}

/// Only the first installation makes the service. An update stops it before the files and starts it after them, unless somebody switched
/// it off or removed it.
#[test]
fn the_service_is_made_once_and_runs_again_after_an_update() {
    let Some(pc) = with_service() else { return };
    assert_eq!(pc.install(""), 0);
    assert_eq!(asked_service(&pc), ["install"], "{:?}", pc.log());
    assert!(!pc.said("--images try.exe,"), "{:?}", pc.log());
    for (start, asked) in [
        ("2", ["stop", "stop", "stop", "start"].as_slice()),
        ("3", &["stop", "stop", "stop"]),
        ("4", &["stop", "stop", "stop"]),
    ] {
        registered(&pc, start);
        assert_eq!(pc.install("/UPDATE /R"), 0);
        assert_eq!(asked_service(&pc), asked, "{start}: {:?}", pc.log());
        let calls = pc.calls();
        let at = |call: &str| calls.iter().position(|there| there == call).expect(call);
        assert!(
            at("stop-all") < at("stop") && at("stop") < at("add-files"),
            "{calls:?}"
        );
        assert!(pc.said("stop TryService"), "{:?}", pc.log());
        if asked.contains(&"start") {
            assert!(pc.said("start TryService"), "{:?}", pc.log());
            assert!(at("clean-files") < at("start") && at("start") < at("start-as-user"));
        }
        assert!(!pc.said("the service does not run"), "{:?}", pc.log());
    }
}

/// A service that doesn't stop holds its file: nothing is replaced, and the app that is there runs on.
#[test]
fn a_service_that_does_not_stop_ends_the_update_before_the_files() {
    let Some(mut pc) = with_service() else { return };
    assert_eq!(pc.install(""), 0);
    registered(&pc, "2");
    let files = pc.files();
    // Windows refuses, or the service never comes to its end.
    for (codes, last, asked) in [("5", 5, 1), ("0,1061", 1061, 4)] {
        pc.choose("EXIT_STOP", codes);
        assert_eq!(pc.install("/UPDATE /R"), 43);
        let says = format!("its service could not be stopped (code {last})");
        assert!(pc.said(&says), "{:?}", pc.log());
        assert_eq!(asked_service(&pc), vec!["stop"; asked], "{codes}");
        let calls = pc.calls();
        assert!(!calls.contains(&"add-files".into()), "{calls:?}");
        assert!(calls.contains(&"start-as-user".into()), "{calls:?}");
        assert_eq!(pc.files(), files);
    }

    // The installed program is never asked: here Windows couldn't even start it.
    std::fs::write(pc.folder().join("try-agent.exe"), "damaged").unwrap();
    pc.choose("EXIT_STOP", "1062");
    assert_eq!(pc.install("/UPDATE"), 0);
    assert_eq!(asked_service(&pc), ["stop", "start"], "{:?}", pc.log());
}

/// What `look` sees with the installer as it is, and then with one that lacks `guard`.
fn with_and_without<T>(pc: &mut Pc, work: &str, guard: &str, look: impl Fn(&Pc) -> T) -> [T; 2] {
    let with = look(pc);
    let lacking = pc.packed_without(work, Some(guard));
    let whole = std::mem::replace(&mut pc.installer, lacking);
    let without = look(pc);
    pc.installer = whole;
    [with, without]
}

/// The looks of the tests here see it when a guard of an update is missing: each is taken out once, and the look comes out otherwise.
#[test]
fn an_update_without_one_of_its_guards_is_seen() {
    let Some(mut pc) = with_service() else { return };
    assert_eq!(pc.install(""), 0);
    registered(&pc, "2");
    let replaced = |pc: &Pc| pc.calls().contains(&"add-files".into());

    // The service is stopped before the files.
    pc.choose("EXIT_STOP", "5");
    let guard = "    !insertmacro SERVICE_STOPPED\n";
    let seen = with_and_without(&mut pc, "no stop", guard, |pc| {
        (pc.install("/UPDATE"), replaced(pc))
    });
    assert_eq!(seen, [(43, false), (0, true)]);

    // And waited for while it is about to stop.
    pc.choose("EXIT_STOP", "0,1061,1062");
    let guard = "      ${OrIf} $0 == 1061 ; it is about to stop or to run\n";
    let seen = with_and_without(&mut pc, "no waiting", guard, |pc| {
        (pc.install("/UPDATE"), replaced(pc))
    });
    assert_eq!(seen, [(0, true), (43, false)]);

    // It is started again, and one that Windows doesn't know is told.
    pc.choose("EXIT_START", "1060");
    let guard = "      !insertmacro SERVICE_STEP \"${SC}\" \"start\" \" ${SERVICE_NAME}\"\n";
    let told = |pc: &Pc| pc.said("the service does not run: Windows knows no service");
    let seen = with_and_without(&mut pc, "no start", guard, |pc| {
        (pc.install("/UPDATE"), told(pc))
    });
    assert_eq!(seen, [(0, true), (0, false)]);

    // An app from an older form of installer is refused, with the reason beside it.
    let quoted = format!("\"{}\"", pc.folder().display());
    let args = ["/v", "InstallLocation", "/d", &quoted, "/f"];
    pc.reg("add", UNINSTALL, &args).unwrap();
    let guard = "    ; The reason is written beside that app, not into the folder behind /D=, which nobody has checked yet.\n    StrCpy $INSTDIR $InstalledIn\n";
    let other = pc.place("Program Files").join("Another Name");
    let other = other.display().to_string();
    let beside = format!("note --dir {}", pc.folder().display());
    let seen = with_and_without(&mut pc, "no reason beside it", guard, |pc| {
        (pc.install_into(&other), pc.said(&beside))
    });
    assert_eq!(seen, [(50, true), (50, false)]);
    let guard = "    StrCpy $OlderForm 1\n";
    let seen = with_and_without(&mut pc, "no refusal", guard, |pc| {
        (pc.install("/UPDATE"), replaced(pc))
    });
    assert_eq!(seen, [(50, false), (0, true)]);
}

/// The app is installed and its service doesn't run: the person is told.
#[test]
fn a_service_that_can_not_be_made_or_started_is_told() {
    let Some(mut pc) = with_service() else { return };
    pc.ends("install", 5);
    assert_eq!(pc.install(""), 0);
    let says = "NOTE the service does not run: install ended with code 5";
    assert!(pc.said(says), "{:?}", pc.log());
    pc.is_installed();
    registered(&pc, "2");
    pc.ends("start", 6);
    assert_eq!(pc.install("/UPDATE"), 0);
    let says = "NOTE the service does not run: start ended with code 6";
    assert!(pc.said(says), "{:?}", pc.log());
    pc.is_installed();

    // It runs already: nothing to tell.
    pc.choose("EXIT_START", "1056");
    assert_eq!(pc.install("/UPDATE"), 0);
    assert!(!pc.said("the service does not run"), "{:?}", pc.log());
    // The app is there and its service isn't, for whatever reason.
    pc.reg("delete", OWN_SERVICE, &["/f"]).unwrap();
    pc.choose("EXIT_START", "1060");
    assert_eq!(pc.install("/UPDATE"), 0);
    let says = "NOTE the service does not run: Windows knows no service of this name";
    assert!(pc.said(says), "{:?}", pc.log());
    assert_eq!(asked_service(&pc), ["start"], "{:?}", pc.log());
    pc.is_installed();
}

/// The service goes before its file, and while it can't be removed the app stays. Without its program, Windows' own tool removes it.
#[test]
fn an_uninstall_removes_the_service_first() {
    let Some(mut pc) = with_service() else { return };
    assert_eq!(pc.install(""), 0);
    registered(&pc, "4");
    pc.ends("uninstall", 1);
    pc.uninstall();
    assert!(
        pc.said("ABORT level 43: Try App is not uninstalled: its service could not be removed"),
        "{:?}",
        pc.log()
    );
    pc.folder().join("try-agent.exe").metadata().unwrap();

    pc.ends("uninstall", 0);
    pc.uninstall();
    let calls = pc.calls();
    let at = |call: &str| calls.iter().position(|there| there == call).expect(call);
    assert!(at("stop-all") < at("uninstall") && at("uninstall") < at("clean-files"));
    pc.is_gone();
    // The service's program took its service away; here a stand-in answered for it.
    pc.reg("delete", OWN_SERVICE, &["/f"]).unwrap();

    assert_eq!(pc.install(""), 0);
    registered(&pc, "4");
    std::fs::remove_file(pc.folder().join("try-agent.exe")).unwrap();
    pc.uninstall();
    assert!(pc.said("stop TryService") && pc.said("delete TryService"));
    assert!(pc.said("NOTE the service could not be asked"));
    pc.is_gone();
}

/// The service goes before its file, and while it can't be removed the app stays. Without its program, Windows' own tool removes it.
#[test]
fn red_without_the_repair() {
    let Some(mut pc) = with_service() else { return };
    assert_eq!(pc.install(""), 0);
    registered(&pc, "4");
    pc.ends("uninstall", 1);
    pc.uninstall();
    assert!(
        pc.said("ABORT level 43: Try App is not uninstalled: its service could not be removed"),
        "{:?}",
        pc.log()
    );
    pc.folder().join("try-agent.exe").metadata().unwrap();

    pc.ends("uninstall", 0);
    pc.uninstall();
    let calls = pc.calls();
    let at = |call: &str| calls.iter().position(|there| there == call).expect(call);
    assert!(at("stop-all") < at("uninstall") && at("uninstall") < at("clean-files"));
    pc.is_gone();

    assert_eq!(pc.install(""), 0);
    std::fs::remove_file(pc.folder().join("try-agent.exe")).unwrap();
    pc.uninstall();
    assert!(pc.said("stop TryService") && pc.said("delete TryService"));
    assert!(pc.said("NOTE the service could not be asked"));
    pc.is_gone();
}

/// What the last uninstall did about the helper. Its app is either whole or gone.
fn did(pc: &Pc) -> Does {
    let calls = pc.calls();
    let asked = calls.contains(&"uninstall".into());
    let service = pc.said("stop TryHelper") && pc.said("delete TryHelper");
    assert_eq!(calls.contains(&"delete".into()), service);
    let says = pc.said("NOTE the helper could not be asked: its files may still be there");
    let stopped = pc.said("ABORT level 43: Try App is not uninstalled: its helper");
    if stopped {
        assert!(pc.said("run the installer of Try App once more"));
        pc.folder().join("try.exe").metadata().unwrap();
        assert!(pc.value(UNINSTALL, "DisplayVersion").is_some());
    } else {
        pc.is_gone();
    }
    match (asked, service, says, stopped) {
        (true, false, false, false) => Does::Asks,
        (true, false, false, true) => Does::AsksAndStops,
        (false, true, true, false) => Does::TakesTheService,
        (false, true, false, true) => Does::FailsWithTheService,
        (false, false, true, false) => Does::SaysIt,
        other => panic!("{other:?}: {:?}", pc.log()),
    }
}

/// H, K3, L2, M4 and Q: an uninstall goes on whatever `paddock-setup` answers, and even without it.
#[test]
fn an_uninstall_ends_well_without_an_answer() {
    let Some(mut pc) = pc() else { return };
    let fallback = "it is not known what runs (code 5): Restart Manager fallback";
    let missing = "paddock-setup.exe is missing";
    let all = &[
        "same-folder",
        "check-dir",
        "stop-all",
        "clean-files",
        "clean-run",
    ][..];
    for (choice, says, calls) in [
        (Some(("EXIT_STOP_ALL", "5")), fallback, all),
        // The folder, or only its `updates`, is not protected any more.
        (Some(("EXIT_CHECK_DIR", "3")), "--scope all", all),
        (Some(("EXIT_CHECK_DIR", "6")), "--scope all", all),
        (
            Some(("GONE_AFTER", "stop-all")),
            missing,
            &["same-folder", "check-dir", "stop-all"],
        ),
        (None, missing, &[]),
    ] {
        pc.chosen = not_the_same();
        assert_eq!(pc.install(""), 0);
        match choice {
            Some((what, value)) => pc.choose(what, value),
            None => std::fs::remove_file(pc.folder().join("paddock-setup.exe")).unwrap(),
        }
        if choice == Some(("GONE_AFTER", "stop-all")) {
            // It goes while it answers that it doesn't know.
            pc.ends("stop-all", 5);
        }
        pc.uninstall();
        assert!(pc.said(says), "{says}: {:?}", pc.log());
        assert_eq!(pc.calls(), calls);
        pc.is_gone();
    }
}

/// The data of the user goes only when he ticked the box, and an answer that isn't "done" is told. The other tests uninstall without it.
#[test]
fn the_data_goes_only_when_somebody_asks_for_it() {
    let Some(mut pc) = pc() else { return };
    for (code, why) in [
        (0, None),
        (5, Some("not all of your data could be deleted")),
        (14, Some("your data is still there: nobody could be asked")),
    ] {
        pc.chosen = not_the_same();
        assert_eq!(pc.install(""), 0);
        pc.choose("DELETE_DATA", "1");
        pc.ends("remove-data", code);
        pc.uninstall();
        // While the app is closed and its folder still has the tool that the user starts.
        let calls = [
            "same-folder",
            "check-dir",
            "stop-all",
            "remove-data",
            "clean-files",
            "clean-run",
        ];
        assert_eq!(pc.calls(), calls);
        let folder = pc.folder().display().to_string();
        assert!(pc.said(&format!("remove-data --dir {folder} --folder Try App")));
        let stays = pc.said("NOTE the data stays");
        assert_eq!(stays, why.is_some(), "{:?}", pc.log());
        assert!(why.is_none_or(|why| pc.said(why)), "{:?}", pc.log());
        pc.is_gone();
    }
}

/// M1 to M3: Windows Security takes the tool away. That is never a success. Before the first file is written nothing is changed.
#[test]
fn a_tool_that_disappears_is_no_success() {
    for (what, after, whole) in [
        ("GONE_AFTER", "check-dir", false),
        ("GONE_AFTER", "stop-all", false),
        ("GONE_AFTER", "add-files", true),
        ("DROP_AFTER", "clean-run", true),
    ] {
        let Some(mut pc) = pc() else { return };
        pc.choose(what, after);
        assert_eq!(pc.install(""), 44, "{what} {after}");
        assert!(pc.said("Windows Security"), "{:?}", pc.log());
        let calls = pc.calls();
        if whole {
            // The app itself is there, and so is its entry in Settings > Apps.
            let files = pc.files().unwrap();
            assert!(files.contains("try.exe") && files.contains("uninstall.exe"));
        }
        assert_eq!(
            calls.contains(&"clean-staging".into()),
            what == "DROP_AFTER",
            "{calls:?}"
        );
        if after == "check-dir" {
            assert_eq!(calls, ["check-dir"]);
        }
        if !whole {
            assert_eq!(pc.files(), None);
        }
        assert_eq!(pc.value(UNINSTALL, "DisplayName").is_some(), whole);
    }
}

/// R: Windows knows the same folder by other names, and the uninstaller would later not trust them. NSIS itself drops the first and the
/// last of these without a word; the app must not go into the usual folder then.
#[test]
fn a_folder_in_another_spelling_is_refused() {
    let Some(pc) = pc() else { return };
    let folder = pc.folder().display().to_string();
    let below = format!("{folder}\\deeper");
    for other in [
        folder.replace('\\', "/"),
        below,
        pc.place("Try App").display().to_string(),
        "Try App".into(),
    ] {
        assert_eq!(pc.install_into(&other), 41, "{other}");
        assert_eq!(pc.files(), None);
        assert_eq!(pc.value(UNINSTALL, "DisplayName"), None);
    }
    // As a shell writes an option with a space in it.
    assert_eq!(pc.installs(format!("/S \"/D={folder}\"")), 41);
    assert_eq!(pc.files(), None);
}

/// A file that only an older version had and that a program holds, and the tool, which Windows may still read after it ran: the uninstall
/// isn't done while one of them is there, and can be started again.
#[test]
fn an_uninstall_that_leaves_a_file_is_no_success() {
    let Some(pc) = pc() else { return };
    for file in ["old-agent.exe", "paddock-setup.exe"] {
        assert_eq!(pc.install(""), 0);
        let path = pc.folder().join(file);
        if file == "old-agent.exe" {
            pc.app_file(file);
            let list = pc.folder().join("installed-files.txt");
            let old = std::fs::read_to_string(&list).unwrap();
            std::fs::write(&list, format!("{old}{file}\n")).unwrap();
        }
        let holds = held(&path);
        pc.uninstall();
        assert!(pc.said("ABORT level 48"), "{file}: {:?}", pc.log());
        assert!(path.try_exists().unwrap());
        assert!(pc.value(UNINSTALL, "UninstallString").is_some());
        drop(holds);
        pc.uninstall();
        pc.is_gone();
    }
}

/// The folder for updates and the log goes only while the tool says that nobody else can change it: NSIS follows a link in it.
#[test]
fn the_updates_folder_goes_only_when_it_is_safe() {
    let Some(mut pc) = pc() else { return };
    for (code, stays) in [(0, false), (6, true)] {
        pc.chosen = not_the_same();
        assert_eq!(pc.install(""), 0);
        pc.app_file("updates/setup.log");
        pc.ends("check-dir", code);
        pc.uninstall();
        assert_eq!(pc.calls().last().map(String::as_str), Some("check-dir"));
        assert_eq!(pc.said("NOTE updates stays"), stays, "{:?}", pc.log());
        if stays {
            let left = BTreeSet::from(["updates/setup.log".into()]);
            assert_eq!(pc.files(), Some(left));
            assert_eq!(pc.value(UNINSTALL, "DisplayName"), None);
        } else {
            pc.is_gone();
        }
    }
}

/// The entry in Settings > Apps is gone, the files are there: a new install makes it whole.
#[test]
fn a_half_removed_app_is_repaired() {
    let Some(pc) = pc() else { return };
    assert_eq!(pc.install(""), 0);
    pc.reg("delete", UNINSTALL, &["/f"]).unwrap();
    std::fs::remove_file(pc.folder().join("try-agent.exe")).unwrap();
    // As from a backup.
    let marked = ["try.exe", "paddock-setup.exe"].map(|name| pc.folder().join(name));
    let rights = |path: &PathBuf| std::fs::metadata(path).unwrap().permissions();
    for path in &marked {
        let mut only_read = rights(path);
        only_read.set_readonly(true);
        std::fs::set_permissions(path, only_read).unwrap();
    }
    assert_eq!(pc.install(""), 0);
    for path in &marked {
        assert!(!rights(path).readonly(), "{}", path.display());
    }
    assert!(pc.calls().contains(&"guard".into()));
    pc.is_installed();
    pc.uninstall();
    pc.is_gone();
}

/// The app is installed, and the user has to know where it is.
#[test]
fn a_shortcut_that_cannot_be_made_is_told() {
    let Some(pc) = pc() else { return };
    // A file stands where the Start menu's folder should be.
    let menu = pc.place("menu");
    std::fs::remove_dir(&menu).unwrap();
    std::fs::write(&menu, "").unwrap();
    assert_eq!(pc.install(""), 0);
    let told = format!("NOTE no shortcut {}", menu.join("Try App.lnk").display());
    assert!(pc.said(&told), "{:?}", pc.log());
    assert!(pc.folder().join("try.exe").try_exists().unwrap());
}

/// U1: somebody reads the uninstaller for a moment, as Windows on Arm does after each start.
#[test]
fn a_file_that_is_held_for_a_moment_is_removed() {
    let Some(pc) = pc() else { return };
    assert_eq!(pc.install(""), 0);
    let held = held(&pc.folder().join("uninstall.exe"));
    pc.begins("the uninstaller, by hand");
    let mut asked = pc.program(&pc.folder().join("uninstall.exe"));
    assert!(asked.arg("/S").status().unwrap().success());
    wait_until("a first try", || pc.said("NOTE uninstall.exe is held"));
    drop(held);
    wait_until("the last step", || pc.said("FINISH_UNINSTALL"));
    pc.all_ended();
    assert!(pc.said("outcome=removed-after-retries"), "{:?}", pc.log());
    assert!(pc.said("open-error-32"), "{:?}", pc.log());
    pc.is_gone();
}

/// U3: only the uninstaller stays, with a note, and a new install takes its place.
#[test]
fn a_file_that_is_held_too_long_stays_and_is_said() {
    let Some(pc) = pc() else { return };
    assert_eq!(pc.install(""), 0);
    let held = held(&pc.folder().join("uninstall.exe"));
    pc.uninstall();
    drop(held);
    assert!(pc.said("outcome=left-in-place tries=50"), "{:?}", pc.log());
    assert!(pc.said("--text uninstall.exe could not be removed after 50 tries"));
    assert_eq!(pc.files(), Some(BTreeSet::from(["uninstall.exe".into()])));
    assert_eq!(pc.value(UNINSTALL, "DisplayName"), None);
    assert_eq!(pc.install(""), 0);
    pc.is_installed();
    pc.uninstall();
    pc.is_gone();
}

/// Opens a file as a virus scanner does: others may read it, and nobody may delete it.
fn held(path: &Path) -> std::fs::File {
    const FILE_SHARE_READ: u32 = 1;
    let mut open = std::fs::OpenOptions::new();
    open.read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .unwrap()
}

/// U2.
#[test]
fn a_file_of_the_user_stays() {
    let Some(pc) = pc() else { return };
    assert_eq!(pc.install(""), 0);
    for own in ["notes.txt", "legal/mine.txt"] {
        std::fs::write(pc.folder().join(own), "mine").unwrap();
    }
    pc.uninstall();
    assert!(pc.said("outcome=kept-other-files"), "{:?}", pc.log());
    let own = ["legal/mine.txt", "notes.txt"].map(String::from);
    assert_eq!(pc.files(), Some(BTreeSet::from(own)));
    assert_eq!(pc.value(UNINSTALL, "DisplayName"), None);
}

/// Whoever got one would have an app that anybody can change.
#[test]
fn an_installer_for_a_test_is_never_accepted() {
    let Some(pc) = pc() else { return };
    let found = check(&pc.installer, &pc.source()).unwrap();
    assert!(
        found.len() == 1 && found[0].what.contains("for a test"),
        "{found:?}"
    );
}
