//! What a finished app for macOS travels in: a `.app.tar.gz`, from which an installed copy updates itself, and a disk image for a first
//! install, with the app and a link to Applications in it. Both hold the app as it was checked, and each is opened again and compared.

use crate::check::{Fault, Finding};
use crate::hashes::Hashes;
use crate::ran;
use crate::stage::{BundleError, Source, unread, unwritten};
use paddock_proc::command;
use paddock_updater::packaging::Packaging;
use paddock_updater::release::image_name;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Where the person drops the app.
const APPLICATIONS: &str = "Applications";

/// The two packages that [`make`] puts beside `app`: the image for a first install, and the one for an update.
pub fn beside(app: &Path, source: &Source) -> [PathBuf; 2] {
    let (name, version) = (source.package_name(), &source.version);
    [
        image_name(&name, version),
        Packaging::App.file_name(&name, version),
    ]
    .map(|file| app.with_file_name(file))
}

/// Packs the finished `app` in both ways, beside it in `work`, and compares what each holds with it.
///
/// # Errors
/// One of macOS's own tools refused, or something could not be read.
pub fn make(app: &Path, source: &Source, work: &Path) -> Result<Vec<Finding>, BundleError> {
    if std::env::consts::ARCH != "aarch64" {
        let why = "An app for macOS is made on a Mac with an Apple processor: its packages say so in their names.";
        return Err(BundleError::Refused(why.into()));
    }
    let [image, update] = &beside(app, source);
    pack(app, update)?;
    draw(app, &source.package_name(), image, work)?;
    let mut found = same(app, update, &unpacked(update, &work.join("unpacked"))?)?;
    found.extend(mounted(image, &work.join("mounted"), |volume| {
        let mut found = same(app, image, volume)?;
        let link = volume.join(APPLICATIONS);
        if std::fs::read_link(&link).map_err(unread(&link))? != Path::new("/Applications") {
            let what = "it leads somewhere else than to /Applications";
            found.push(Finding::new(Fault::Changed, APPLICATIONS, what));
        }
        Ok(found)
    })?);
    Ok(found)
}

/// Packs `app` for an update: the app's folder and nothing beside it, without a user of this computer and without what macOS notes about files.
fn pack(app: &Path, to: &Path) -> Result<(), BundleError> {
    let mut asked = command("/usr/bin/tar");
    asked
        .args(["--no-mac-metadata", "--no-xattrs", "--no-acls"])
        .args(["--uid", "0", "--gid", "0", "--uname", "", "--gname", ""])
        .args(["-czf".as_ref(), to.as_os_str(), "-C".as_ref()])
        .arg(app.parent().unwrap_or(app))
        .arg(app.file_name().unwrap_or_default());
    run(asked, to, "pack the app for an update")
}

/// Opens it again, and gives the folder.
fn unpacked(packed: &Path, into: &Path) -> Result<PathBuf, BundleError> {
    std::fs::create_dir(into).map_err(unwritten(into))?;
    let mut asked = command("/usr/bin/tar");
    asked.arg("-xzf").arg(packed).arg("-C").arg(into);
    run(asked, packed, "open the package for an update")?;
    Ok(into.to_path_buf())
}

/// Makes the image. Not with `makehybrid`, although that would need no disk: it adds Finder information to each file, and `codesign` refuses
/// an app that has it.
fn draw(app: &Path, name: &str, to: &Path, work: &Path) -> Result<(), BundleError> {
    let content = work.join("image");
    std::fs::create_dir(&content).map_err(unwritten(&content))?;
    // A clone, where the disk can do it.
    let mut copy = command("/bin/cp");
    copy.arg("-Rc").arg(app).arg(&content);
    run(copy, app, "copy the app for the image")?;
    link("/Applications", &content.join(APPLICATIONS))?;
    let mut asked = hdiutil("create");
    asked.args(["-fs", "HFS+", "-format", "UDZO", "-volname", name]);
    asked.arg("-srcfolder").arg(&content).arg(to);
    run(asked, to, "make the image")
}

/// Opens the image at the folder `at`, where no window shows it, asks `look`, and closes it again whatever the answer was.
fn mounted<T>(
    image: &Path,
    at: &Path,
    look: impl FnOnce(&Path) -> Result<T, BundleError>,
) -> Result<T, BundleError> {
    std::fs::create_dir(at).map_err(unwritten(at))?;
    let mut asked = hdiutil("attach");
    asked.args(["-readonly", "-nobrowse", "-noautoopen", "-mountpoint"]);
    asked.arg(at).arg(image);
    run(asked, image, "open the image")?;
    let answer = look(at);
    let mut asked = hdiutil("detach");
    // Nothing can be lost on a disk that is only read, and a program that looks at each new disk may still be at it.
    asked.arg("-force").arg(at);
    let closed = run(asked, at, "close the image");
    let answer = answer?;
    closed.map(|()| answer)
}

