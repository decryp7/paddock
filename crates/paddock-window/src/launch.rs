//! What a launch asks for, and where it goes: the command line (flags, paths, deep links), whether this process joins
//! the single-instance group, and the plan for files and links that arrive from outside (a second launch, the OS's
//! "Open with" or a URL scheme, the tray).
//!
//! Ported from Debrief's `instance.rs` with deep links added; parsing and planning are pure.

use serde::Serialize;
use std::path::{Path, PathBuf};

/// Starts a separate process even when the app is already running.
pub const NEW_INSTANCE_FLAG: &str = "--new-instance";
/// Opens the given files (or nothing) in a new window of the running instance.
pub const NEW_WINDOW_FLAG: &str = "--new-window";
/// Starts in Safe Mode (a separate process; ADR 0058's Restart in Safe Mode).
pub const SAFE_MODE_FLAG: &str = "--safe-mode";
/// Starts in the tray without a window (the log-in item passes it); a second launch with it changes nothing.
pub const HIDDEN_FLAG: &str = "--hidden";
/// Ends the flags: every later argument is a path (or a link), even one that looks like a flag.
pub const END_OF_FLAGS: &str = "--";
/// Command-line paths are capped (a hostile caller cannot make the app open millions of paths).
pub const MAX_PATHS: usize = 256;
/// Deep links per launch.
pub const MAX_LINKS: usize = 16;
/// The longest deep link, in bytes.
pub const MAX_LINK_LEN: usize = 2048;
/// Query parameters per deep link.
pub const MAX_LINK_PARAMS: usize = 32;

/// The arguments before [`END_OF_FLAGS`]: the only ones read as flags, so a path after it never switches on a mode.
pub fn flags<S: AsRef<str>>(args: &[S]) -> &[S] {
    let end = args
        .iter()
        .position(|a| a.as_ref() == END_OF_FLAGS)
        .unwrap_or(args.len());
    &args[..end]
}

/// A link into the app (`pitwall://models/llama?tab=files`), parsed once at the edge. Only the app's own schemes are
/// links; anything else on a command line is a path.
#[cfg_attr(test, derive(ts_rs::TS))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepLink {
    /// The link as parsed (normalised).
    pub url: String,
    /// The scheme, lowercase (one of the app's).
    pub scheme: String,
    /// What the link points at: the host part (`models`), possibly empty.
    pub host: String,
    /// The path after the host (`/llama`), possibly empty.
    pub path: String,
    /// The query parameters, decoded, in order.
    pub query: Vec<(String, String)>,
}

/// A deep link for one of `schemes` (lowercase, without `://`), or `None`: another scheme, too long, control
/// characters, credentials in the URL, or not a URL at all.
pub fn parse_link(text: &str, schemes: &[&str]) -> Option<DeepLink> {
    if text.len() > MAX_LINK_LEN || text.chars().any(char::is_control) {
        return None;
    }
    let (scheme, _) = text.split_once(':')?;
    let scheme = scheme.to_ascii_lowercase();
    if !schemes.contains(&scheme.as_str()) {
        return None;
    }
    let url = url::Url::parse(text).ok()?;
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let query: Vec<(String, String)> = url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if query.len() > MAX_LINK_PARAMS {
        return None;
    }
    Some(DeepLink {
        scheme,
        host: url.host_str().unwrap_or_default().to_string(),
        path: url.path().to_string(),
        query,
        url: url.to_string(),
    })
}

