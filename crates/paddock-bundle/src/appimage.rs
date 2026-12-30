//! The AppImage: one file that starts the app on a Linux system without installing it.
//!
//! It consists of a small program, the runtime, and the packed files of the app. The AppImage project's own tool puts both together. The
//! tool, the runtime and the runtime's sources are pinned here by their hashes; nothing is taken from the net.

use crate::check::{Fault, Finding, Purpose, failed_self_test, purpose_fits, tree};
use crate::elf;
use crate::linux::{self, Linux, desktop_file, home, make_links, of, open_folders, take_links};
use crate::stage::{BundleError, Content, Item, Source, files, set_rights, unread, unwritten};
use paddock_proc::{Limits, Outcome, command, run_bounded, self_test};
use paddock_updater::packaging::Packaging;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// appimagetool 1.9.1.
const TOOL: Pinned = Pinned {
    name: "appimagetool-x86_64.AppImage",
    sha256: "ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0",
};
/// type2-runtime 20251108.
const RUNTIME: Pinned = Pinned {
    name: "runtime-x86_64",
    sha256: "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d",
};
/// The runtime's sources and those of libfuse, which is built into it. libfuse is under the LGPL-2.1: whoever gives the AppImage to others
/// gives these files with it.
const SOURCES: [Pinned; 2] = [
    Pinned {
        name: "type2-runtime-20251108-source.tar.gz",
        sha256: "4c4f6df4647c9f01f871d7edd3716d8aeeffda9d22ffbebe3fccd95a6ab52c95",
    },
    Pinned {
        name: "fuse-3.15.0-source.tar.xz",
        sha256: "70589cfd5e1cff7ccd6ac91c86c01be340b227285c5e200baa284e401eea2ca0",
    },
];
/// The licences of everything in the runtime. Every AppImage holds this text, whatever the app's own notices say.
const LICENCES: &str = include_str!("../licences/appimage-runtime.txt");
/// Its name beside the app's programs.
const LICENCES_NAME: &str = "appimage-runtime.txt";
/// The file that the runtime starts.
const START: &str = "AppRun";
/// With it the runtime unpacks the files into a folder instead of mounting them, for which a machine without FUSE has no way.
const UNPACKED: &str = "APPIMAGE_EXTRACT_AND_RUN";

/// Libraries that every desktop Linux has and that belong to it: its C library, its graphics driver, its window system. Bringing our own
/// would break the app on a system with newer ones. They are the ones of the AppImage project's `excludelist` that our apps can need.
const OF_THE_SYSTEM: [&str; 25] = [
    "ld-linux-x86-64.so.2",
    "libEGL.so.1",
    "libGL.so.1",
    "libGLX.so.0",
    "libGLdispatch.so.0",
    "libOpenGL.so.0",
    "libX11-xcb.so.1",
    "libX11.so.6",
    "libasound.so.2",
    "libc.so.6",
    "libdl.so.2",
    "libdrm.so.2",
    "libexpat.so.1",
    "libfontconfig.so.1",
    "libfreetype.so.6",
    "libgbm.so.1",
    "libgcc_s.so.1",
    "libm.so.6",
    "libpthread.so.0",
    "libresolv.so.2",
    "librt.so.1",
    "libstdc++.so.6",
    "libwayland-client.so.0",
    "libxcb.so.1",
    "libz.so.1",
];

/// A file of others that we use as it is.
struct Pinned {
    name: &'static str,
    sha256: &'static str,
}

impl Pinned {
    /// Where it lies in `folder`, when it is this very file.
    fn find(&self, folder: &Path) -> Result<PathBuf, BundleError> {
        let path = folder.join(self.name);
        let bytes = std::fs::read(&path).map_err(unread(&path))?;
        if !self.is(&bytes) {
            let (path, wanted) = (path.display(), self.sha256);
            let why = format!(
                "{path} is not the file that we use. Fetch the one with the SHA-256 {wanted} from the package store."
            );
            return Err(BundleError::Refused(why));
        }
        Ok(path)
    }

