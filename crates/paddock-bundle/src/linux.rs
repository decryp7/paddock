//! What the packages for Linux have in common: `[linux]` in `bundle.toml`, the app's folder, its icons, its entry in the list of apps and
//! the kinds of file that it opens.
//!
//! ```text
//! [linux]
//! package = "paddock-sample"                    # the package's name for the system
//! section = "devel"
//! folder = "Sample"                             # below /usr/lib; without it `package`
//! icons = ["icons/32x32.png", "icons/256x256.png"]
//! commands = ["paddock-sample-cli"]             # side programs that a person starts by name; the main program always is one
//! mime_types = ["text/plain"]                   # known kinds of file, beside the app's own in `file_types`
//! glibc = "2.35"                                # the C library of the oldest systems that the app runs on
//! depends = ["libxcb1"]                         # beside the C library, which the bundler names itself
//! recommends = ["libvulkan1"]
//! conflicts = ["paddock-old-sample"]
//! postinst = "linux/postinst"                   # scripts of the app, each may be left out
//! prerm = "linux/prerm"
//! postrm = "linux/postrm"
//!
//! [[linux.system_files]]                        # services and rules, only in the .deb
//! from = "linux/sample.service"
//! to = "usr/lib/systemd/system/sample.service"
//! ```

use crate::check::{Fault, Finding, start_all};
use crate::elf::{self, Glibc, Needs};
use crate::icon::{Picture, problems};
use crate::manifest::{Category, File, Manifest, inside, wrong};
use crate::stage::{BundleError, Content, Item, Source, files, set_rights, unread, unwritten};
use paddock_updater::packaging::{NOTE, Packaging};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The folders that a system file may go to. None of them holds settings of the user, so a package may replace and remove what it put there.
const SYSTEM_FOLDERS: [&str; 4] = [
    "usr/lib/systemd/system/",
    "usr/lib/systemd/user/",
    "usr/share/polkit-1/actions/",
    "usr/share/polkit-1/rules.d/",
];
/// The Debian package of the C library.
pub(crate) const LIBC: &str = "libc6";
/// The most packages in one list.
const MOST: usize = 64;

/// `[linux]` in `bundle.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Linux {
    /// The package's name for the system, such as `paddock-sample`.
    pub package: String,
    /// The section of the system's list of packages.
    pub section: String,
    /// The app's folder below `/usr/lib`, when it isn't called as the package.
    folder: Option<String>,
    /// PNG files, one for each size.
    pub icons: Vec<String>,
    /// Side programs that a person starts by their name alone. Two packages can't bring the same name, so a helper doesn't stand here.
    #[serde(default)]
    pub commands: Vec<String>,
    /// Kinds of file that the system knows and the app opens, such as `text/plain`.
    #[serde(default)]
    pub mime_types: Vec<String>,
    /// The C library of the oldest systems that the app has to run on. No program may need a newer one.
    pub glibc: Glibc,
    /// Packages without which this one can't be installed. The one of the C library is added from what the programs need.
    #[serde(default)]
    pub depends: Vec<String>,
    /// Packages that are installed with it where they exist.
    #[serde(default)]
    pub recommends: Vec<String>,
    /// Packages that can't be there at the same time.
    #[serde(default)]
    pub conflicts: Vec<String>,
    /// Services and rules.
    #[serde(default)]
    pub system_files: Vec<File>,
    /// Runs after the package was unpacked.
    pub postinst: Option<String>,
    /// Runs before the package goes.
    pub prerm: Option<String>,
    /// Runs after the package went.
    pub postrm: Option<String>,
}

impl Linux {
    /// The app's folder below `/usr/lib`.
    pub fn folder(&self) -> &str {
        self.folder.as_deref().unwrap_or(&self.package)
    }

    /// The scripts that there are, by the name that the system knows them by.
    pub(crate) fn scripts(&self) -> impl Iterator<Item = (&'static str, &str)> {
        [
            ("postinst", &self.postinst),
            ("prerm", &self.prerm),
            ("postrm", &self.postrm),
        ]
        .into_iter()
        .filter_map(|(name, file)| Some((name, file.as_deref()?)))
    }

