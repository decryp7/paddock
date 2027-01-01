//! `bundle.toml`: what is in an app's package. The version isn't in it, because it stands in `Cargo.toml`.
//!
//! ```text
//! name = "Paddock Sample"                       # as the user sees it
//! id = "net.decryptology.paddock.sample"
//! program = "paddock-sample"                    # the program that starts, without `.exe`
//! publisher = "decryptology.net"
//! summary = "Shows every part of the kit"
//! category = "developer-tools"
//! side_programs = ["sample-agent"]              # they lie beside it and answer `--self-test`; `paddock-setup` isn't named, it comes by itself
//! links = ["paddock-sample"]                    # `paddock-sample://...` opens the app
//!
//! [[files]]                                     # `from` is seen from the folder of bundle.toml, `to` from the app's resources
//! from = "THIRD-PARTY-NOTICES.md"
//! to = "THIRD-PARTY-NOTICES.md"
//!
//! [[file_types]]
//! name = "Sample report"
//! extensions = ["sample"]
//! role = "editor"
//!
//! [macos]
//! icon = "icons/icon.icns"
//! least_system = "13.0"
//! info = "macos/Info.plist"                     # more entries of the app's own
//! launch_agents = ["macos/net.example.agent.plist"]
//! helper = "sample-helper"                      # one of `side_programs` that installs itself with administrator rights ([`HELPER_NUMBER`])
//!
//! [windows]                                     # without it there is no package for Windows
//! icon = "icons/icon.ico"
//!
//! [windows.helper]                              # for an app with a helper that has administrator rights
//! program = "sample-helper"                     # one of `side_programs`
//! service = "SampleHelper"                      # the service that it runs as
//!
//! [windows.service]                             # for an app with a service that runs from the app's folder
//! program = "sample-server"                     # one of `side_programs`
//! name = "Sample"                               # the name of the service
//!
//! [linux]                                       # without it there is no package for Linux. Its fields stand in linux.rs
//! ```

use crate::windows::Windows;
use serde::Deserialize;

/// The most that a `bundle.toml` may hold.
const MAX_BYTES: usize = 64 * 1024;
/// The longest name.
const MAX_NAME: usize = 64;
/// The longest path and the longest summary.
const MAX_TEXT: usize = 256;

/// Our own program that does what needs an administrator, such as an update (ADR 0053). The bundler puts it into the packages that need
/// it, for Windows and Debian, so no `bundle.toml` names it.
pub const SETUP: &str = "paddock-setup";

/// What is wrong with a `bundle.toml`.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("bundle.toml: {0}")]
pub struct ManifestError(String);

/// A checked `bundle.toml`. [`Manifest::parse`] is the only way to one.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Manifest {
    /// The app's name as the user sees it. Its package carries it too.
    pub name: String,
    /// Its id, such as `net.example.app`.
    pub id: String,
    /// The program that starts, without `.exe`.
    pub program: String,
    /// Who makes it.
    pub publisher: String,
    /// What it is for, in one line.
    pub summary: String,
    /// Its place in the system's lists of apps.
    pub category: Category,
    /// The programs beside it, without `.exe`.
    #[serde(default)]
    pub side_programs: Vec<String>,
    /// What the app's links begin with, without `://`.
    #[serde(default)]
    pub links: Vec<String>,
    /// Files that the app reads.
    #[serde(default)]
    pub files: Vec<File>,
    /// Files of the user that the app opens.
    #[serde(default)]
    pub file_types: Vec<FileType>,
    /// Only for macOS.
    pub macos: Macos,
    /// Only for Windows.
    pub windows: Option<Windows>,
    /// Only for Linux.
    pub linux: Option<crate::linux::Linux>,
}

/// The places in the system's lists that our apps use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Category {
    /// Tools for programmers.
    DeveloperTools,
    /// Tools for the computer.
    Utilities,
}

/// A file that goes into the package unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    /// Seen from the folder of `bundle.toml`.
    pub from: String,
    /// Seen from the app's resources.
    pub to: String,
}

/// A kind of file that the app opens.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileType {
    /// As the user sees it.
    pub name: String,
    /// Without the dot, in small letters.
    pub extensions: Vec<String>,
    /// What the app does with it.
    pub role: Role,
}

/// What an app does with a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    /// It changes it.
    Editor,
    /// It only shows it.
    Viewer,
}

/// What only macOS needs.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Macos {
    /// The `.icns` file.
    pub icon: String,
    /// The oldest macOS it runs on.
    pub least_system: SystemVersion,
    /// A property list with more entries for `Info.plist`, such as the reason why the app wants the microphone.
    pub info: Option<String>,
    /// Property lists of programs that launchd starts.
    #[serde(default)]
    pub launch_agents: Vec<String>,
    /// The side program that installs itself with administrator rights. It is built and sealed first, and [`HELPER_NUMBER`] says to the others which
    /// one it is.
    pub helper: Option<String>,
}

/// The variable with the SHA-256 of the finished `macos.helper`. The program that starts the helper's install reads it with `option_env!` and
/// installs no other helper: the app belongs to its user on macOS, so nothing about its folder can vouch for the helper in it.
pub const HELPER_NUMBER: &str = "PADDOCK_HELPER_SHA256";

/// A version of macOS, such as `13.0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(try_from = "String")]
pub struct SystemVersion(pub u16, pub u16);

impl TryFrom<String> for SystemVersion {
    type Error = String;

    fn try_from(text: String) -> Result<SystemVersion, String> {
        SystemVersion::parse(&text)
            .ok_or_else(|| wrong("least_system", &text, "write it like 13.0"))
    }
}

