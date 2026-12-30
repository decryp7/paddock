#![cfg(target_os = "linux")]

use crate::linux_app::{App, is_there, places};
use crate::support::{Place, broken_in_every_way, drawing, without_self_test};
use paddock_bundle::check::{Fault, Finding, Purpose};
use paddock_bundle::deb;
use paddock_proc::command;
use paddock_updater::packaging::Packaging;
use std::collections::BTreeSet;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

const HOME: &str = "usr/lib/TryApp";

/// The faults of `package`, held against what the `bundle.toml` of `app` says.
fn faults(package: &Path, app: &App) -> Vec<Finding> {
    deb::check(
        package,
        &app.source("1.2.0"),
        Purpose::Release,
        &app.new_folder(),
    )
    .unwrap()
}

/// The faults of the package that `app` makes.
fn own_faults(app: &App) -> Vec<Finding> {
    faults(&app.deb("1.2.0"), app)
}

fn has(found: &[Finding], fault: Fault, part: &str) -> bool {
    found
        .iter()
        .any(|f| f.fault == fault && f.to_string().contains(part))
}

#[test]
fn a_package_that_we_make_has_no_fault_and_one_that_was_broken_is_found() {
    let finished = || {
        let app = App::new();
        let folder = app.staged_deb("1.2.0");
        let home = folder.join(HOME);
        let place: Place = Box::new(move |name| home.join(name));
        ((app, folder), place)
    };
    broken_in_every_way(finished, |(app, folder)| {
        let package = deb::pack(folder, &app.source("1.2.0"), &app.root()).unwrap();
        faults(&package, app)
    });
}

#[test]
fn each_fault_in_a_package_is_named() {
    let app = App::new();
    let found = faults(
        &App::new()
            .with("to = \"notices.md\"", "to = \"other.md\"")
            .deb("1.2.0"),
        &app,
    );
    assert!(
        has(&found, Fault::Missing, "usr/lib/TryApp/notices.md"),
        "{found:?}"
    );
    assert!(
        has(&found, Fault::Extra, "usr/lib/TryApp/other.md"),
        "{found:?}"
    );

    let found = faults(
        &App::new()
            .with("An app that", "A program that")
            .deb("1.2.0"),
        &app,
    );
    assert!(has(&found, Fault::Changed, "control"), "{found:?}");
    assert!(has(&found, Fault::Changed, ".desktop"), "{found:?}");

    // Every package has a postrm, because the bundler adds lines to it.
    let without = App::new().with("prerm = \"prerm\"\n", "");
    let found = faults(&without.deb("1.2.0"), &app);
    assert!(has(&found, Fault::Missing, "prerm"), "{found:?}");
    let found = faults(&app.deb("1.2.0"), &without);
    assert!(has(&found, Fault::Extra, "prerm"), "{found:?}");

    let command = App::new().with("section =", "commands = [\"try-agent\"]\nsection =");
    assert_eq!(own_faults(&command), []);
    let found = faults(&app.deb("1.2.0"), &command);
    assert!(
        has(&found, Fault::Missing, "usr/bin/try-agent"),
        "{found:?}"
    );

    // Its `paddock-setup` was built for the app with the old name.
    let found = own_faults(&App::new().with("\"Try App\"", "\"Try App Preview\""));
    assert_eq!(
        found.iter().map(|f| f.fault).collect::<Vec<_>>(),
        [Fault::Preview, Fault::Updates],
        "{found:?}"
    );
    let found = own_faults(&App::new().put("try.service", "ExecStart=/usr/bin/try-agent\n"));
    assert!(
        has(&found, Fault::Changed, "it starts /usr/bin/try-agent"),
        "{found:?}"
    );

    let renamed = app.root().join("another.deb");
    std::fs::rename(app.deb("1.2.0"), &renamed).unwrap();
    let found = faults(&renamed, &app);
    assert!(
        has(
            &found,
            Fault::Changed,
            "it has to be called Try App_1.2.0_amd64.deb"
        ),
        "{found:?}"
    );
    let found = own_faults(&App::new().with("glibc = \"2.35\"", "glibc = \"2.17\""));
    assert!(
        has(
            &found,
            Fault::Linked,
            "`glibc` in bundle.toml promises 2.17"
        ),
        "{found:?}"
    );

    let found = own_faults(&App::new().put("prerm", "#!/bin/sh\nif then\n"));
    assert!(has(&found, Fault::Changed, "prerm"), "{found:?}");
    let found = own_faults(&App::new().put("icon.png", drawing(0..8)));
    assert!(has(&found, Fault::Icon, "32x32"), "{found:?}");
}

