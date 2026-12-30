//! Which package may take the place of the installed app: the one table for all systems.

use paddock_updater::Product;
use paddock_updater::packaging::Packaging::{self, App, AppImage, Deb, Rpm, Setup};
use paddock_updater::rules::{self, Inside, Installed, Misfit, Update, decide, signed_for};
use paddock_updater::signature::Signed;
use semver::Version;

fn version(text: &str) -> Version {
    Version::parse(text).unwrap()
}

fn signed(file: &str, version: &str) -> Signed {
    Signed::pretend(&format!("timestamp:1\tfile:{file}\tversion:{version}")).unwrap()
}

/// The right file name for each kind.
fn file(kind: Packaging, version: &str) -> String {
    match kind {
        App => "Dyno.app.tar.gz".into(),
        AppImage => format!("Dyno_{version}_amd64.AppImage"),
        Deb => format!("Dyno_{version}_amd64.deb"),
        Rpm => format!("Dyno-{version}-1.x86_64.rpm"),
        Setup => format!("Dyno_{version}_x64-setup.exe"),
    }
}

/// What the rules say to 1.2.0 in the place of 1.1.0, after `change` made one thing wrong.
struct Case {
    file: String,
    signed_version: &'static str,
    announced: &'static str,
    inside: Option<Inside>,
    installed: Installed,
}

fn answer(kind: Packaging, change: impl Fn(&mut Case)) -> Result<(), Misfit> {
    let says = matches!(kind, App | Deb | Rpm);
    let mut case = Case {
        file: file(kind, "1.2.0"),
        signed_version: "1.2.0",
        announced: "1.2.0",
        inside: says.then(|| Inside {
            known_as: "dyno".into(),
            version: "1.2.0".into(),
        }),
        installed: Installed::Whole(version("1.1.0")),
    };
    change(&mut case);
    let app = rules::App {
        product: &Product::new("Dyno").unwrap(),
        packaging: kind,
        known_as: "dyno",
        installed: case.installed,
    };
    let update = Update {
        signed: &signed(&case.file, case.signed_version),
        announced: &version(case.announced),
        inside: case.inside.as_ref(),
    };
    decide(&app, &update)
}

#[test]
fn a_newer_package_of_the_same_app_and_kind_is_taken() {
    for kind in Packaging::ALL {
        assert_eq!(answer(kind, |_| {}), Ok(()), "{kind:?}");
    }
}

#[test]
fn one_wrong_thing_is_enough_to_refuse_every_kind() {
    for kind in Packaging::ALL {
        let refused = |what: &str, change: &dyn Fn(&mut Case)| {
            answer(kind, change).expect_err(&format!("{kind:?}: {what}"))
        };
        let other = refused("a signed package of another app", &|c| {
            c.file = c.file.replace("Dyno", "Spotter");
        });
        assert!(matches!(other, Misfit::OtherProduct { .. }), "{other:?}");
        let other = refused("signed as an older version than announced", &|c| {
            c.signed_version = "1.0.0";
        });
        assert!(matches!(other, Misfit::OtherVersion { .. }), "{other:?}");
        for wrong in Packaging::ALL.into_iter().filter(|wrong| *wrong != kind) {
            let other = refused("a package of another kind", &|c| {
                c.file = file(wrong, "1.2.0")
            });
            let wanted = Misfit::OtherPackaging {
                signed: wrong,
                app: kind,
            };
            assert_eq!(other, wanted);
        }
        for installed in ["1.2.0", "1.2.0+build.7", "1.2.1", "2.0.0"] {
            let old = refused("not newer", &|c| {
                c.installed = Installed::Whole(version(installed));
            });
            assert!(matches!(old, Misfit::NotNewer { .. }), "{old:?}");
        }
        // Both what it says and, for the kinds that have to say it, that it says nothing.
        for (name, version) in [("other", "1.2.0"), ("dyno", "1.1.9"), ("dyno", "")] {
            let other = refused("it calls itself otherwise", &|c| {
                c.inside = Some(Inside {
                    known_as: name.into(),
                    version: version.into(),
                });
            });
            assert!(matches!(other, Misfit::OtherInside { .. }), "{other:?}");
        }
        let silent = answer(kind, |c| c.inside = None);
        let wanted = match kind {
            App | Deb | Rpm => Err(Misfit::SaysNothing),
            AppImage | Setup => Ok(()),
        };
        assert_eq!(silent, wanted, "{kind:?}");
    }
}

#[test]
fn a_try_version_is_written_inside_a_package_as_its_system_writes_it() {
    for (kind, inside) in [
        (App, "1.2.0-rc.1"),
        (Deb, "1.2.0~rc.1"),
        (Rpm, "1.2.0~rc.1"),
    ] {
        let answer = answer(kind, |c| {
            c.file = file(kind, "1.2.0-rc.1");
            (c.signed_version, c.announced) = ("1.2.0-rc.1", "1.2.0-rc.1");
            c.inside = Some(Inside {
                known_as: "dyno".into(),
                version: inside.into(),
            });
        });
        assert_eq!(answer, Ok(()), "{kind:?}");
    }
    for (ours, theirs) in [
        ("1.2.0", "1.2.0"),
        ("1.3.0-a-b", "1.3.0~a.b"),
        ("1.3.0+build.5", "1.3.0"),
    ] {
        assert_eq!(Deb.version(&version(ours)), theirs);
        assert_eq!(App.version(&version(ours)), ours);
    }
}

