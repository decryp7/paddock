//! Where a job's native test reports are: one bounded walk of the checkout, replacing the three `find` listings the `job-record` step ran
//! (two of the checkout, one of the build folder). What they cost and why is in docs/benchmarks.md ("Test results search"). The reports lie in
//! a few known folders, so this reads those and enters no `node_modules`, `.git`, `target` or `.angular` folder except the one named place
//! inside it (ER-22: one place that knows where the reports are; it works the same on every system).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Folders never entered: another program's tree (`node_modules`, `.git`) and the build and cache folders, whose one report place is read
/// by name instead (`target/nextest/ci`, `.angular/vitest-results`).
const NEVER_ENTERED: [&str; 2] = ["node_modules", ".git"];

/// How deep below the root a `target` folder may lie (a test checks every contract's cargo folder against it). The old listings
/// (`find -maxdepth 6`) reached a `target` at depth 3; a demo app's `apps/<demo>/src-tauri/target` lies at depth 4 and their reports were never
/// found, so `target` is read one level deeper than before (the Linux legs of the demos run nextest there).
pub const TARGET_DEPTH: usize = 4;
/// How deep below the root an `.angular` folder may lie (a test checks every `angular.json` folder against it).
pub const ANGULAR_DEPTH: usize = 4;

/// The reports found and how many folders were read to find them (the bound a test counts; never a wall clock).
#[derive(Debug, Default, PartialEq)]
pub struct Found {
    /// nextest's `junit*.xml` files, sorted, each once.
    pub nextest: Vec<PathBuf>,
    /// vitest's `vitest-*.json` files, sorted, each once.
    pub vitest: Vec<PathBuf>,
    /// Folders listed (every `read_dir`).
    pub folders: usize,
    /// A folder that exists and cannot be listed: the reports in it are unknown, so the tool's results are not whole (ER-33).
    pub problems: Vec<Problem>,
}

/// A folder of the search that could not be read.
#[derive(Debug, PartialEq)]
pub struct Problem {
    /// The tool whose reports lie there, `None` for an ordinary folder of the checkout (any tool's reports may lie below it).
    pub tool: Option<super::results::Tool>,
    /// What happened, with the path.
    pub why: String,
}

/// The reports of the job: nextest's under `build_folder` (`<build folder>/[<one folder>/]nextest/ci`) and under every `target` folder
/// of the checkout `root`, vitest's under every `.angular` folder of it.
pub fn find_reports(root: &Path, build_folder: Option<&Path>) -> Found {
    use super::results::Tool;
    let mut out = Found::default();
    let (mut nextest, mut vitest) = (BTreeMap::new(), BTreeMap::new());
    let mut cx = Cx {
        folders: 0,
        problems: Vec::new(),
    };
    if let Some(bf) = build_folder {
        list(
            &bf.join("nextest").join("ci"),
            "junit",
            ".xml",
            Some(Tool::Nextest),
            &mut nextest,
            &mut cx,
        );
        for child in subfolders(bf, None, &mut cx) {
            list(&child.join("nextest").join("ci"), "junit", ".xml", None, &mut nextest, &mut cx);
        }
    }
    walk(root, 0, &mut nextest, &mut vitest, &mut cx);
    out.nextest = nextest.into_values().collect();
    out.vitest = vitest.into_values().collect();
    out.folders = cx.folders;
    out.problems = cx.problems;
    out
}

/// What the walk counts and collects.
struct Cx {
    folders: usize,
    problems: Vec<Problem>,
}

fn walk(dir: &Path, depth: usize, nextest: &mut BTreeMap<PathBuf, PathBuf>, vitest: &mut BTreeMap<PathBuf, PathBuf>, cx: &mut Cx) {
    use super::results::Tool;
    for child in subfolders(dir, None, cx) {
        let name = child.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let at = depth + 1;
        if name == "target" {
            if at <= TARGET_DEPTH {
                list(&child.join("nextest").join("ci"), "junit", ".xml", Some(Tool::Nextest), nextest, cx);
                // One folder down: a build folder of its own beside `debug` (`llvm-cov-target/nextest/ci`, `<triple>/nextest/ci`).
                for below in subfolders(&child, Some(Tool::Nextest), cx) {
                    list(&below.join("nextest").join("ci"), "junit", ".xml", None, nextest, cx);
                }
            }
        } else if name == ".angular" {
            if at <= ANGULAR_DEPTH {
                list(&child.join("vitest-results"), "vitest-", ".json", Some(Tool::Vitest), vitest, cx);
            }
        } else if !NEVER_ENTERED.contains(&name) && at < TARGET_DEPTH.max(ANGULAR_DEPTH) {
            walk(&child, at, nextest, vitest, cx);
        }
    }
}

/// A listing that failed: a folder that is not there is the quiet case (the leg ran no such tests); any other error leaves the reports of
/// that folder unknown, so it is a problem the tool's results carry (ER-33).
fn failed(dir: &Path, e: &std::io::Error, tool: Option<super::results::Tool>, cx: &mut Cx) {
    if e.kind() != std::io::ErrorKind::NotFound {
        cx.problems.push(Problem {
            tool,
            why: format!("{} cannot be listed ({e}); the reports in it are unknown", dir.display()),
        });
    }
}

