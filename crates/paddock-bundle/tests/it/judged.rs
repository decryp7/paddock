//! How a finished app for macOS is judged, on every Unix: the answers of `codesign` and `otool` are recorded ones (macOS 27.3, 30 December
//! 2026), shortened and changed at one place each. `mac.rs` asks the real tools.

use crate::support::{MANIFEST, Try, drawing, icns};
use paddock_bundle::check::{Fault, Finding, Mac, app_by};
use paddock_bundle::{BundleError, macos, stage};
use paddock_codesign::{Certificate, Seal, SealError, Signer, read};
use std::path::Path;

const SEAL: &str = "Identifier=net.example.try
CodeDirectory v=20400 size=613127 flags=0x0(none) hashes=19157+3 location=embedded
Signature size=1700
Authority=Somebody
TeamIdentifier=not set
";
/// The certificate that the app has to be sealed with.
const OURS: &str = "0123456789abcdef0123456789abcdef01234567";
const PRINTED: &str = "/tmp/app:
Load command 9
      cmd LC_BUILD_VERSION
  cmdsize 32
    minos 11.0
Load command 14
          cmd LC_LOAD_DYLIB
      cmdsize 56
         name /usr/lib/libobjc.A.dylib (offset 24)
";

/// What the tools say. `was` is replaced by `is` in what they say about the side program.
#[derive(Clone, Copy)]
struct Said {
    change: Option<(&'static str, &'static str)>,
    /// `codesign` refuses the whole app.
    broken: bool,
    /// `codesign` was ended before it answered.
    silent: bool,
    /// The certificate of all seals.
    by: &'static str,
}

impl Default for Said {
    fn default() -> Said {
        Said {
            change: None,
            broken: false,
            silent: false,
            by: OURS,
        }
    }
}

impl Said {
    fn about(&self, path: &Path, text: &str) -> String {
        if !path.ends_with("try-agent") {
            return text.into();
        }
        let text = text.replace("=net.example.try\n", "=net.example.try.try-agent\n");
        self.change
            .map_or(text.clone(), |(was, is)| text.replace(was, is))
    }
}

impl Mac for Said {
    fn verify(&self, app: &Path) -> Result<(), SealError> {
        let path = app.to_path_buf();
        match (self.broken, self.silent) {
            (true, _) => Err(SealError::Refused {
                path,
                said: "a sealed resource is missing or invalid".into(),
            }),
            (_, true) => Err(SealError::NoAnswer {
                path,
                why: "it was ended".into(),
            }),
            _ => Ok(()),
        }
    }

    fn look(&self, path: &Path) -> Result<Seal, SealError> {
        read(&self.about(path, SEAL))
    }

    fn made_by(&self, path: &Path, name: &str, wanted: &Certificate) -> Result<(), SealError> {
        if wanted.to_string() == self.by {
            return Ok(());
        }
        Err(SealError::Refused {
            path: path.to_path_buf(),
            said: format!(
                "{name}: test-requirement: code failed to satisfy specified code requirement(s)"
            ),
        })
    }

    fn otool(&self, path: &Path) -> Result<String, BundleError> {
        Ok(self.about(path, PRINTED))
    }
}

fn staged(change: impl FnOnce(&Try)) -> Try {
    staged_from(Try::new(), change)
}

fn staged_from(made: Try, change: impl FnOnce(&Try)) -> Try {
    change(&made);
    let items = macos::items(&made.source()).unwrap();
    stage::write(&items, &made.programs(), &made.out()).unwrap();
    // `codesign` writes it.
    let seal = made.out().join("Contents/_CodeSignature");
    std::fs::create_dir(&seal).unwrap();
    std::fs::write(seal.join("CodeResources"), "").unwrap();
    made
}

fn check(made: &Try, said: Said) -> Result<Vec<Finding>, BundleError> {
    let signer = Signer::Identity {
        certificate: OURS.parse().unwrap(),
        keychain: "/nowhere".into(),
    };
    app_by(&said, &made.out(), &made.source(), &signer)
}

#[test]
fn a_good_app_has_no_finding() {
    let made = staged(|_| {});
    assert_eq!(check(&made, Said::default()).unwrap(), []);
}