    /// The first thing that is wrong.
    pub(crate) fn check(&self, side_programs: &[String]) -> Result<(), String> {
        if !is_package(&self.package) {
            let how =
                "use 2 to 64 small letters, digits, + . and -, and begin with a letter or digit";
            return Err(wrong("linux.package", &self.package, how));
        }
        let small = |b: u8| b.is_ascii_lowercase() || b == b'-';
        if self.section.is_empty() || !self.section.bytes().all(small) {
            return Err(wrong("linux.section", &self.section, "write it like devel"));
        }
        inside("linux.folder", self.folder())?;
        if self.folder().contains(['/', ' ', '%', '"']) {
            return Err(wrong(
                "linux.folder",
                self.folder(),
                "name one folder, without spaces",
            ));
        }
        if self.icons.is_empty() {
            return Err("linux.icons: name at least one PNG file".into());
        }
        if let Some(other) = self
            .commands
            .iter()
            .find(|command| !side_programs.contains(command))
        {
            let how = "name one of side_programs; the main program is a command already";
            return Err(wrong("linux.commands", other, how));
        }
        for kind in &self.mime_types {
            let part = |text: &str| {
                let letter = |b: u8| b.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&b);
                !text.is_empty() && text.bytes().all(letter)
            };
            if !kind
                .split_once('/')
                .is_some_and(|(a, b)| part(a) && part(b))
            {
                return Err(wrong("linux.mime_types", kind, "write it like text/plain"));
            }
        }
        for (field, list) in [
            ("depends", &self.depends),
            ("recommends", &self.recommends),
            ("conflicts", &self.conflicts),
        ] {
            if list.len() > MOST {
                return Err(format!("linux.{field}: it names more than {MOST} packages"));
            }
            if let Some(entry) = list
                .iter()
                .find(|entry| !entry.split(" | ").all(is_relation))
            {
                let how = "write it like libc6 (>= 2.35), one package for each entry";
                return Err(wrong(&format!("linux.{field}"), entry, how));
            }
        }
        if self
            .depends
            .iter()
            .any(|entry| entry.split(' ').next() == Some(LIBC))
        {
            return Err(wrong(
                "linux.depends",
                LIBC,
                "leave it out: its version is read from the programs",
            ));
        }
        for file in &self.system_files {
            inside("linux.system_files", &file.from)?;
            inside("linux.system_files", &file.to)?;
            let name = SYSTEM_FOLDERS
                .iter()
                .find_map(|folder| file.to.strip_prefix(folder));
            if !name.is_some_and(|name| !name.contains('/')) {
                let how = format!(
                    "a system file goes straight into one of {}",
                    SYSTEM_FOLDERS.join(", ")
                );
                return Err(wrong("linux.system_files", &file.to, &how));
            }
        }
        self.icons
            .iter()
            .map(String::as_str)
            .chain(self.scripts().map(|(_, file)| file))
            .try_for_each(|path| inside("linux", path))
    }
}

/// A package's name, as Debian's policy has it (5.6.1).
fn is_package(name: &str) -> bool {
    let letter = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    (2..=64).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii() && letter(c as u8))
        && name.bytes().all(|b| letter(b) || b"+.-".contains(&b))
}

/// `name` or `name (>= version)`.
fn is_relation(text: &str) -> bool {
    let Some((name, rest)) = text.split_once(' ') else {
        return is_package(text);
    };
    let version = rest
        .strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))
        .and_then(|rest| rest.split_once(' '))
        .filter(|(sign, _)| ["<<", "<=", "=", ">=", ">>"].contains(sign))
        .map(|(_, version)| version);
    let letter = |b: u8| b.is_ascii_alphanumeric() || b".+-:~".contains(&b);
    is_package(name) && version.is_some_and(|v| !v.is_empty() && v.bytes().all(letter))
}

/// What `bundle.toml` says about Linux.
pub(crate) fn of(manifest: &Manifest) -> Result<&Linux, BundleError> {
    manifest.linux.as_ref().ok_or_else(|| {
        BundleError::Refused(
            "bundle.toml has no [linux], so there is no package for Linux. Add it.".into(),
        )
    })
}

/// We build for one kind of processor, and the packages say so in their names.
pub(crate) fn only_x86_64() -> Result<(), BundleError> {
    if std::env::consts::ARCH == "x86_64" {
        return Ok(());
    }
    let why = "We make packages for Linux only for x86_64, on such a computer.";
    Err(BundleError::Refused(why.into()))
}

/// Where the app's folder lies in a package.
pub(crate) fn home(linux: &Linux) -> String {
    format!("usr/lib/{}", linux.folder())
}

