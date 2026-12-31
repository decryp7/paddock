//! Whether an installed copy can update itself. The finished programs say it: each prints the id of the update key that it was built with,
//! `paddock-setup` in its `self-test` and the app in its `--self-test`, and the app also where it looks. Without this check a package without them would look good, and
//! everybody who installed it would keep that version for ever.

use crate::stage::{Purpose, Source};
use paddock_setup::selftest::{ADDRESS, IDENTIFIER, KEY, NONE};

/// What is wrong with what the main program says about its updates.
pub fn of_app(source: &Source, says: &str) -> Option<String> {
    let [Some(id), Some(key), Some(address)] =
        [IDENTIFIER, KEY, ADDRESS].map(|name| value(says, name))
    else {
        return Some("doesn't say all about its updates. It has to print the lines of paddock_setup::selftest::of_app, as the kit does".into());
    };
    if source.purpose == Purpose::Try {
        return (key != NONE).then(|| {
            format!("was built with the update key {key}, and this is a package to try. Only a release has the key")
        });
    }
    if key == NONE {
        return Some("was built without the update key, so an installed copy could never update itself. Build it with the key".into());
    }
    if !address.starts_with("https://") {
        return Some(format!(
            "looks for updates at {address:?}, so an installed copy could never update itself. Give it an address with https://"
        ));
    }
    let manifest = &source.manifest;
    (id != manifest.id).then(|| {
        format!(
            "calls itself {id}, and bundle.toml {}. It would not see that its installer runs",
            manifest.id
        )
    })
}

/// What is wrong with `paddock-setup`, which printed `says`. `app` is what the main program printed; without it the two keys can't be compared.
pub fn of_setup(source: &Source, app: Option<&str>, says: &str) -> Vec<String> {
    let (manifest, mut wrong) = (&source.manifest, Vec::new());
    let program = format!("{}{}", manifest.program, std::env::consts::EXE_SUFFIX);
    for (name, expected) in [
        (IDENTIFIER, &manifest.id),
        ("product=", &manifest.name),
        ("main=", &program),
    ] {
        match value(says, name) {
            Some(is) if is == expected => {}
            // It is only asked for an update, and there is none.
            Some(NONE) if source.purpose == Purpose::Try => {}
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
