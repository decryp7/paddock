//! The program that this crate's tests put into an app. It answers the self-test; under a name with `broken` in it, it fails it, and
//! with `silent` it ends well without a word; with `loose` it fails it only inside an AppImage. As `paddock-setup` it answers for that one's `self-test`. With `PADDOCK_STUB_LOG` it stands in for `paddock-setup`, which an installer calls.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use paddock_bundle::SETUP;
use paddock_proc::self_test::{Check, handle};
use paddock_setup::Baked;
use paddock_setup::appfiles::{self, Listed};
use paddock_setup::selftest::{Published, of_app, report};
use std::io::Write as _;
use std::path::Path;

/// A key that this test program is said to be built with. Nobody has the other half.
const UPDATE_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDA4MDcwNjA1MDQwMzAyMDEKUldRQkFnTUVCUVlIQ0FjSEJ3Y0hCd2NIQndjSEJ3Y0hCd2NIQndjSEJ3Y0hCd2NIQndjSEJ3Y0gK";

/// The place where a test puts the number of a helper, 64 letters as a SHA-256 has.
const HELPER: &str = "no-number-of-a-helper-was-given---------------------------------";

fn main() -> std::io::Result<()> {
    paddock_proc::guardian::run_if_requested();
    if let Some(log) = std::env::var_os("PADDOCK_STUB_LOG") {
        std::process::exit(stand_in(Path::new(&log))?);
    }
    let me = std::env::args().next().unwrap_or_default();
    if me.contains("silent") {
        return Ok(());
    }
    if Path::new(&me).file_stem().is_some_and(|name| name == SETUP) {
        if std::env::args().nth(1).as_deref() == Some("self-test") {
            let built = Baked {
                identifier: Some("net.example.try"),
                product: Some("Try App"),
                main: Some(if cfg!(windows) { "try.exe" } else { "try" }),
                update_key: Some(UPDATE_KEY),
            };
            for line in report(&built, true, false) {
                println!("{line}");
            }
        }
        return Ok(());
    }
    let engine = Check::new("engine", move || {
        if me.contains("broken") {
            return Err("the engine is broken".into());
        }
        // The AppImage's runtime sets it.
        if me.contains("loose") && std::env::var_os("APPIMAGE").is_some() {
            return Err("it only works outside an AppImage".into());
        }
        Ok(())
    });
    let version = env!("CARGO_PKG_VERSION");
    if let Some(code) = handle("paddock-bundle-test-program", version, &[engine]) {
        let from = "https://try.test/latest.json";
        let updates = Published::new("net.example.try", Some(UPDATE_KEY), from);
        print!("{}", of_app(updates).map_err(std::io::Error::other)?);
        println!("helper={HELPER}");
        std::process::exit(code);
    }
    Ok(())
}

struct Quiet;
impl paddock_setup::log::Sink for Quiet {
    fn line(&mut self, _: &str, _: &str) {}
}

/// Writes the call into the log, all but `hold-installing`, and does what the test chose for it, by variables that begin with `PADDOCK_STUB_`:
/// `EXIT_<COMMAND>` is its exit code (`0,7` for 0 the first time and 7 from then on) and `SAY_<COMMAND>` what it prints; after the command `GONE_AFTER` its own file is away, and after
/// `DROP_AFTER` the installed copy, as when Windows Security takes it.
fn stand_in(log: &Path) -> std::io::Result<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().cloned().unwrap_or_default();
    // The installer doesn't wait for this one. While it had the log open, the installer could not write into it, and its line was lost.
    if command == "hold-installing" {
        // Planted: it is still there when the uninstaller writes its last line.
        std::thread::sleep(std::time::Duration::from_secs(10));
        return Ok(0);
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)?;
    let line = match args.is_empty() {
        // The installer started the app.
        true => format!("started {}", std::env::current_exe()?.display()),
        false => args.join(" "),
    };
    // In one piece: another program may write at the same time.
    file.write_all(format!("{line}\n").as_bytes())?;
    let chosen = |what: &str| {
        let text = std::env::var_os(format!("PADDOCK_STUB_{what}"));
        text.map(|text| text.to_string_lossy().into_owned())
    };
    let name = command.to_uppercase().replace('-', "_");
    if let Some(says) = chosen(&format!("SAY_{name}")) {
        println!("{says}");
    }
    let value = |name: &str| {
        let at = args.iter().position(|arg| arg == name)? + 1;
        args.get(at).map(Path::new)
    };
    let folder = || value("--dir").ok_or_else(|| std::io::Error::other("the call has no --dir"));
    if command == "add-files" {
        let new = match value("--list").map(appfiles::read).transpose() {
            Ok(Some(Listed::Files(new))) => new,
            strange => return Err(std::io::Error::other(format!("{strange:?}"))),
        };
        if appfiles::add(folder()?, &new, &mut Quiet).is_err() {
            return Ok(5);
        }
    }
    if command == "clean-files" {
        // The real work, without the question whether an administrator owns the folder.
        let keep = match value("--keep").map(appfiles::read).transpose() {
            Ok(Some(Listed::Files(keep))) => Some(keep),
            Ok(None) => None,
            strange => return Err(std::io::Error::other(format!("{strange:?}"))),
        };
        if !appfiles::clean(folder()?, keep.as_ref(), &mut Quiet) {
            return Ok(5);
        }
    }
    if chosen("GONE_AFTER").as_ref() == Some(&command) {
        // Windows doesn't delete a program that runs, but it moves one.
        let me = std::env::current_exe()?;
        std::fs::rename(&me, me.with_extension("gone"))?;
    }
    if chosen("DROP_AFTER").as_ref() == Some(&command) {
        std::fs::remove_file(folder()?.join("paddock-setup.exe"))?;
    }
    if let Some(code) = chosen(&format!("EXIT_{name}")) {
        let codes: Vec<&str> = code.split(',').collect();
        let calls = std::fs::read_to_string(log)?;
        let asked = calls
            .lines()
            .filter(|line| line.split(' ').next() == Some(&command))
            .count();
        let code = codes[asked.clamp(1, codes.len()) - 1];
        return code.parse().map_err(std::io::Error::other);
    }
    Ok(0)
}