    fn is(&self, bytes: &[u8]) -> bool {
        let sum = Sha256::digest(bytes);
        sum.iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
            == self.sha256
    }
}

/// The four files of the AppImage project, each looked at.
pub struct Tools {
    tool: PathBuf,
    runtime: PathBuf,
    sources: Vec<PathBuf>,
}

impl Tools {
    /// Takes them from `folder`.
    ///
    /// # Errors
    /// One is missing or is another file.
    pub fn open(folder: &Path) -> Result<Tools, BundleError> {
        let tool = TOOL.find(folder)?;
        // A file from the store can't be started yet.
        set_rights(&tool, true).map_err(unwritten(&tool))?;
        Ok(Tools {
            tool,
            runtime: RUNTIME.find(folder)?,
            sources: SOURCES
                .iter()
                .map(|source| source.find(folder))
                .collect::<Result<_, _>>()?,
        })
    }
}

/// Every file in the AppImage, but not the links at its top.
///
/// # Errors
/// A file that `bundle.toml` names is missing or can't be used, or this system doesn't have one of the libraries.
pub fn items(source: &Source) -> Result<Vec<Item>, BundleError> {
    let linux = of(&source.manifest)?;
    let mut items = without_libraries(source, linux)?;
    for library in &linux.appimage_libraries {
        let Some(bytes) = elf::on_this_system(library)? else {
            let why = format!(
                "This system has no {library}, which appimage_libraries in bundle.toml names. Install its package."
            );
            return Err(BundleError::Refused(why));
        };
        items.push(Item {
            to: library_place(linux, library),
            content: Content::Bytes(bytes),
        });
    }
    Ok(items)
}

fn without_libraries(source: &Source, linux: &Linux) -> Result<Vec<Item>, BundleError> {
    let mut items = linux::items(source, Packaging::AppImage)?;
    items.push(Item {
        to: format!("{}/{LICENCES_NAME}", home(linux)),
        content: Content::Bytes(LICENCES.into()),
    });
    Ok(items)
}

/// Where a library lies that the AppImage brings along. The programs find it with the run path `$ORIGIN/lib`.
fn library_place(linux: &Linux, library: &str) -> String {
    format!("{}/lib/{library}", home(linux))
}

/// The file's name, such as `Paddock Sample_1.2.0_amd64.AppImage`.
pub fn file_name(source: &Source) -> String {
    Packaging::AppImage.file_name(&source.manifest.name, &source.version)
}

/// What the runtime and the tool look for at the top: the program to start, the entry and the icon. Each is a link: where it lies and where
/// it leads.
fn links(source: &Source, linux: &Linux, items: &[Item]) -> Vec<(String, String)> {
    let manifest = &source.manifest;
    let entry = desktop_file(manifest);
    let width = |item: &&Item| {
        let folder = item.to.strip_prefix("usr/share/icons/hicolor/")?;
        folder.split('x').next()?.parse::<u32>().ok()
    };
    let icon = items
        .iter()
        .filter(|item| width(item).is_some())
        .max_by_key(width);
    let icon = icon.map(|icon| icon.to.clone()).unwrap_or_default();
    vec![
        (
            START.into(),
            format!("{}/{}", home(linux), manifest.program),
        ),
        (format!("{}.desktop", manifest.id), entry),
        (format!("{}.png", manifest.id), icon.clone()),
        (".DirIcon".into(), icon),
    ]
}

