//! The Windows glue: reads the machine, calls the pure core, prints, logs and returns the exit code. No decisions of its
//! own (they are in the library modules, unit-tested over fakes); this directory is excluded from the coverage gate and is
//! tested on a Windows machine (`tests/vm`, opt-in, ER-14).

mod apply;
mod facts;
pub mod fileversion;
mod folders;
mod handle;
mod hold;
pub mod mutex;
mod registry;
mod staging_fs;
mod start;
#[cfg(feature = "test-seams")]
pub mod test_seams;
mod wide;

pub use mutex::{installer_probe, wait_for_installer};

use crate::appfiles::{self, Listed};
use crate::args::{self, Command};
use crate::checkdir::{self, CheckedDir};
use crate::exit::Exit;
use crate::localpath::LocalPath;
use crate::log::{Clock, NoLog, SetupLog, Sink};
use crate::logfs::{FileLog, SystemClock};
use crate::{BAKED, guard, remove_data, runvalues, samefolder, selftest, staging, stop};
use facts::Machine;
pub use facts::RealDirs;
use registry::{Root, View};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};

type FileSetupLog = SetupLog<Option<FileLog>, SystemClock>;

/// An install folder that passed `check-dir`. Everything uses `proof.path()`, the canonical folder that was checked, never the text that
/// was passed in.
struct Checked {
    proof: CheckedDir,
    log: FileSetupLog,
    /// Why `updates\` could not be made safe. Nothing is then written to it or deleted in it, and so there is no log.
    updates_unsafe: Option<String>,
}

/// `check-dir`, then `updates\` is made or checked, then the log is opened in it.
fn checked(dir: &str) -> Result<Checked, checkdir::DirRefusal> {
    let proof = checkdir::check(&RealDirs, dir)?;
    let updates = PathBuf::from(proof.path()).join("updates");
    // Before a first install there is no folder. Then nothing is made, so that a refused install leaves nothing, and there is no log.
    // The first command after the installer made the folder makes `updates\`.
    let made = proof
        .exists()
        .then(|| folders::ensure_updates(&updates.to_string_lossy()));
    let (place, updates_unsafe) = match made {
        None => (None, None),
        Some(Ok(_)) => (Some(FileLog::new(updates.join("setup.log"))), None),
        Some(Err(why)) => (None, Some(why)),
    };
    let log = SetupLog::open(&proof, place, SystemClock);
    Ok(Checked {
        proof,
        log,
        updates_unsafe,
    })
}

/// The folder of a command whose output nobody parses, or its exit code. What is wrong goes to standard error, which the installer
/// shows in its details. An `updates\` that is not safe stops only what needs it: an uninstall must still end the programs.
fn folder_of(dir: &str) -> Result<Checked, Exit> {
    let c = checked(dir).map_err(|why| {
        eprintln!("paddock-setup: the install folder is not allowed: {why}");
        Exit::BadDir
    })?;
    if let Some(why) = &c.updates_unsafe {
        eprintln!("paddock-setup: there is no setup.log, the updates folder is not safe: {why}");
    }
    Ok(c)
}

/// The folder of a command that needs it for its log only; a folder that is refused means no log. `check-dir`, which the installer
/// runs before, is what stops at such a folder and says why.
fn for_the_log(dir: &str) -> Option<Checked> {
    // conformance: dropped-error — `check-dir` has said why, and a line here would land in what the installer reads as the answer
    checked(dir).ok()
}

fn say(text: &str) {
    println!("{text}");
}

/// One log shared by the sequence and the port that it drives.
#[derive(Clone, Copy)]
pub struct Shared<'a>(&'a std::cell::RefCell<FileSetupLog>);

impl Sink for Shared<'_> {
    fn line(&mut self, phase: &str, message: &str) {
        self.0.borrow_mut().line(phase, message);
    }
}

/// The proof that libraries which are loaded later come only from Windows' own folder. [`main`] asks for it, so no program can forget it.
#[derive(Debug)]
pub struct OnlySystemLibraries(());

