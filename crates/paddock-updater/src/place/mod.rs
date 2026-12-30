//! Puts an update in the place of the installed app. How depends on the way the app was packaged, which the note inside the package says
//! ([`crate::packaging`]). [`installs`] finds that out for the running program.
//!
//! Every way asks the same rules ([`crate::rules`]) and has the same promise: when the program is ended at any moment, one whole app is
//! there, the old one or the new one. For a power cut the new app is flushed to the disk before it gets its place, and the old one goes only
//! after that; the order is tested, a real power cut was never tried.

use crate::packaging::{Packaging, note_of};
use crate::updater::{Installer, Installs, UpdaterConfig};
use crate::{InstallScope, Target};
use paddock_env::appimage::runs_from;
use paddock_env::{There, there};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(unix)]
pub mod appimage;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(unix)]
mod stage;
#[cfg(unix)]
pub use stage::{Disk, Ours, RealDisk, Step, Tell};

/// No note of ours is longer.
const LONGEST_NOTE: u64 = 64;

/// Makes the installer for a kind of package that only an administrator can replace. It gets the kind, the program and how it is updated, and
/// says why there is none.
pub type ByAdministrator<'a> =
    &'a dyn Fn(Packaging, &Path, &UpdaterConfig) -> Result<Arc<dyn Installer>, String>;

/// How the running program installs its updates, and which package it looks for: `config` gets the kind. A program that can't be updated in
/// place only tells the user of a new version, and the log says why.
pub fn installs(config: &mut UpdaterConfig, by_administrator: ByAdministrator) -> Installs {
    let program = std::env::current_exe()
        .and_then(|program| paddock_env::winpath::real(&program))
        .map_err(|why| format!("where this program is could not be found out: {why}"));
    how(program, config, by_administrator, &|program| {
        runs_from(program, &|name| std::env::var_os(name))
    })
}

fn how(
    program: Result<PathBuf, String>,
    config: &mut UpdaterConfig,
    by_administrator: ByAdministrator,
    appimage: &dyn Fn(&Path) -> Option<PathBuf>,
) -> Installs {
    let found = program.and_then(|program| {
        let kind = kind_of(&program)?;
        config.target = Target::current(Some(target(kind)));
        let appimage = appimage(&program);
        Ok((
            kind,
            installer(kind, &program, appimage, config, by_administrator)?,
        ))
    });
    match found {
        Ok((kind, installer)) => {
            if !matches!(kind, Packaging::App | Packaging::AppImage) {
                config.scope = InstallScope::PerMachine;
            }
            Installs::With(installer)
        }
        Err(why) => {
            log::info!(Why = why.as_str(); "update.place: this program only tells of new versions");
            Installs::OnlyTells
        }
    }
}

/// How `program` was packaged.
fn kind_of(program: &Path) -> Result<Packaging, String> {
    let note = note_of(program).ok_or("this program is in no folder")?;
    let opened = match there(File::open(&note)) {
        There::Yes(file) => file,
        There::No => return Err("it was not installed from a package of ours".into()),
        There::NotKnown(why) => return Err(format!("{} can't be read: {why}", note.display())),
    };
    let mut text = String::new();
    opened
        .take(LONGEST_NOTE)
        .read_to_string(&mut text)
        .map_err(|why| format!("{} can't be read: {why}", note.display()))?;
    Packaging::of_note(&text).ok_or_else(|| {
        format!(
            "{} names a kind of package that this version doesn't know",
            note.display()
        )
    })
}

/// How the release information calls a kind of package.
fn target(kind: Packaging) -> &'static str {
    match kind {
        Packaging::App => "app",
        Packaging::AppImage => "appimage",
        Packaging::Deb => "deb",
        Packaging::Rpm => "rpm",
        Packaging::Setup => "nsis",
    }
}

#[cfg_attr(
    not(unix),
    expect(
        unused_variables,
        reason = "only an administrator replaces an app there"
    )
)]
fn installer(
    kind: Packaging,
    program: &Path,
    appimage: Option<PathBuf>,
    config: &UpdaterConfig,
    by_administrator: ByAdministrator,
) -> Result<Arc<dyn Installer>, String> {
    let Some(key) = config.key.clone() else {
        return Err("this build has no key to check an update with".into());
    };
    #[cfg(unix)]
    let ours = Ours {
        product: config.product.clone(),
        key,
    };
    match kind {
        #[cfg(target_os = "macos")]
        Packaging::App => {
            let app = macos::app_of(program).ok_or("this program is in no app")?;
            Ok(Arc::new(macos::InApp::new(app, ours)))
        }
        #[cfg(unix)]
        Packaging::AppImage => {
            let file = appimage.ok_or("this program doesn't run from its AppImage")?;
            let running = semver::Version::parse(&config.current_version)
                .map_err(|why| format!("the running version can't be read: {why}"))?;
            let installer = appimage::InAppImage::new(&file, running, ours)
                .map_err(|why| format!("{} can't be looked at: {why}", file.display()))?;
            Ok(Arc::new(installer))
        }
        kind => by_administrator(kind, program, config),
    }
}

