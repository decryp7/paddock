//! Where Dyno keeps its files on this computer, and who may use what the installed Dyno has there.
//!
//! The Macs and PCs that run the tests have a Dyno of their own installed, under the same names. So a development build, which every
//! test is, never gets the folders of the person whose computer it is: without a folder of its own it stops here. What a system keeps one
//! of, whatever the folder (the login item, the agent's service, the helper), it never touches at all ([`installed_only`]).

use crate::names;
use paddock_env::{AppDirs, AppId, EnvError, Part, ProcessVars, Source, Vars};

/// Every program that a test starts through `paddock_testkit::TestCommand` has this, and home folders made for it alone.
pub const TEST_RUN_VARIABLE: &str = "PADDOCK_TEST_RUN";

/// What [`EnvError::Io`] says was tried when a development build is refused.
const REFUSED: &str = "use the installed Dyno's folder";

/// Whose folders these are.
#[expect(clippy::expect_used, reason = "the names are constants, and a test turns them into an id")]
pub fn app_id() -> AppId {
    AppId::new(names::SHORT, names::NAME).expect("the names are valid folder names")
}

/// The app's own folders: the window's.
///
/// # Errors
/// They are not known, or this is a development build without a folder of its own.
pub fn window() -> Result<AppDirs, EnvError> {
    for_this_build(AppDirs::for_app(&app_id())?, cfg!(debug_assertions), &ProcessVars)
}

/// The agent's folders: one below each of the app's, or the one that its variable names.
///
/// # Errors
/// As [`window`].
pub fn agent() -> Result<AppDirs, EnvError> {
    let app = app_id();
    for_this_build(part(&app).current()?, cfg!(debug_assertions), &ProcessVars)
}

/// The rule for the agent's folders.
pub fn part(app: &AppId) -> Part<'_> {
    Part {
        app,
        name: names::AGENT_FOLDER,
        variable: names::DATA_VARIABLE,
    }
}

/// `dirs`, unless they are the person's own and the program is a development build.
fn for_this_build(dirs: AppDirs, development: bool, vars: &dyn Vars) -> Result<AppDirs, EnvError> {
    let its_own = match dirs.source() {
        Source::Named | Source::Override => true,
        // The home folder of a test's program is made for that test.
        Source::Os | Source::Fallback | Source::Portable => vars.get(TEST_RUN_VARIABLE).is_some_and(|v| v == "1"),
    };
    if !development || its_own {
        return Ok(dirs);
    }
    Err(EnvError::Io {
        op: REFUSED,
        path: dirs.data().to_path_buf(),
        source: std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "this is a development build, and it leaves the installed Dyno alone. Set {} to a folder of its own",
                app_id().home_var()
            ),
        ),
    })
}

/// Asked by whoever is about to use what the system keeps one of for Dyno: the agent's service, its helper.
///
/// # Errors
/// This is a development build.
pub fn installed_only() -> Result<(), String> {
    installed_only_for(cfg!(debug_assertions))
}

/// Whether `e` refuses a development build. Another home folder doesn't help it then; the error says what does.
pub fn is_refusal(e: &EnvError) -> bool {
    matches!(e, EnvError::Io { op, .. } if *op == REFUSED)
}

fn installed_only_for(development: bool) -> Result<(), String> {
    if development {
        return Err(
            "This is a development build of Dyno. It leaves the login entry, the service and the helper of this computer alone.".into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_env::{MapVars, Os};

    fn home() -> MapVars {
        MapVars::new().with("HOME", "/u").with("USERPROFILE", "C:\\u")
    }

    fn folders(vars: &MapVars) -> AppDirs {
        let app = app_id();
        part(&app).on(Os::current(), vars, None, true).unwrap()
    }

    /// Each place a folder can come from, for a development build and for an installed one.
    #[test]
    fn only_an_installed_dyno_gets_the_persons_own_folders() {
        let named = home().with(names::DATA_VARIABLE, "/x");
        let moved = home().with(&app_id().home_var(), "/x");
        let of_a_test = home().with(TEST_RUN_VARIABLE, "1");
        for (what, vars, allowed) in [
            ("the person's own", home(), false),
            ("one for the agent", named, true),
            ("one for the app", moved, true),
            ("a home that a test made", of_a_test, true),
            ("any other value", home().with(TEST_RUN_VARIABLE, "0"), false),
        ] {
            let dirs = folders(&vars);
            assert_eq!(for_this_build(dirs.clone(), true, &vars).is_ok(), allowed, "development, {what}");
            assert!(for_this_build(dirs, false, &vars).is_ok(), "installed, {what}");
        }
    }

    /// What really holds for every test, this one included.
    #[test]
    fn no_test_gets_the_folders_or_the_service_of_the_installed_dyno() {
        for got in [window(), agent()] {
            let text = got.expect_err("this test has no folder of its own").to_string();
            assert!(text.contains("DYNO_HOME") && text.contains("development build"), "{text}");
        }
        assert!(installed_only().is_err());
        assert!(installed_only_for(false).is_ok());
    }
}
