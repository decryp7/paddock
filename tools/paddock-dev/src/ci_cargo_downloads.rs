//! Cargo's downloaded crates and registry index, kept between the jobs of one Linux CI lane (docs/kept-folders.toml, entry
//! `cargo-downloads`; ADR 0111, ADR 0115).
//!
//! Every Linux job runs in a fresh container, so it downloaded the same 300 to 540 crates again (CI runs 11293 and 11297: 2 to 8 s
//! a job, 128 to 147 s summed over a run). A host runner keeps `~/.cargo` and downloads nothing. This keeps the two folders Cargo
//! fills with downloads, `registry/index` and `registry/cache`, in a folder of the lane the job already holds, and links the
//! container's `$CARGO_HOME/registry/{index,cache}` to it. `registry/src` (the unpacked sources) and git checkouts stay in the job.
//!
//! **Per lane, not one folder for every lane.** ADR 0111 says no writable folder is shared between concurrent CI lanes; Cargo's
//! package-cache lock would make a shared one safe ("Cargo will place a lock on the package cache while downloading",
//! <https://doc.rust-lang.org/cargo/guide/cargo-home.html>, "Caching the Cargo home in CI"), but the lane's own folder needs no lock
//! at all and costs only one warm-up download per lane. Cargo's documentation names exactly these two folders as what a CI cache
//! keeps (`registry/index/`, `registry/cache/`, and `git/db/`), and `registry/src` as what it must not keep.
//!
//! **The folder is Cargo's own layout** (`<dir>/registry/index/<registry>-<hash>/…`, `<dir>/registry/cache/<registry>-<hash>/<name>-<version>.crate`),
//! so a later layer that fills it from elsewhere (a local disk layer of a package cache, keyed by lockfile hash) writes exactly what
//! Cargo reads: one location, named by [`lane_cargo_dir`], and no second copy.
//!
//! The folder lives beside the lane's sccache folder, never inside it: sccache's LRU evicts any file below `SCCACHE_DIR` (ADR 0111,
//! earlier instance 4). It is cleared whole when it is over [`CAP_BYTES`] at the start of a job; Cargo fetches again what it needs.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::look::listing;
use paddock_env::{There, there};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The size above which a lane's kept downloads are cleared at the start of a job. A lockfile closure of this repository's
/// workspaces is a few hundred crates (about 100 to 200 MB of `.crate` files and the sparse index entries); the cap is far above that
/// and below what a lane that has seen many lockfile generations would grow to (every version of every crate ever fetched is kept).
pub const CAP_BYTES: u64 = 3 << 30;

/// The most entries read when sizing the folder: a bound against a runaway folder, not a measure of a normal one.
const ENTRY_BUDGET: u32 = 500_000;

/// The two folders of Cargo's registry that hold downloads, relative to `registry/`.
pub const KEPT: [&str; 2] = ["index", "cache"];

/// The folder of lane `lane` on the kept `mount` (`<mount>/cargo-<lane>`): the one place that names it. A sibling of the lane's
/// sccache folder ([`crate::ci_setup_rust::lane_sccache_dir`]), never below it.
pub fn lane_cargo_dir(mount: &str, lane: &str) -> String {
    format!("{mount}/cargo-{lane}")
}

/// What the folder held when the job took it, and what was done about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// No crate was kept: this job downloads, and fills the folder for the next one.
    Miss,
    /// Crates were kept: Cargo reads them and downloads only what the lockfile has beyond them.
    Hit,
    /// The folder was over the cap and was cleared whole; this job downloads.
    Cleared,
}

impl Outcome {
    /// The word of the log line.
    pub fn word(&self) -> &'static str {
        match self {
            Outcome::Miss => "miss",
            Outcome::Hit => "hit",
            Outcome::Cleared => "cleared",
        }
    }
}

/// The numbers and the outcome of one [`keep`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// What the folder held at the start of the job.
    pub outcome: Outcome,
    /// `.crate` files in `registry/cache` at the start of the job (before a clear).
    pub crates: u64,
    /// Bytes of the whole kept folder at the start of the job (before a clear).
    pub bytes: u64,
    /// `.crate` files the job had already downloaded into its own container folder (a `./dev` built from source before this step) and
    /// that were moved into the kept folder, so that the next job has them too.
    pub adopted: u64,
    /// What [`verify_crates`] found in the kept folder after the link: crates whose hash is the lockfile's, those removed for a wrong
    /// hash, and those removed because no lockfile of the checkout names them.
    pub verified: Verified,
    /// Milliseconds the check of the kept crates took (purge, adoption and hashing).
    pub verify_ms: u128,
}

impl Report {
    /// The one fixed log line, in the shape of `cache-report:` (`key=value` words), for the job log and for a later reader.
    pub fn line(&self, lane: &str, dir: &str) -> String {
        format!(
            "cargo-downloads: lane={lane} outcome={} crates={} mb={} adopted={} verified={} bad={} unnamed={} verify_ms={} cap_mb={} dir={dir}",
            self.outcome.word(),
            self.crates,
            self.bytes / 1_000_000,
            self.adopted,
            self.verified.ok,
            self.verified.bad,
            self.verified.unnamed,
            self.verify_ms,
            CAP_BYTES / 1_000_000,
        )
    }

