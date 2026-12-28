//! Whether a folder holds only what cargo and npm make again. The list is closed: a name at the top of a build folder that is not on it
//! was put there by somebody else, so the folder is somebody's.

use super::Refusal;
use crate::disk::record;
use std::path::Path;

/// What cargo puts at the top of a folder it builds in.
pub(super) const CARGO_MARKS: [&str; 2] = [".rustc_info.json", "CACHEDIR.TAG"];

/// The lock of a build of the tool itself, in the folder it builds in (`dev`, `run_cargo_build`; a test holds the two names equal).
const TOOL_BUILD_LOCK: &str = ".paddock-dev.lock";

/// Beside it: the process id of the build that has it (`dev`, `under_lock`).
const TOOL_BUILD_HOLDER: &str = ".paddock-dev.lock.holder";

/// The other names cargo, nextest and our own tools put beside a mark (and the Finder's file).
const BESIDE: [&str; 18] = [
    TOOL_BUILD_LOCK,
    TOOL_BUILD_HOLDER,
    record::FILE,
    ".DS_Store",
    ".cargo-lock",
    ".cargo-build-lock",
    ".cargo-artifact-lock",
    ".rustdoc_fingerprint.json",
    ".future-incompat-report.json",
    "debug",
    "release",
    "doc",
    "tmp",
    "nextest",
    "package",
    "xwin",
    "libduckdb",
    "paddock-test-toolchain",
];

/// What cargo puts into the folder of a profile (`debug`, `release`, one of our own).
const PROFILE_MARKS: [&str; 4] = [".fingerprint", ".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"];

/// Whether `dir` holds only what is made again: a cargo build folder with nothing beside cargo's own at its top, a folder of such
/// folders and nothing else (`gen-check`; an empty one in it is nobody's), or a `node_modules` that npm filled or nobody. Cargo's mark at
/// the top says that it is one; for a folder of ours (`ours`: its owner record says so) that is the mark. What cannot be read is an
/// error, never "yes".
pub fn made_again(dir: &Path, ours: bool) -> Result<bool, Refusal> {
    let top = entries(dir)?;
    if dir.file_name().is_some_and(|n| n == "node_modules") {
        return Ok(top.is_empty() || top.iter().any(|(n, folder)| n == ".package-lock.json" && !folder));
    }
    if by_cargo(dir, &top, ours)? {
        return Ok(true);
    }
    let mut folders = 0;
    for (name, folder) in &top {
        if !folder {
            if name == record::FILE || name == ".DS_Store" {
                continue;
            }
            return Ok(false);
        }
        let sub = dir.join(name);
        let in_it = entries(&sub)?;
        if in_it.is_empty() {
            continue;
        }
        if !by_cargo(&sub, &in_it, false)? {
            return Ok(false);
        }
        folders += 1;
    }
    // One of ours with only empty folders in it holds nothing of anybody.
    Ok(ours || folders > 0)
}

type Entries = Vec<(String, bool)>;

/// The names in `dir`, and whether each is a real folder.
fn entries(dir: &Path) -> Result<Entries, Refusal> {
    let unread = |e: std::io::Error| format!("{} cannot be read ({e}), so what is in it is not known", dir.display());
    std::fs::read_dir(dir)
        .map_err(unread)?
        .map(|e| {
            let e = e.map_err(unread)?;
            Ok((
                e.file_name().to_string_lossy().into_owned(),
                e.file_type().map_err(unread)?.is_dir(),
            ))
        })
        .collect()
}

