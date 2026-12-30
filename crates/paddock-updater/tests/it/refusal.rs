//! What the user reads when an update was refused: for each kind of package every refusal, its words and its next step.

use Refusal as R;
use paddock_updater::packaging::Packaging;
use paddock_updater::refusal::Refusal;
use paddock_updater::{UpdateError, record::FailedInstall};

/// A refusal, words of its sentence and words of its next step.
type Row = (Refusal, &'static str, &'static str);

const BY_HAND: &str = "install it by hand.";
const ANEW: &str = "Check for updates again, and download it anew.";

/// The same for every kind of package.
const EVERYWHERE: [Row; 20] = [
    (R::NoKey, "no key", BY_HAND),
    (R::Busy, "Another update", "Wait until it has ended"),
    (R::TooLarge, "larger than announced", ANEW),
    (R::Io, "could not be read or written", "Try again. If that"),
    (R::SignatureInvalid, "signature check", ANEW),
    (R::NotNewer, "as new as the update", "start it again"),
    (R::StartFailed, "could not be started", "Try again. If that"),
    (R::WrongProduct, "another app", ANEW),
    (R::Squatted, "lock", "Restart the computer"),
    (R::LockUnknown, "not known whether", "Restart the computer"),
    (R::DiskFull, "not enough room", "Free some space"),
    (
        R::PackagesBusy,
        "something else",
        "Wait until the system's own updates are through, then try again.",
    ),
    (R::CantExchange, "disk", BY_HAND),
    (R::Replaced, "was replaced", "start it again"),
    (R::Broken, "damaged", ANEW),
    (R::SetupUnsafe, "missing, or others", BY_HAND),
    (R::NotAllowed, "may not install", "Ask an administrator"),
    (R::NoPrompt, "can't ask for a password", BY_HAND),
    (R::NotStarted, "could not be started", "Try again. If that"),
    (R::SetupFailed, "before it began", "Try again. If that"),
];

const IN_THE_APP: [Row; 6] = [
    (R::InstallDir, "can't be looked at", BY_HAND),
    (R::SourceNotLocal, "can't be read", ANEW),
    (R::InstallerEnded, "stopped before", "Try again. If that"),
    (R::UpdatesFolder, "changed by others", BY_HAND),
    (R::Declined, "nothing was changed", "Click Install again"),
    (R::NotKnown, "not known", "in a few minutes"),
];

const DEB: [Row; 7] = [
    (R::InstallDir, "which package", BY_HAND),
    (R::SourceNotLocal, "no file of yours", BY_HAND),
    (
        R::InstallerEnded,
        "package program",
        "Read the reason there",
    ),
    (R::UpdatesFolder, "/var/lib", BY_HAND),
    (R::NotWritable, "may not change", BY_HAND),
    (R::Declined, "No password", "an administrator's password"),
    (R::NotKnown, "no answer", "in a few minutes"),
];

const SETUP: [Row; 7] = [
    (R::InstallDir, "Program Files", BY_HAND),
    (R::SourceNotLocal, "this PC's own disk", BY_HAND),
    (R::InstallerEnded, "stopped before", "Try again. If that"),
    (R::UpdatesFolder, "updates folder", "Restart the computer"),
    (R::NotWritable, "may not change", BY_HAND),
    (R::Declined, "Windows permission", "choose Yes"),
    (R::NotKnown, "no answer", "in a few minutes"),
];

/// Every refusal has exactly one row, and the user reads what stands in it. `never`: words that belong to another system.
fn check(way: Packaging, own: &[Row], never: &[&str]) {
    let rows: Vec<&Row> = EVERYWHERE.iter().chain(own).collect();
    assert_eq!(rows.len(), Refusal::ALL.len());
    for refusal in Refusal::ALL {
        let row = rows.iter().filter(|row| row.0 == refusal);
        let [(_, what, next)] = row.copied().collect::<Vec<_>>()[..] else {
            panic!("{refusal:?} needs one row for {way:?}");
        };
        let error = UpdateError::Refused {
            refusal,
            way,
            detail: String::new(),
        };
        let (message, step) = (error.message(), error.next_step());
        assert!(message.contains(what), "{way:?} {refusal:?}: {message}");
        assert!(step.contains(next), "{way:?} {refusal:?}: {step}");
        let all = format!("{message} {step}");
        for word in never {
            assert!(!all.contains(word), "{way:?} {refusal:?}: {all}");
        }
        // The next start of the app says the same.
        let kept = FailedInstall::of("1.1.0", &error).error();
        assert_eq!(kept, error);
    }
}

#[test]
fn every_refusal_on_macos_has_its_words_and_a_step_that_works_there() {
    let mut own = IN_THE_APP.to_vec();
    own.push((
        R::NotWritable,
        "may not change",
        "Applications in your home",
    ));
    check(Packaging::App, &own, &["Windows", "PC", "setup.log"]);
}

#[test]
fn every_refusal_of_an_appimage_has_its_words_and_a_step_that_works_there() {
    let mut own = IN_THE_APP.to_vec();
    own.push((R::NotWritable, "may not change", "move its file"));
    let never = ["Windows", "PC", "setup.log", "Applications"];
    check(Packaging::AppImage, &own, &never);
}

#[test]
fn every_refusal_of_a_linux_package_has_its_words_and_a_step_that_works_there() {
    for way in [Packaging::Deb, Packaging::Rpm] {
        check(way, &DEB, &["Windows", "PC", "Program Files"]);
    }
}

#[test]
fn every_refusal_on_windows_has_its_words_and_a_step_that_works_there() {
    check(Packaging::Setup, &SETUP, &["/var/lib"]);
}

#[test]
fn a_number_belongs_to_one_refusal_and_only_those_of_the_setup_program_are_taken_from_it() {
    let mut seen = std::collections::BTreeSet::new();
    for refusal in Refusal::ALL {
        assert!(seen.insert(refusal.code()));
        assert_eq!(Refusal::from_code(refusal.code()), Some(refusal));
        let of_setup = (20..=35).contains(&refusal.code());
        let expected = of_setup.then_some(refusal);
        assert_eq!(Refusal::of_setup(refusal.code()), expected);
    }
    assert_eq!(Refusal::from_code(1), None);
    assert_eq!(Refusal::of_setup(5), Some(Refusal::SetupFailed));
}