/// Something that the app was asked to open and can't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotOpened {
    /// The last part of its path or address, for the person. None: it has none, or it may hold a part of a password.
    pub name: Option<String>,
    pub why: WhyNot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhyNot {
    /// It is on another computer, or its address is of a kind that the app doesn't open.
    Elsewhere,
    /// Its address isn't one, for this reason.
    Damaged(&'static str),
    /// It begins like a link of the app's own and is none.
    NoLink,
    /// Nothing is there.
    Missing,
    /// Whether it is there can't be found out.
    Unreachable,
    /// More than [`MAX_PATHS`] files or [`MAX_LINKS`] links came at once.
    TooMany,
}

impl NotOpened {
    /// The log gets the reason, never the name.
    fn new(name: Option<String>, why: WhyNot) -> Self {
        log::warn!("Something that the app was opened with is left out: {why:?}");
        Self { name, why }
    }
}

/// The path in the address of a file (`file:///home/x/my%20notes.md`), as file managers on Linux and macOS write it. `None`: the text is no
/// address. One that can't be opened says why; nothing is guessed. Bytes that are no UTF-8 stay as they are. Links of the app's own
/// `schemes` are [`parse_link`]'s, which comes first: here they are [`WhyNot::NoLink`].
pub fn parse_address(text: &str, schemes: &[&str]) -> Option<Result<PathBuf, NotOpened>> {
    let (scheme, rest) = text.split_once(':')?;
    let path = if scheme.eq_ignore_ascii_case("file") && rest.starts_with('/') {
        file_path(text)
    } else if is_scheme(scheme) && rest.starts_with('/') {
        let own = schemes.contains(&scheme.to_ascii_lowercase().as_str());
        Err(if own {
            WhyNot::NoLink
        } else {
            WhyNot::Elsewhere
        })
    } else {
        return None;
    };
    Some(path.map_err(|why| NotOpened::new(name_in(rest), why)))
}

/// One letter is a drive of Windows.
fn is_scheme(text: &str) -> bool {
    text.len() > 1
        && text.starts_with(|c: char| c.is_ascii_alphabetic())
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
}

fn file_path(text: &str) -> Result<PathBuf, WhyNot> {
    // `Url` would drop the first and read the second as `/`. An address writes both as `%..`.
    if text.chars().any(|c| c.is_control() || c == '\\') {
        return Err(WhyNot::Damaged(
            "it holds a character that an address can't have",
        ));
    }
    let url = url::Url::parse(text).map_err(|_| WhyNot::Damaged("it can't be read"))?;
    // `localhost` is gone by now.
    if url.host().is_some() {
        return Err(WhyNot::Elsewhere);
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(WhyNot::Damaged("it has more than a path"));
    }
    let path = url
        .to_file_path()
        .map_err(|()| WhyNot::Damaged("it names no file of this computer"))?;
    if path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(WhyNot::Damaged("its path holds a zero byte"));
    }
    Ok(path)
}

/// The last part of an address, from behind its scheme. It may be damaged.
fn name_in(address: &str) -> Option<String> {
    let (host, path) = match address.strip_prefix("//") {
        Some(rest) => rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len())),
        None => ("", address),
    };
    // A password that isn't written as `%..` may hold a sign that ends the host: `smb://me:pa/ss@nas`.
    if host.contains(':') && path.contains('@') {
        return None;
    }
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let Some(last) = path.rsplit('/').find(|part| !part.is_empty()) else {
        // Without the name and password of whoever may open it.
        let host = host.rsplit('@').next().unwrap_or_default();
        return (!host.is_empty()).then(|| host.to_owned());
    };
    // In `smb:///me:pa@nas` the host is empty, and this is what should be one.
    if last
        .split_once(':')
        .is_some_and(|(_, rest)| rest.contains('@'))
    {
        return None;
    }
    // `Url` decodes it. Windows takes no path without a drive.
    let decoded = url::Url::parse(&format!("file:///C:/{last}")).map(|url| url.to_file_path());
    match decoded {
        Ok(Ok(path)) => name_of(&path),
        // conformance: dropped-error — a damaged name is shown as it was written; the caller says why the address is refused
        Ok(Err(())) | Err(_) => Some(last.to_owned()),
    }
}

/// What a command line asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchArgs {
    /// Absolute paths (relative ones resolved against the caller's folder), not yet checked.
    pub paths: Vec<PathBuf>,
    /// Links for the app's schemes.
    pub links: Vec<DeepLink>,
    /// What can't be opened, as far as the words alone say it.
    pub not_opened: Vec<NotOpened>,
    pub new_window: bool,
    pub new_instance: bool,
    pub safe_mode: bool,
    pub hidden: bool,
}

