//! Builds an app and makes its packages for the system that it runs on.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use paddock_bundle::packages::{Outcome, Verdict, kinds, make, verdict};
use paddock_bundle::programs::{Places, build};
use std::ffi::OsString;
use std::path::absolute;
use std::process::ExitCode;

const USAGE: &str = "Usage: paddock-bundle <folder of bundle.toml> <folder of the crate paddock-setup> <kept folder to build in> <new folder>";
/// The exit code when a package was not made because its tool is missing, as `./dev` has it.
const NOT_MEASURED: u8 = 6;

fn main() -> ExitCode {
    paddock_proc::guardian::run_if_requested();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [app, setup, kept, out] = args.as_slice() else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match packages([app, setup, kept, out]) {
        Ok(Verdict::Good) => ExitCode::SUCCESS,
        Ok(Verdict::Bad) => ExitCode::FAILURE,
        Ok(Verdict::NotMeasured) => ExitCode::from(NOT_MEASURED),
        Err(why) => {
            eprintln!("error: {why}");
            ExitCode::FAILURE
        }
    }
}

fn packages(named: [&OsString; 4]) -> Result<Verdict, Box<dyn std::error::Error>> {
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
    let source = build(places, &programs)?;
    println!("{} {}:", source.manifest.name, source.version);
    let mut outcomes = Vec::new();
    for kind in kinds(std::env::consts::OS) {
        let outcome = make(*kind, &source, &programs, out, &|name| {
            std::env::var_os(name)
        });
        let found = match &outcome {
            Outcome::Made(package, found) => {
                println!("{kind}: {}", package.display());
                found.as_slice()
            }
            Outcome::Failed(why) => {
                println!("{kind}: not made: {why}");
                &[]
            }
            Outcome::NoTool { variable, found } => {
                println!(
                    "{kind}: NOT MEASURED: {variable} names no tool that makes it. Next: `./dev bundle tools <folder>` fetches it."
                );
                found.as_slice()
            }
        };
        for finding in found {
            println!("{kind}: fault: {finding}");
        }
        outcomes.push((*kind, outcome));
    }
    Ok(verdict(&outcomes))
}