/// Where the entry for the list of apps lies.
pub(crate) fn desktop_file(manifest: &Manifest) -> String {
    format!("usr/share/applications/{}.desktop", manifest.id)
}

/// The files that every package for Linux holds. Only the note says which kind it is.
pub(crate) fn items(source: &Source, kind: Packaging) -> Result<Vec<Item>, BundleError> {
    let manifest = &source.manifest;
    let linux = of(manifest)?;
    let home = home(linux);
    let bytes = |to: String, bytes: Vec<u8>| Item {
        to,
        content: Content::Bytes(bytes),
    };
    let mut items: Vec<Item> = manifest
        .programs()
        .map(|name| Item {
            to: format!("{home}/{name}"),
            content: Content::Program(name.into()),
        })
        .collect();
    items.push(bytes(format!("{home}/{NOTE}"), kind.note().into()));
    items.push(bytes(
        desktop_file(manifest),
        desktop_entry(manifest, linux).into(),
    ));
    if !manifest.file_types.is_empty() {
        let to = format!("usr/share/mime/packages/{}.xml", manifest.id);
        items.push(bytes(to, own_types(manifest, linux).into()));
    }
    for named in &linux.icons {
        let png = source.read(named)?;
        let refused =
            |why: String| BundleError::Refused(format!("The icon {named} can't be used: {why}."));
        let (width, height) = Picture::png(&png).map_err(refused)?.size();
        if width != height {
            return Err(refused(format!(
                "it is {width} by {height}, and an icon is square"
            )));
        }
        let to = format!(
            "usr/share/icons/hicolor/{width}x{width}/apps/{}.png",
            manifest.id
        );
        items.push(bytes(to, png));
    }
    for file in &manifest.files {
        items.push(bytes(
            format!("{home}/{}", file.to),
            source.read(&file.from)?,
        ));
    }
    Ok(items)
}

/// What is wrong with the drawings of the icons.
pub(crate) fn icon_faults(items: &[Item]) -> Vec<Finding> {
    let icons = items
        .iter()
        .filter(|item| item.to.starts_with("usr/share/icons/"));
    let mut found = Vec::new();
    for icon in icons {
        let Content::Bytes(png) = &icon.content else {
            continue;
        };
        let wrong = Picture::png(png).map_or_else(|why| vec![why], |picture| problems(&picture));
        found.extend(
            wrong
                .into_iter()
                .map(|what| Finding::new(Fault::Icon, &icon.to, what)),
        );
    }
    found
}

/// Makes each link in `folder`: where it lies and where it leads.
pub(crate) fn make_links(folder: &Path, links: &[(String, String)]) -> Result<(), BundleError> {
    links.iter().try_for_each(|(place, target)| {
        let link = folder.join(place);
        link_to(target, &link).map_err(unwritten(&link))
    })
}

