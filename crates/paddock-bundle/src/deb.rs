//! The package for Debian and Ubuntu. The system's `dpkg-deb` makes it and takes it apart again.

use crate::check::{Fault, Finding, Purpose, purpose_fits, tree};
use crate::elf::{self, Glibc, Needs};
use crate::linux::{self, LIBC, Linux, home, make_links, of, open_folders, take_links};
use crate::manifest::SETUP;
use crate::ran;
use crate::stage::{BundleError, Content, Item, Source, files, set_rights, unread, unwritten};
use paddock_proc::{Limits, Outcome, Output, command, run_bounded};
use paddock_updater::packaging::{Packaging, policy};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The folder in which `dpkg-deb` looks for what the system has to know.
const CONTROL: &str = "DEBIAN";
/// How every script begins.
const FIRST_LINE: &str = "#!/bin/sh\n";

/// Every file that the package puts on the system, but not the links in `/usr/bin`.
///
/// # Errors
/// A file that `bundle.toml` names is missing or can't be used.
pub fn items(source: &Source) -> Result<Vec<Item>, BundleError> {
    let manifest = &source.manifest;
    let linux = of(manifest)?;
    let mut items = linux::items(source, Packaging::Deb)?;
    // The program that installs an update, and the question for the password that it needs.
    let setup = format!("{}/{SETUP}", home(linux));
    items.push(Item {
        to: format!("usr/share/polkit-1/actions/{}.policy", manifest.id),
        content: Content::Bytes(policy(&manifest.id, &manifest.name, &format!("/{setup}")).into()),
    });
    items.push(Item {
        to: setup,
        content: Content::Program(SETUP.into()),
    });
    for file in &linux.system_files {
        items.push(Item {
            to: file.to.clone(),
            content: Content::Bytes(source.read(&file.from)?),
        });
    }
    Ok(items)
}

/// The package's file name, such as `Paddock Sample_1.2.0_amd64.deb`.
pub fn file_name(source: &Source) -> String {
    Packaging::Deb.file_name(&source.manifest.package_name(), &source.version)
}

/// Makes the package in the folder `output` from `folder`, which holds the [`items`]. The folder is used up: what the system has to know
/// lies in it afterwards.
///
/// # Errors
/// Something is missing or could not be written, or `dpkg-deb` refused.
pub fn pack(folder: &Path, source: &Source, output: &Path) -> Result<PathBuf, BundleError> {
    let linux = of(&source.manifest)?;
    linux::only_x86_64()?;
    let package = output.join(file_name(source));
    let control = control(
        source,
        linux,
        installed_size(folder)?,
        linux::glibc(&linux::needs(folder)?),
    );
    // Fails when it is there: this folder was packed before.
    let about = folder.join(CONTROL);
    std::fs::create_dir(&about).map_err(unwritten(&about))?;
    write(&about.join("control"), control.as_bytes(), false)?;
    for (name, text) in scripts(source, linux)? {
        write(&about.join(name), &text, true)?;
    }
    make_links(folder, &links(source, linux))?;
    open_folders(folder)?;
    let mut asked = command("dpkg-deb");
    // Without a user of the building machine in it, and packed the way that every supported Debian and Ubuntu reads.
    asked
        .args(["--root-owner-group", "-Zxz", "--build"])
        .arg(folder)
        .arg(&package);
    // It writes the parts of the package into a file for temporary things first.
    dpkg_deb(asked, &folder.join(".."), "make the package")?;
    Ok(package)
}