impl LaunchArgs {
    fn take(&mut self, arg: &str, cwd: Option<&Path>, schemes: &[&str]) {
        if arg.is_empty() || arg.contains('\0') {
            return;
        }
        if let Some(link) = parse_link(arg, schemes) {
            if self.links.len() < MAX_LINKS {
                self.links.push(link);
            } else {
                let name = name_in(link.url.split_once(':').unwrap_or_default().1);
                self.not_opened.push(NotOpened {
                    name,
                    why: WhyNot::TooMany,
                });
            }
            return;
        }
        match parse_address(arg, schemes).unwrap_or_else(|| Ok(resolve(arg, cwd))) {
            Ok(path) if self.paths.len() < MAX_PATHS => self.paths.push(path),
            Ok(path) => self.not_opened.push(NotOpened {
                name: name_of(&path),
                why: WhyNot::TooMany,
            }),
            Err(not) => self.not_opened.push(not),
        }
    }
}

/// Parses arguments (without the program name). Unknown flags are ignored; an argument that is a link for one of
/// `schemes` is a link, every other one a path or an address ([`parse_address`]).
pub fn parse_args<I: IntoIterator<Item = String>>(
    args: I,
    cwd: Option<&Path>,
    schemes: &[&str],
) -> LaunchArgs {
    let mut out = LaunchArgs::default();
    let mut paths_only = false;
    for arg in args {
        match arg.as_str() {
            a if paths_only => out.take(a, cwd, schemes),
            END_OF_FLAGS => paths_only = true,
            NEW_INSTANCE_FLAG => out.new_instance = true,
            NEW_WINDOW_FLAG => out.new_window = true,
            SAFE_MODE_FLAG => out.safe_mode = true,
            HIDDEN_FLAG => out.hidden = true,
            a if a.starts_with('-') => {}
            a => out.take(a, cwd, schemes),
        }
    }
    let many = out
        .not_opened
        .iter()
        .filter(|n| n.why == WhyNot::TooMany)
        .count();
    if many > 0 {
        log::warn!(
            "{many} files and links that the app was opened with are left out: too many at once"
        );
    }
    out
}

fn resolve(arg: &str, cwd: Option<&Path>) -> PathBuf {
    let p = PathBuf::from(arg);
    match cwd {
        Some(dir) if p.is_relative() => dir.join(p),
        _ => p,
    }
}

/// Whether this process joins the single-instance group (and hands its arguments over when another instance runs):
/// not with `--new-instance`, and not in Safe Mode (a flag or the app's environment variable).
pub fn wants_single_instance(args: &LaunchArgs, safe_mode_env: bool) -> bool {
    !args.new_instance && !args.safe_mode && !safe_mode_env
}

/// Each path as it really is, or why it can't be opened (the edge between the OS and the app).
#[expect(
    clippy::disallowed_methods,
    reason = "an existing path resolved at the edge between the OS and the app; paddock-window has no paddock-env dependency to use winpath, WP-P2 moves it (ADR 0021 amendment 2026-11-11)"
)]
pub fn real(paths: &[PathBuf]) -> impl Iterator<Item = Result<PathBuf, NotOpened>> {
    paths.iter().map(|path| {
        let why = match paddock_env::there(path.canonicalize()) {
            paddock_env::There::Yes(real) => return Ok(real),
            paddock_env::There::No => WhyNot::Missing,
            paddock_env::There::NotKnown(why) => {
                log::warn!("Whether a file is there can't be found out: {why}");
                WhyNot::Unreachable
            }
        };
        Err(NotOpened::new(name_of(path), why))
    })
}

fn name_of(path: &Path) -> Option<String> {
    let name = path.file_name().unwrap_or(path.as_os_str());
    Some(name.to_string_lossy().into_owned())
}

