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
}

impl Report {
    /// The one fixed log line, in the shape of `cache-report:` (`key=value` words), for the job log and for a later reader.
    pub fn line(&self, lane: &str, dir: &str) -> String {
        format!(
            "cargo-downloads: lane={lane} outcome={} crates={} mb={} adopted={} cap_mb={} dir={dir}",
            self.outcome.word(),
            self.crates,
            self.bytes / 1_000_000,
            self.adopted,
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
            "- cargo downloads (lane {lane}): {what}; {} crates, {} MB at the start; {} crates this job had already downloaded were added",
            self.crates,
            self.bytes / 1_000_000,
            self.adopted
        )
    }
}

/// Keeps Cargo's downloads of `cargo_home` in `kept` (a folder of the lane on `mount`): measures it, clears it when it is over `cap`,
/// makes `kept/registry/{index,cache}` and links `cargo_home/registry/{index,cache}` to them. A real folder where a link belongs is
/// what the job's own Cargo already downloaded (`./dev` built from source runs before this step): what the kept folder lacks is
/// copied into it and the real folder is removed through [`crate::safe_remove`], so nothing downloaded is lost and the next job has
/// it. `home` is the user's home, which a removal refuses to reach.
pub fn keep(mount: &Path, kept: &Path, cargo_home: &Path, cap: u64, home: Option<&Path>) -> Result<Report, String> {
    let registry = kept.join("registry");
    let (crates, bytes) = measure(&registry);
    let mut outcome = if crates > 0 { Outcome::Hit } else { Outcome::Miss };
    if bytes > cap {
        crate::safe_remove::remove_in_mount(mount, &registry, home).map_err(|e| format!("could not clear {} ({e})", registry.display()))?;
        outcome = Outcome::Cleared;
    }
    for name in KEPT {
        std::fs::create_dir_all(registry.join(name)).map_err(|e| format!("cannot make {}: {e}", registry.join(name).display()))?;
    }
    let jobs_registry = cargo_home.join("registry");
    std::fs::create_dir_all(&jobs_registry).map_err(|e| format!("cannot make {}: {e}", jobs_registry.display()))?;
    let mut adopted = 0;
    for name in KEPT {
        adopted += link(&jobs_registry.join(name), &registry.join(name), cargo_home, home)?;
    }
    Ok(Report {
        outcome,
        crates,
        bytes,
        adopted,
    })
}

