//! What to download, parsed once at the edge: the URL (with its host for the per-host caps), where the file goes, the pinned
//! checksum and size, and the size limit.

use crate::error::DownloadError;
use crate::resume::ResumeState;
use crate::transport::Header;
use paddock_env::{There, known, shown_address, shown_host, there};
use std::fmt;
use std::path::{Path, PathBuf};

/// Most headers a request carries.
pub const MAX_HEADERS: usize = 16;

/// Longest URL a request accepts.
pub const MAX_URL_LEN: usize = 8 * 1024;

/// A SHA-256 digest. Parsed from 64 hex digits (either case); shown as lower-case hex.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Sha256Digest(pub [u8; 32]);

impl Sha256Digest {
    /// Parses 64 hex digits.
    pub fn from_hex(text: &str) -> Result<Self, DownloadError> {
        let t = text.trim().as_bytes();
        let bad = || {
            DownloadError::InvalidRequest(format!(
                "'{}' is not a SHA-256 checksum (64 hex digits)",
                text.trim()
            ))
        };
        if t.len() != 64 {
            return Err(bad());
        }
        let mut out = [0u8; 32];
        for (i, [h, l]) in t.as_chunks::<2>().0.iter().enumerate() {
            let hi = (*h as char).to_digit(16).ok_or_else(bad)?;
            let lo = (*l as char).to_digit(16).ok_or_else(bad)?;
            out[i] = (hi * 16 + lo) as u8;
        }
        Ok(Sha256Digest(out))
    }

    /// Lower-case hex.
    pub fn to_hex(&self) -> String {
        paddock_jobs::hex(&self.0)
    }
}

impl fmt::Display for Sha256Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl fmt::Debug for Sha256Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Sha256Digest({})", self.to_hex())
    }
}

/// How the downloaded bytes are checked before the file appears under its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Integrity {
    /// The file must have this SHA-256; anything else is deleted and reported as [`DownloadError::ChecksumMismatch`].
    Sha256(Sha256Digest),
    /// No checksum is known in advance (the caller checks a signature, say): the digest is returned for the caller to check.
    Unpinned,
}

/// One file to download. Built with [`Request::new`], which refuses a URL that is not `http`/`https`, too long or without a host,
/// and a destination without a file name.
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    url: String,
    host: Host,
    dest: PathBuf,
    integrity: Integrity,
    size: Option<u64>,
    max_bytes: Option<u64>,
    headers: Vec<Header>,
}

/// What a stopped download left that a run of the same request would continue from ([`Request::resumable`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resumable {
    /// Leading bytes that are written and hashed, and will not be fetched again.
    pub bytes: u64,
    /// The size of the whole file as the host reported it.
    pub size: u64,
}

/// The address without its login and query.
impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("url", &shown_address(&self.url))
            .field("dest", &self.dest)
            .field("integrity", &self.integrity)
            .field("size", &self.size)
            .field("max_bytes", &self.max_bytes)
            .field("headers", &self.headers)
            .finish_non_exhaustive()
    }
}

impl Request {
    pub fn new(
        url: &str,
        dest: impl Into<PathBuf>,
        integrity: Integrity,
    ) -> Result<Self, DownloadError> {
        let dest = dest.into();
        let host = Host::of(url)?;
        if dest.file_name().is_none() {
            return Err(DownloadError::InvalidRequest(format!(
                "'{}' does not name a file",
                dest.display()
            )));
        }
        Ok(Request {
            url: url.to_string(),
            host,
            dest,
            integrity,
            size: None,
            max_bytes: None,
            headers: Vec::new(),
        })
    }

    /// Adds a request header, sent with every request of the download (the probe, range requests and the stream): an
    /// `Authorization` token for a private release, an `Accept`. Not sent to another host after a redirect. Refuses a bad name or
    /// value and the headers the downloader owns (`Range`, `If-Range`, `Accept-Encoding`, `Host`, framing, `Proxy-Authorization`).
    /// Values are never shown by `Debug` or in an error. A repeated name is sent twice.
    pub fn header(mut self, name: &str, value: &str) -> Result<Self, DownloadError> {
        if self.headers.len() >= MAX_HEADERS {
            return Err(DownloadError::InvalidRequest(format!(
                "a request takes at most {MAX_HEADERS} added headers"
            )));
        }
        self.headers.push(Header::new(name, value)?);
        Ok(self)
    }

    /// The headers added with [`header`](Self::header).
    pub fn headers(&self) -> &[Header] {
        &self.headers
    }

