//! Whether an installed copy can update itself. The finished programs say it: each prints the id of the update key that it was built with,
//! `paddock-setup` in its `self-test` and the app in its `--self-test`. Without this check a package without a key would look good, and
//! everybody who installed it would keep that version for ever.

use crate::manifest::Manifest;
use paddock_setup::selftest::{KEY, NO_KEY};

/// What is wrong with the key of the main program, which printed `says`.
pub fn of_app(manifest: &Manifest, says: &str) -> Option<String> {
    match (manifest.updates, value(says, KEY)) {
        (_, None) => Some("doesn't say which update key it was built with. It has to print the line of paddock_setup::selftest::key_line".into()),
        (true, Some(NO_KEY)) => Some("was built without the update key, so an installed copy could never update itself. Build it with the key. For a package to try, write updates = false in bundle.toml".into()),
        (false, Some(key)) if key != NO_KEY => Some(format!("was built with the update key {key}, and bundle.toml says updates = false. Build it without the key, or take that line out")),
        _ => None,
    }
}

/// What is wrong with `paddock-setup`, which printed `says`. `app` is what the main program printed; without it the two keys can't be compared.
pub fn of_setup(manifest: &Manifest, app: Option<&str>, says: &str) -> Vec<String> {
    let mut wrong = Vec::new();
    let program = format!("{}{}", manifest.program, std::env::consts::EXE_SUFFIX);
    for (name, expected) in [
        ("identifier=", &manifest.id),
        ("product=", &manifest.name),
        ("main=", &program),
    ] {
        match value(says, name) {
            Some(is) if is == expected => {}
            // It is only asked for an update, and there is none.
            Some("none") if !manifest.updates => {}
            is => wrong.push(format!(
                "was built with {name}{}, and this app needs {name}{expected}",
                is.unwrap_or("nothing")
            )),
        }
    }
    let key = value(says, KEY);
    if let Some(of_app) = app.and_then(|says| value(says, KEY))
        && key != Some(of_app)
    {
        wrong.push(format!(
            "was built with the update key {}, and the app with {of_app}. It would refuse every update that the app fetches",
            key.unwrap_or("not known")
        ));
    }
    if value(says, "stop_all=") != Some("present") {
        wrong.push("can't end the app's programs before an update".into());
    }
    if value(says, "seams=") != Some("absent") {
        wrong.push("was built for tests (the feature test-seams), so it would listen to variables that anybody can set. Build it without".into());
    }
    wrong
}

/// What stands behind `name` in its line.
fn value<'a>(says: &'a str, name: &str) -> Option<&'a str> {
    says.lines().find_map(|line| line.strip_prefix(name))
}