/// What is wrong with the one app in `folder`, compared with the finished `app`. `package` is where it came from.
fn same(app: &Path, package: &Path, folder: &Path) -> Result<Vec<Finding>, BundleError> {
    let place = package.file_name().unwrap_or_default().to_string_lossy();
    let mut names = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(unread(folder))? {
        names.push(entry.map_err(unread(folder))?.file_name());
    }
    names.retain(|name| name != APPLICATIONS);
    if names != [app.file_name().unwrap_or_default()] {
        let what = format!("it holds {names:?} instead of the app alone");
        return Ok(vec![Finding::new(Fault::Changed, &place, what)]);
    }
    let there = folder.join(&names[0]);
    let (wanted, now) = (Hashes::of(app)?, Hashes::of(&there)?);
    let changed = wanted.changed(&now);
    let mut found: Vec<_> = changed
        .into_iter()
        .map(|file| {
            Finding::new(
                Fault::Changed,
                &place,
                format!("{file} is another one in it"),
            )
        })
        .collect();
    // The rights too: a program that may not be started looks the same by its hash.
    if let Err(why) = paddock_codesign::verify(&there) {
        found.push(Finding::new(Fault::Seal, &place, why));
    }
    for (file, path) in crate::stage::files(&there)? {
        let before = app.join(&file);
        let rights = |path: &Path| path.metadata().map(|about| about.permissions());
        if rights(&path).map_err(unread(&path))? != rights(&before).map_err(unread(&before))? {
            let what = format!("{file} has other rights in it");
            found.push(Finding::new(Fault::Changed, &place, what));
        }
    }
    Ok(found)
}

fn hdiutil(verb: &str) -> Command {
    let mut asked = command("/usr/bin/hdiutil");
    asked.args([verb, "-quiet"]);
    asked
}

#[cfg(unix)]
fn link(to: &str, at: &Path) -> Result<(), BundleError> {
    std::os::unix::fs::symlink(to, at).map_err(unwritten(at))
}

#[cfg(not(unix))]
fn link(_: &str, _: &Path) -> Result<(), BundleError> {
    Err(BundleError::Refused(
        "An app for macOS is made on a Mac.".into(),
    ))
}

fn run(asked: Command, about: &Path, what: &str) -> Result<(), BundleError> {
    let ran = ran::started(asked, about.parent().unwrap_or(about)).and_then(ran::done);
    ran.map(|_| ()).map_err(|why| {
        BundleError::Refused(format!(
            "{}: macOS could not {what}: {why}",
            about.display()
        ))
    })
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use paddock_codesign::Signer;

    /// An app with one program, sealed without an identity.
    fn app(at: &Path) -> PathBuf {
        let app = at.join("Try App.app");
        let programs = app.join("Contents/MacOS");
        std::fs::create_dir_all(&programs).unwrap();
        std::fs::copy("/usr/bin/true", programs.join("try")).unwrap();
        let info = r#"<plist version="1.0"><dict><key>CFBundleExecutable</key><string>try</string><key>CFBundleIdentifier</key><string>net.example.try</string></dict></plist>"#;
        std::fs::write(app.join("Contents/Info.plist"), info).unwrap();
        paddock_codesign::seal(&app, "net.example.try", &[], &Signer::Nobody).unwrap();
        app
    }

    #[test]
    fn a_package_with_another_app_or_something_beside_it_is_a_fault() {
        let dir = tempfile::tempdir().unwrap();
        let good = app(dir.path());
        let there = dir.path().join("there");
        std::fs::create_dir(&there).unwrap();
        let copy = app(&there);
        let package = Path::new("Try App.app.tar.gz");
        let said = |found: Vec<Finding>| found.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(said(same(&good, package, &there).unwrap()), [""; 0]);

        let program = copy.join("Contents/MacOS/try");
        let mut rights = program.metadata().unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut rights, 0o644);
        std::fs::set_permissions(&program, rights).unwrap();
        let found = said(same(&good, package, &there).unwrap());
        assert!(
            found.iter().any(|f| f.contains("other rights")),
            "{found:?}"
        );

        std::fs::write(copy.join("Contents/Info.plist"), "<plist/>").unwrap();
        let found = said(same(&good, package, &there).unwrap());
        assert!(
            found
                .iter()
                .any(|f| f.contains("Contents/Info.plist is another one")),
            "{found:?}"
        );

        std::fs::write(there.join("more"), "").unwrap();
        let found = said(same(&good, package, &there).unwrap());
        assert!(
            found.len() == 1 && found[0].contains("instead of the app alone"),
            "{found:?}"
        );
    }
}