    /// The job-summary line.
    pub fn summary(&self, lane: &str) -> String {
        let what = match &self.outcome {
            Outcome::Miss => "miss: nothing kept yet, this job downloads and fills it".to_string(),
            Outcome::Hit => "hit: Cargo reads the kept crates and downloads only what is new".to_string(),
            Outcome::Cleared => format!("cleared: it was over {} MB", CAP_BYTES / 1_000_000),
        };
        format!(
            "- cargo downloads (lane {lane}): {what}; {} crates, {} MB at the start; {} crates this job had already downloaded were added; \
             {} crates match their lockfile's hash, {} removed for a wrong hash, {} removed because no lockfile names them",
            self.crates,
            self.bytes / 1_000_000,
            self.adopted,
            self.verified.ok,
            self.verified.bad,
            self.verified.unnamed
        )
    }
}

/// Keeps Cargo's downloads of `cargo_home` in `kept` (a folder of the lane on `mount`). In this order, so that a failure leaves the job
/// exactly as it was (no link, its own folders untouched, the job downloads into its container): (1) measure the folder and clear it
/// when it is over `cap`; (2) make `kept/registry/{index,cache}` real folders and remove every entry in them that is not a regular file
/// or a real folder ([`purge_non_regular`]); (3) copy into them what the job's own Cargo already downloaded (`./dev` built from source
/// runs before this step) and the lane lacks; (4) hold every kept `.crate` against the lockfile hashes ([`verify_crates`]); (5) only
/// then make `cargo_home/registry/{index,cache}` links to them, removing the job's real folders through [`crate::safe_remove`] (their
/// files are in the kept folder by now). `home` is the user's home, which a removal refuses to reach.
pub fn keep(mount: &Path, kept: &Path, cargo_home: &Path, cap: u64, home: Option<&Path>, expected: &Checksums) -> Result<Report, String> {
    keep_bounded(mount, kept, cargo_home, cap, home, expected, ENTRY_BUDGET)
}

/// [`keep`] with its own bound on the entries read (a test makes it small to make that fail).
pub fn keep_bounded(
    mount: &Path,
    kept: &Path,
    cargo_home: &Path,
    cap: u64,
    home: Option<&Path>,
    expected: &Checksums,
    entries: u32,
) -> Result<Report, String> {
    let started = std::time::Instant::now();
    let registry = kept.join("registry");
    // A link planted where the lane's folder or its `registry` belongs is replaced first (never followed): measuring or clearing through
    // it would reach what it points at, and a link left there would turn this lane's cache off for good.
    let mut purged = 0;
    for dir in [kept.to_path_buf(), registry.clone()] {
        purged += ensure_real_dir(&dir)?;
    }
    // What a clearing that was stopped left: a lane that stays under its cap would keep it for ever.
    let rest = crate::safe_remove::going(&registry);
    crate::safe_remove::remove_in_mount(mount, &rest, home).map_err(|e| format!("could not clear {} ({e})", rest.display()))?;
    let (crates, bytes) = measure(&registry, entries)?;
    let mut outcome = if crates > 0 { Outcome::Hit } else { Outcome::Miss };
    if bytes > cap {
        crate::safe_remove::remove_in_mount(mount, &registry, home).map_err(|e| format!("could not clear {} ({e})", registry.display()))?;
        outcome = Outcome::Cleared;
    }
    // A link is never followed: one where a folder of the lane belongs (a planted one) is removed, then the folder is made.
    for dir in [registry.join("index"), registry.join("cache")] {
        purged += ensure_real_dir(&dir)?;
    }
    purged += purge_non_regular(&registry)?;
    let jobs_registry = cargo_home.join("registry");
    std::fs::create_dir_all(&jobs_registry).map_err(|e| format!("cannot make {}: {e}", jobs_registry.display()))?;
    let mut adopted = 0;
    for name in KEPT {
        let own = jobs_registry.join(name);
        // Refused before anything is copied or linked: a file where a folder or a link belongs is not ours to remove.
        let there_is = match there(std::fs::symlink_metadata(&own)) {
            There::Yes(m) => Some(m.file_type()),
            There::No => None,
            There::NotKnown(e) => return Err(cannot_read(&own)(e)),
        };
        if there_is.is_some_and(|t| !t.is_dir() && !t.is_symlink()) {
            return Err(format!("{} is a file, not a folder or a link", own.display()));
        }
        if there_is.is_some_and(|t| t.is_dir()) {
            let mut budget = entries;
            adopted += adopt(&own, &registry.join(name), &mut budget)
                .map_err(|e| format!("cannot copy {} into {}: {e}", own.display(), registry.join(name).display()))?;
        }
    }
    // Cargo does not look at a `.crate` it finds in `registry/cache` again: a file a cancelled job left cut short, or one a build script of
    // a branch run wrote, would be built from as it is by every later job of the lane (ER-51: a kept folder never turns an untrusted
    // entry into a trusted one). Each file is held against the hash the lockfiles of the checkout name before any build reads it.
    let mut verified = verify_crates_bounded(&registry.join("cache"), expected, entries)?;
    verified.bad += purged;
    for name in KEPT {
        link(&jobs_registry.join(name), &registry.join(name), cargo_home, home)?;
    }
    Ok(Report {
        outcome,
        crates,
        bytes,
        adopted,
        verified,
        verify_ms: started.elapsed().as_millis(),
    })
}

