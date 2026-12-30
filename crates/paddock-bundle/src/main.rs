//! Builds an app and makes its packages for the system that it runs on.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use paddock_bundle::packages::{Outcome, Verdict, kinds, make, verdict};
use paddock_bundle::programs::{Places, build};
use std::path::{Path, absolute};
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
    let whole = [app, setup, kept, out].map(absolute);
    let done = match whole {
        [Ok(app), Ok(setup), Ok(kept), Ok(out)] => packages(&app, &setup, &kept, &out),
        _ => Err("one of the four paths is empty, or the current folder is not known".into()),
    };
    match done {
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
    app: &Path,
    setup: &Path,
    kept: &Path,
    out: &Path,
) -> Result<Verdict, Box<dyn std::error::Error>> {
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
