//! The format readers: each walks its archive and hands every entry to the [`Writer`].

use crate::control::Control;
use crate::error::{ArchiveError, Result, io};
#[cfg(feature = "zip")]
use crate::limits;
#[cfg(feature = "xz")]
use crate::options::Limits;
use crate::options::Options;
#[cfg(feature = "xz")]
use crate::unxz::{Stopped, Unxz};
use crate::writer::{Cap, Kind, Report, Writer};
use std::cell::Cell;
use std::fs::File;
#[cfg(feature = "xz")]
use std::io::Write;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::rc::Rc;

/// An archive format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// `.zip`
    Zip,
    /// `.tar`
    Tar,
    /// `.tar.gz`, `.tgz`
    TarGz,
    /// `.tar.xz`
    TarXz,
}

impl Format {
    /// Recognises the format from the file's first bytes (the name is not trusted: a download may be misnamed).
    pub fn sniff(path: &Path) -> Result<Format> {
        let mut f = std::fs::File::open(path).map_err(io("open", path))?;
        let mut head = [0u8; 6];
        let n = read_up_to(&mut f, &mut head).map_err(io("read", path))?;
        let head = &head[..n];
        if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
            return Ok(Format::Zip);
        }
        if head.starts_with(&[0x1f, 0x8b]) {
            return Ok(Format::TarGz);
        }
        if head.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0]) {
            return Ok(Format::TarXz);
        }
        let mut magic = [0u8; 5];
        f.seek(SeekFrom::Start(257)).map_err(io("read", path))?;
        if read_up_to(&mut f, &mut magic).map_err(io("read", path))? == 5 && &magic == b"ustar" {
            return Ok(Format::Tar);
        }
        Err(ArchiveError::Unsupported(format!(
            "{} is not a .zip, .tar, .tar.gz or .tar.xz archive. Download it again, or pick one of those.",
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("the file")
        )))
    }
}

fn read_up_to(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// Counts the bytes pulled through it: the compressed position, which is what progress measures for streams.
struct Counting<R> {
    inner: R,
    pos: Rc<Cell<u64>>,
}

impl Counting<File> {
    fn open(path: &Path) -> Result<Self> {
        Ok(Counting {
            inner: File::open(path).map_err(io("open", path))?,
            pos: Rc::default(),
        })
    }
}

impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.pos.set(self.pos.get() + n as u64);
        Ok(n)
    }
}

/// Reports progress that never goes backwards.
struct Monotonic<'a> {
    ctl: &'a dyn Control,
    last: Cell<u64>,
}

impl<'a> Monotonic<'a> {
    fn new(ctl: &'a dyn Control) -> Self {
        Monotonic {
            ctl,
            last: Cell::new(0),
        }
    }

    fn set(&self, done: u64) {
        if done > self.last.get() {
            self.last.set(done);
            self.ctl.progress(done);
        }
    }
}

/// Unpacks `archive` (of `format`) into the existing, empty folder `root`.
pub(crate) fn read_into(
    archive: &Path,
    format: Format,
    root: &Path,
    opts: &Options,
    ctl: &dyn Control,
) -> Result<Report> {
    let len = std::fs::metadata(archive)
        .map_err(io("read", archive))?
        .len();
    let cap = Cap::new(&opts.limits, len);
    let to = Target {
        root,
        opts,
        ctl,
        cap,
    };
    match format {
        #[cfg(feature = "zip")]
        Format::Zip => zip_into(archive, root, opts, ctl, cap),
        Format::Tar => {
            let mut packed = Counting::open(archive)?;
            let pos = packed.pos.clone();
            tar_into(&mut packed, &pos, len, to)
        }
        Format::TarGz => {
            let packed = Counting::open(archive)?;
            let pos = packed.pos.clone();
            tar_into(&mut flate2::read::GzDecoder::new(packed), &pos, len, to)
        }
        #[cfg(feature = "xz")]
        Format::TarXz => {
            // Tar adds a 512-byte header per entry and padding on top of the content.
            let around = (opts.limits.max_entries as u64)
                .saturating_mul(1024)
                .saturating_add(1024);
            let whole = Cap {
                bytes: cap.bytes.saturating_add(around),
                ..cap
            };
            let packed = Counting::open(archive)?;
            let pos = packed.pos.clone();
            let stopped = Stopped::default();
            let mut content = Unxz::new(
                BufReader::new(packed),
                archive.to_path_buf(),
                whole,
                ctl,
                stopped.clone(),
            );
            let done = tar_into(&mut content, &pos, len, to);
            if let Some(why) = stopped.take() {
                return Err(why);
            }
            let report = done?;
            // Behind the last entry stands the checksum of everything before it.
            let mut buf = vec![0; 64 * 1024];
            while content.more(&mut buf)? > 0 {}
            Ok(report)
        }
        #[cfg(not(all(feature = "xz", feature = "zip")))]
        other => Err(ArchiveError::Unsupported(format!(
            "this program does not read archives of the kind {other:?}"
        ))),
    }
}

