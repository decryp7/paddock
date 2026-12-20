//! Where a job's native test reports are: one bounded walk of the checkout instead of two `find -maxdepth 6` listings of it.
//!
//! The `job-record` step used to run `find "$root" -maxdepth 6` twice (nextest's `*/target/nextest/ci/junit*.xml`, vitest's
//! `*/.angular/vitest-results/vitest-*.json`). In a crate job the build folder is `crates/target`, inside the checkout, so both listings
//! walked every folder of it down to six levels (tens of thousands) before the tool started: on the Windows runner about 20 s of the 56 s
//! the step took in run 11200 (docs/benchmarks.md, "test results search"). The reports lie in a few known folders, so this reads those and
//! enters no `node_modules`, `.git`, `target` or `.angular` folder except the one named place inside it (ER-22: one place that knows
//! where the reports are; it works the same on every system, which an msys `find` on Windows does not).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Folders never entered: another program's tree (`node_modules`, `.git`) and the build and cache folders, whose one report place is read
/// by name instead (`target/nextest/ci`, `.angular/vitest-results`).
const NEVER_ENTERED: [&str; 2] = ["node_modules", ".git"];

/// How deep below the root a `target` folder may lie (`find -maxdepth 6` with `target/nextest/ci/<file>` below it) and an `.angular`
/// folder (`.angular/vitest-results/<file>` below it): the same reach the two listings had.
const TARGET_DEPTH: usize = 3;
const ANGULAR_DEPTH: usize = 4;

/// The reports found and how many folders were read to find them (the bound a test counts; never a wall clock).
#[derive(Debug, Default, PartialEq)]
pub struct Found {
    /// nextest's `junit*.xml` files, sorted, each once.
    pub nextest: Vec<PathBuf>,
    /// vitest's `vitest-*.json` files, sorted, each once.
    pub vitest: Vec<PathBuf>,
    /// Folders listed (every `read_dir`).
    pub folders: usize,
}

/// The reports of the job: nextest's under `build_folder` (`<build folder>/[<one folder>/]nextest/ci`) and under every `target` folder
/// of the checkout `root`, vitest's under every `.angular` folder of it.
pub fn find_reports(root: &Path, build_folder: Option<&Path>) -> Found {
    let mut out = Found::default();
    let (mut nextest, mut vitest) = (BTreeSet::new(), BTreeSet::new());
    if let Some(bf) = build_folder {
        list(&bf.join("nextest").join("ci"), "junit", ".xml", &mut nextest, &mut out.folders);
        for child in subfolders(bf, &mut out.folders) {
            list(&child.join("nextest").join("ci"), "junit", ".xml", &mut nextest, &mut out.folders);
        }
    }
    walk(root, 0, &mut nextest, &mut vitest, &mut out.folders);
    out.nextest = nextest.into_iter().collect();
    out.vitest = vitest.into_iter().collect();
    out
}

fn walk(dir: &Path, depth: usize, nextest: &mut BTreeSet<PathBuf>, vitest: &mut BTreeSet<PathBuf>, folders: &mut usize) {
    for child in subfolders(dir, folders) {
        let name = child.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let at = depth + 1;
        if name == "target" {
            if at <= TARGET_DEPTH {
                list(&child.join("nextest").join("ci"), "junit", ".xml", nextest, folders);
            }
        } else if name == ".angular" {
            if at <= ANGULAR_DEPTH {
                list(&child.join("vitest-results"), "vitest-", ".json", vitest, folders);
            }
        } else if !NEVER_ENTERED.contains(&name) && at < ANGULAR_DEPTH {
            walk(&child, at, nextest, vitest, folders);
        }
    }
}