/// Compares the finished `package` with what `bundle.toml` says, on the system that it is made for. It is unpacked into `into`, a new folder.
///
/// # Errors
/// There is no such package, or something could not be looked at. Then nothing is known about it.
pub fn check(
    package: &Path,
    source: &Source,
    purpose: Purpose,
    into: &Path,
) -> Result<Vec<Finding>, BundleError> {
    let linux = of(&source.manifest)?;
    std::fs::create_dir(into).map_err(unwritten(into))?;
    let work = into;
    let (about, into) = (into.join("about"), &into.join("files"));
    for (way, folder) in [("--control", &about), ("--extract", into)] {
        let mut asked = command("dpkg-deb");
        asked.arg(way).arg(package).arg(folder);
        dpkg_deb(asked, work, "open the package")?;
    }
    // Unpacked they belong to whoever unpacks, so owner and rights can only be read in the package itself.
    let mut asked = command("dpkg-deb");
    asked.arg("--contents").arg(package).env("LC_ALL", "C");
    let listed = dpkg_deb(asked, work, "list the package")?;

    let mut found = Vec::from_iter(purpose_fits(&source.manifest, purpose));
    let name = package.file_name().unwrap_or_default().to_string_lossy();
    if name != file_name(source) {
        let what = format!("it has to be called {}", file_name(source));
        found.push(Finding::new(Fault::Changed, &name, what));
    }
    found.extend(rights_faults(&listed));
    // The links first: they are no files, and what follows takes only files.
    found.extend(take_links(into, &links(source, linux))?);
    let needs = linux::needs(into)?;
    let glibc = linux::glibc(&needs);
    found.extend(known_to_the_system(source, linux, &about, into, glibc)?);
    let items = items(source)?;
    found.extend(tree(into, &items)?);
    found.extend(linux::icon_faults(&items));
    found.extend(service_faults(&items));
    programs(&mut found, source, &items, into, &needs)?;
    Ok(found)
}

/// What `dpkg-deb --contents` lists that somebody else than root owns or may change, or that runs with other rights than its caller's.
fn rights_faults(listed: &str) -> Vec<Finding> {
    let mut found = Vec::new();
    for line in listed.lines() {
        // `-rwxr-xr-x root/root    302456 2026-12-31 09:12 ./usr/lib/App/app`
        let (about, place) = line
            .split_once(" ./")
            .unwrap_or((line, "a line of the package's list"));
        let mut words = about.split_whitespace();
        let (rights, owner) = (
            words.next().unwrap_or_default(),
            words.next().unwrap_or_default(),
        );
        let usual = ["drwxr-xr-x", "-rwxr-xr-x", "-rw-r--r--", "lrwxrwxrwx"].contains(&rights);
        if !usual || owner != "root/root" {
            let what = format!(
                "it is {rights} {owner}, and has to belong to root/root, with the rights 0755 or 0644"
            );
            found.push(Finding::new(Fault::Changed, place, what));
        }
    }
    found
}

/// Services that start a program which the package doesn't bring: one that moved, for example. The system says so only when it starts.
fn service_faults(items: &[Item]) -> Vec<Finding> {
    let programs: Vec<String> = items
        .iter()
        .filter(|item| matches!(item.content, Content::Program(_)))
        .map(|item| format!("/{}", item.to))
        .collect();
    let mut found = Vec::new();
    for service in items.iter().filter(|item| item.to.ends_with(".service")) {
        let Content::Bytes(text) = &service.content else {
            continue;
        };
        let text = String::from_utf8_lossy(text);
        let starts: Vec<&str> = text
            .lines()
            .filter_map(|line| line.strip_prefix("ExecStart="))
            .collect();
        if starts.is_empty() {
            found.push(Finding::new(
                Fault::Changed,
                &service.to,
                "it has no line ExecStart=",
            ));
        }
        for start in starts {
            // Before the path may stand signs with a meaning (systemd.service(5)), and the path may stand in quotes.
            let start = start.trim_start_matches(['@', '-', ':', '+', '!', '"']);
            let program = start.split([' ', '"']).next().unwrap_or(start);
            if !programs.iter().any(|ours| ours == program) {
                let what = format!(
                    "it starts {program}, which is no program of the package. They are {}",
                    programs.join(", ")
                );
                found.push(Finding::new(Fault::Changed, &service.to, what));
            }
        }
    }
    found
}