/// The folders directly in `dir` (a link is not followed: `find` does not either), counting the listing. `tool` is the tool whose reports
/// lie in `dir`, if it is a known place. An entry that cannot be read is a problem too, never skipped in silence.
fn subfolders(dir: &Path, tool: Option<super::results::Tool>, cx: &mut Cx) -> Vec<PathBuf> {
    cx.folders += 1;
    let mut out: Vec<PathBuf> = Vec::new();
    for_each_entry(dir, tool, cx, |e, is_dir, _| {
        if is_dir {
            out.push(e.path());
        }
    });
    out.sort();
    out
}

/// The files of `dir` named `<prefix>*<suffix>`.
fn list(dir: &Path, prefix: &str, suffix: &str, tool: Option<super::results::Tool>, into: &mut BTreeMap<PathBuf, PathBuf>, cx: &mut Cx) {
    cx.folders += 1;
    let mut hits = Vec::new();
    for_each_entry(dir, tool, cx, |e, is_dir, name| {
        if !is_dir && name.starts_with(prefix) && name.ends_with(suffix) && e.file_type().is_ok_and(|t| t.is_file()) {
            hits.push(e.path());
        }
    });
    for path in hits {
        // One file reached by two routes (the build folder inside the checkout) is read once: keyed by its real path.
        into.entry(paddock_env::winpath::real(&path).unwrap_or_else(|_| path.clone()))
            .or_insert(path);
    }
}