/// The folders directly in `dir` (a link is not followed: `find` does not either), counting the listing.
fn subfolders(dir: &Path, folders: &mut usize) -> Vec<PathBuf> {
    *folders += 1;
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

/// The files of `dir` named `<prefix>*<suffix>`.
fn list(dir: &Path, prefix: &str, suffix: &str, into: &mut BTreeSet<PathBuf>, folders: &mut usize) {
    *folders += 1;
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name();
        let Some(n) = name.to_str() else { continue };
        if n.starts_with(prefix) && n.ends_with(suffix) && e.file_type().is_ok_and(|t| t.is_file()) {
            into.insert(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(p: &Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "x").unwrap();
    }

    /// A checkout like a crate job's: reports in `crates/target/nextest/ci` and `ui/apps/a/.angular/vitest-results`, a decoy of each kind in
    /// `node_modules`, and a `target/debug/deps` of many folders.
    fn tree(deps: usize) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        touch(&r.join("crates/target/nextest/ci/junit.xml"));
        touch(&r.join("crates/target/nextest/ci/junit-all-features.xml"));
        touch(&r.join("crates/target/nextest/ci/other.xml"));
        touch(&r.join("ui/apps/a/.angular/vitest-results/vitest-1.json"));
        touch(&r.join("node_modules/x/target/nextest/ci/junit.xml"));
        touch(&r.join("ui/node_modules/y/.angular/vitest-results/vitest-9.json"));
        for i in 0..deps {
            touch(&r.join(format!("crates/target/debug/deps/d{i}/inner/f.rlib")));
        }
        d
    }

    /// The reports are found where the two listings found them, a decoy in `node_modules` is not, and the folders read do not grow with the
    /// folders of `target/debug/deps` (the count of an empty and of a large one are equal). Control: the old listing's reach (walking
    /// everything to six levels) reads every one of them.
    #[test]
    fn the_reports_are_found_without_walking_the_build_folder() {
        let (small, large) = (tree(0), tree(300));
        let (a, b) = (find_reports(small.path(), None), find_reports(large.path(), None));
        let rel = |f: &Found, root: &Path| {
            f.nextest
                .iter()
                .chain(&f.vitest)
                .map(|p| p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            rel(&b, large.path()),
            [
                "crates/target/nextest/ci/junit-all-features.xml",
                "crates/target/nextest/ci/junit.xml",
                "ui/apps/a/.angular/vitest-results/vitest-1.json"
            ]
        );
        assert_eq!(rel(&a, small.path()), rel(&b, large.path()));
        assert_eq!(
            a.folders, b.folders,
            "folders read grew with target/debug/deps: {} against {}",
            a.folders, b.folders
        );
        assert!(b.folders <= 12, "{}", b.folders);
        let everything = walkdir_count(large.path());
        assert!(
            everything > 600 && everything > 50 * b.folders,
            "control: a full walk reads {everything} folders, this read {}",
            b.folders
        );
    }

    fn walkdir_count(dir: &Path) -> usize {
        1 + std::fs::read_dir(dir)
            .map(|d| {
                d.flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                    .map(|e| walkdir_count(&e.path()))
                    .sum::<usize>()
            })
            .unwrap_or(0)
    }

    /// The build folder's own place (`<build folder>/nextest/ci`, and one folder below it) is read, a file of another name is not, and a
    /// file named in both places is returned once.
    #[test]
    fn the_build_folders_reports_are_found_once() {
        let d = tempfile::tempdir().unwrap();
        let bf = d.path().join("build");
        touch(&bf.join("nextest/ci/junit.xml"));
        touch(&bf.join("nextest/ci/readme.txt"));
        touch(&bf.join("x86_64/nextest/ci/junit-b.xml"));
        let f = find_reports(d.path(), Some(&bf));
        assert_eq!(f.nextest.len(), 2, "{f:?}");
        assert!(f.nextest.iter().any(|p| p.ends_with("junit-b.xml")) && f.nextest.iter().any(|p| p.ends_with("junit.xml")));
        // `d/build` is also below the root, but it is not a `target` folder: no second copy.
        assert!(f.vitest.is_empty());
    }

    /// A root that is missing finds nothing and says so with a count, never an error.
    #[test]
    fn a_missing_root_finds_nothing() {
        let f = find_reports(Path::new("/no/such/root/for/paddock"), None);
        assert!(f.nextest.is_empty() && f.vitest.is_empty() && f.folders == 1);
    }
}