/// Compares the folder of what the system has to know. `into` holds the files of the package.
fn known_to_the_system(
    source: &Source,
    linux: &Linux,
    about: &Path,
    into: &Path,
    glibc: Option<Glibc>,
) -> Result<Vec<Finding>, BundleError> {
    let there = files(about)?;
    let read = |name: &str| {
        there
            .get(name)
            .map(|path| std::fs::read(path).map_err(unread(path)))
            .transpose()
    };
    let scripts = scripts(source, linux)?;
    let mut found = Vec::new();
    let mut known: BTreeSet<&str> = BTreeSet::from(["control"]);
    for (name, wanted) in &scripts {
        known.insert(name);
        match read(name)? {
            None => found.push(Finding::new(Fault::Missing, name, "the script is missing")),
            Some(text) if text != *wanted => found.push(Finding::new(
                Fault::Changed,
                name,
                "the script holds something else",
            )),
            Some(_) => found.extend(script_problem(&about.join(name), name)?),
        }
    }
    let strange = there.keys().filter(|name| !known.contains(name.as_str()));
    found.extend(strange.map(|name| {
        Finding::new(
            Fault::Extra,
            name,
            "the system would read a file that we didn't write",
        )
    }));
    let wanted = control(source, linux, installed_size(into)?, glibc);
    if read("control")?.as_deref() != Some(wanted.as_bytes()) {
        let what = format!("it has to be\n{wanted}");
        found.push(Finding::new(Fault::Changed, "control", what));
    }
    Ok(found)
}

/// What is wrong with the programs and libraries: one needs a library that nobody brings, or a program doesn't start.
fn programs(
    found: &mut Vec<Finding>,
    source: &Source,
    items: &[Item],
    into: &Path,
    needs: &BTreeMap<String, Needs>,
) -> Result<(), BundleError> {
    let depends: BTreeSet<&str> = of(&source.manifest)?
        .depends
        .iter()
        .flat_map(|entry| entry.split(" | "))
        .filter_map(|one| one.split(' ').next())
        .chain(linux::glibc(needs).map(|_| LIBC))
        .collect();
    linux::programs(found, source, items, into, needs, |from_system| {
        let owners = elf::owners(from_system.iter().map(String::as_str))?;
        let wrong = |library: &String| match owners.get(library) {
            None => Some(format!(
                "it needs {library}, which is neither in the package nor on this system"
            )),
            Some(owner) if depends.contains(owner.as_str()) => None,
            Some(owner) => Some(format!(
                "it needs {library}, so `depends` in bundle.toml has to name {owner}"
            )),
        };
        Ok(from_system
            .iter()
            .filter_map(|library| Some((library.clone(), wrong(library)?)))
            .collect())
    })
}

/// What the system shows and compares (Debian Policy, 5.3).
fn control(source: &Source, linux: &Linux, size: u64, glibc: Option<Glibc>) -> String {
    let Source {
        manifest, version, ..
    } = source;
    let mut text = format!(
        "Package: {}\nVersion: {}\nArchitecture: amd64\nMaintainer: {}\nInstalled-Size: {size}\nSection: {}\nPriority: optional\n",
        linux.package,
        Packaging::Deb.version(version),
        manifest.publisher,
        linux.section,
    );
    let libc = glibc.map(|version| format!("{LIBC} (>= {version})"));
    let depends = libc
        .into_iter()
        .chain(linux.depends.iter().cloned())
        .collect();
    for (field, list) in [
        ("Depends", &depends),
        ("Recommends", &linux.recommends),
        ("Conflicts", &linux.conflicts),
    ] {
        if !list.is_empty() {
            text += &format!("{field}: {}\n", list.join(", "));
        }
    }
    text + &format!("Description: {}\n", manifest.summary)
}

/// The size of the files in KiB, each rounded up, as Debian's own tools count it.
fn installed_size(folder: &Path) -> Result<u64, BundleError> {
    files(folder)?.values().try_fold(0, |sum, path| {
        let bytes = std::fs::metadata(path).map_err(unread(path))?.len();
        Ok(sum + bytes.div_ceil(1024))
    })
}