#[test]
fn each_bad_answer_is_a_fault_and_nothing_is_started() {
    let made = staged(|_| {});
    let library = "/usr/lib/libobjc.A.dylib";
    for (change, fault, says) in [
        (("(none)", "(adhoc,linker-signed)"), Fault::Seal, "damaged"),
        (("(none)", "(runtime)"), Fault::Seal, "hardened"),
        (("try-agent", "other"), Fault::Seal, "net.example.try.other"),
        ((library, "/opt/lib/x.dylib"), Fault::Linked, "/opt/lib/x"),
        (("minos 11.0", "minos 26.0"), Fault::Linked, "26.0"),
    ] {
        let change = Some(change);
        let said = Said {
            change,
            ..Said::default()
        };
        let found = check(&made, said).unwrap();
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(
            (found[0].fault, found[0].place.as_str()),
            (fault, "Contents/MacOS/try-agent")
        );
        assert!(found[0].what.contains(says), "{found:?}");
        assert!(found[1].what.contains("none was started"), "{found:?}");
    }
}

#[test]
fn a_release_sealed_by_another_certificate_is_red() {
    let made = staged(|_| {});
    let other = Said {
        by: "9123456789abcdef0123456789abcdef01234567",
        ..Said::default()
    };
    let found = check(&made, other).unwrap();
    // Each program, and that none was started because of it.
    assert_eq!(found.len(), 3, "{found:?}");
    assert!(
        found[..2].iter().all(|f| f.fault == Fault::Seal),
        "{found:?}"
    );
}

#[test]
fn a_release_without_our_seal_is_red_on_every_system() {
    let made = staged(|_| {});
    let nobody = app_by(
        &Said::default(),
        &made.out(),
        &made.source(),
        &Signer::Nobody,
    )
    .unwrap();
    assert!(
        nobody[0].what.contains("without our identity"),
        "{nobody:?}"
    );
}

#[test]
fn a_refused_seal_is_a_fault_and_no_answer_is_not_known() {
    let made = staged(|_| {});
    let broken = Said {
        broken: true,
        ..Said::default()
    };
    let found = check(&made, broken).unwrap();
    assert_eq!(
        (found[0].fault, found[0].place.as_str()),
        (Fault::Seal, "the app")
    );
    let silent = Said {
        silent: true,
        ..Said::default()
    };
    assert!(check(&made, silent).is_err());
    for change in [("Identifier=", "Name="), ("minos ", "called ")] {
        let change = Some(change);
        let said = Said {
            change,
            ..Said::default()
        };
        assert!(check(&made, said).is_err(), "{change:?}");
    }
}

#[test]
fn what_the_app_holds_is_judged_too() {
    let small = staged(|app| app.put("icon.icns", icns(&drawing(0..10))));
    let library = staged(|app| app.put("NOTICES.md", 0xcafe_babe_u32.to_be_bytes()));
    let more = staged(|_| {});
    std::fs::write(more.out().join("Contents/more"), "").unwrap();
    let text = MANIFEST.replace("\"try\"\npub", "\"try-preview\"\npub");
    let preview = staged(|app| {
        app.put("bundle.toml", text);
        app.program("try-preview");
    });
    for (made, fault) in [
        (small, Fault::Icon),
        (library, Fault::Linked),
        (more, Fault::Extra),
        (preview, Fault::Preview),
    ] {
        let found = check(&made, Said::default()).unwrap();
        assert_eq!(found[0].fault, fault, "{found:?}");
    }
}

/// Nothing is started here: the answer about the seal is a bad one.
#[test]
fn a_helper_that_no_program_knows_is_a_fault_on_every_system() {
    let made = staged_from(Try::with_helper(), |_| {});
    let said = Said {
        broken: true,
        ..Said::default()
    };
    let found = check(&made, said).unwrap();
    let helper: Vec<_> = found.iter().filter(|f| f.fault == Fault::Helper).collect();
    assert_eq!(helper.len(), 1, "{found:?}");
    assert!(helper[0].what.contains("never be turned on"), "{found:?}");
}