/// Makes `link` a symbolic link to `target`; returns the `.crate` files adopted from a real folder that was at `link`.
fn link(link: &Path, target: &Path, cargo_home: &Path, home: Option<&Path>) -> Result<u64, String> {
    let mut adopted = 0;
    match std::fs::symlink_metadata(link) {
        Ok(m) if m.file_type().is_symlink() => {
            if std::fs::read_link(link).is_ok_and(|t| t == target) {
                return Ok(0);
            }
            std::fs::remove_file(link).map_err(|e| format!("cannot replace the link {}: {e}", link.display()))?;
        }
        Ok(m) if m.is_dir() => {
            let mut budget = ENTRY_BUDGET;
            adopted =
                adopt(link, target, &mut budget).map_err(|e| format!("cannot move {} into {}: {e}", link.display(), target.display()))?;
            crate::safe_remove::remove_in_mount(cargo_home, link, home)
                .map_err(|e| format!("cannot remove {} after copying it ({e})", link.display()))?;
        }
        Ok(_) => return Err(format!("{} is a file, not a folder or a link", link.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("cannot read {}: {e}", link.display())),
    }
    symlink(target, link).map_err(|e| format!("cannot link {} to {}: {e}", link.display(), target.display()))?;
    Ok(adopted)
}

/// Copies what `to` lacks from the folder `from` (files only, links skipped, bounded), each file under a temporary name and then
/// renamed, so a half-copied file is never read as a crate. Returns the `.crate` files copied.
fn adopt(from: &Path, to: &Path, budget: &mut u32) -> std::io::Result<u64> {
    std::fs::create_dir_all(to)?;
    let mut crates = 0;
    for e in std::fs::read_dir(from)?.flatten() {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let (src, dst) = (e.path(), to.join(e.file_name()));
        let kind = e.file_type()?;
        if kind.is_dir() {
            crates += adopt(&src, &dst, budget)?;
        } else if kind.is_file() && !dst.exists() {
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
fn measure(registry: &Path) -> (u64, u64) {
    let mut budget = ENTRY_BUDGET;
    let mut crates = 0;
    let mut bytes = 0;
    let mut stack: Vec<PathBuf> = vec![registry.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            if budget == 0 {
                return (crates, bytes);
            }
            budget -= 1;
            let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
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
    (crates, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let r = keep(&mount, &kept, &cargo_home, CAP_BYTES, None).unwrap();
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
        assert!(
            kept.join("registry/cache/index.crates.io-1949cf8c6b5b557f/serde-1.0.0.crate")
                .is_file()
        );
        // The unpacked sources stay in the job.
        assert!(!cargo_home.join("registry/src").exists());
    }

    #[test]
    #[cfg(unix)]
    fn the_next_job_of_the_lane_finds_the_crates_and_counts_them() {
        let (_d, mount, kept, cargo_home) = setup();
        put(&kept.join("registry/cache/index.crates.io-x/a-1.0.0.crate"), 1000);
        put(&kept.join("registry/cache/index.crates.io-x/b-2.0.0.crate"), 2000);
        put(&kept.join("registry/index/index.crates.io-x/.cache/a/b/ab"), 500);
        let r = keep(&mount, &kept, &cargo_home, CAP_BYTES, None).unwrap();
        assert_eq!((r.outcome.clone(), r.crates, r.bytes), (Outcome::Hit, 2, 3500));
        // A second use in the same job (a link already there) changes nothing.
        let again = keep(&mount, &kept, &cargo_home, CAP_BYTES, None).unwrap();
        assert_eq!(again.outcome, Outcome::Hit);
        let line = r.line("s1", "/m/cargo-s1");
        assert_eq!(
            line,
            "cargo-downloads: lane=s1 outcome=hit crates=2 mb=0 adopted=0 cap_mb=3221 dir=/m/cargo-s1"
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_folder_over_the_cap_is_cleared_whole_and_the_job_downloads() {
        let (_d, mount, kept, cargo_home) = setup();
        put(&kept.join("registry/cache/index.crates.io-x/a-1.0.0.crate"), 3000);
        let r = keep(&mount, &kept, &cargo_home, 2000, None).unwrap();
        assert_eq!((r.outcome.clone(), r.crates, r.bytes), (Outcome::Cleared, 1, 3000));
        assert!(!kept.join("registry/cache/index.crates.io-x").exists(), "the old crates are gone");
        assert!(kept.join("registry/cache").is_dir() && cargo_home.join("registry/cache").is_symlink());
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
        let r = keep(&mount, &kept, &cargo_home, CAP_BYTES, None).unwrap();
        assert_eq!((r.outcome.clone(), r.crates, r.adopted), (Outcome::Hit, 1, 1), "{r:?}");
        assert!(cargo_home.join("registry/cache").is_symlink() && cargo_home.join("registry/index").is_symlink());
        assert!(kept.join("registry/cache/index.crates.io-x/mine-1.0.0.crate").is_file(), "adopted");
        assert!(
            kept.join("registry/index/index.crates.io-x/.cache/m/i/mine").is_file(),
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
        let e = keep(&mount, &kept, &cargo_home, CAP_BYTES, None).unwrap_err();
        assert!(e.contains("is a file"), "{e}");
        assert!(cargo_home.join("registry/cache").is_file());
    }

    #[test]
    #[cfg(unix)]
    fn a_link_to_another_place_is_replaced() {
        let (_d, mount, kept, cargo_home) = setup();
        std::fs::create_dir_all(cargo_home.join("registry")).unwrap();
        std::os::unix::fs::symlink("/nonexistent-elsewhere", cargo_home.join("registry/index")).unwrap();
        keep(&mount, &kept, &cargo_home, CAP_BYTES, None).unwrap();
        assert_eq!(
            std::fs::read_link(cargo_home.join("registry/index")).unwrap(),
            kept.join("registry/index")
        );
    }
}