/// The app's scripts, each looked at, and what the bundler adds to them.
fn scripts(source: &Source, linux: &Linux) -> Result<Vec<(&'static str, Vec<u8>)>, BundleError> {
    let mut scripts = Vec::new();
    for (name, file) in linux.scripts() {
        let text = source.read(file)?;
        // The system starts the file itself: without this line, or with a \r in it, the installation stops half way.
        if !text.starts_with(FIRST_LINE.as_bytes()) || text.contains(&b'\r') {
            let why = format!(
                "{file} has to begin with the line #!/bin/sh, and its lines have to end without \\r."
            );
            return Err(BundleError::Refused(why));
        }
        scripts.push((name, text));
    }
    let at = scripts
        .iter()
        .position(|(name, _)| *name == "postrm")
        .unwrap_or_else(|| {
            scripts.push(("postrm", FIRST_LINE.into()));
            scripts.len() - 1
        });
    // In front of the app's own lines, which may end the script.
    let own = scripts[at].1.split_off(FIRST_LINE.len());
    scripts[at].1.extend(without_updates(linux).into_bytes());
    scripts[at].1.extend(own);
    Ok(scripts)
}

/// Removes the working folder of [`SETUP`] when the user removes the package with all its data (`purge`), and the folder above it when
/// nothing else lies in it.
fn without_updates(linux: &Linux) -> String {
    let data = format!("/var/lib/{}", linux.package);
    format!(
        "if [ \"$1\" = purge ] && [ -d {data} ]; then\n    rm -rf {data}/updates || exit 1\n    rmdir --ignore-fail-on-non-empty {data} || exit 1\nfi\n"
    )
}

/// What the shell says about a script. It reads it and runs nothing.
fn script_problem(path: &Path, name: &str) -> Result<Option<Finding>, BundleError> {
    let mut asked = command("/bin/sh");
    asked.arg("-n").arg(path);
    run_bounded(asked, Limits::hang_guarded())
        .map_err(|e| e.to_string())
        .and_then(|out| judged(&out))
        .map(|said| said.map(|what| Finding::new(Fault::Changed, name, what)))
        .map_err(|why| BundleError::Refused(format!("The shell can't look at {name}: {why}")))
}

/// What the shell found, if anything. One that didn't end by itself has judged nothing: without a code it was killed.
fn judged(out: &Output) -> Result<Option<String>, String> {
    match out.outcome {
        Outcome::Exited(status) if status.success() => Ok(None),
        Outcome::Exited(status) if status.code().is_some() => Ok(Some(out.stderr().last_words())),
        _ => Err(ran::end(out)),
    }
}

/// The links that find a program by its name alone: where each lies and where it leads.
fn links(source: &Source, linux: &Linux) -> Vec<(String, String)> {
    let commands = std::iter::once(&source.manifest.program).chain(&linux.commands);
    let link = |program| {
        (
            format!("usr/bin/{program}"),
            format!("../lib/{}/{program}", linux.folder()),
        )
    };
    commands.map(link).collect()
}

fn write(path: &Path, bytes: &[u8], program: bool) -> Result<(), BundleError> {
    std::fs::write(path, bytes)
        .and_then(|()| set_rights(path, program))
        .map_err(unwritten(path))
}