#[test]
fn a_version_is_newer_by_its_numbers_and_its_try_version_as_far_as_they_are_known() {
    // Installed, announced, newer when the whole version is known, newer when only its numbers are.
    for (installed, announced, whole, numbers) in [
        ("1.2.0", "1.2.1", true, true),
        ("1.2.0", "1.3.0-rc.1", true, true),
        ("1.9.9", "1.10.0", true, true),
        ("1.2.0-rc.1", "1.2.0", true, false),
        ("1.2.0-rc.1", "1.2.0-rc.2", true, false),
        ("1.2.0", "1.2.0-rc.1", false, false),
        ("1.2.0", "1.2.0", false, false),
        ("1.2.0", "1.2.0+build.7", false, false),
        ("1.2.0+build.9", "1.2.0+build.10", false, false),
        ("1.2.0", "1.1.9", false, false),
        ("2.0.0", "1.9.9", false, false),
    ] {
        let (old, new) = (version(installed), version(announced));
        let told = format!("{installed} to {announced}");
        assert_eq!(
            Installed::Whole(old.clone()).is_older_than(&new),
            whole,
            "{told}"
        );
        assert_eq!(
            Installed::Numbers(old).is_older_than(&new),
            numbers,
            "{told}"
        );
    }
}

#[test]
fn every_released_package_is_taken_for_its_own_app_and_for_no_other() {
    let released = [
        ("Debrief", "1.0.1", "Debrief.app.tar.gz", App),
        ("Debrief", "1.0.1", "Debrief_1.0.1_amd64.deb", Deb),
        ("Debrief", "1.0.1", "Debrief-1.0.1-1.x86_64.rpm", Rpm),
        ("Debrief", "1.0.1", "Debrief_1.0.1_x64-setup.exe", Setup),
        ("Dyno", "1.1.0", "Dyno.app.tar.gz", App),
        ("Dyno", "1.1.0", "Dyno_1.1.0_amd64.AppImage", AppImage),
        ("Dyno", "1.1.0", "Dyno_1.1.0_amd64.deb", Deb),
        ("Dyno", "1.1.0", "Dyno_1.1.0_x64-setup.exe", Setup),
        ("Dyno", "1.1.0", "Dyno_1.1.0_arm64-setup.exe", Setup),
        ("Pitcrew", "1.0.1", "Pitcrew_1.0.1_amd64.AppImage", AppImage),
        ("Pitwall", "1.0.3", "Pitwall_1.0.3_amd64.deb", Deb),
        ("Dyno preview", "1.0.3", "Dyno preview.app.tar.gz", App),
        ("Dyno preview", "1.0.3", "Dyno preview_1.0.3_amd64.deb", Deb),
    ];
    let kind = |product: &str, at: &str, file: &str| {
        signed_for(
            &signed(file, at),
            &Product::new(product).unwrap(),
            &version(at),
        )
    };
    for (product, at, file, wanted) in released {
        for app in [
            "Debrief",
            "Dyno",
            "Dyno preview",
            "Pitcrew",
            "Pitwall",
            "Spotter",
        ] {
            let taken = kind(app, at, file);
            assert_eq!(taken.as_ref().ok(), (app == product).then_some(&wanted));
        }
    }
    for file in [
        "Dyno_Pro_1.1.0_x64-setup.exe",
        "Dyno-Pro-1.1.0-1.x86_64.rpm",
        "Dyno_Pro.app.tar.gz",
        "Dyno_1.1.0",
        "Dyno_1.1.0_",
        "Dyno_1.1.0_-setup.exe",
        "Dyno_-setup.exe",
        "Dyno_1.1.0_.deb",
        "Dyno_1.1.0_x64.msi",
        "Dyno_1.1.0_x64-setup.exe.bin",
        "Dyno_1.0.0_x64-setup.exe",
        "Dyno-1.1.0-1.x86_64.exe",
        "Dyno-1.1.0-x86_64.deb",
        "Dyno_1.1.0_x/../Spotter-setup.exe",
        "Dyno_1.1.0_..\\evil-setup.exe",
        "dyno.app.tar.gz",
        "",
    ] {
        assert!(kind("Dyno", "1.1.0", file).is_err(), "{file}");
    }
    for bad in ["", "  ", "a/b", "a\\b", "a\tb"] {
        assert!(Product::new(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn a_signature_has_to_name_its_file_and_its_version() {
    let told = |comment: &str| Signed::pretend(comment).unwrap_err();
    assert!(told("timestamp:1\tversion:1.1.0").contains("does not name the package"));
    assert!(told("timestamp:1\tfile:a").contains("does not name the version"));
    assert!(told("timestamp:1\tfile:app-version:2.zip").contains("does not name the version"));
    assert!(told("file:a\tversion:latest").contains("made for version latest"));
    assert_eq!(signed("a", "v1.2.3").version(), &version("1.2.3"));
}