/// Looks for libraries that are loaded later only in Windows' own folder. The first call of the program; for those at the start see build.rs.
pub fn only_system_libraries() -> std::io::Result<OnlySystemLibraries> {
    use windows_sys::Win32::System::LibraryLoader::{
        LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
    };
    // SAFETY: the call takes a documented number and no memory of ours.
    match unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } {
        0 => Err(std::io::Error::last_os_error()),
        _ => Ok(OnlySystemLibraries(())),
    }
}

/// Runs a command line; returns the process exit code.
pub fn main(argv: &[String], _: OnlySystemLibraries) -> i32 {
    #[cfg(feature = "test-seams")]
    if let Err(e) = test_seams::apply() {
        eprintln!("paddock-setup: {e}");
        return Exit::Failed.code();
    }
    let command = match args::parse(argv) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("paddock-setup: {e}");
            return Exit::Usage.code();
        }
    };
    run(command).code()
}

/// Ends a command that has a log: its name, the exit code and its meaning go to `setup.log`.
fn finish(c: &mut Checked, command: &str, exit: Exit) -> Exit {
    c.log.exit(command, exit.code(), exit.sentence());
    exit
}

fn run(command: Command) -> Exit {
    match command {
        Command::SelfTest => {
            for line in selftest::report(&BAKED, crate::STOP_ALL_PRESENT, crate::TEST_SEAMS_PRESENT)
            {
                say(&line);
            }
            Exit::Ok
        }
        Command::SameFolder { a, b } => {
            // `Ok(None)`: there is no such folder, so it is not the same as the other one.
            let name = |p: &str| match handle::open_for_query(p) {
                Ok(h) => handle::final_path(&h)
                    .map(Some)
                    .ok_or_else(|| "the name of a folder could not be read".to_string()),
                Err(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => Ok(None),
                Err(e) => Err(format!("a folder could not be opened (error {e})")),
            };
            let equal = |x: &str, y: &str| wide::compare_ordinal_ignore_case(x, y);
            let (exit, said) = match (name(&a), name(&b)) {
                (Ok(a), Ok(b)) if samefolder::same_with(a.as_deref(), b.as_deref(), &equal) => (
                    Exit::Ok,
                    "the installer runs from the install folder: a reinstall".to_string(),
                ),
                (Ok(_), Ok(_)) => (Exit::NotSame, "not the same folder".to_string()),
                // Neither yes nor no: the installer then compares the two names itself.
                (Err(why), _) | (_, Err(why)) => (
                    Exit::Failed,
                    format!("not known whether it is the same folder: {why}"),
                ),
            };
            match checked(&b) {
                Ok(mut c) => c.log.line("same-folder", &said),
                Err(why) => eprintln!("paddock-setup: {said}; there is no log: {why}"),
            }
            exit
        }
        Command::CheckDir { dir } => match checked(&dir) {
            Ok(mut c) => {
                if let Some(why) = &c.updates_unsafe {
                    let app = BAKED.product.unwrap_or("the app");
                    say(&checkdir::updates_message(app, c.proof.path(), why));
                    return Exit::UpdatesUnsafe;
                }
                c.log.line("check-dir", "folder accepted");
                say(&format!("ok {}", c.proof.path()));
                finish(&mut c, "check-dir", Exit::Ok)
            }
            Err(refusal) => {
                // Nothing is written for a refusal: the folder is the thing refused.
                let app = BAKED.product.unwrap_or("the app");
                say(&refusal.message(app, &dir));
                Exit::BadDir
            }
        },
        Command::Guard {
            dir,
            product,
            main,
            update,
            restart,
        } => {
            // The names of the app are compiled in; the options are only the fallback of a build without them.
            let (Some(product), Some(main)) = (
                BAKED.product.map(String::from).or(product),
                BAKED.main.map(String::from).or(main),
            ) else {
                eprintln!(
                    "paddock-setup: this build does not know the product and main binary names"
                );
                return Exit::Usage;
            };
            let mut folder = dir.as_deref().and_then(for_the_log);
            let mut none = NoLog;
            let log: &mut dyn Sink = match folder.as_mut() {
                Some(c) => &mut c.log,
                None => &mut none,
            };
            let decision = guard::decide(
                &Machine {
                    product: product.clone(),
                },
                &product,
                &main,
                update,
                restart,
                log,
            );
            // The include reads stdout: the message on the first line and, when the older copy is to be started again as the
            // desktop user (its PADDOCK_ABORT does that), a last `RESTART:<path>` line.
            let (exit, lines) = guard::outcome(&decision);
            lines.iter().for_each(|l| say(l));
            match folder.as_mut() {
                Some(c) => finish(c, "guard", exit),
                None => exit,
            }
        }
        Command::StopAll { dir, images } => {
            let mut c = match folder_of(&dir) {
                Ok(c) => c,
                Err(exit) => {
                    say("The install folder is not allowed.");
                    return exit;
                }
            };
            let t = c.log.begin("stop-all");
            // An older version may have programs that this one doesn't have.
            let mut images = images;
            let listed = appfiles::read(&PathBuf::from(c.proof.path()).join(appfiles::LIST));
            match listed {
                Ok(Listed::Files(files)) => images.extend(files.programs()),
                Ok(Listed::Nothing) => {}
                Ok(Listed::Damaged(why)) | Err(why) => c.log.line(
                    "stop-all",
                    &format!("the programs of the installed version are not known: {why}"),
                ),
            }
            let (exit, still_running) =
                stop::run(&mut StopAdapter, c.proof.path(), &images, &mut c.log);
            c.log.end("stop-all", t, exit.sentence());
            if exit == Exit::StillRunning {
                say(&stop::abort_message(
                    BAKED.product.unwrap_or("The app"),
                    &still_running,
                ));
            }
            finish(&mut c, "stop-all", exit)
        }
        Command::CleanRun { dir, scope } => {
            let mut c = match folder_of(&dir) {
                Ok(c) => c,
                Err(exit) => return exit,
            };
            let done = runvalues::clean(
                &mut RegistryRuns,
                scope,
                c.proof.path(),
                BAKED.product.unwrap_or_default(),
                &mut c.log,
            );
            finish(
                &mut c,
                "clean-run",
                if done.failed > 0 {
                    Exit::Failed
                } else {
                    Exit::Ok
                },
            )
        }
        Command::CheckVersion { dir, expect } => {
            let mut c = match folder_of(&dir) {
                Ok(c) => c,
                Err(exit) => return exit,
            };
            let installed =
                fileversion::file_version(&PathBuf::from(c.proof.path()).join("paddock-setup.exe"));
            if let Err(why) = &installed {
                c.log.line(
                    "check-version",
                    &format!("the version could not be read: {why}"),
                );
            }
            let check = crate::versioncheck::compare(installed.as_ref().ok(), &expect);
            c.log.line("check-version", &check.sentence());
            say(&check.sentence());
            let exit = if check.is_problem() {
                Exit::VersionMismatch
            } else {
                Exit::Ok
            };
            finish(&mut c, "check-version", exit)
        }
        Command::NotOlder { installed, version } => {
            match crate::versioncheck::may_replace(&installed, &version) {
                Ok(true) => Exit::Ok,
                Ok(false) => {
                    say(&format!("{installed} is installed, and {version} is older"));
                    Exit::NewerInstalled
                }
                Err(why) => {
                    eprintln!("paddock-setup: the installed version can't be read: {why}");
                    Exit::Failed
                }
            }
        }
        Command::StartAsUser { dir, program } => {
            let (exit, said) = match start::as_desktop_user(program.as_str(), "") {
                Ok(_) => {
                    say("started");
                    (Exit::Ok, "the app was started".to_string())
                }
                // The installer shows it to the person.
                Err(why) => {
                    say(&why);
                    (Exit::Failed, format!("the app was not started: {why}"))
                }
            };
            match for_the_log(&dir) {
                Some(mut c) => {
                    c.log.line("start-as-user", &said);
                    finish(&mut c, "start-as-user", exit)
                }
                None => exit,
            }
        }
        Command::RemoveData { dir, folder } => {
            let mut c = match folder_of(&dir) {
                Ok(c) => c,
                Err(exit) => return exit,
            };
            // The installed copy: nobody but an administrator may read the installer's own folder.
            let program = format!(r"{}\paddock-setup.exe", c.proof.path());
            let asked = format!("remove-my-data --folder \"{}\"", folder.as_str());
            // Once it has run, a part of the data may be gone, however it ended.
            let (exit, why) = match start::as_desktop_user(&program, &asked) {
                Err(why) => (Exit::NotAsked, why),
                Ok(started) => match started.ended() {
                    Ok(0) => (Exit::Ok, "deleted".to_string()),
                    Ok(code) => (Exit::Failed, format!("the program ended with {code}")),
                    Err(why) => (Exit::Failed, why),
                },
            };
            c.log
                .line("remove-data", &format!("the user's data: {why}"));
            say(&format!("the user's data: {why}"));
            finish(&mut c, "remove-data", exit)
        }
        Command::RemoveMyData { folder } => {
            // Where the app itself looks (`paddock_env::dirs`).
            let local = std::env::var("LOCALAPPDATA").map_err(|e| e.to_string());
            let removed = local
                .and_then(|local| LocalPath::parse(&local).map_err(|e| e.to_string()))
                .and_then(|local| remove_data::remove(Path::new(local.as_str()), &folder));
            match removed {
                Ok(_) => Exit::Ok,
                Err(why) => {
                    eprintln!("paddock-setup: the data stays: {why}");
                    Exit::Failed
                }
            }
        }
        Command::Note { dir, text } => {
            // Through the checked log only: a folder that fails `check-dir` gets no file (the include then has the message and
            // the exit level only).
            let mut c = match folder_of(&dir) {
                Ok(c) => c,
                Err(exit) => return exit,
            };
            c.log.line("refused", &text);
            // The installer names the log only after 0.
            if c.log.dropped() > 0 {
                eprintln!("paddock-setup: the reason could not be written to setup.log");
                return Exit::Failed;
            }
            finish(&mut c, "note", Exit::Ok)
        }
        Command::CleanFiles { dir, keep } => {
            let mut c = match folder_of(&dir) {
                Ok(c) => c,
                Err(exit) => return exit,
            };
            let keep = keep.map(|list| new_list(&list));
            let exit = match keep.transpose() {
                Err(why) => {
                    let text =
                        format!("nothing is removed, the new version's list is not known: {why}");
                    c.log.line("clean-files", &text);
                    Exit::Failed
                }
                Ok(keep) => {
                    let folder = PathBuf::from(c.proof.path());
                    match appfiles::clean(&folder, keep.as_ref(), &mut c.log) {
                        true => Exit::Ok,
                        false => Exit::Failed,
                    }
                }
            };
            finish(&mut c, "clean-files", exit)
        }
        Command::AddFiles { dir, list } => {
            let mut c = match folder_of(&dir) {
                Ok(c) => c,
                Err(exit) => return exit,
            };
            let folder = PathBuf::from(c.proof.path());
            let added = new_list(&list).and_then(|new| appfiles::add(&folder, &new, &mut c.log));
            let exit = match added {
                Ok(()) => Exit::Ok,
                Err(why) => {
                    let text = format!("the list of the installed files is not known: {why}");
                    c.log.line("add-files", &text);
                    Exit::Failed
                }
            };
            finish(&mut c, "add-files", exit)
        }
        Command::CleanStaging { dir, keep } => {
            let mut c = match folder_of(&dir) {
                Ok(c) => c,
                Err(exit) => return exit,
            };
            if c.updates_unsafe.is_some() {
                return Exit::UpdatesUnsafe;
            }
            let mut fs = staging_fs::UpdatesFolder {
                dir: PathBuf::from(c.proof.path()).join("updates"),
            };
            let updates = fs.dir.to_string_lossy().into_owned();
            let kept = keep
                .as_deref()
                .and_then(|k| staging::kept_child(&updates, k));
            let exit = match staging::clean(&mut fs, kept.as_deref(), &mut c.log) {
                Ok(done) if done.failed == 0 => Exit::Ok,
                Ok(_) => Exit::Failed,
                Err(why) => {
                    c.log.line(
                        "clean-staging",
                        &format!("the updates folder could not be listed: {why}"),
                    );
                    Exit::Failed
                }
            };
            finish(&mut c, "clean-staging", exit)
        }
        Command::ApplyUpdate {
            file,
            signature,
            version,
            size,
        } => apply_update(file, signature, version, size),
        Command::HoldInstalling { dir } => {
            let mut folder = dir.as_deref().and_then(for_the_log);
            let mut none = NoLog;
            let log: &mut dyn Sink = match folder.as_mut() {
                Some(c) => &mut c.log,
                None => &mut none,
            };
            let Some(id) = BAKED.identifier else {
                eprintln!("paddock-setup: this build does not know the app identifier");
                return Exit::Failed;
            };
            match hold::hold(id, log) {
                Ok(()) => Exit::Ok,
                Err(e) => {
                    log.line("hold-installing", &format!("failed: {e}"));
                    eprintln!("paddock-setup: {e}");
                    Exit::Failed
                }
            }
        }
    }
}

/// The files of the version that is being installed.
fn new_list(list: &LocalPath) -> Result<appfiles::AppFiles, String> {
    match appfiles::read(Path::new(list.as_str()))? {
        Listed::Files(files) => Ok(files),
        Listed::Nothing => Err(format!("there is no {}", list.as_str())),
        Listed::Damaged(why) => Err(why),
    }
}

/// Prints a refusal for the caller (the updater reads the exit code and shows the sentence; a person running it sees it).
fn refused(r: crate::apply::Refusal) -> Exit {
    say(crate::apply::sentence(r));
    Exit::Refused(r)
}

fn apply_update(
    file: crate::localpath::LocalPath,
    signature: String,
    version: semver::Version,
    size: Option<u64>,
) -> Exit {
    use crate::apply::Refusal;
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(why) => {
            eprintln!("paddock-setup: the install folder is not known: {why}");
            return refused(Refusal::InstallDir);
        }
    };
    let Some(instdir) = exe.parent().map(|p| p.to_string_lossy().into_owned()) else {
        return refused(Refusal::InstallDir);
    };
    // The log exists only after check-dir passed (a refusal returns before any write).
    let Checked {
        proof,
        mut log,
        updates_unsafe,
    } = match checked(&instdir) {
        Ok(c) => c,
        Err(why) => {
            eprintln!("paddock-setup: the install folder is not allowed: {why}");
            return refused(Refusal::InstallDir);
        }
    };
    if let Some(why) = &updates_unsafe {
        eprintln!("paddock-setup: the updates folder is not safe: {why}");
        return refused(Refusal::UpdatesFolder);
    }
    let layout = crate::apply::Layout::new(proof.path());
    let (Some(main), Some(identifier), Some(product)) =
        (BAKED.main, BAKED.identifier, BAKED.product)
    else {
        eprintln!(
            "paddock-setup: this build does not know the app identifier, product and main binary"
        );
        return refused(Refusal::NoKey);
    };
    let key = match paddock_updater::signature::UpdateKey::resolve([BAKED.update_key]) {
        Ok(key) => key,
        Err(why) => {
            log.line("apply-update", &format!(
                "the update key of this build is damaged: {why}. Install the new version by hand"
            ));
            eprintln!("paddock-setup: the update key of this build is damaged: {why}");
            return refused(Refusal::NoKey);
        }
    };
    let product = match paddock_updater::Product::new(product) {
        Ok(product) => product,
        Err(e) => {
            log.line("apply-update", &format!("this build names no product: {e}"));
            return refused(Refusal::WrongProduct);
        }
    };
    let started = SystemClock.unix_ms();
    let request = crate::apply::Request {
        file,
        signature,
        version,
        size,
        product,
        run: crate::apply::RunId::new(std::process::id(), started),
    };
    let cell = std::cell::RefCell::new(log);
    let result = {
        let mut port = apply::Real::new(
            layout.clone(),
            main.to_string(),
            identifier.to_string(),
            key,
            Shared(&cell),
        );
        crate::apply::run(&mut port, &layout, &request, &mut Shared(&cell))
    };
    let mut c = Checked {
        proof,
        log: cell.into_inner(),
        updates_unsafe,
    };
    c.log.line(
        "apply-update",
        &format!(
            "finished in {} ms",
            SystemClock.unix_ms().saturating_sub(started)
        ),
    );
    match result {
        Ok(()) => finish(&mut c, "apply-update", Exit::Ok),
        Err(r) => {
            finish(&mut c, "apply-update", Exit::Refused(r));
            refused(r)
        }
    }
}