fn dpkg_deb(asked: std::process::Command, work: &Path, what: &str) -> Result<String, BundleError> {
    ran::started(asked, work)
        .and_then(ran::whole)
        .map_err(|why| BundleError::Refused(format!("dpkg-deb could not {what}: {why}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_control_file_says_what_bundle_toml_says() {
        let source = crate::linux::tests::source("");
        let linux = source.manifest.linux.as_ref().unwrap();
        let wanted = "Package: paddock-sample\nVersion: 1.2.0\nArchitecture: amd64\nMaintainer: example.net\nInstalled-Size: 7\nSection: devel\n\
             Priority: optional\nDepends: libc6 (>= 2.35), libgcc-s1\nRecommends: libvulkan1\nConflicts: old-sample\nDescription: Shows & tells\n";
        assert_eq!(control(&source, linux, 7, Some(linux.glibc)), wanted);
    }

    #[test]
    fn a_shell_that_did_not_end_by_itself_has_found_no_fault() {
        let after = |outcome| judged(&Output::fake(outcome, "", "line 2: syntax error"));
        assert_eq!(after(Outcome::fake_exit(0)), Ok(None));
        let found = after(Outcome::fake_exit(2));
        assert_eq!(found, Ok(Some("line 2: syntax error".into())));
        assert!(after(Outcome::TimedOut).is_err());
        #[cfg(unix)]
        {
            let killed = std::os::unix::process::ExitStatusExt::from_raw(9);
            assert!(after(Outcome::Exited(killed)).is_err());
        }
    }

    #[test]
    fn a_file_that_others_own_or_may_change_is_named() {
        // Printed by dpkg-deb 1.22.6.
        let listed = "drwxr-xr-x root/root         0 2026-12-31 01:02 ./\n\
                      drwxr-xr-x root/root         0 2026-12-31 01:02 ./usr/\n\
                      -rwsrwxrwx ubuntu/ubuntu 302456 2026-12-31 01:02 ./usr/lib/App/app\n\
                      -rw-r--r-- root/root        42 2026-12-31 01:02 ./usr/lib/App/a note.md\n\
                      -rw-r--r-- 501/20           42 2026-12-31 01:02 ./usr/lib/App/b.md\n\
                      lrwxrwxrwx root/root         0 2026-12-31 01:02 ./usr/bin/app -> ../lib/App/app\n";
        let found: Vec<_> = rights_faults(listed).into_iter().map(|f| f.place).collect();
        assert_eq!(found, ["usr/lib/App/app", "usr/lib/App/b.md"]);
        assert_eq!(
            rights_faults("something else").len(),
            1,
            "a line that we can't read is no good answer"
        );
    }

    #[test]
    fn a_service_starts_a_program_of_the_package() {
        let faults = |text: &str| {
            let item = |to: &str, content| Item {
                to: to.into(),
                content,
            };
            let program = item("usr/lib/App/helper", Content::Program("helper".into()));
            let service = item(
                "usr/lib/systemd/system/a.service",
                Content::Bytes(text.into()),
            );
            service_faults(&[program, service])
                .into_iter()
                .map(|f| f.what)
                .collect::<Vec<_>>()
        };
        for good in [
            "ExecStart=/usr/lib/App/helper serve\n",
            "[Service]\nExecStart=-+\"/usr/lib/App/helper\" \"serve\"\n",
        ] {
            assert_eq!(faults(good), [""; 0], "{good}");
        }
        for (wrong, said) in [
            (
                "ExecStart=/usr/bin/helper serve\n",
                "it starts /usr/bin/helper, ",
            ),
            (
                "ExecStart=/usr/lib/App/helper-old\n",
                "it starts /usr/lib/App/helper-old, ",
            ),
            ("ExecStart=\n", "it starts , "),
            ("[Service]\n", "it has no line ExecStart="),
        ] {
            assert!(
                faults(wrong)[0].starts_with(said),
                "{wrong}: {:?}",
                faults(wrong)
            );
        }
    }

    #[test]
    fn the_working_folder_of_the_updates_goes_with_all_data() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("after"), "#!/bin/sh\nexit 0\n").unwrap();
        let postrm = |more: &str| {
            let mut source = crate::linux::tests::source(more);
            source.folder = folder.path().into();
            let mut made = scripts(&source, source.manifest.linux.as_ref().unwrap()).unwrap();
            made.pop()
                .map(|(name, text)| (name, String::from_utf8(text).unwrap()))
        };
        let ours = "if [ \"$1\" = purge ] && [ -d /var/lib/paddock-sample ]; then\n    rm -rf /var/lib/paddock-sample/updates || exit 1\n    \
                    rmdir --ignore-fail-on-non-empty /var/lib/paddock-sample || exit 1\nfi\n";
        assert_eq!(postrm(""), Some(("postrm", format!("#!/bin/sh\n{ours}"))));
        let both = format!("#!/bin/sh\n{ours}exit 0\n");
        assert_eq!(postrm("postrm = \"after\"\n"), Some(("postrm", both)));
    }
}