/// The sentence for something that can't be read.
fn cannot_read(path: &Path) -> impl Fn(std::io::Error) -> String + '_ {
    move |why| format!("cannot read {}: {why}", path.display())
}

/// Makes `dir` a real folder: a link or a file at its place is removed (the link itself, never what it points to). Returns how many
/// entries it removed (0 or 1).
fn ensure_real_dir(dir: &Path) -> Result<u64, String> {
    let removed = match std::fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() => 0,
        Ok(_) => {
            std::fs::remove_file(dir).map_err(|e| format!("cannot remove {} (not a real folder): {e}", dir.display()))?;
            1
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
        Err(e) => return Err(cannot_read(dir)(e)),
    };
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    Ok(removed)
}

/// The one walk of a kept folder: removes every entry below `dir` that is neither a regular file nor a real folder (a symbolic link,
/// whether it points at a file, a folder or nothing; a socket; a device), and returns how many. The entry itself is removed and never
/// followed, so what a link points at is not touched; real folders are entered, links to folders are not. Bounded; a folder that cannot
/// be read or an entry that cannot be removed is an error: nothing unchecked stays.
pub fn purge_non_regular(dir: &Path) -> Result<u64, String> {
    let mut removed = 0;
    let mut budget = ENTRY_BUDGET;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in listing(&d).map_err(cannot_read(&d))? {
            if budget == 0 {
                return Err(format!("{} holds more than {ENTRY_BUDGET} entries", dir.display()));
            }
            budget -= 1;
            let kind = e.file_type().map_err(cannot_read(&e.path()))?;
            if kind.is_dir() {
                stack.push(e.path());
            } else if !kind.is_file() {
                std::fs::remove_file(e.path())
                    .map_err(|err| format!("cannot remove {} (not a regular file): {err}", e.path().display()))?;
                removed += 1;
            }
        }
    }
    Ok(removed)
}

/// The hashes the lockfiles name, by the file name Cargo gives the crate: `<name>-<version>.crate` to every `checksum` of a registry
/// package of that name and version (a set: two lockfiles may name one version with the same hash, a private registry's crate has its own).
pub type Checksums = HashMap<String, HashSet<String>>;

/// Folders a search for lockfiles never enters: dependencies, build output and git's own.
const SKIPPED: [&str; 4] = ["node_modules", "target", ".git", "dist"];

/// The deepest folder below the workspace a lockfile is looked for in.
const LOCK_DEPTH: u32 = 8;

/// Reads every `Cargo.lock` below `workspace` (bounded) and returns the checksums they name and how many lockfiles were read. A lockfile
/// that does not parse is skipped, so the crates only it names count as unnamed (removed): never trusted for want of a reader.
///
/// # Errors
/// Not everything could be looked at, so which crates the lockfiles name is not known, and [`keep`] must not remove any of them.
pub fn lock_checksums(workspace: &Path) -> Result<(Checksums, usize), String> {
    lock_checksums_bounded(workspace, ENTRY_BUDGET)
}

/// [`lock_checksums`] with its own bound on the entries read (a test makes it small).
fn lock_checksums_bounded(workspace: &Path, entries: u32) -> Result<(Checksums, usize), String> {
    let mut out: Checksums = HashMap::new();
    let mut files = 0;
    let mut budget = entries;
    let mut stack: Vec<(PathBuf, u32)> = vec![(workspace.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        for e in listing(&dir).map_err(cannot_read(&dir))? {
            if budget == 0 {
                return Err(format!("{} holds more than {entries} entries", workspace.display()));
            }
            budget -= 1;
            let kind = e.file_type().map_err(cannot_read(&e.path()))?;
            let name = e.file_name();
            if kind.is_dir() {
                if depth < LOCK_DEPTH && !SKIPPED.iter().any(|s| name == *s) {
                    stack.push((e.path(), depth + 1));
                }
            } else if kind.is_file() && name == "Cargo.lock" {
                let text = std::fs::read(e.path()).map_err(cannot_read(&e.path()))?;
                files += usize::from(parse_lock(&String::from_utf8_lossy(&text), &mut out).is_some());
            }
        }
    }
    Ok((out, files))
}

/// Adds the registry packages of one lockfile's text to `out`; `None` when the text is not a lockfile.
fn parse_lock(text: &str, out: &mut Checksums) -> Option<()> {
    let table: toml::Table = text.parse().ok()?;
    // A lockfile of a workspace with no dependency has no `package` array at all.
    let Some(packages) = table.get("package").and_then(|p| p.as_array()) else {
        return Some(());
    };
    for package in packages {
        let get = |k: &str| package.get(k).and_then(|v| v.as_str());
        let (Some(name), Some(version), Some(source), Some(sum)) = (get("name"), get("version"), get("source"), get("checksum")) else {
            continue;
        };
        if source.starts_with("registry+") || source.starts_with("sparse+") {
            out.entry(format!("{name}-{version}.crate"))
                .or_default()
                .insert(sum.to_ascii_lowercase());
        }
    }
    Some(())
}

/// What [`verify_crates`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Verified {
    /// `.crate` files whose SHA-256 is one the lockfiles name for that file.
    pub ok: u64,
    /// Removed: the file's SHA-256 is none of the hashes named for it (cut short, replaced).
    pub bad: u64,
    /// Removed: no lockfile names the file, so it cannot be checked.
    pub unnamed: u64,
}