impl std::fmt::Display for SystemVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.0, self.1)
    }
}

impl SystemVersion {
    /// Reads `13.0`.
    pub fn parse(text: &str) -> Option<SystemVersion> {
        let (major, minor) = text.split_once('.')?;
        let number = |digits: &str| {
            let plain = digits.bytes().all(|b| b.is_ascii_digit());
            plain.then(|| digits.parse().ok()).flatten()
        };
        Some(SystemVersion(number(major)?, number(minor)?))
    }
}

impl Manifest {
    /// Reads and checks a `bundle.toml`.
    ///
    /// # Errors
    /// The first thing that is wrong, with the field's name.
    pub fn parse(text: &str) -> Result<Manifest, ManifestError> {
        if text.len() > MAX_BYTES {
            let most = MAX_BYTES / 1024;
            return Err(ManifestError(format!("it is larger than {most} KiB")));
        }
        let manifest: Manifest =
            toml::from_str(text).map_err(|e| ManifestError(e.to_string().trim_end().into()))?;
        manifest.checked().map_err(ManifestError)
    }

    /// Every program of the app, the main one first.
    pub fn programs(&self) -> impl Iterator<Item = &str> {
        std::iter::once(&self.program)
            .chain(&self.side_programs)
            .map(String::as_str)
    }

    /// Whether this is a try build, which never goes out as a release: its name, program or id says `preview`.
    pub fn is_preview(&self) -> bool {
        [&self.name, &self.program, &self.id]
            .iter()
            .any(|name| name.to_lowercase().contains("preview"))
    }

    fn checked(self) -> Result<Manifest, String> {
        file_name("name", &self.name)?;
        for (field, text) in [("publisher", &self.publisher), ("summary", &self.summary)] {
            line(field, text)?;
        }
        if !self.id.contains('.') || !self.id.split('.').all(is_plain) {
            return Err(wrong("id", &self.id, "write it like net.example.app"));
        }
        for name in self.programs() {
            if !is_plain(name) {
                let how = "use letters, digits, - and _, and leave .exe out";
                return Err(wrong("program", name, how));
            }
            // Windows takes `A` and `a` for one letter.
            if name.eq_ignore_ascii_case(SETUP) {
                let how = "the bundler puts it into the packages that need it. Leave it out";
                return Err(wrong("program", name, how));
            }
        }
        for link in &self.links {
            let mut letters = link.bytes();
            let ok = letters.next().is_some_and(|b| b.is_ascii_lowercase())
                && letters.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
            if !ok {
                return Err(wrong("links", link, "use small letters, digits and -"));
            }
        }
        for kind in &self.file_types {
            line("file_types", &kind.name)?;
            if kind.extensions.is_empty() {
                let how = "it needs an extension, such as [\"txt\"]";
                return Err(wrong("file_types", &kind.name, how));
            }
            for extension in &kind.extensions {
                let small = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
                if extension.is_empty() || !extension.bytes().all(small) {
                    let how = "use small letters and digits, without the dot";
                    return Err(wrong("extensions", extension, how));
                }
            }
        }
        for file in &self.files {
            inside("files", &file.from)?;
            inside("files", &file.to)?;
        }
        if let Some(linux) = &self.linux {
            linux.check(&self.side_programs)?;
        }
        inside("macos.icon", &self.macos.icon)?;
        for path in self.macos.info.iter().chain(&self.macos.launch_agents) {
            inside("macos", path)?;
        }
        if let Some(helper) = &self.macos.helper
            && !self.side_programs.contains(helper)
        {
            return Err(wrong("macos.helper", helper, "name one of side_programs"));
        }
        if let Some(windows) = &self.windows {
            windows.checked(&self.programs().collect::<Vec<_>>())?;
        }
        Ok(self)
    }
}

/// One line that a person reads.
pub(crate) fn line(field: &str, text: &str) -> Result<(), String> {
    if text.is_empty()
        || text.len() > MAX_TEXT
        || text.trim() != text
        || text.chars().any(char::is_control)
    {
        let how = format!("write one line of 1 to {MAX_TEXT} characters");
        return Err(wrong(field, text, &how));
    }
    Ok(())
}

/// A name that a person reads and that stands in file names, on every system.
fn file_name(field: &str, name: &str) -> Result<(), String> {
    line(field, name)?;
    let strange = name.contains([
        '/', '\\', ':', '*', '?', '"', '<', '>', '|', '_', '\'', '`', '$',
    ]);
    if strange || name.len() > MAX_NAME || name.starts_with('.') || name.ends_with('.') {
        let how = format!(
            "use up to {MAX_NAME} characters that can stand in a file name, and no _ $ ` or '"
        );
        return Err(wrong(field, name, &how));
    }
    Ok(())
}

/// A name of letters, digits, `-` and `_`.
pub(crate) fn is_plain(name: &str) -> bool {
    let letter = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    (1..=MAX_NAME).contains(&name.len()) && !name.starts_with('-') && name.bytes().all(letter)
}

/// A path that can't lead out of the folder it starts in, on any system.
pub(crate) fn inside(field: &str, path: &str) -> Result<(), String> {
    line(field, path)?;
    let steps = |step: &str| !step.is_empty() && step != "." && step != "..";
    if path.contains(['\\', ':']) || !path.split('/').all(steps) {
        let how = "write it with / and without a drive, . or ..";
        return Err(wrong(field, path, how));
    }
    Ok(())
}

pub(crate) fn wrong(field: &str, value: &str, how: &str) -> String {
    let shown: String = value.escape_debug().take(MAX_NAME).collect();
    format!("{field}: `{shown}` can't be used, {how}")
}