/// `clean-run` over the real registry.
struct RegistryRuns;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

fn views() -> [(&'static str, View); 2] {
    [("64", View::Wide), ("32", View::Narrow)]
}

/// The `Run` values of a key; none when the key is not there.
fn values_of(root: Root, path: &str, view: View) -> Result<Vec<runvalues::RunValue>, String> {
    let Some(key) = registry::look(root, path, view)? else {
        return Ok(Vec::new());
    };
    Ok(key
        .string_values()?
        .into_iter()
        .map(|(name, command)| runvalues::RunValue { name, command })
        .collect())
}

impl runvalues::RunPort for RegistryRuns {
    fn machine_values(&mut self) -> Vec<(&'static str, Result<Vec<runvalues::RunValue>, String>)> {
        views()
            .into_iter()
            .map(|(label, view)| (label, values_of(Root::Machine, RUN_KEY, view)))
            .collect()
    }
    fn delete_machine(&mut self, view: &str, name: &str) -> bool {
        views()
            .into_iter()
            .find(|(l, _)| *l == view)
            .and_then(|(_, v)| registry::open_write(Root::Machine, RUN_KEY, v))
            .is_some_and(|k| k.delete_value(name))
    }
    fn hives(&mut self) -> Result<Vec<String>, String> {
        registry::user_hives()
    }
    fn user_values(&mut self, hive: &str) -> Result<Vec<runvalues::RunValue>, String> {
        values_of(Root::Users, &format!(r"{hive}\{RUN_KEY}"), View::Wide)
    }
    fn delete_user(&mut self, hive: &str, name: &str) -> bool {
        registry::open_write(Root::Users, &format!(r"{hive}\{RUN_KEY}"), View::Wide)
            .is_some_and(|k| k.delete_value(name))
    }
}

/// `stop-all` over `paddock_proc::installed::stop_all_here` (plan S1), compiled in when that module is in the tree
/// (`has_proc_installed`, set by build.rs); otherwise the command fails with "no process stopper".
struct StopAdapter;

#[cfg(not(has_proc_installed))]
impl stop::StopPort for StopAdapter {
    fn stop_all(&mut self, _dir: &str, _images: &[String]) -> Result<stop::StopReport, String> {
        Err("this build of paddock-setup has no process stopper (paddock_proc::installed is not in this tree)".into())
    }
}

#[cfg(has_proc_installed)]
impl stop::StopPort for StopAdapter {
    fn stop_all(&mut self, dir: &str, images: &[String]) -> Result<stop::StopReport, String> {
        use paddock_proc::installed::{Bounds, stop_all_here};
        let (dir, bounds) = (std::path::Path::new(dir), Bounds::default());
        #[cfg(feature = "test-seams")]
        if crate::principals::current().plays_administrators() {
            let report = test_seams::stop_own(dir, images, &bounds);
            return stop::StopReport::of(&report);
        }
        stop::StopReport::of(&stop_all_here(dir, images, &bounds))
    }
}
