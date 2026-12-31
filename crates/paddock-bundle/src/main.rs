//! Builds an app and makes its packages for the system that it runs on; and looks at the finished packages of a release.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use paddock_bundle::packages::{Verdict, kinds, make, said, verdict};
use paddock_bundle::programs::{KEY, Places, build};
use paddock_bundle::release::{self, About};
use paddock_bundle::{Purpose, Source};
use std::ffi::OsString;
use std::path::{Path, absolute};
use std::process::ExitCode;

const USAGE: &str = "Usage: paddock-bundle [--release] <folder of bundle.toml> <folder of the crate paddock-setup> <kept folder to build in> <new folder>
   or: paddock-bundle finish <folder of bundle.toml> <version> <CHANGELOG.md> <folder of the signed packages> <their address> <date> <text about the first launch> <new folder>";
/// The exit code when a package was not made because its tool is missing, as `./dev` has it.
const NOT_MEASURED: u8 = 6;

fn main() -> ExitCode {
    paddock_proc::guardian::run_if_requested();
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|first| first == "finish") {
        return finished(&args[1..]);
    }
    let purpose = match args.first().is_some_and(|first| first == "--release") {
        true => {
            args.remove(0);
            Purpose::Release
        }
        false => Purpose::Try,
    };
    let [app, setup, kept, out] = args.as_slice() else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match packages(purpose, [app, setup, kept, out]) {
        Ok(Verdict::Good) => ExitCode::SUCCESS,
        Ok(Verdict::Bad) => ExitCode::FAILURE,
        Ok(Verdict::NotMeasured) => ExitCode::from(NOT_MEASURED),
        Err(why) => {
            eprintln!("error: {why}");
            ExitCode::FAILURE
        }
    }
}

fn packages(
    purpose: Purpose,
    named: [&OsString; 4],
) -> Result<Verdict, Box<dyn std::error::Error>> {
    let whole = |path: &OsString| {
        absolute(path).map_err(|e| format!("the path \"{}\" can't be used: {e}", path.display()))
    };
    let [app, setup, kept, out] = named.map(whole);
    let (app, setup, kept, out) = (&app?, &setup?, &kept?, &out?);
    // Fails when it is there: nothing of an earlier run may be taken for one of this.
    std::fs::create_dir(out).map_err(|e| {
        format!(
            "{} could not be made: {e}. Name a new folder.",
            out.display()
        )
    })?;
    let programs = out.join("programs");
    let places = Places {
        app,
        setup,
        build: kept,
    };
    let source = build(places, purpose, &programs)?;
    println!("{} {}:", source.manifest.name, source.version);
    let mut outcomes = Vec::new();
    for kind in kinds(std::env::consts::OS) {
        let outcome = make(*kind, &source, &programs, out, &|name| {
            std::env::var_os(name)
        });
        for line in said(*kind, purpose, &outcome) {
            println!("{line}");
        }
        outcomes.push((*kind, outcome));
    }
    Ok(verdict(&outcomes))
}

/// The packages of all systems, signed and in one folder.
fn finished(args: &[OsString]) -> ExitCode {
    let [
        app,
        version,
        changelog,
        folder,
        address,
        date,
        first_launch,
        out,
    ] = args
    else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match finish(
        app,
        version,
        changelog,
        folder,
        [address, date],
        first_launch,
        out,
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            for line in why.to_string().lines() {
                eprintln!("error: {line}");
            }
            ExitCode::FAILURE
        }
    }
}

fn finish(
    app: &OsString,
    version: &OsString,
    changelog: &OsString,
    folder: &OsString,
    about: [&OsString; 2],
    first_launch: &OsString,
    out: &OsString,
) -> Result<(), Box<dyn std::error::Error>> {
    let text = |value: &OsString| {
        let text = value.to_str().map(str::to_string);
        text.ok_or_else(|| format!("{} is no text", value.display()))
    };
    let version = text(version)?;
    let version = version
        .parse()
        .map_err(|why| format!("{version} is no version: {why}"))?;
    let bundle = Path::new(app).join("bundle.toml");
    let source = Source::open(&bundle, version, Purpose::Release)?;
    let key = std::env::var(KEY).map_err(|why| format!("{KEY}, the public key: {why}"))?;
    let out = Path::new(out);
    std::fs::create_dir(out).map_err(|e| format!("{} could not be made: {e}", out.display()))?;
    let first_launch = std::fs::read_to_string(first_launch)
        .map_err(|e| format!("{} could not be read: {e}", first_launch.display()))?;
    let [address, date] = about.map(text);
    let about = About {
        address: &address?,
        date: &date?,
        first_launch: &first_launch,
    };
    let (changelog, folder) = (Path::new(changelog), Path::new(folder));
    release::finish(&source, changelog, folder, &key, about, out)?;
    println!(
        "{} {}: every package is there, whole and signed.",
        source.manifest.name, source.version
    );
    Ok(())
}
