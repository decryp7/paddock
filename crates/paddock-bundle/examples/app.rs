//! Makes an app for macOS by hand, to look at: puts it together, seals it without an identity and compares it. `./dev bundle` takes its
//! place.
//!
//! ```text
//! cargo run -p paddock-bundle --example app -- <bundle.toml> <version> <folder of the built programs> <new folder>
//! ```

use paddock_bundle::check::{self, Purpose};
use paddock_bundle::{Source, macos, stage};
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [bundle, version, programs, out] = args.as_slice() else {
        eprintln!("Usage: app <bundle.toml> <version> <folder of the built programs> <new folder>");
        return ExitCode::from(2);
    };
    match make(bundle, version, programs, out) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

/// Makes it and says whether nothing is wrong with it.
fn make(
    bundle: &str,
    version: &str,
    programs: &str,
    out: &str,
) -> Result<bool, Box<dyn std::error::Error>> {
    let source = Source::open(Path::new(bundle), version.parse()?)?;
    let app = Path::new(out).join(macos::folder(&source));
    stage::write(&macos::items(&source)?, Path::new(programs), &app)?;
    macos::seal(&app, &source)?;
    let found = check::app(&app, &source, Purpose::Try)?;
    for finding in &found {
        println!("{finding}");
    }
    println!(
        "{}: {} faults. The main program was not started.",
        app.display(),
        found.len()
    );
    Ok(found.is_empty())
}