/// Makes the AppImage in the folder `output` from `folder`, which holds the [`items`], and puts the sources beside it that have to go with
/// it. The folder is used up: it holds the links afterwards.
///
/// # Errors
/// Something is missing or could not be written, the AppImage is there already, or the tool refused.
pub fn pack(
    folder: &Path,
    source: &Source,
    tools: &Tools,
    output: &Path,
) -> Result<PathBuf, BundleError> {
    linux::only_x86_64()?;
    let linux = of(&source.manifest)?;
    let image = output.join(file_name(source));
    // `mksquashfs` adds to a file that is there.
    match image.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(unread(&image)(e)),
        Ok(_) => {
            let why = format!(
                "{} is there already. Pack into an empty folder.",
                image.display()
            );
            return Err(BundleError::Refused(why));
        }
    }
    make_links(
        folder,
        &links(source, linux, &without_libraries(source, linux)?),
    )?;
    open_folders(folder)?;
    for from in &tools.sources {
        let to = output.join(from.file_name().unwrap_or_default());
        std::fs::copy(from, &to).map_err(unwritten(&to))?;
    }
    let mut asked = command(&tools.tool);
    // Without the runtime's own file it would fetch one from the net. A `VERSION` of the building machine would go into the entry.
    asked
        .args(["--no-appstream", "--runtime-file"])
        .args([&tools.runtime, folder, &image])
        .env("ARCH", "x86_64")
        .env(UNPACKED, "1")
        .env_remove("VERSION");
    run(asked, "appimagetool could not make the AppImage")?;
    Ok(image)
}

/// Compares the finished `image` with what `bundle.toml` says and starts it, on the system that it is made for. It is unpacked into `into`,
/// a new folder.
///
/// It is started from an unpacked folder. That it also starts from a mounted one, as on the user's computer, is not looked at here: a
/// container has no FUSE.
///
/// # Errors
/// There is no such file, or something could not be looked at. Then nothing is known about it.
pub fn check(
    image: &Path,
    source: &Source,
    purpose: Purpose,
    into: &Path,
) -> Result<Vec<Finding>, BundleError> {
    let linux = of(&source.manifest)?;
    let mut found = Vec::from_iter(purpose_fits(&source.manifest, purpose));
    let name = image.file_name().unwrap_or_default().to_string_lossy();
    if name != file_name(source) {
        let what = format!("it has to be called {}", file_name(source));
        found.push(Finding::new(Fault::Changed, &name, what));
    }
    for wanted in &SOURCES {
        let path = image.with_file_name(wanted.name);
        match std::fs::read(&path) {
            Ok(bytes) if wanted.is(&bytes) => {}
            Ok(_) => found.push(Finding::new(
                Fault::Changed,
                wanted.name,
                "it is another file",
            )),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let what = "the licence of libfuse asks for it beside the AppImage";
                found.push(Finding::new(Fault::Missing, wanted.name, what));
            }
            Err(e) => return Err(unread(&path)(e)),
        }
    }

    std::fs::create_dir(into).map_err(unwritten(into))?;
    let image = &std::path::absolute(image).map_err(unread(image))?;
    let mut asked = command(image);
    asked.arg("--appimage-extract").current_dir(into);
    run(asked, "the AppImage could not be unpacked")?;
    // The name is the runtime's.
    let folder = &into.join("squashfs-root");

    let links = links(source, linux, &without_libraries(source, linux)?);
    found.extend(take_links(folder, &links)?);
    found.extend(self::folder(folder, source)?);
    // Only now is it known that the program knows a self-test and opens no window.
    if found.is_empty() {
        let mut asked = command(image);
        asked.arg(self_test::FLAG).env(UNPACKED, "1");
        let out = run_bounded(asked, Limits::hang_guarded())
            .map_err(|e| BundleError::Refused(format!("The AppImage could not be started: {e}")))?;
        found.extend(failed_self_test(&out).map(|what| Finding::new(Fault::Start, &name, what)));
    }
    Ok(found)
}