/// The paths of [`real`] that are there, as text for the wire. A name that is no UTF-8 isn't kept whole.
pub fn existing(paths: &[PathBuf]) -> Vec<String> {
    real(paths)
        .flatten()
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

/// Files and links for a window, waiting until its UI takes them (`window_take_pending`).
#[cfg_attr(test, derive(ts_rs::TS))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRequest {
    /// Canonical paths of existing files and folders.
    pub paths: Vec<String>,
    pub links: Vec<DeepLink>,
}

impl OpenRequest {
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.links.is_empty()
    }

    /// `other` after this one, within the caps.
    pub fn extend(&mut self, other: OpenRequest) {
        let room = MAX_PATHS.saturating_sub(self.paths.len());
        self.paths.extend(other.paths.into_iter().take(room));
        let room = MAX_LINKS.saturating_sub(self.links.len());
        self.links.extend(other.links.into_iter().take(room));
    }
}

/// Where files from another app open when the window in front already shows something (a user setting).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenFilesIn {
    NewWindow,
    CurrentWindow,
    #[default]
    Ask,
}

/// The window files would go to: its label, and whether nothing is open there yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub label: String,
    pub pristine: bool,
}

/// What to do with files and links from outside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenPlan {
    /// Nothing to open: show and focus this window.
    Reveal(String),
    /// Open a new window with these.
    NewWindow(OpenRequest),
    /// Give these to this window.
    OpenIn(String, OpenRequest),
    /// Ask in this window whether the paths open here or in a new window; the links open here at once.
    Ask {
        label: String,
        paths: Vec<String>,
        links: Vec<DeepLink>,
    },
}

impl OpenPlan {
    /// For logs (paths and links stay out of them).
    pub fn kind(&self) -> &'static str {
        match self {
            OpenPlan::Reveal(_) => "reveal",
            OpenPlan::NewWindow(_) => "new-window",
            OpenPlan::OpenIn(..) => "current-window",
            OpenPlan::Ask { .. } => "ask",
        }
    }
}

/// Where files and links from outside go. A single-window app (`multi_window` false) always uses its one window; an
/// empty window is always reused; links never ask.
pub fn plan(
    request: OpenRequest,
    force_new_window: bool,
    setting: OpenFilesIn,
    target: Option<Target>,
    multi_window: bool,
) -> OpenPlan {
    let Some(t) = target else {
        return OpenPlan::NewWindow(request);
    };
    if force_new_window && multi_window {
        return OpenPlan::NewWindow(request);
    }
    if request.is_empty() {
        return OpenPlan::Reveal(t.label);
    }
    if t.pristine || !multi_window || request.paths.is_empty() {
        return OpenPlan::OpenIn(t.label, request);
    }
    match setting {
        OpenFilesIn::NewWindow => OpenPlan::NewWindow(request),
        OpenFilesIn::CurrentWindow => OpenPlan::OpenIn(t.label, request),
        OpenFilesIn::Ask => OpenPlan::Ask {
            label: t.label,
            paths: request.paths,
            links: request.links,
        },
    }
}