/// Writes what the `.xz` file `archive` holds into `out`, at most `cap` bytes of it. Returns how many they were.
#[cfg(feature = "xz")]
pub(crate) fn xz_into(
    archive: &Path,
    limits: &Limits,
    out: &mut File,
    dest: &Path,
    ctl: &dyn Control,
) -> Result<u64> {
    let len = std::fs::metadata(archive)
        .map_err(io("read", archive))?
        .len();
    let cap = Cap::new(limits, len).or_file(limits);
    ctl.phase("unpack", "Unpacking", Some(len));
    let packed = Counting::open(archive)?;
    let pos = packed.pos.clone();
    let progress = Monotonic::new(ctl);
    let name = archive.to_path_buf();
    let mut content = Unxz::new(BufReader::new(packed), name, cap, ctl, Stopped::default());
    let mut buf = vec![0; 64 * 1024];
    let mut written = 0;
    loop {
        let n = content.more(&mut buf)?;
        if n == 0 {
            progress.set(len);
            return Ok(written);
        }
        out.write_all(&buf[..n]).map_err(io("write", dest))?;
        written += n as u64;
        progress.set(pos.get().min(len));
    }
}

/// Where the entries of an archive go, and what holds for them.
struct Target<'a> {
    root: &'a Path,
    opts: &'a Options,
    ctl: &'a dyn Control,
    cap: Cap,
}

/// Unpacks the tar that `content` reads. `pos` counts what was read of the archive, which has `len` bytes.
fn tar_into(content: &mut dyn Read, pos: &Cell<u64>, len: u64, to: Target<'_>) -> Result<Report> {
    let Target {
        root,
        opts,
        ctl,
        cap,
    } = to;
    ctl.phase("unpack", "Unpacking", Some(len));
    let progress = Monotonic::new(ctl);
    let mut tar = tar::Archive::new(BufReader::new(content));
    let mut w = Writer::new(root, opts, ctl, cap);
    let corrupt = |e: std::io::Error| ArchiveError::Corrupt(e.to_string());
    for entry in tar.entries().map_err(corrupt)? {
        let mut entry = entry.map_err(corrupt)?;
        let raw = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        let t = entry.header().entry_type();
        let exec = match entry.header().mode() {
            Ok(mode) => mode & 0o111 != 0,
            Err(why) => {
                w.modes.add(|| {
                    format!(
                        "whether {raw:?} is a program is not known ({why}): it is unpacked as a plain file"
                    )
                });
                false
            }
        };
        let link = |e: &mut tar::Entry<'_, _>| {
            e.link_name_bytes()
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default()
        };
        let kind = if t.is_file() {
            Kind::File
        } else if t.is_dir() {
            Kind::Dir
        } else if t.is_symlink() {
            Kind::Symlink(link(&mut entry))
        } else if t.is_hard_link() {
            Kind::Hardlink(link(&mut entry))
        } else {
            Kind::Other
        };
        let size = entry.size();
        w.entry(&raw, kind, exec, size, &mut entry)?;
        progress.set(pos.get().min(len));
    }
    let report = w.finish()?;
    progress.set(len);
    Ok(report)
}

#[cfg(feature = "zip")]
fn zip_into(
    archive: &Path,
    root: &Path,
    opts: &Options,
    ctl: &dyn Control,
    cap: Cap,
) -> Result<Report> {
    let corrupt = |e: zip::result::ZipError| ArchiveError::Corrupt(e.to_string());
    let file = std::fs::File::open(archive).map_err(io("open", archive))?;
    let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(corrupt)?;
    if zip.len() > opts.limits.max_entries {
        return Err(limits::entries(opts.limits.max_entries as u64));
    }
    let mut total = 0u64;
    for i in 0..zip.len() {
        total = total.saturating_add(zip.by_index_raw(i).map_err(corrupt)?.size());
    }
    ctl.phase("unpack", "Unpacking", Some(total));
    let progress = Monotonic::new(ctl);
    let mut w = Writer::new(root, opts, ctl, cap);
    let mut done = 0u64;
    for i in 0..zip.len() {
        let mut e = zip.by_index(i).map_err(corrupt)?;
        let raw = e.name().map_err(corrupt)?.into_owned();
        let size = e.size();
        let exec = e.unix_mode().is_some_and(|m| m & 0o111 != 0);
        let kind = if e.is_dir() {
            Kind::Dir
        } else if e.is_symlink() {
            let mut target = String::new();
            (&mut e)
                .take(4096)
                .read_to_string(&mut target)
                .map_err(|x| ArchiveError::Corrupt(x.to_string()))?;
            Kind::Symlink(target)
        } else {
            Kind::File
        };
        w.entry(&raw, kind, exec, size, &mut e)?;
        done = done.saturating_add(size);
        progress.set(done.min(total));
    }
    let report = w.finish()?;
    progress.set(total);
    Ok(report)
}