/// Compares the app's files in `folder`, which are not packed yet or unpacked again, with what `bundle.toml` says, and starts its programs.
///
/// # Errors
/// Something could not be looked at.
pub fn folder(folder: &Path, source: &Source) -> Result<Vec<Finding>, BundleError> {
    let linux = of(&source.manifest)?;
    let items = without_libraries(source, linux)?;
    let mut found = Vec::new();
    // A library is a file of the system that packed it, and the one here may be newer.
    let mut there = files(folder)?;
    let mut libraries = Vec::new();
    for library in &linux.appimage_libraries {
        let place = library_place(linux, library);
        match there.remove(&place) {
            Some(path) if elf::is_one(&path)? => {}
            Some(_) => found.push(Finding::new(Fault::Changed, &place, "it is no library")),
            None => found.push(Finding::new(
                Fault::Missing,
                &place,
                "the library is missing",
            )),
        }
        libraries.push(place);
    }
    let whole = tree(folder, &items)?;
    found.extend(
        whole
            .into_iter()
            .filter(|f| f.fault != Fault::Extra || !libraries.contains(&f.place)),
    );
    found.extend(linux::icon_faults(&items));
    linux::programs(&mut found, source, folder, |from_system| {
        let missing = from_system
            .iter()
            .filter(|library| !OF_THE_SYSTEM.contains(&library.as_str()));
        let why = |library: &String| {
            let what = format!(
                "it needs {library}, which not every system has. Name it in `appimage_libraries` in bundle.toml, and call paddock_bundle::linux::build in the program's build.rs"
            );
            (library.clone(), what)
        };
        Ok(missing.map(why).collect::<BTreeMap<_, _>>())
    })?;
    Ok(found)
}

fn run(asked: std::process::Command, what: &str) -> Result<(), BundleError> {
    let refused = |why: String| BundleError::Refused(format!("{what}: {why}"));
    let out = run_bounded(asked, Limits::hang_guarded()).map_err(|e| refused(e.to_string()))?;
    match out.outcome {
        Outcome::Exited(status) if status.success() => Ok(()),
        _ => Err(refused(
            [out.stdout().last_words(), out.stderr().last_words()].concat(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_very_files_that_we_use_are_taken() {
        let folder = tempfile::tempdir().unwrap();
        let refused = || Tools::open(folder.path()).err().unwrap().to_string();
        assert!(
            refused().contains(TOOL.name),
            "one that is missing is named"
        );
        std::fs::write(folder.path().join(TOOL.name), "another tool").unwrap();
        assert!(refused().contains(TOOL.sha256), "{}", refused());
        let empty = Pinned {
            name: "empty",
            sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        };
        assert!(empty.is(b"") && !empty.is(b"x"));
    }

    #[test]
    fn every_appimage_holds_the_licences_of_what_is_in_the_runtime() {
        let parts = [
            "type2-runtime",
            "musl",
            "squashfuse",
            "libzstd",
            "zlib",
            "mimalloc",
            "libfuse",
        ];
        let missing: Vec<_> = parts
            .iter()
            .filter(|part| !LICENCES.contains(&format!("- {part} ")))
            .collect();
        assert!(missing.is_empty(), "{missing:?}");
        assert!(LICENCES.contains("GNU LESSER GENERAL PUBLIC LICENSE\n"));
        for source in &SOURCES {
            assert!(LICENCES.contains(source.name), "{}", source.name);
        }
    }

    #[test]
    fn the_top_leads_to_the_program_the_entry_and_the_biggest_icon() {
        let source = linux::tests::source("");
        let icon = |width: u32| Item {
            to: format!("usr/share/icons/hicolor/{width}x{width}/apps/a.png"),
            content: Content::Bytes(Vec::new()),
        };
        let items = [icon(32), icon(256), icon(128)];
        let made = links(&source, of(&source.manifest).unwrap(), &items);
        let made: Vec<_> = made
            .iter()
            .map(|(place, to)| (place.as_str(), to.as_str()))
            .collect();
        let biggest = "usr/share/icons/hicolor/256x256/apps/a.png";
        let wanted = [
            ("AppRun", "usr/lib/paddock-sample/paddock-sample"),
            (
                "net.example.sample.desktop",
                "usr/share/applications/net.example.sample.desktop",
            ),
            ("net.example.sample.png", biggest),
            (".DirIcon", biggest),
        ];
        assert_eq!(made, wanted);
    }
}