    /// Whether a run of this request would continue a stopped download rather than start over: the partial file and its saved
    /// state (`<name>.part` and `<name>.part.json`) exist, the state is readable and the partial file holds the prefix it
    /// promises. `None` for a fresh start. The host is not asked: a changed file is still detected when the download connects
    /// (it then starts over), so this says "there is something to continue", for a "Resume" button or the text beside it.
    pub fn resumable(&self) -> Option<Resumable> {
        const NOT_KNOWN: &str = "Whether a stopped download can go on is not known";
        let state = known(NOT_KNOWN, ResumeState::load(&self.resume_path())).flatten()?;
        let len = match there(self.part_path().metadata()) {
            There::Yes(found) => found.len(),
            There::No => return None,
            There::NotKnown(why) => return known(NOT_KNOWN, Err(why)),
        };
        (state.hashed > 0
            && len >= state.hashed
            && self.pinned_size().is_none_or(|n| n == state.size))
        .then_some(Resumable {
            bytes: state.hashed,
            size: state.size,
        })
    }

    /// Pins the size: a server that reports another size is refused before anything is written.
    pub fn size(mut self, bytes: u64) -> Self {
        self.size = Some(bytes);
        self
    }

    /// Lowers (or raises) the size limit of [`Config::max_bytes`](crate::Config::max_bytes) for this file.
    pub fn max_bytes(mut self, bytes: u64) -> Self {
        self.max_bytes = Some(bytes);
        self
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// The host key of the per-host caps: lower-case host and port, without user info.
    pub fn host(&self) -> &str {
        &self.host.key
    }

    pub(crate) fn named_host(&self) -> &Host {
        &self.host
    }

    pub fn dest(&self) -> &Path {
        &self.dest
    }

    pub fn integrity(&self) -> Integrity {
        self.integrity
    }

    pub fn pinned_size(&self) -> Option<u64> {
        self.size
    }

    pub(crate) fn limit(&self, default: u64) -> u64 {
        self.max_bytes.unwrap_or(default)
    }

    /// The partial file next to the destination (`<name>.part`); it becomes the destination by one rename.
    pub fn part_path(&self) -> PathBuf {
        with_suffix(&self.dest, ".part")
    }

    /// What a resumable download remembers (`<name>.part.json`).
    pub fn resume_path(&self) -> PathBuf {
        with_suffix(&self.dest, ".part.json")
    }
}

fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(suffix);
    s.into()
}

/// The host of an address: the key that the caps count, and the words that a message shows. They differ where it is not clear where a login
/// ends: the key may then hold a part of it.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Host {
    pub(crate) key: String,
    pub(crate) shown: String,
}

impl Host {
    pub(crate) fn of(url: &str) -> Result<Host, DownloadError> {
        Ok(Host {
            key: host_of(url)?,
            shown: shown(url),
        })
    }
}

/// The host of `url` for a message, or "the server" when it is not clear where a login ends.
pub(crate) fn shown(url: &str) -> String {
    shown_host(url).map_or_else(|| "the server".into(), |h| h.to_ascii_lowercase())
}

/// The host key of `url`: `host[:port]` in lower case, without user info, as the parser of the request reads it (what may be shown of an
/// address is another question, [`shown_address`]). Refuses other schemes, control characters and spaces, URLs over [`MAX_URL_LEN`], a
/// missing host and a port that is no number.
pub fn host_of(url: &str) -> Result<String, DownloadError> {
    let bad = |why: &str| {
        DownloadError::InvalidRequest(format!("cannot download '{}': {why}", shown_address(url)))
    };
    if url.len() > MAX_URL_LEN {
        return Err(bad("the address is too long"));
    }
    if url.chars().any(|c| c.is_control() || c == ' ') {
        return Err(bad("the address contains spaces or control characters"));
    }
    let lower = url.to_ascii_lowercase();
    if !["https://", "http://"].iter().any(|s| lower.starts_with(s)) {
        return Err(bad("only http and https addresses can be downloaded"));
    }
    let uri: uri::Uri = lower
        .parse()
        .map_err(|e| bad(&format!("it is no valid address: {e}")))?;
    let authority = uri.authority().filter(|a| !a.host().is_empty());
    let authority = authority.ok_or_else(|| bad("the address has no host"))?;
    let host = authority.host();
    let whole = authority.as_str();
    let past_login = whole.rsplit_once('@').map_or(whole, |(_, rest)| rest);
    match past_login.strip_prefix(host) {
        Some("" | ":") => Ok(host.to_string()),
        Some(port) if port[1..].parse::<u16>().is_ok() => Ok(format!("{host}{port}")),
        _ => Err(bad(
            "the port is no number (in a password, write / as %2F, ? as %3F, # as %23 and @ as %40)",
        )),
    }
}