#[cfg(all(test, unix, feature = "test-support"))]
mod tests {
    use super::*;
    use crate::packaging::NOTE;
    use crate::signing::SigningKey;

    fn nobody(kind: Packaging, _: &Path, _: &UpdaterConfig) -> Result<Arc<dyn Installer>, String> {
        Err(format!("asked for {kind:?}"))
    }

    #[derive(Debug)]
    struct Administrator;

    impl Installer for Administrator {
        fn install(&self, _: &crate::Package<'_>, _: bool) -> Result<(), crate::UpdateError> {
            Ok(())
        }
    }

    /// A program with this note beside it: what it looks for, whom the update is for, and whether it can install one.
    fn found(note: &str, by: ByAdministrator) -> (Vec<String>, InstallScope, bool) {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("try");
        std::fs::write(&program, "").unwrap();
        std::fs::write(folder.path().join(NOTE), note).unwrap();
        let mut config = config(true);
        let how = how(Ok(program.clone()), &mut config, by, &|_| {
            Some(program.clone())
        });
        let installs = matches!(how, Installs::With(_));
        (config.target.keys(), config.scope, installs)
    }

    #[test]
    fn a_program_looks_for_its_own_kind_and_only_tells_when_it_cannot_install_it() {
        let able: ByAdministrator = &|_, _, _| Ok(Arc::new(Administrator));
        for (note, kind, scope) in [
            ("appimage\n", "appimage", InstallScope::PerUser),
            ("deb\n", "deb", InstallScope::PerMachine),
            ("rpm\n", "rpm", InstallScope::PerMachine),
            ("setup\n", "nsis", InstallScope::PerMachine),
        ] {
            let (looks_for, whom, installs) = found(note, able);
            assert!(
                looks_for.iter().any(|key| key.ends_with(kind)),
                "{looks_for:?}"
            );
            assert_eq!((whom, installs), (scope, true), "{note}");
        }
        // Nobody can install it, but the release information of the right kind still says what is new.
        let (looks_for, _, installs) = found("rpm\n", &nobody);
        assert!(looks_for.iter().any(|key| key.ends_with("rpm")));
        assert!(!installs);
        assert!(!found("snap\n", able).2, "a kind of a later version");
    }

    fn config(with_key: bool) -> UpdaterConfig {
        let key = with_key.then(|| {
            let key = SigningKey::generate().unwrap().public_text();
            crate::UpdateKey::parse(&key).unwrap()
        });
        UpdaterConfig::new(
            crate::Product::new("Try").unwrap(),
            "1.0.0",
            key,
            vec![],
            "",
        )
    }

    #[test]
    fn without_a_note_that_we_know_nothing_is_updated() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("try");
        let kind = || kind_of(&program);
        assert!(kind().unwrap_err().contains("not installed from a package"));
        for strange in ["", "msi\n", "deb", &"deb\n".repeat(99)] {
            std::fs::write(dir.path().join(NOTE), strange).unwrap();
            assert!(kind().unwrap_err().contains("doesn't know"), "{strange:?}");
        }
        std::fs::write(dir.path().join(NOTE), "deb\n").unwrap();
        assert_eq!(kind(), Ok(Packaging::Deb));
        std::fs::remove_file(dir.path().join(NOTE)).unwrap();
        std::fs::create_dir(dir.path().join(NOTE)).unwrap();
        assert!(kind().unwrap_err().contains("can't be read"));
    }

    #[test]
    fn this_test_was_not_installed_so_it_only_tells() {
        let mut config = config(true);
        let before = config.target.clone();
        assert!(matches!(
            installs(&mut config, &nobody),
            Installs::OnlyTells
        ));
        assert_eq!(config.target, before);
    }

    #[test]
    fn an_update_needs_a_key_and_the_place_of_the_app() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("try.AppImage");
        std::fs::write(&file, "old").unwrap();
        let ask = |kind, file: Option<&Path>, with_key| {
            let program = &dir.path().join("try");
            let file = file.map(Path::to_path_buf);
            match installer(kind, program, file, &config(with_key), &nobody) {
                Ok(_) => "installs".to_string(),
                Err(why) => why,
            }
        };
        let appimage = Packaging::AppImage;
        assert_eq!(ask(appimage, Some(&file), true), "installs");
        assert!(ask(appimage, Some(&file), false).contains("no key"));
        assert!(ask(appimage, None, true).contains("doesn't run from its"));
        let gone = dir.path().join("gone");
        assert!(ask(appimage, Some(&gone), true).contains("can't be looked at"));
        for kind in [Packaging::Setup, Packaging::Deb] {
            assert_eq!(ask(kind, None, true), format!("asked for {kind:?}"));
            assert!(ask(kind, None, false).contains("no key"));
        }
        #[cfg(target_os = "macos")]
        assert!(ask(Packaging::App, None, true).contains("in no app"));
    }
}