/// Holds every `<registry>/<name>-<version>.crate` below `cache` (Cargo's `registry/cache`) against `expected` and removes the ones that
/// do not match or that nothing names. One function for every kept package folder that Cargo reads (the shape a package cache keyed by
/// lockfile hash reuses). A file that cannot be read or removed is an error: nothing unverified is left in the folder.
pub fn verify_crates(cache: &Path, expected: &Checksums) -> Result<Verified, String> {
    verify_crates_bounded(cache, expected, ENTRY_BUDGET)
}

/// [`verify_crates`] with its own bound on the entries read (a test makes it small).
pub fn verify_crates_bounded(cache: &Path, expected: &Checksums, entries: u32) -> Result<Verified, String> {
    // A link named like a crate, or standing for a registry folder, is Cargo's to follow: it goes first, counted as a bad entry.
    let mut v = Verified {
        bad: purge_non_regular(cache)?,
        ..Verified::default()
    };
    let mut budget = entries;
    for registry in listing(cache).map_err(cannot_read(cache))? {
        let registry = registry.path();
        if !std::fs::symlink_metadata(&registry).map_err(cannot_read(&registry))?.is_dir() {
            continue;
        }
        for f in listing(&registry).map_err(cannot_read(&registry))? {
            let path = f.path();
            if budget == 0 {
                return Err(format!("{} holds more than {entries} entries", cache.display()));
            }
            budget -= 1;
            if !f.file_type().map_err(cannot_read(&path))?.is_file() || path.extension().is_none_or(|x| x != "crate") {
                continue;
            }
            let file_name = f.file_name().to_string_lossy().to_string();
            let remove = |why: &str| std::fs::remove_file(&path).map_err(|e| format!("cannot remove {} ({why}): {e}", path.display()));
            match expected.get(&file_name) {
                None => {
                    remove("no lockfile names it")?;
                    v.unnamed += 1;
                }
                Some(sums) => {
                    let sum = crate::ci_setup_rust::sha256_file(&path).map_err(cannot_read(&path))?;
                    if sums.contains(&sum) {
                        v.ok += 1;
                    } else {
                        remove("its hash is not the lockfile's")?;
                        v.bad += 1;
                    }
                }
            }
        }
    }
    Ok(v)
}