/// `f(entry, is_dir, name)` for every entry of `dir`. A folder or an entry that exists and cannot be read goes to [`failed`] (an entry that
/// vanished is quiet).
fn for_each_entry(dir: &Path, tool: Option<super::results::Tool>, cx: &mut Cx, mut f: impl FnMut(&std::fs::DirEntry, bool, &str)) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            failed(dir, &e, tool, cx);
            return;
        }
    };
    for entry in entries {
        match entry {
            Ok(e) => match e.file_type() {
                Ok(kind) => {
                    let name = e.file_name();
                    f(&e, kind.is_dir(), name.to_str().unwrap_or(""));
                }
                Err(err) => failed(&e.path(), &err, tool, cx),
            },
            Err(err) => failed(dir, &err, tool, cx),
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

    /// A checkout like a job's and a build folder beside it, with `many` folders in each place a walk must not enter: `target/debug/deps`,
    /// `node_modules` and the build folder's `debug/deps`. Reports lie in `crates/target` (depth 2), `apps/a/target` (3), the demo's
    /// `apps/d/src-tauri/target` (4) and its `llvm-cov-target` one folder down, and vitest's in `ui/apps/a/.angular`; decoys lie in
    /// `node_modules`, and a linked folder holds a report that `find` never reached either.
    fn tree(many: usize) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("checkout");
        let bf = d.path().join("build");
        touch(&root.join("crates/target/nextest/ci/junit.xml"));
        touch(&root.join("crates/target/nextest/ci/junit-all-features.xml"));
        touch(&root.join("crates/target/nextest/ci/other.xml"));
        touch(&root.join("apps/a/target/nextest/ci/junit.xml"));
        touch(&root.join("apps/d/src-tauri/target/nextest/ci/junit.xml"));
        touch(&root.join("apps/d/src-tauri/target/llvm-cov-target/nextest/ci/junit.xml"));
        touch(&root.join("ui/apps/a/.angular/vitest-results/vitest-1.json"));
        touch(&root.join("node_modules/x/target/nextest/ci/junit.xml"));
        touch(&root.join("ui/node_modules/y/.angular/vitest-results/vitest-9.json"));
        touch(&bf.join("nextest/ci/junit-b.xml"));
        // The places exist whatever `many` is, so that only their size differs between two trees.
        touch(&root.join("crates/target/debug/deps/first/f.rlib")); // conformance: layout-guess — fake build folder, never read as a layout
        touch(&root.join("node_modules/first/f.js"));
        touch(&bf.join("debug/deps/first/f.rlib")); // conformance: layout-guess — fake build folder, never read as a layout
        for i in 0..many {
            touch(&root.join(format!("crates/target/debug/deps/d{i}/inner/f.rlib"))); // conformance: layout-guess — fake build folder, never read as a layout
            touch(&root.join(format!("node_modules/m{i}/lib/f.js")));
            touch(&bf.join(format!("debug/deps/d{i}/inner/f.rlib"))); // conformance: layout-guess — fake build folder, never read as a layout
        }
        #[cfg(unix)]
        {
            let outside = d.path().join("outside");
            touch(&outside.join("target/nextest/ci/junit.xml"));
            std::os::unix::fs::symlink(&outside, root.join("crates/linked")).unwrap();
        }
        (d, root, bf)
    }

    fn rel(f: &Found, base: &Path) -> Vec<String> {
        let mut v: Vec<String> = f
            .nextest
            .iter()
            .chain(&f.vitest)
            .map(|p| p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/"))
            .collect();
        v.sort();
        v
    }

    /// The reports are found where the two listings found them (and in the demo's `src-tauri/target` and one folder down in `target`, which
    /// they never reached), none in `node_modules` or through a link, and the folders read do not grow with the folders of
    /// `target/debug/deps`, `node_modules` and the build folder (the counts of 0 and of 300 are equal). Control: a full walk reads them all.
    #[test]
    fn the_reports_are_found_without_walking_the_build_folders() {
        let (small, root_s, bf_s) = tree(0);
        let (large, root_l, bf_l) = tree(300);
        let (a, b) = (find_reports(&root_s, Some(&bf_s)), find_reports(&root_l, Some(&bf_l)));
        assert_eq!(
            rel(&b, large.path()),
            [
                "build/nextest/ci/junit-b.xml",
                "checkout/apps/a/target/nextest/ci/junit.xml",
                "checkout/apps/d/src-tauri/target/llvm-cov-target/nextest/ci/junit.xml",
                "checkout/apps/d/src-tauri/target/nextest/ci/junit.xml",
                "checkout/crates/target/nextest/ci/junit-all-features.xml",
                "checkout/crates/target/nextest/ci/junit.xml",
                "checkout/ui/apps/a/.angular/vitest-results/vitest-1.json",
            ]
        );
        assert_eq!(rel(&a, small.path()), rel(&b, large.path()));
        assert_eq!(
            a.folders, b.folders,
            "folders read grew with the build folders: {} against {}",
            a.folders, b.folders
        );
        // The listings, by hand: the build folder 4 (its `nextest/ci`, itself, and `nextest/ci` of `debug` and `nextest`); the checkout 1 (root)
        // + apps 11 (apps 1, a 4, d 6) + crates 5 (crates 1, target: its `nextest/ci`, itself, `nextest/ci` of `debug` and `nextest`)
        // + ui 4 (ui 1, ui/apps 1, a 1, its `.angular/vitest-results` 1) = 25. `node_modules` and a link are not listed.
        assert_eq!(b.folders, 25);
        assert!(a.problems.is_empty() && b.problems.is_empty(), "{:?}", b.problems);
        let everything = walkdir_count(large.path());
        assert!(
            everything > 1500 && everything > 40 * b.folders,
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
    /// file reached twice (the build folder lies inside the checkout) is returned once.
    #[test]
    fn the_build_folders_reports_are_found_once() {
        let d = tempfile::tempdir().unwrap();
        let bf = d.path().join("crates/target");
        touch(&bf.join("nextest/ci/junit.xml"));
        touch(&bf.join("nextest/ci/readme.txt"));
        touch(&bf.join("x86_64/nextest/ci/junit-b.xml"));
        let f = find_reports(d.path(), Some(&bf));
        assert_eq!(f.nextest.len(), 2, "{f:?}");
        assert!(f.nextest.iter().any(|p| p.ends_with("junit-b.xml")) && f.nextest.iter().any(|p| p.ends_with("junit.xml")));
        assert!(f.vitest.is_empty());
    }

    /// A root or build folder that is not there finds nothing and is no problem: a leg that ran no such tests leaves no folder.
    #[test]
    fn a_missing_root_finds_nothing_and_is_no_problem() {
        let d = tempfile::tempdir().unwrap();
        let f = find_reports(&d.path().join("no-such-root"), Some(&d.path().join("no-such-build-folder")));
        assert!(f.nextest.is_empty() && f.vitest.is_empty() && f.problems.is_empty(), "{f:?}");
    }

    /// A report place that exists and cannot be listed is a problem of that tool, named with its path (ER-33), and an ordinary folder that
    /// cannot be listed is a problem of no one tool. (`target/nextest` is a file, so `target/nextest/ci` is not a folder: the listing fails
    /// with something other than "not found".)
    #[cfg(unix)]
    #[test]
    fn a_report_place_that_cannot_be_listed_is_a_problem_with_its_path() {
        use super::super::results::Tool;
        let d = tempfile::tempdir().unwrap();
        touch(&d.path().join("crates/target/nextest"));
        touch(&d.path().join("crates/target/llvm-cov-target/nextest"));
        touch(&d.path().join("ui/.angular/vitest-results"));
        let f = find_reports(d.path(), None);
        let nextest: Vec<&Problem> = f.problems.iter().filter(|p| p.tool == Some(Tool::Nextest)).collect();
        let vitest: Vec<&Problem> = f.problems.iter().filter(|p| p.tool == Some(Tool::Vitest)).collect();
        assert_eq!(nextest.len(), 1, "{:?}", f.problems);
        assert!(
            nextest[0].why.contains("crates/target/nextest/ci") && nextest[0].why.contains("cannot be listed"),
            "{}",
            nextest[0].why
        );
        assert_eq!(vitest.len(), 1, "{:?}", f.problems);
        assert!(vitest[0].why.contains("vitest-results"), "{}", vitest[0].why);
        // One folder down is no report place of its own: its failure belongs to no one tool (a lint-only job must not get a nextest line).
        let below: Vec<&Problem> = f.problems.iter().filter(|p| p.why.contains("llvm-cov-target")).collect();
        assert!(below.len() == 1 && below[0].tool.is_none(), "{:?}", f.problems);
    }
}