fn by_cargo(dir: &Path, top: &Entries, marked: bool) -> Result<bool, Refusal> {
    if !marked && !top.iter().any(|(n, folder)| CARGO_MARKS.contains(&n.as_str()) && !folder) {
        return Ok(false);
    }
    for (name, folder) in top {
        let known = CARGO_MARKS.contains(&name.as_str()) || BESIDE.contains(&name.as_str());
        if !known && !(*folder && (is_rustc_info(name) || profile_or_target(&dir.join(name))?)) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `rustc-<hash>`, where the test toolchain is kept.
fn is_rustc_info(name: &str) -> bool {
    name.strip_prefix("rustc-")
        .is_some_and(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The folder of a profile, or of another system (`x86_64-pc-windows-msvc`) with nothing but profiles in it.
fn profile_or_target(dir: &Path) -> Result<bool, Refusal> {
    let is_profile = |e: &Entries| e.iter().any(|(n, _)| PROFILE_MARKS.contains(&n.as_str()));
    let top = entries(dir)?;
    if is_profile(&top) {
        return Ok(true);
    }
    let mut profiles = 0;
    for (name, folder) in &top {
        if ["CACHEDIR.TAG", ".DS_Store", "doc", "tmp"].contains(&name.as_str()) {
            continue;
        }
        if !folder || !is_profile(&entries(&dir.join(name))?) {
            return Ok(false);
        }
        profiles += 1;
    }
    Ok(profiles > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each row is a folder by its files; only the first ones are made again. `dotnet-profiler-trial` held the only copy of a report
    /// beside the `target` of what it had tried.
    #[test]
    fn only_a_folder_with_nothing_of_anybody_else_is_made_again() {
        let rows: &[(&str, &[&str], bool)] = &[
            ("t", &[".rustc_info.json", "debug/a", "tmp/x"], true),
            ("t", &["CACHEDIR.TAG", record::FILE, "nextest/x", "rustc-0ef1bc386059/x"], true),
            ("t", &[".rustc_info.json", "x86_64-pc-windows-msvc/debug/.fingerprint/x"], true),
            // A folder in which `dev` built itself, and the folder of such folders.
            (
                "t",
                &[
                    ".rustc_info.json",
                    "release/.cargo-lock",
                    ".paddock-dev.lock",
                    ".paddock-dev.lock.holder",
                ],
                true,
            ),
            (
                "target",
                &["rustc-0ef1bc386059/.rustc_info.json", "rustc-0ef1bc386059/.paddock-dev.lock"],
                true,
            ),
            ("t", &[".rustc_info.json", "ci-test/.cargo-lock"], true),
            // Seen in this machine's folders: cargo's `tmp` below another system, and a workspace folder nothing was built in.
            (
                "t",
                &[
                    ".rustc_info.json",
                    "x86_64-pc-windows-msvc/debug/.fingerprint/x",
                    "x86_64-pc-windows-msvc/tmp/",
                ],
                true,
            ),
            ("k", &["crates/.rustc_info.json", "root/", record::FILE], true),
            ("node_modules", &[], true),
            ("k", &["root/", record::FILE], false),
            ("k", &["crates/.rustc_info.json", "root/CACHEDIR.TAG", record::FILE], true),
            ("node_modules", &[".package-lock.json", "a/index.js"], true),
            ("node_modules", &["a/index.js"], false),
            ("t", &["debug/a"], false),
            ("t", &[".rustc_info.json", "REPORT.md"], false),
            ("t", &[".rustc_info.json", "notes/a.md"], false),
            ("t", &[".rustc_info.json", "x86_64-pc-windows-msvc/notes.md"], false),
            ("t", &[".rustc_info.json", "wasm/debug/.fingerprint/x", "wasm/REVIEW.md"], false),
            ("k", &["crates/.rustc_info.json", "REPORT.md"], false),
            ("k", &["crates/.rustc_info.json", "review/a.md"], false),
            ("dotnet-profiler-trial", &["REPORT.md", "target/CACHEDIR.TAG"], false),
            ("a-project", &["src/main.ts", "node_modules/.package-lock.json"], false),
            ("empty", &[], false),
            // What a removal leaves.
            (
                "t",
                &["CACHEDIR.TAG", "ci-test/.cargo-lock", "x86_64-pc-windows-msvc/debug/.cargo-lock"],
                true,
            ),
        ];
        for (name, files, yes) in rows {
            let d = tempfile::tempdir().unwrap();
            let dir = d.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            for f in *files {
                // `name/` is an empty folder.
                if let Some(folder) = f.strip_suffix('/') {
                    std::fs::create_dir_all(dir.join(folder)).unwrap();
                    continue;
                }
                std::fs::create_dir_all(dir.join(f).parent().unwrap()).unwrap();
                std::fs::write(dir.join(f), "x").unwrap();
            }
            assert_eq!(made_again(&dir, false), Ok(*yes), "{name}: {files:?}");
        }
    }

    #[test]
    fn the_lock_of_the_tools_build_has_the_name_that_dev_gives_it() {
        let dev = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dev")).unwrap();
        assert!(dev.contains(&format!("under_lock \"$_rt/{TOOL_BUILD_LOCK}\"")));
        assert_eq!(TOOL_BUILD_HOLDER, format!("{TOOL_BUILD_LOCK}.holder"));
        assert!(dev.contains("\"$file.holder\""));
    }

    /// The owner record is the mark of a folder of ours, also when nothing else is left; it lets no foreign name in.
    #[test]
    fn a_recorded_folder_needs_no_mark_of_cargo_but_holds_nothing_foreign() {
        for (files, yes) in [
            (&["debug/a"][..], true),
            // What a push that generated nothing leaves in `gen-check`.
            (&["root/", "crates/"], true),
            (&["root/", "notes.md"], false),
            (&[], true),
            (&["debug/a", "REPORT.md"], false),
            (&["crates/debug/a", "crates/CACHEDIR.TAG"], true),
            (&["crates/debug/a", "crates/CACHEDIR.TAG", "notes/doc/a.md"], false),
        ] {
            let d = tempfile::tempdir().unwrap();
            for f in files.iter().chain(&[record::FILE]) {
                if let Some(folder) = f.strip_suffix('/') {
                    std::fs::create_dir_all(d.path().join(folder)).unwrap();
                    continue;
                }
                std::fs::create_dir_all(d.path().join(f).parent().unwrap()).unwrap();
                std::fs::write(d.path().join(f), "x").unwrap();
            }
            assert_eq!(made_again(d.path(), true), Ok(yes), "{files:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_with_a_known_name_is_a_file_and_an_unread_folder_is_no_answer() {
        use std::os::unix::fs::PermissionsExt;
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("CACHEDIR.TAG"), "x").unwrap();
        std::os::unix::fs::symlink("/", d.path().join("other")).unwrap();
        assert_eq!(made_again(d.path(), false), Ok(false));
        std::fs::remove_file(d.path().join("other")).unwrap();
        std::fs::create_dir(d.path().join("other")).unwrap();
        let mode = |m| std::fs::set_permissions(d.path().join("other"), std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o000);
        let got = made_again(d.path(), false);
        mode(0o700);
        assert!(got.as_ref().is_err_and(|e| e.contains("not known")), "{got:?}");
    }
}