/// Makes `link` a symbolic link to `target`. A real folder at `link` is removed first (its files were copied into `target` already);
/// a link to another place is replaced.
fn link(link: &Path, target: &Path, cargo_home: &Path, home: Option<&Path>) -> Result<(), String> {
    match std::fs::symlink_metadata(link) {
        Ok(m) if m.file_type().is_symlink() => {
            if std::fs::read_link(link).map_err(cannot_read(link))? == target {
                return Ok(());
            }
            std::fs::remove_file(link).map_err(|e| format!("cannot replace the link {}: {e}", link.display()))?;
        }
        Ok(m) if m.is_dir() => {
            crate::safe_remove::remove_in_mount(cargo_home, link, home)
                .map_err(|e| format!("cannot remove {} after copying it ({e})", link.display()))?;
        }
        Ok(_) => return Err(format!("{} is a file, not a folder or a link", link.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(cannot_read(link)(e)),
    }
    symlink(target, link).map_err(|e| format!("cannot link {} to {}: {e}", link.display(), target.display()))
}

/// Copies what `to` lacks from the folder `from` (files only, links skipped, bounded), each file under a temporary name and then
/// renamed, so a half-copied file is never read as a crate. Returns the `.crate` files copied.
fn adopt(from: &Path, to: &Path, budget: &mut u32) -> std::io::Result<u64> {
    std::fs::create_dir_all(to)?;
    let mut crates = 0;
    for e in listing(from)? {
        // The caller removes `from` afterwards, so a part of it is not enough.
        if *budget == 0 {
            return Err(std::io::Error::other("it holds more entries than are looked at"));
        }
        *budget -= 1;
        let (src, dst) = (e.path(), to.join(e.file_name()));
        let kind = e.file_type()?;
        if kind.is_dir() {
            crates += adopt(&src, &dst, budget)?;
        } else if kind.is_file() {
            match there(std::fs::symlink_metadata(&dst)) {
                There::Yes(_) => continue,
                There::No => {}
                There::NotKnown(why) => return Err(why),
            }
            let part = dst.with_extension("adopting");
            std::fs::copy(&src, &part)?;
            std::fs::rename(&part, &dst)?;
            if dst.extension().is_some_and(|x| x == "crate") {
                crates += 1;
            }
        }
    }
    Ok(crates)
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn symlink(_target: &Path, _link: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other("kept Cargo downloads are for Linux CI lanes"))
}

/// `(.crate files in registry/cache, bytes of everything below registry)`; links are never followed and the walk is bounded.
/// A part of it would read as a small folder, and one that is over its cap would stay: so it is the whole size or an error.
fn measure(registry: &Path, entries: u32) -> Result<(u64, u64), String> {
    let mut budget = entries;
    let mut crates = 0;
    let mut bytes = 0;
    let mut stack: Vec<PathBuf> = vec![registry.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in listing(&dir).map_err(cannot_read(&dir))? {
            if budget == 0 {
                return Err(format!("{} holds more than {entries} entries", registry.display()));
            }
            budget -= 1;
            let m = std::fs::symlink_metadata(e.path()).map_err(cannot_read(&e.path()))?;
            if m.is_dir() {
                stack.push(e.path());
            } else if m.is_file() {
                bytes += m.len();
                if e.path().extension().is_some_and(|x| x == "crate") && e.path().strip_prefix(registry.join("cache")).is_ok() {
                    crates += 1;
                }
            }
        }
    }
    Ok((crates, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use sha2::{Digest, Sha256};

    #[cfg(unix)]
    /// The checksums a lockfile would name for crates made by `put` with these sizes: file name and byte count.
    fn named(items: &[(&str, usize)]) -> Checksums {
        let mut out = Checksums::new();
        for (file, n) in items {
            let sum: String = Sha256::digest(vec![b'x'; *n]).iter().map(|b| format!("{b:02x}")).collect();
            out.entry((*file).to_string()).or_default().insert(sum);
        }
        out
    }

    #[cfg(unix)]
    fn put(path: &Path, bytes: usize) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![b'x'; bytes]).unwrap();
    }

    #[cfg(unix)]
    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let root = paddock_env::winpath::real(d.path()).unwrap();
        let mount = root.join("mount");
        let kept = mount.join("cargo-s1");
        let cargo_home = root.join("cargo");
        std::fs::create_dir_all(&mount).unwrap();
        (d, mount, kept, cargo_home)
    }

    #[test]
    fn the_folder_is_a_sibling_of_the_lanes_compile_cache_never_below_it() {
        assert_eq!(lane_cargo_dir("/m", "s4"), "/m/cargo-s4");
        assert!(!lane_cargo_dir("/m", "s4").starts_with(&crate::ci_setup_rust::lane_sccache_dir("/m", "s4")));
    }

    #[test]
    #[cfg(unix)]
    fn an_empty_lane_is_a_miss_and_cargos_download_folders_become_links_into_it() {
        let (_d, mount, kept, cargo_home) = setup();
        let r = keep(&mount, &kept, &cargo_home, CAP_BYTES, None, &Checksums::new()).unwrap();
        assert_eq!((r.outcome.clone(), r.crates), (Outcome::Miss, 0));
        for name in KEPT {
            assert_eq!(
                std::fs::read_link(cargo_home.join("registry").join(name)).unwrap(),
                kept.join("registry").join(name)
            );
        }
        // What Cargo writes through the link lands in the lane's folder, in Cargo's own layout.
        put(
            &cargo_home.join("registry/cache/index.crates.io-1949cf8c6b5b557f/serde-1.0.0.crate"),
            10,
        );
        assert!(paddock_testkit::path::is_file(
            kept.join("registry/cache/index.crates.io-1949cf8c6b5b557f/serde-1.0.0.crate")
        ));
        // The unpacked sources stay in the job.
        assert!(!cargo_home.join("registry/src").try_exists().unwrap());
    }

    #[test]
    #[cfg(unix)]
    fn the_next_job_of_the_lane_finds_the_crates_and_counts_them() {
        let (_d, mount, kept, cargo_home) = setup();
        put(&kept.join("registry/cache/index.crates.io-x/a-1.0.0.crate"), 1000);
        put(&kept.join("registry/cache/index.crates.io-x/b-2.0.0.crate"), 2000);
        put(&kept.join("registry/index/index.crates.io-x/.cache/a/b/ab"), 500);
        let expected = named(&[("a-1.0.0.crate", 1000), ("b-2.0.0.crate", 2000)]);
        let r = keep(&mount, &kept, &cargo_home, CAP_BYTES, None, &expected).unwrap();
        assert_eq!((r.outcome.clone(), r.crates, r.bytes, r.verified.ok), (Outcome::Hit, 2, 3500, 2));
        // A second use in the same job (a link already there) changes nothing.
        let again = keep(&mount, &kept, &cargo_home, CAP_BYTES, None, &expected).unwrap();
        assert_eq!(again.outcome, Outcome::Hit);
        let line = Report { verify_ms: 0, ..r.clone() }.line("s1", "/m/cargo-s1");
        assert_eq!(
            line,
            "cargo-downloads: lane=s1 outcome=hit crates=2 mb=0 adopted=0 verified=2 bad=0 unnamed=0 verify_ms=0 cap_mb=3221 dir=/m/cargo-s1"
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_folder_over_the_cap_is_cleared_whole_and_the_job_downloads() {
        let (_d, mount, kept, cargo_home) = setup();
        put(&kept.join("registry/cache/index.crates.io-x/a-1.0.0.crate"), 3000);
        let r = keep(&mount, &kept, &cargo_home, 2000, None, &Checksums::new()).unwrap();
        assert_eq!((r.outcome.clone(), r.crates, r.bytes), (Outcome::Cleared, 1, 3000));
        assert!(
            !kept.join("registry/cache/index.crates.io-x").try_exists().unwrap(),
            "the old crates are gone"
        );
        assert!(
            paddock_testkit::path::is_dir(kept.join("registry/cache"))
                && cargo_home.join("registry/cache").symlink_metadata().unwrap().is_symlink()
        );
    }

    #[test]
    #[cfg(unix)]
    fn what_the_job_already_downloaded_is_added_to_the_lane_and_the_folder_becomes_a_link() {
        let (_d, mount, kept, cargo_home) = setup();
        // `./dev` built from source before this step: the job's own Cargo wrote real folders, and the lane already has one of the crates.
        put(&cargo_home.join("registry/cache/index.crates.io-x/mine-1.0.0.crate"), 5);
        put(&cargo_home.join("registry/cache/index.crates.io-x/both-1.0.0.crate"), 7);
        put(&cargo_home.join("registry/index/index.crates.io-x/.cache/m/i/mine"), 3);
        put(&kept.join("registry/cache/index.crates.io-x/both-1.0.0.crate"), 11);
        let expected = named(&[("mine-1.0.0.crate", 5), ("both-1.0.0.crate", 11)]);
        let r = keep(&mount, &kept, &cargo_home, CAP_BYTES, None, &expected).unwrap();
        assert_eq!((r.outcome.clone(), r.crates, r.adopted), (Outcome::Hit, 1, 1), "{r:?}");
        assert!(
            cargo_home.join("registry/cache").symlink_metadata().unwrap().is_symlink()
                && cargo_home.join("registry/index").symlink_metadata().unwrap().is_symlink()
        );
        assert!(
            paddock_testkit::path::is_file(kept.join("registry/cache/index.crates.io-x/mine-1.0.0.crate")),
            "adopted"
        );
        assert!(
            paddock_testkit::path::is_file(kept.join("registry/index/index.crates.io-x/.cache/m/i/mine")),
            "the index too"
        );
        assert_eq!(
            std::fs::metadata(kept.join("registry/cache/index.crates.io-x/both-1.0.0.crate"))
                .unwrap()
                .len(),
            11,
            "kept wins"
        );
        assert!(
            std::fs::read_dir(kept.join("registry/cache/index.crates.io-x"))
                .unwrap()
                .flatten()
                .all(|e| e.path().extension().is_some_and(|x| x == "crate")),
            "no temporary file is left"
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_file_where_a_folder_belongs_is_an_error_and_nothing_is_deleted() {
        let (_d, mount, kept, cargo_home) = setup();
        put(&cargo_home.join("registry/cache"), 5);
        let e = keep(&mount, &kept, &cargo_home, CAP_BYTES, None, &Checksums::new()).unwrap_err();
        assert!(e.contains("is a file"), "{e}");
        assert!(paddock_testkit::path::is_file(cargo_home.join("registry/cache")));
    }

    /// Whoever adopts a folder removes it afterwards, so a file that is not known to be there already may not be left out.
    #[test]
    #[cfg(unix)]
    fn a_folder_is_not_adopted_when_nobody_can_say_what_is_there_already() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let d = tempfile::tempdir().unwrap();
        put(&d.path().join("from/a-1.0.0.crate"), 5);
        std::fs::create_dir(d.path().join("to")).unwrap();
        let _shut = paddock_testkit::shut_folder(&d.path().join("to"), 0o600);
        let why = adopt(&d.path().join("from"), &d.path().join("to"), &mut 9).unwrap_err();
        assert_eq!(why.kind(), std::io::ErrorKind::PermissionDenied);
    }

    #[test]
    #[cfg(unix)]
    fn a_link_to_another_place_is_replaced() {
        let (_d, mount, kept, cargo_home) = setup();
        std::fs::create_dir_all(cargo_home.join("registry")).unwrap();
        std::os::unix::fs::symlink("/nonexistent-elsewhere", cargo_home.join("registry/index")).unwrap();
        keep(&mount, &kept, &cargo_home, CAP_BYTES, None, &Checksums::new()).unwrap();
        assert_eq!(
            std::fs::read_link(cargo_home.join("registry/index")).unwrap(),
            kept.join("registry/index")
        );
    }

    #[test]
    #[cfg(unix)]
    fn what_a_stopped_clearing_left_goes_with_the_next_job() {
        let (_d, mount, kept, cargo_home) = setup();
        let rest = crate::safe_remove::going(&kept.join("registry"));
        put(&rest.join("cache/x/half-1.0.0.crate"), 100);
        keep(&mount, &kept, &cargo_home, CAP_BYTES, None, &Checksums::new()).unwrap();
        assert!(!rest.try_exists().unwrap());
    }

    #[test]
    #[cfg(unix)]
    fn a_crate_cut_short_or_replaced_or_named_by_no_lockfile_is_removed_before_any_build_reads_it() {
        let (_d, mount, kept, cargo_home) = setup();
        let dir = "registry/cache/index.crates.io-x";
        put(&kept.join(dir).join("good-1.0.0.crate"), 100);
        put(&kept.join(dir).join("cut-1.0.0.crate"), 40); // the lockfile names 100 bytes: a cancelled job's cut-short file
        put(&kept.join(dir).join("forged-1.0.0.crate"), 100); // a file a build script wrote under the name of another hash
        put(&kept.join(dir).join("stranger-9.9.9.crate"), 100); // no lockfile of this checkout names it
        let expected = named(&[("good-1.0.0.crate", 100), ("cut-1.0.0.crate", 100), ("forged-1.0.0.crate", 101)]);
        let r = keep(&mount, &kept, &cargo_home, CAP_BYTES, None, &expected).unwrap();
        assert_eq!(r.verified, Verified { ok: 1, bad: 2, unnamed: 1 }, "{r:?}");
        assert!(paddock_testkit::path::is_file(kept.join(dir).join("good-1.0.0.crate")));
        for gone in ["cut-1.0.0.crate", "forged-1.0.0.crate", "stranger-9.9.9.crate"] {
            assert!(!kept.join(dir).join(gone).try_exists().unwrap(), "{gone} must be gone");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_link_named_like_a_crate_and_a_linked_registry_folder_are_removed_never_followed_and_counted_bad() {
        let (_d, mount, kept, cargo_home) = setup();
        let outside = mount.parent().unwrap().join("outside");
        put(&outside.join("real-1.0.0.crate"), 100);
        put(&outside.join("inner/other-1.0.0.crate"), 100);
        let dir = kept.join("registry/cache/index.crates.io-x");
        put(&dir.join("good-1.0.0.crate"), 100);
        // A link named like a crate whose target has exactly the right bytes: Cargo would follow it, so it must go.
        std::os::unix::fs::symlink(outside.join("real-1.0.0.crate"), dir.join("real-1.0.0.crate")).unwrap();
        // A linked registry folder, and a dangling link.
        std::os::unix::fs::symlink(outside.join("inner"), kept.join("registry/cache/index.crates.io-linked")).unwrap();
        std::os::unix::fs::symlink("/nonexistent-target", dir.join("dangling-1.0.0.crate")).unwrap();
        let expected = named(&[("good-1.0.0.crate", 100), ("real-1.0.0.crate", 100), ("other-1.0.0.crate", 100)]);
        let r = keep(&mount, &kept, &cargo_home, CAP_BYTES, None, &expected).unwrap();
        assert_eq!(r.verified, Verified { ok: 1, bad: 3, unnamed: 0 }, "{r:?}");
        assert!(paddock_testkit::path::is_file(dir.join("good-1.0.0.crate")));
        assert!(std::fs::symlink_metadata(dir.join("real-1.0.0.crate")).is_err(), "the link is gone");
        assert!(std::fs::symlink_metadata(kept.join("registry/cache/index.crates.io-linked")).is_err());
        assert!(
            paddock_testkit::path::is_file(outside.join("real-1.0.0.crate"))
                && paddock_testkit::path::is_file(outside.join("inner/other-1.0.0.crate")),
            "what a link pointed at is never touched"
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_link_planted_at_the_lanes_folder_is_replaced_and_what_it_points_at_is_never_measured_or_cleared() {
        let (_d, mount, _kept, cargo_home) = setup();
        let outside = mount.parent().unwrap().join("target-of-link");
        put(&outside.join("registry/cache/index.crates.io-x/big-1.0.0.crate"), 100);
        let kept = mount.join("cargo-planted");
        std::os::unix::fs::symlink(&outside, &kept).unwrap();
        let r = keep(&mount, &kept, &cargo_home, 10, None, &Checksums::new()).unwrap();
        assert_eq!(r.crates, 0, "{r:?}");
        assert!(
            std::fs::symlink_metadata(&kept).unwrap().is_dir(),
            "the lane's folder is a real folder now"
        );
        assert!(
            paddock_testkit::path::is_file(outside.join("registry/cache/index.crates.io-x/big-1.0.0.crate")),
            "the target of the link is untouched"
        );
        assert!(cargo_home.join("registry/cache").symlink_metadata().unwrap().is_symlink());
    }

    #[test]
    #[cfg(unix)]
    fn a_link_where_the_lanes_own_folder_belongs_is_replaced_by_a_real_folder() {
        let (_d, mount, kept, cargo_home) = setup();
        let outside = mount.parent().unwrap().join("elsewhere");
        put(&outside.join("x"), 1);
        std::fs::create_dir_all(kept.join("registry")).unwrap();
        std::os::unix::fs::symlink(&outside, kept.join("registry/cache")).unwrap();
        keep(&mount, &kept, &cargo_home, CAP_BYTES, None, &Checksums::new()).unwrap();
        assert!(std::fs::symlink_metadata(kept.join("registry/cache")).unwrap().is_dir());
        assert!(
            paddock_testkit::path::is_file(outside.join("x")),
            "the target of the link is untouched"
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_check_that_fails_leaves_no_link_and_the_jobs_own_folders_as_they_were() {
        let (_d, mount, kept, cargo_home) = setup();
        put(&cargo_home.join("registry/cache/index.crates.io-x/mine-1.0.0.crate"), 5);
        put(&kept.join("registry/cache/index.crates.io-x/a-1.0.0.crate"), 5);
        put(&kept.join("registry/cache/index.crates.io-x/b-1.0.0.crate"), 5);
        let e = keep_bounded(&mount, &kept, &cargo_home, CAP_BYTES, None, &Checksums::new(), 1).unwrap_err();
        assert!(e.contains("holds more than 1 entries"), "{e}");
        for name in KEPT {
            let linked = match paddock_env::there(cargo_home.join("registry").join(name).symlink_metadata()) {
                paddock_env::There::Yes(m) => m.is_symlink(),
                paddock_env::There::No => false,
                paddock_env::There::NotKnown(e) => panic!("{name}: {e}"),
            };
            assert!(!linked, "{name} must not be linked");
        }
        assert!(paddock_testkit::path::is_file(
            cargo_home.join("registry/cache/index.crates.io-x/mine-1.0.0.crate")
        ));
    }

    /// The job's own folder is removed once it is copied, so half a copy is none.
    #[test]
    #[cfg(unix)]
    fn a_jobs_own_folder_that_was_not_copied_whole_stays() {
        let (_d, mount, kept, cargo_home) = setup();
        let own = cargo_home.join("registry/cache/index.crates.io-x");
        let crates = [("a-1.0.0.crate", 5), ("b-1.0.0.crate", 5)];
        for (name, bytes) in crates {
            put(&own.join(name), bytes);
        }
        let e = keep_bounded(&mount, &kept, &cargo_home, CAP_BYTES, None, &named(&crates), 2).unwrap_err();
        assert!(e.contains("cannot copy") && e.contains("more entries than are looked at"), "{e}");
        for (name, _) in crates {
            assert!(paddock_testkit::path::is_file(own.join(name)), "{name}");
        }
    }

    /// Whether something of the job stands where the link belongs can't be told: nothing is put there.
    #[test]
    #[cfg(unix)]
    fn a_jobs_registry_that_cannot_be_looked_at_is_not_an_empty_one() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let (_d, mount, kept, cargo_home) = setup();
        let registry = cargo_home.join("registry");
        std::fs::create_dir_all(&registry).unwrap();
        let _shut = paddock_testkit::shut_folder(&registry, 0o600);
        let e = keep_bounded(&mount, &kept, &cargo_home, CAP_BYTES, None, &named(&[]), 9).unwrap_err();
        assert!(e.contains("cannot read") && e.contains("registry"), "{e}");
    }

    /// The crates that only an unread lockfile names would be deleted as if nothing named them.
    #[test]
    fn which_crates_are_named_is_not_known_when_a_part_of_the_checkout_was_not_read() {
        let d = tempfile::tempdir().unwrap();
        let read = |entries| lock_checksums_bounded(d.path(), entries).map(|(_, files)| files);
        for app in ["a", "b"] {
            std::fs::create_dir(d.path().join(app)).unwrap();
            std::fs::write(d.path().join(app).join("Cargo.lock"), "version = 4\n").unwrap();
        }
        assert_eq!(read(4), Ok(2));
        assert!(read(3).unwrap_err().contains("more than 3 entries"));
        // A lockfile that was read and is none names nothing.
        std::fs::write(d.path().join("a/Cargo.lock"), [0xff, 0xfe]).unwrap();
        assert_eq!(read(9), Ok(1));
        assert!(lock_checksums(&d.path().join("a/Cargo.lock")).is_err(), "a file is no checkout");
        #[cfg(unix)]
        {
            let _shut = paddock_testkit::shut_folder(&d.path().join("b"), 0o000);
            if paddock_testkit::file_rights_hold() {
                assert!(read(9).unwrap_err().contains("cannot read"));
            } else {
                paddock_testkit::not_measured!("root reads the shut folder", "run this test as a normal user");
            }
        }
    }

    /// A folder over its cap that can't be measured whole would read as a small one and stay.
    #[test]
    #[cfg(unix)]
    fn a_kept_folder_that_cannot_be_measured_or_checked_whole_is_an_error() {
        let (_d, _mount, kept, _cargo_home) = setup();
        let cache = kept.join("cache");
        put(&cache.join("x/a-1.0.0.crate"), 10);
        put(&cache.join("y/b-1.0.0.crate"), 10);
        assert_eq!(measure(&kept, 5), Ok((2, 20)));
        assert!(measure(&kept, 4).is_err());
        assert!(measure(&cache.join("x/a-1.0.0.crate"), 9).is_err(), "a file is no folder");
        let _shut = paddock_testkit::shut_folder(&cache.join("x"), 0o000);
        if paddock_testkit::file_rights_hold() {
            assert!(measure(&kept, 9).is_err());
            assert!(verify_crates(&cache, &Checksums::new()).is_err());
            assert!(
                paddock_testkit::path::is_file(cache.join("y/b-1.0.0.crate")),
                "nothing goes before everything is looked at"
            );
        } else {
            paddock_testkit::not_measured!("root reads the shut folder", "run this test as a normal user");
        }
    }

    #[test]
    fn the_hashes_come_from_every_lockfile_below_the_workspace_and_only_from_registry_packages() {
        let d = tempfile::tempdir().unwrap();
        let ws = d.path();
        let lock = |sum: &str| {
            format!(
                "version = 4\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{sum}\"\n\n[[package]]\nname = \"mine\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"gitdep\"\nversion = \"0.2.0\"\nsource = \"git+https://example.invalid/x\"\n"
            )
        };
        std::fs::create_dir_all(ws.join("apps/a")).unwrap();
        std::fs::create_dir_all(ws.join("node_modules/pkg")).unwrap();
        std::fs::write(ws.join("Cargo.lock"), lock("AA")).unwrap();
        std::fs::write(ws.join("apps/a/Cargo.lock"), lock("bb")).unwrap();
        std::fs::write(ws.join("node_modules/pkg/Cargo.lock"), lock("cc")).unwrap();
        std::fs::write(ws.join("apps/Cargo.lock"), "this is not toml [[").unwrap();
        let (sums, files) = lock_checksums(ws).unwrap();
        assert_eq!(files, 2, "the unparsable one and the one below node_modules are not read");
        assert_eq!(sums.len(), 1, "{sums:?}");
        let mut got: Vec<_> = sums["serde-1.0.0.crate"].iter().cloned().collect();
        got.sort();
        assert_eq!(got, ["aa", "bb"], "both lockfiles' hashes, lower-cased");
    }
}