/// What the package says about itself.
fn field(package: &Path, name: &str) -> String {
    let out = command("dpkg-deb")
        .arg("--field")
        .arg(package)
        .arg(name)
        .output()
        .unwrap();
    String::from_utf8(out.stdout)
        .unwrap()
        .trim_end()
        .to_string()
}

#[test]
fn a_package_asks_for_the_c_library_that_its_programs_need() {
    let depends = field(&App::new().deb("1.2.0"), "Depends");
    let version = depends
        .strip_prefix("libc6 (>= 2.")
        .and_then(|rest| rest.strip_suffix("), libgcc-s1"));
    assert!(
        version.is_some_and(|minor| minor.parse::<u32>().is_ok()),
        "{depends}"
    );
}

#[test]
fn every_file_belongs_to_root_and_only_root_may_change_it() {
    let app = App::new();
    let folder = app.staged_deb("1.2.0");
    let root = std::fs::metadata("/proc/self").unwrap().uid() == 0;
    if root {
        // As if another user had built it.
        std::os::unix::fs::chown(folder.join(HOME).join("try"), Some(1000), Some(1000)).unwrap();
    }
    let package = deb::pack(&folder, &app.source("1.2.0"), &app.root()).unwrap();
    assert_eq!(faults(&package, &app), []);

    // The same files, packed without us.
    let agent = folder.join(HOME).join("try-agent");
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o4777)).unwrap();
    std::fs::remove_file(&package).unwrap();
    let made = command("dpkg-deb")
        .arg("--build")
        .arg(&folder)
        .arg(&package)
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    let found = faults(&package, &app);
    assert!(
        has(&found, Fault::Changed, "try-agent: it is -rwsrwxrwx "),
        "{found:?}"
    );
    assert!(
        has(&found, Fault::Changed, "TryApp/try: it is -rwxr-xr-x "),
        "{found:?}"
    );
}

#[test]
fn a_library_that_no_dependency_brings_is_named_with_its_package() {
    let app = App::new().with("depends = [\"libgcc-s1\"]", "depends = []");
    let named = |place: &str, found: &[Finding]| {
        let of_gcc = |f: &Finding| {
            f.what.contains("needs libgcc_s.so.1, ") && f.what.ends_with("has to name libgcc-s1")
        };
        found
            .iter()
            .any(|f| f.fault == Fault::Linked && f.place == format!("{HOME}/{place}") && of_gcc(f))
    };
    let found = own_faults(&app);
    for program in ["try", "try-agent", "paddock-setup"] {
        assert!(named(program, &found), "{program}: {found:?}");
    }
    assert!(!named("notices.md", &found));
    // One that lies among the files is looked at too.
    let program = std::fs::read(app.built("try")).unwrap();
    let found = own_faults(&app.put("NOTICES.md", program));
    assert!(named("notices.md", &found), "{found:?}");
}

#[test]
fn a_program_that_does_not_make_its_self_test_is_named() {
    for name in ["try", "try-agent", "paddock-setup"] {
        let app = App::new();
        without_self_test(&app.built(name));
        let found = own_faults(&app);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            has(&found, Fault::Start, &format!("{HOME}/{name}: ")),
            "{found:?}"
        );
    }
}

#[test]
fn a_folder_is_packed_once_and_a_script_that_would_stop_the_installation_is_refused() {
    let app = App::new();
    let folder = app.staged_deb("1.2.0");
    deb::pack(&folder, &app.source("1.2.0"), &app.root()).unwrap();
    let again = deb::pack(&folder, &app.source("1.2.0"), &app.root());
    assert!(
        again.is_err(),
        "it holds what the first package said to the system"
    );

    for text in ["echo hello\n", "#!/bin/sh\r\necho hello\r\n"] {
        let app = App::new().put("postinst", text);
        let refused =
            deb::pack(&app.staged_deb("1.2.0"), &app.source("1.2.0"), &app.root()).unwrap_err();
        assert!(
            refused.to_string().contains("postinst has to begin"),
            "{refused}"
        );
    }
}

#[test]
fn the_system_takes_a_try_version_for_older_than_the_finished_one() {
    let version = |text: &str| Packaging::Deb.version(&text.parse().unwrap());
    for (older, newer) in [
        ("1.3.0-rc.1", "1.3.0"),
        ("1.2.9", "1.3.0-rc.1"),
        ("1.3.0-rc.2", "1.3.0-rc.10"),
    ] {
        let compared = ["--compare-versions", &version(older), "lt", &version(newer)];
        let asked = command("dpkg").args(compared).status().unwrap();
        assert!(asked.success(), "{older} is not older than {newer}");
    }
}

