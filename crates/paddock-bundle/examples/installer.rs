//! Makes an installer for Windows by hand, to look at. With a part of the registry it is one for a test. The command `bundle` of the
//! developer tool takes its place.
//!
//! ```text
//! cargo run -p paddock-bundle --example installer -- <bundle.toml> <version> <folder of the built programs> <makensis> <new folder> [<part of the registry>]
//! ```

use paddock_bundle::check::Purpose;
use paddock_bundle::installer::{Harness, check, make_with};
use paddock_bundle::{Source, windows};
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match make(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

fn make(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let [bundle, version, programs, makensis, out, key @ ..] = args else {
        return Err("Usage: installer <bundle.toml> <version> <programs> <makensis> <new folder> [<part of the registry>]".into());
    };
    let source = Source::open(Path::new(bundle), version.parse()?)?;
    let harness = key.first().map(|key| Harness {
        key: key.clone(),
        setup_version: "9.8.7".into(),
    });
    let [programs, makensis, out] = [programs, makensis, out].map(Path::new);
    let made = make_with(&source, programs, makensis, out, harness.as_ref())?;
    let mut found = windows::folder(&out.join("files"), &source)?;
    found.extend(check(&made, &source, Purpose::Try)?);
    for finding in &found {
        println!("{finding}");
    }
    println!("{}: {} faults", made.display(), found.len());
    Ok(())
}