#[cfg(unix)]
fn link_to(target: &str, link: &Path) -> std::io::Result<()> {
    if let Some(folder) = link.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn link_to(_: &str, _: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Takes the links out of the unpacked `folder`, so that only files are left, and says which are missing or lead elsewhere.
pub(crate) fn take_links(
    folder: &Path,
    links: &[(String, String)],
) -> Result<Vec<Finding>, BundleError> {
    use std::io::ErrorKind::{InvalidInput, NotFound};
    let mut found = Vec::new();
    for (place, target) in links {
        let path = folder.join(place);
        match std::fs::read_link(&path) {
            Ok(to) if to == Path::new(target) => {}
            Ok(to) => {
                let what = format!("it leads to {}, not to {target}", to.display());
                found.push(Finding::new(Fault::Changed, place, what));
            }
            // Something that is no link is found later, as a file too many.
            Err(e) if e.kind() == NotFound || e.kind() == InvalidInput => {
                found.push(Finding::new(Fault::Missing, place, "the link is missing"));
                continue;
            }
            Err(e) => return Err(unread(&path)(e)),
        }
        std::fs::remove_file(&path).map_err(unwritten(&path))?;
    }
    Ok(found)
}

/// Everybody may open every folder, whatever the machine that builds has set: the packing takes the rights over as they are.
pub(crate) fn open_folders(folder: &Path) -> Result<(), BundleError> {
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        set_rights(&folder, true).map_err(unwritten(&folder))?;
        for entry in std::fs::read_dir(&folder).map_err(unread(&folder))? {
            let entry = entry.map_err(unread(&folder))?;
            if entry.file_type().map_err(unread(&entry.path()))?.is_dir() {
                folders.push(entry.path());
            }
        }
    }
    Ok(())
}

/// What each program and library in `folder` asks for, by its place.
pub(crate) fn needs(folder: &Path) -> Result<BTreeMap<String, Needs>, BundleError> {
    let mut needs = BTreeMap::new();
    // per-item: a package holds a handful of programs, and each answer stands for itself.
    for (place, path) in files(folder)? {
        // A library may be one of the `files` in bundle.toml, so each file is asked what it is.
        if elf::is_one(&path)? {
            needs.insert(place, elf::read(&path)?);
        }
    }
    Ok(needs)
}

/// The C library that a system has to have for all of them.
pub(crate) fn glibc(needs: &BTreeMap<String, Needs>) -> Option<Glibc> {
    needs.values().filter_map(|one| one.glibc).max()
}

/// What makes a program or library fail on another computer than the one that built it.
fn elsewhere(needs: &BTreeMap<String, Needs>, oldest: Glibc) -> Vec<Finding> {
    let mut found = Vec::new();
    for (place, one) in needs {
        let mut wrong = elf::path_problems(one);
        if let Some(newer) = one.glibc.filter(|version| *version > oldest) {
            wrong.push(format!(
                "it needs the C library {newer}, and `glibc` in bundle.toml promises {oldest}. Build it on an older system, or raise `glibc`"
            ));
        }
        found.extend(
            wrong
                .into_iter()
                .map(|what| Finding::new(Fault::Linked, place, what)),
        );
    }
    found
}

/// What is wrong with the programs among `items` and with the libraries, in the unpacked `folder`; they ask for `needs`. `outside` gets the libraries that only the
/// system can bring, and says which of them it may not count on, and why.
pub(crate) fn programs(
    found: &mut Vec<Finding>,
    source: &Source,
    items: &[Item],
    folder: &Path,
    needs: &BTreeMap<String, Needs>,
    outside: impl Fn(&BTreeSet<String>) -> Result<BTreeMap<String, String>, BundleError>,
) -> Result<(), BundleError> {
    let manifest = &source.manifest;
    found.extend(elsewhere(needs, of(manifest)?.glibc));
    let programs: Vec<String> = items
        .iter()
        .filter(|item| matches!(item.content, Content::Program(_)))
        .map(|item| item.to.clone())
        .collect();
    let from_system = elf::from_outside(&programs, needs);
    let refused = outside(
        &from_system
            .iter()
            .map(|(_, library)| library.clone())
            .collect(),
    )?;
    for (place, library) in &from_system {
        found.extend(
            refused
                .get(library)
                .map(|why| Finding::new(Fault::Linked, place, why)),
        );
    }
    // One that is missing is found by `tree`.
    let there = files(folder)?;
    let programs = programs.into_iter();
    let programs: Vec<_> = programs
        .filter_map(|place| Some((there.get(&place)?.as_path(), place)))
        .collect();
    start_all(found, source, &programs)
}

/// The name of one of the app's own kinds of file for the system.
fn own_type(linux: &Linux, extension: &str) -> String {
    format!("application/x-{}-{extension}", linux.package)
}

/// The app's entry in the list of apps (freedesktop.org, Desktop Entry Specification 1.5).
fn desktop_entry(manifest: &Manifest, linux: &Linux) -> String {
    let category = match manifest.category {
        Category::DeveloperTools => "Development;",
        Category::Utilities => "Utility;",
    };
    let types: Vec<String> = linux
        .mime_types
        .iter()
        .cloned()
        .chain(
            manifest
                .file_types
                .iter()
                .map(|kind| own_type(linux, &kind.extensions[0])),
        )
        .chain(
            manifest
                .links
                .iter()
                .map(|link| format!("x-scheme-handler/{link}")),
        )
        .collect();
    // `%F` gives files as paths, and `%U` addresses as well: some desktops then hand over a file on another computer as `smb://...`.
    // An app without a kind of file or link gets nothing, so it isn't offered for a file.
    let link = |kind: &String| kind.starts_with("x-scheme-handler/");
    let given = match types.as_slice() {
        [] => "",
        some if some.iter().any(link) => " %U",
        _ => " %F",
    };
    let mut entry = format!(
        "[Desktop Entry]\nType=Application\nVersion=1.5\nName={}\nComment={}\nExec={}{given}\nIcon={}\nCategories={category}\nTerminal=false\n",
        escaped(&manifest.name),
        escaped(&manifest.summary),
        manifest.program,
        manifest.id,
    );
    if !types.is_empty() {
        entry += &format!("MimeType={};\n", types.join(";"));
    }
    entry
}

/// A line of an entry: only the backslash means something in it.
fn escaped(text: &str) -> String {
    text.replace('\\', "\\\\")
}

/// The app's own kinds of file (freedesktop.org, Shared MIME-info). With the weight 40 a kind that the system knows already stays first.
fn own_types(manifest: &Manifest, linux: &Linux) -> String {
    let xml = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let kinds: String = manifest
        .file_types
        .iter()
        .map(|kind| {
            let globs: String = kind
                .extensions
                .iter()
                .map(|extension| format!("    <glob pattern=\"*.{extension}\" weight=\"40\"/>\n"))
                .collect();
            let name = own_type(linux, &kind.extensions[0]);
            format!(
                "  <mime-type type=\"{name}\">\n    <comment>{}</comment>\n{globs}  </mime-type>\n",
                xml(&kind.name)
            )
        })
        .collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<mime-info xmlns=\"http://www.freedesktop.org/standards/shared-mime-info\">\n{kinds}</mime-info>\n"
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const TEXT: &str = r#"
name = "Paddock Sample"
id = "net.example.sample"
program = "paddock-sample"
publisher = "example.net"
summary = "Shows & tells"
category = "developer-tools"
links = ["paddock-sample"]
[[file_types]]
name = "Sample <report>"
extensions = ["sample", "smp"]
role = "editor"
[macos]
icon = "icon.icns"
least_system = "13.0"
[linux]
package = "paddock-sample"
section = "devel"
icons = ["icon.png"]
mime_types = ["text/plain"]
glibc = "2.35"
depends = ["libgcc-s1"]
recommends = ["libvulkan1"]
conflicts = ["old-sample"]
"#;

    /// An app that isn't there: `more` stands at the end of its `bundle.toml`, below `[linux]`.
    pub(crate) fn source(more: &str) -> Source {
        Source {
            manifest: Manifest::parse(&format!("{TEXT}{more}")).unwrap(),
            version: "1.2.0".parse().unwrap(),
            folder: "/nowhere".into(),
            purpose: crate::Purpose::Release,
        }
    }

    #[test]
    fn the_entry_and_the_kinds_of_file_are_written_the_way_the_system_reads_them() {
        let source = source("");
        let linux = source.manifest.linux.as_ref().unwrap();
        let entry = "[Desktop Entry]\nType=Application\nVersion=1.5\nName=Paddock Sample\nComment=Shows & tells\nExec=paddock-sample %U\n\
                     Icon=net.example.sample\nCategories=Development;\nTerminal=false\n\
                     MimeType=text/plain;application/x-paddock-sample-sample;x-scheme-handler/paddock-sample;\n";
        assert_eq!(desktop_entry(&source.manifest, linux), entry);
        let types = own_types(&source.manifest, linux);
        for part in [
            "<mime-type type=\"application/x-paddock-sample-sample\">",
            "<comment>Sample &lt;report&gt;</comment>",
            "<glob pattern=\"*.sample\" weight=\"40\"/>",
            "<glob pattern=\"*.smp\" weight=\"40\"/>",
        ] {
            assert!(types.contains(part), "{part} is not in\n{types}");
        }
    }

    /// A file on another computer comes as a path only with `%F`: with `%U` the desktop may hand over its address.
    #[test]
    fn an_app_gets_addresses_only_when_it_has_links_of_its_own() {
        let links = "links = [\"paddock-sample\"]\n";
        let mime = "mime_types = [\"text/plain\"]\n";
        let files = &TEXT[TEXT.find("[[file_types]]").unwrap()..TEXT.find("[macos]").unwrap()];
        for (without, given) in [
            (&[][..], " %U"),
            (&[files, mime], " %U"),
            (&[links], " %F"),
            (&[links, mime], " %F"),
            (&[links, files], " %F"),
            (&[links, files, mime], ""),
        ] {
            let text = without
                .iter()
                .fold(TEXT.to_string(), |text, part| text.replacen(part, "", 1));
            let manifest = Manifest::parse(&text).unwrap();
            let entry = desktop_entry(&manifest, manifest.linux.as_ref().unwrap());
            let line = format!("\nExec=paddock-sample{given}\n");
            assert!(entry.contains(&line), "{given:?} is not in\n{entry}");
        }
        // A link that is everybody's.
        let text = TEXT.replace("text/plain", "x-scheme-handler/mailto");
        let manifest = Manifest::parse(&text.replacen(links, "", 1)).unwrap();
        let entry = desktop_entry(&manifest, manifest.linux.as_ref().unwrap());
        assert!(entry.contains("Exec=paddock-sample %U\n"), "{entry}");
    }

    #[test]
    fn a_wrong_entry_is_refused_by_its_name() {
        let changed = |from: &str, to: &str| {
            assert!(TEXT.contains(from), "{from}");
            Manifest::parse(&TEXT.replace(from, to))
                .map(drop)
                .map_err(|e| e.to_string())
        };
        assert_eq!(
            changed("libgcc-s1", "libgcc-s1 | libgcc1 (>= 1:3.0)"),
            Ok(())
        );
        for (from, to, field) in [
            (
                "package = \"paddock-sample\"",
                "package = \"Paddock\"",
                "linux.package",
            ),
            (
                "package = \"paddock-sample\"",
                "package = \"p\"",
                "linux.package",
            ),
            ("\"devel\"", "\"devel\\nEssential: yes\"", "linux.section"),
            ("section", "folder = \"../bin\"\nsection", "linux.folder"),
            ("section", "folder = \"a/b\"\nsection", "linux.folder"),
            ("[\"icon.png\"]", "[]", "linux.icons"),
            ("[\"icon.png\"]", "[\"../icon.png\"]", "linux"),
            ("text/plain", "text", "linux.mime_types"),
            ("text/plain", "text/plain;x/y", "linux.mime_types"),
            ("libgcc-s1", "libgcc-s1, other", "linux.depends"),
            ("libgcc-s1", "libgcc-s1 (> 3)", "linux.depends"),
            ("libvulkan1", "libvulkan1\\nX: y", "linux.recommends"),
            ("old-sample", "", "linux.conflicts"),
            (
                "section",
                "commands = [\"nobody\"]\nsection",
                "linux.commands",
            ),
            ("libgcc-s1", "libc6 (>= 2.35)", "leave it out"),
            ("\"2.35\"", "\"2\"", "write it like 2.35"),
            ("section", "strange = 1\nsection", "strange"),
        ] {
            let said = changed(from, to).unwrap_err();
            assert!(said.contains(field), "{to}: {said}");
        }
    }

    #[test]
    fn what_fails_on_another_computer_is_named_with_its_place() {
        let version = |text: &str| Glibc::try_from(text.to_string()).unwrap();
        let of = |run_path: &str, glibc: &str| Needs {
            run_paths: vec![run_path.into()],
            glibc: Some(version(glibc)),
            ..Needs::default()
        };
        let needs = BTreeMap::from([
            ("a".to_string(), of("$ORIGIN/lib", "2.35")),
            ("b".to_string(), of("$ORIGIN", "2.38")),
            ("c".to_string(), of("/home/builder/lib", "2.9")),
        ]);
        assert_eq!(glibc(&needs), Some(version("2.38")));
        let found: Vec<String> = elsewhere(&needs, version("2.35"))
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].starts_with(
            "b: it needs the C library 2.38, and `glibc` in bundle.toml promises 2.35."
        ));
        assert!(found[1].starts_with("c: it looks for its libraries in `/home/builder/lib`"));
    }

    #[test]
    fn a_system_file_goes_only_where_a_package_may_replace_it() {
        let with = |to: &str| {
            let more = format!("[[linux.system_files]]\nfrom = \"a.service\"\nto = \"{to}\"\n");
            Manifest::parse(&format!("{TEXT}{more}")).map(drop)
        };
        assert_eq!(with("usr/lib/systemd/system/a.service"), Ok(()));
        for elsewhere in [
            "etc/sudoers.d/a",
            "usr/bin/a",
            "/usr/lib/systemd/system/a",
            "usr/lib/systemd/system/b.service.d/a",
            "usr/lib/systemd/system/",
        ] {
            assert!(with(elsewhere).is_err(), "{elsewhere}");
        }
    }
}