/// A place on the system.
fn at(place: &str) -> PathBuf {
    Path::new("/").join(place)
}

/// Runs `dpkg`, with the app's scripts writing into `log`.
fn dpkg(log: &Path, arguments: &[&str]) {
    let out = command("dpkg")
        .args(arguments)
        .env("TRY_LOG", log)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "dpkg {arguments:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn an_installed_app_starts_is_replaced_by_a_newer_one_and_leaves_nothing_but_the_users_data() {
    // It changes the system, so it runs only where the whole system is thrown away afterwards: as root in a container of our CI.
    let user = std::fs::metadata("/proc/self").unwrap().uid();
    if std::env::var_os("PADDOCK_CI_IMAGE").is_none() || user != 0 {
        paddock_testkit::not_measured!(
            "a .deb can only be installed as root in a container of our CI image; run it with `./dev ci run-test --os linux`"
        );
    }
    let app = App::new();
    let log = app.root().join("scripts.log");
    let ran = || std::fs::read_to_string(&log).unwrap();
    // The system's own list of packages is left out.
    let system = || -> BTreeSet<_> {
        ["usr", "etc", "opt"]
            .iter()
            .flat_map(|folder| places(&at(folder)))
            .collect()
    };
    let before = system();
    assert!(
        before.contains(&at("usr/bin/dpkg")),
        "the look at the system sees nothing"
    );
    let data = app.root().join("home/.local/share/net.example.try");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("notes.db"), "the user's notes").unwrap();

    dpkg(
        &log,
        &["--install", app.deb("1.2.0-rc.1").to_str().unwrap()],
    );
    assert_eq!(ran(), "postinst configure \n");
    let home = at(HOME);
    for place in [
        "",
        "try",
        "try-agent",
        "paddock-setup",
        "packaged-as",
        "notices.md",
    ] {
        let about = std::fs::metadata(home.join(place)).unwrap();
        assert_eq!(
            (about.uid(), about.gid(), about.mode() & 0o022),
            (0, 0, 0),
            "{place}: only root may write"
        );
    }
    assert!(is_there(&at("usr/lib/systemd/system/paddock-try.service")));
    let asks =
        std::fs::read_to_string(at("usr/share/polkit-1/actions/net.example.try.policy")).unwrap();
    assert!(asks.contains(">/usr/lib/TryApp/paddock-setup<"), "{asks}");
    let wanted = at("etc/systemd/system/multi-user.target.wants/paddock-try.service");
    assert!(!is_there(&wanted), "a service is off at first");
    let started = command("try")
        .arg("--self-test")
        .output()
        .expect("it is found by its name");
    assert!(started.status.success());
    assert!(
        !is_there(&at("usr/bin/try-agent")),
        "nobody named it a command"
    );

    dpkg(&log, &["--install", app.deb("1.2.0").to_str().unwrap()]);
    let asked = ["--show", "--showformat=${Version}", "paddock-try"];
    let version = command("dpkg-query").args(asked).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&version.stdout), "1.2.0");
    let upgrade = "prerm upgrade 1.2.0\npostrm upgrade 1.2.0\npostinst configure 1.2.0~rc.1\n";
    assert!(ran().ends_with(upgrade), "{}", ran());

    // What the program that installs updates leaves behind.
    let updates = at("var/lib/paddock-try/updates");
    std::fs::create_dir_all(updates.join("run-1")).unwrap();
    for file in ["setup.log", "lock", "run-1/package.deb"] {
        std::fs::write(updates.join(file), "").unwrap();
    }
    dpkg(&log, &["--remove", "paddock-try"]);
    assert!(
        is_there(&updates.join("setup.log")),
        "it goes only with all data"
    );
    dpkg(&log, &["--purge", "paddock-try"]);
    assert!(!is_there(&at("var/lib/paddock-try")));
    assert!(
        ran().ends_with("prerm remove\npostrm remove\npostrm purge\n"),
        "{}",
        ran()
    );
    let after = system();
    let left: Vec<_> = after.difference(&before).collect();
    let gone: Vec<_> = before.difference(&after).collect();
    assert!(
        left.is_empty() && gone.is_empty(),
        "left behind: {left:?}, taken away: {gone:?}"
    );
    assert_eq!(
        std::fs::read_to_string(data.join("notes.db")).unwrap(),
        "the user's notes"
    );
}