/// The file names of `paths` for the "open here or in a new window?" question (the full paths stay in Rust).
pub fn names(paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .map(|p| {
            Path::new(p)
                .file_name()
                .map_or_else(|| p.clone(), |n| n.to_string_lossy().into_owned())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMES: &[&str] = &["pitwall"];

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn req(paths: &[&str], links: usize) -> OpenRequest {
        OpenRequest {
            paths: paths.iter().map(|s| s.to_string()).collect(),
            links: (0..links)
                .map(|i| parse_link(&format!("pitwall://x/{i}"), SCHEMES).unwrap())
                .collect(),
        }
    }

    #[test]
    fn parses_flags_and_resolves_relative_paths() {
        let a = parse_args(
            args(&["logs", "/abs/x.proj", "--new-window", "--verbose", ""]),
            Some(Path::new("/home/u")),
            SCHEMES,
        );
        assert_eq!(
            a.paths,
            [PathBuf::from("/home/u/logs"), PathBuf::from("/abs/x.proj")]
        );
        assert!(a.new_window && !a.new_instance && !a.safe_mode && !a.hidden);
        assert!(wants_single_instance(&a, false));
        let b = parse_args(args(&["--new-instance", "rel"]), None, SCHEMES);
        assert_eq!(b.paths, [PathBuf::from("rel")]);
        assert!(!wants_single_instance(&b, false));
        let c = parse_args(args(&[SAFE_MODE_FLAG, HIDDEN_FLAG]), None, SCHEMES);
        assert!(c.safe_mode && c.hidden && !wants_single_instance(&c, false));
        assert!(
            !wants_single_instance(&LaunchArgs::default(), true),
            "the app's Safe Mode variable"
        );
        let many: Vec<String> = (0..1000).map(|i| format!("/p{i}")).collect();
        assert_eq!(parse_args(many, None, SCHEMES).paths.len(), MAX_PATHS);
        assert!(parse_args(args(&["a\0b"]), None, SCHEMES).paths.is_empty());
    }

    #[test]
    fn everything_after_the_end_of_flags_is_a_path_or_a_link() {
        let a = parse_args(
            args(&[
                "--new-window",
                "--",
                "--safe-mode",
                "/x.log",
                "",
                "a\0b",
                "pitwall://open",
            ]),
            None,
            SCHEMES,
        );
        assert!(a.new_window && !a.safe_mode);
        assert_eq!(
            a.paths,
            [PathBuf::from("--safe-mode"), PathBuf::from("/x.log")]
        );
        assert_eq!(a.links.len(), 1);
        assert_eq!(
            flags(&["--isolated", "--", "--export-diagnostics"]),
            ["--isolated"]
        );
        assert_eq!(flags(&["a", "b"]), ["a", "b"]);
        assert!(flags::<&str>(&[]).is_empty());
    }

    #[test]
    fn links_of_the_apps_schemes_are_parsed_and_everything_else_is_a_path() {
        let a = parse_args(
            args(&[
                "PITWALL://models/llama%20b?tab=files&x=1",
                "C:\\logs\\a.log",
                "a file://x",
            ]),
            None,
            SCHEMES,
        );
        assert_eq!(
            a.paths,
            [
                PathBuf::from("C:\\logs\\a.log"),
                PathBuf::from("a file://x"),
            ]
        );
        let link = &a.links[0];
        assert_eq!(
            (link.scheme.as_str(), link.host.as_str(), link.path.as_str()),
            ("pitwall", "models", "/llama%20b")
        );
        assert_eq!(
            link.query,
            [
                ("tab".to_string(), "files".to_string()),
                ("x".to_string(), "1".to_string())
            ]
        );
        assert_eq!(link.url, "pitwall://models/llama%20b?tab=files&x=1");
        let many: Vec<String> = (0..40).map(|i| format!("pitwall://x/{i}")).collect();
        let b = parse_args(many, None, SCHEMES);
        assert_eq!((b.links.len(), b.paths.len()), (MAX_LINKS, 0));
        assert_eq!(b.not_opened.len(), 40 - MAX_LINKS);
        assert_eq!(b.not_opened[0], not("16", WhyNot::TooMany));
        let many: Vec<String> = (0..=MAX_PATHS).map(|i| format!("{i}.md")).collect();
        let c = parse_args(many, None, SCHEMES);
        assert_eq!(c.paths.len(), MAX_PATHS);
        assert_eq!(c.not_opened, [not("256.md", WhyNot::TooMany)]);
    }

    #[test]
    fn the_address_of_a_file_is_its_path() {
        let folder = paddock_testkit::tempdir();
        for name in ["my notes.md", "100%.md", "a#b?c.md", "\u{fc}ber.md"] {
            let path = folder.path().join(name);
            let address = url::Url::from_file_path(&path).unwrap().to_string();
            assert_ne!(address, format!("file://{}", path.display()), "{name}");
            let here = address.replace("file:///", "file://localhost/");
            let one = address.replace("file:///", "FILE:/");
            for text in [&address, &here, &one] {
                assert_eq!(
                    parse_address(text, SCHEMES),
                    Some(Ok(path.clone())),
                    "{text}"
                );
                let args = parse_args(args(&[text]), Some(Path::new("/work")), SCHEMES);
                assert_eq!(args.paths, std::slice::from_ref(&path), "{text}");
            }
        }
        for no in [
            "notes.md",
            "/x/file:/y",
            "file:notes.md",
            "file",
            "C://x",
            "a b://x",
            "\u{fc}\u{fc}\u{fc}",
        ] {
            assert_eq!(parse_address(no, SCHEMES), None, "{no}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_name_that_is_no_utf_8_keeps_its_bytes() {
        use std::os::unix::ffi::OsStrExt;
        let path = parse_address("file:///x/caf%E9%5C.md", SCHEMES)
            .unwrap()
            .unwrap();
        assert_eq!(path.as_os_str().as_bytes(), b"/x/caf\xE9\\.md");
    }

    fn not(name: &str, why: WhyNot) -> NotOpened {
        let name = (!name.is_empty()).then(|| name.to_owned());
        NotOpened { name, why }
    }

    #[test]
    fn an_address_that_names_no_file_here_is_refused_and_opens_nothing() {
        use WhyNot::{Damaged, Elsewhere};
        let folder = paddock_testkit::tempdir();
        let own = |rest: &str| {
            let path = folder.path().join("a");
            format!("{}{rest}", url::Url::from_file_path(path).unwrap())
        };
        let more = Damaged("it has more than a path");
        let character = Damaged("it holds a character that an address can't have");
        for (bad, name, why) in [
            ("file://server/x.md", "x.md", Elsewhere),
            (
                "smb://me:secret@nas/share/my%20notes.md",
                "my notes.md",
                Elsewhere,
            ),
            ("SFTP://nas/films/", "films", Elsewhere),
            ("https://me:secret@example.com", "example.com", Elsewhere),
            ("file://[x", "[x", Damaged("it can't be read")),
            ("pitwall://me:secret@host/", "host", WhyNot::NoLink),
            // Where a password may reach into what follows, nothing of the address is shown.
            ("https://me:pa#ss@example.com", "", Elsewhere),
            ("smb://me:pa/ss@nas", "", Elsewhere),
            ("smb://me:pa?ss@nas/a.md", "", Elsewhere),
            ("smb:///", "", Elsewhere),
            ("smb:///me:secret@nas", "", Elsewhere),
            ("smb:/me:secret@nas", "", Elsewhere),
            ("smb:/share/a.md", "a.md", Elsewhere),
            ("smb://nas/a@b.md", "a@b.md", Elsewhere),
            (&own("?b"), "a", more),
            (&own("#b"), "a", more),
            (&own("%00"), "a\0", Damaged("its path holds a zero byte")),
            (&own("\nb"), "ab", character),
        ] {
            let not = not(name, why);
            assert_eq!(parse_address(bad, SCHEMES), Some(Err(not.clone())), "{bad}");
            let only = LaunchArgs {
                not_opened: vec![not],
                ..LaunchArgs::default()
            };
            assert_eq!(parse_args(args(&[bad]), None, SCHEMES), only, "{bad}");
        }
        let bad = parse_address(&own("\\b"), SCHEMES).unwrap().unwrap_err();
        assert_eq!(bad.why, character);
    }

    #[test]
    fn hostile_links_are_refused() {
        let long = format!("pitwall://x/{}", "a".repeat(MAX_LINK_LEN));
        let params = format!(
            "pitwall://x?{}",
            (0..=MAX_LINK_PARAMS)
                .map(|i| format!("k{i}=v"))
                .collect::<Vec<_>>()
                .join("&")
        );
        for bad in [
            long.as_str(),
            "pitwall://x/\u{7}",
            "pitwall://user:secret@host/",
            "pitwall://user@host/",
            "pitwall://[bad",
            params.as_str(),
            "no-colon",
            "other://x",
        ] {
            assert_eq!(parse_link(bad, SCHEMES), None, "{bad}");
        }
        assert!(parse_link("pitwall:", SCHEMES).is_some_and(|l| l.host.is_empty()));
    }

    #[test]
    fn existing_keeps_real_paths_only() {
        let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let found = existing(&[here.join("src"), PathBuf::from("/does/not/exist")]);
        assert_eq!(found.len(), 1);
        assert!(Path::new(&found[0]).is_absolute());
    }

    #[test]
    fn what_is_not_there_says_so_and_so_does_what_cannot_be_read() {
        let folder = paddock_testkit::tempdir();
        std::fs::write(folder.path().join("a.md"), "").unwrap();
        let ask = |name: &str| real(&[folder.path().join(name)]).next().unwrap();
        assert_eq!(ask("b.md"), Err(not("b.md", WhyNot::Missing)));
        assert!(ask("a.md").is_ok());
        // No system takes such a name, so none can say whether it is there.
        assert_eq!(ask("c\0"), Err(not("c\0", WhyNot::Unreachable)));
    }

    #[test]
    fn plans_per_setting() {
        use OpenFilesIn::*;
        let busy = || {
            Some(Target {
                label: "w-2".into(),
                pristine: false,
            })
        };
        let empty = || {
            Some(Target {
                label: "main".into(),
                pristine: true,
            })
        };
        let p = || req(&["/a"], 0);
        assert_eq!(
            plan(p(), false, NewWindow, busy(), true),
            OpenPlan::NewWindow(p())
        );
        assert_eq!(
            plan(p(), false, CurrentWindow, busy(), true),
            OpenPlan::OpenIn("w-2".into(), p())
        );
        assert_eq!(
            plan(req(&["/a"], 1), false, Ask, busy(), true),
            OpenPlan::Ask {
                label: "w-2".into(),
                paths: vec!["/a".into()],
                links: req(&[], 1).links
            }
        );
        assert_eq!(
            plan(p(), false, NewWindow, empty(), true),
            OpenPlan::OpenIn("main".into(), p()),
            "an empty window is reused"
        );
        assert_eq!(
            plan(p(), true, CurrentWindow, empty(), true),
            OpenPlan::NewWindow(p()),
            "--new-window"
        );
        assert_eq!(
            plan(OpenRequest::default(), false, Ask, busy(), true),
            OpenPlan::Reveal("w-2".into())
        );
        assert_eq!(
            plan(OpenRequest::default(), true, Ask, busy(), true),
            OpenPlan::NewWindow(OpenRequest::default())
        );
        assert_eq!(
            plan(p(), false, CurrentWindow, None, true),
            OpenPlan::NewWindow(p()),
            "no window left (tray)"
        );
        assert_eq!(
            plan(req(&[], 2), false, NewWindow, busy(), true),
            OpenPlan::OpenIn("w-2".into(), req(&[], 2)),
            "links never ask and never open a window"
        );
        assert_eq!(
            plan(p(), true, NewWindow, busy(), false),
            OpenPlan::OpenIn("w-2".into(), p()),
            "a single-window app uses its window"
        );
        for k in [
            plan(p(), false, Ask, busy(), true),
            OpenPlan::Reveal("x".into()),
        ] {
            assert!(["ask", "reveal"].contains(&k.kind()));
        }
        assert_eq!(OpenPlan::NewWindow(p()).kind(), "new-window");
        assert_eq!(OpenPlan::OpenIn("x".into(), p()).kind(), "current-window");
    }

    #[test]
    fn requests_merge_within_the_caps_and_names_hide_folders() {
        let mut a = req(&["/a"], 1);
        a.extend(req(&["/b"], 1));
        assert_eq!((a.paths.len(), a.links.len()), (2, 2));
        let mut full = OpenRequest {
            paths: vec!["/p".into(); MAX_PATHS],
            links: req(&[], MAX_LINKS).links,
        };
        full.extend(req(&["/c"], 1));
        assert_eq!((full.paths.len(), full.links.len()), (MAX_PATHS, MAX_LINKS));
        assert_eq!(
            names(&["/logs/a.log".into(), "/".into()]),
            ["a.log".to_string(), "/".to_string()]
        );
        assert!(OpenRequest::default().is_empty() && !a.is_empty());
    }
}
