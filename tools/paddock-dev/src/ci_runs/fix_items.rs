// ci-runs-reader: the fix items of a run that is green with fix items (ADR 0117 WP-4, ER-12)
//! The one accessor that records the fix items of a run that is green with fix items ([`super::green::GradedResult`]).
//!
//! ER-12: a FLAKY test of a crate or app the change did not reach lands, and is recorded with its log as a fix item for the next train.
//! Three places read what this module writes, and none formats it twice:
//! - the pull request comment the queue writes before it lands ([`lines`], read back by [`already_commented`], so a retried tick
//!   never writes it twice);
//! - the landing comment ([`lines`] again);
//! - the project's fix-item home, `docs/lessons.md` ([`record`]: the bullet of [`lessons_entry`], in the shape of the earlier ones,
//!   for example f707a4965, added once whatever the number of calls). The queue cannot commit, so a landing, the queue's or an
//!   integrator's by hand, records here with `./dev ci fix-items --workflow <file> --sha <sha>` on the landed commit.

use super::green::FixItem;
use crate::registers::LESSONS;
use std::path::Path;

/// One line a comment gives for each item: workflow, run, job (with its id), test and the job's page.
pub fn lines(workflow: &str, run: u64, items: &[FixItem]) -> Vec<String> {
    items.iter().map(|i| format!("- {workflow}: {}", i.line(run))).collect()
}

/// Whether `existing` (the comments already on a pull request) holds exactly this comment: a retried tick writes nothing twice.
pub fn already_commented(existing: &[String], text: &str) -> bool {
    existing.iter().any(|c| c.trim() == text.trim())
}

fn short(sha: &str) -> &str {
    sha.get(..9).unwrap_or(sha)
}

/// The lessons bullet for the fix items of `workflow` run `run` on `sha`, in the shape of the earlier ones.
pub fn lessons_entry(workflow: &str, run: u64, sha: &str, items: &[FixItem]) -> String {
    let mut out = format!(
        "- **From the full {workflow} run {run} ({}), in crates and apps the change did not reach (each FLAKY: failed once, passed its retry):**\n",
        short(sha)
    );
    for i in items {
        out.push_str(&format!("  `{}` (job {}, {}; log {}).\n", i.test, i.job_id, i.job, i.url));
    }
    out.push_str("  Next: a failing reproduction for each first.\n");
    out
}

/// Whether the file already holds every item of the run: the run's name and each job id, as [`lessons_entry`] writes them.
fn recorded(text: &str, workflow: &str, run: u64, items: &[FixItem]) -> bool {
    text.contains(&format!("full {workflow} run {run} "))
        && items.iter().all(|i| text.contains(&format!("`{}` (job {},", i.test, i.job_id)))
}

/// The lessons text with the entry added at the end, `None` when the run's items are already in it.
pub fn add_to_lessons(text: &str, workflow: &str, run: u64, sha: &str, items: &[FixItem]) -> Option<String> {
    if items.is_empty() || recorded(text, workflow, run, items) {
        return None;
    }
    Some(crate::registers::append_entry(text, &lessons_entry(workflow, run, sha, items)))
}

/// A FLAKY test of a push or member gate's host-test row that sits outside the change's reach (user decision 292, ER-12): the one fix
/// item of the local gates, beside the CI run's [`FixItem`] and filed the same way, as a bullet of the lessons file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalItem {
    /// The row that saw it (`tests crates`, `overlap-tests apps/dyno/app/src-tauri`).
    pub row: String,
    /// The test as nextest names it: binary and test.
    pub test: String,
    /// The file that holds the row's whole output, when there is one.
    pub log: Option<String>,
}

/// The one line a FLAKY test outside the change's reach is reported with, by the local gates and by the readers of their answer.
pub fn flaky_outside_line(test: &str) -> String {
    format!("FLAKY (outside this change): {test}")
}

fn local_key(i: &LocalItem, sha: &str) -> String {
    format!("`{}` (gate row {}, commit {})", i.test, i.row, short(sha))
}

/// The lessons bullet for the FLAKY tests outside the reach that gate rows saw on `sha`.
pub fn local_entry(sha: &str, items: &[LocalItem]) -> String {
    let mut out = format!(
        "- **From the local gates on {}, in packages the change did not reach (each FLAKY: failed once, passed its retry):**\n",
        short(sha)
    );
    for i in items {
        out.push_str(&format!("  {}", local_key(i, sha)));
        if let Some(l) = &i.log {
            out.push_str(&format!("; log {l}"));
        }
        out.push_str(".\n");
    }
    out.push_str("  Next: a failing reproduction for each first.\n");
    out
}

/// The lessons text with the local entry added, `None` when every item is already in it for this commit.
pub fn add_local_to_lessons(text: &str, sha: &str, items: &[LocalItem]) -> Option<String> {
    let fresh: Vec<LocalItem> = items.iter().filter(|i| !text.contains(&local_key(i, sha))).cloned().collect();
    (!fresh.is_empty()).then(|| crate::registers::append_entry(text, &local_entry(sha, &fresh)))
}

/// Records the local items in the lessons file of the checkout at `root`, once per test and commit.
pub fn record_local(root: &Path, sha: &str, items: &[LocalItem]) -> Result<Recorded, String> {
    let file = root.join(LESSONS);
    let text = std::fs::read_to_string(&file)
        .map_err(|e| format!("{} cannot be read ({e}): run it in a checkout of the repository", file.display()))?;
    match add_local_to_lessons(&text, sha, items) {
        None => Ok(Recorded::Already),
        Some(next) => {
            std::fs::write(&file, next).map_err(|e| format!("{} cannot be written ({e})", file.display()))?;
            Ok(Recorded::Added)
        }
    }
}

/// The most bytes the note file keeps (docs/kept-folders.toml, entry `land-fix-notes`): past it the oldest bullets are dropped.
pub const NOTE_CAP_BYTES: usize = 256 * 1024;

/// The one file the fix items of a landing are noted in, outside every worktree: below the repository's shared state folder
/// ([`crate::git::state_dir`]), so a landing worktree is left clean and the next fix branch finds the note whichever worktree it works in.
pub fn note_path(root: &Path) -> std::path::PathBuf {
    crate::git::state_dir(root).join("fix-notes").join("fix-items.md")
}

/// The first line of a note file that was cut: what is missing is said where it is missing.
const CUT: &str = "Older entries were left out here: the note keeps its newest 256 KiB.\n\n";

/// The flaky tests of the note file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Noted {
    /// Each test with the run it was seen in.
    pub tests: Vec<(String, u64)>,
    /// The lines that are not as [`lessons_entry`] writes them, by number, and whether the oldest entries were left out: a test may be missing
    /// with each.
    pub unread: Vec<String>,
}

/// Reads the text of the note file back.
pub fn noted(text: &str) -> Noted {
    let mut out = Noted::default();
    let mut run = None;
    for (n, line) in text.lines().enumerate() {
        if line.trim().is_empty() || line.starts_with("  Next: ") {
            continue;
        }
        if line == CUT.trim_end() {
            out.unread.push("older entries were left out of the note".into());
            continue;
        }
        if let Some(head) = line.strip_prefix("- **From the full ") {
            run = head
                .split_once(" run ")
                .and_then(|(_, r)| r.split_once(' '))
                .and_then(|(id, _)| id.parse().ok());
            if run.is_some() {
                continue;
            }
        } else if let (Some(run), Some((test, _))) = (run, line.strip_prefix("  `").and_then(|l| l.split_once("` (job "))) {
            out.tests.push((test.to_string(), run));
            continue;
        }
        out.unread.push(format!("line {} of the note is no line of a landing", n + 1));
    }
    out
}

/// `text` (the note file) with `entry` added, then cut to [`NOTE_CAP_BYTES`] by dropping whole bullets from the start, which its first
/// line then says.
fn append_note(text: &str, entry: &str, cap: usize) -> String {
    let (mut text, mut cut) = (text, false);
    if let Some(rest) = text.strip_prefix(CUT) {
        (text, cut) = (rest, true);
    }
    let mut out = crate::registers::append_entry(text, entry);
    while out.len() > cap {
        // The first bullet goes: the next one starts at the first line that begins with `- `. The last (just added) is never dropped.
        match out.match_indices("\n- ").next().map(|(i, _)| i + 1) {
            Some(next) => (out, cut) = (out[next..].to_string(), true),
            None => break,
        }
    }
    if cut { format!("{CUT}{out}") } else { out }
}

/// Notes the fix items in the file at `file` instead of the lessons file (a landing must leave its worktree clean): the same bullet
/// with the run, each test and each job, added once whatever the number of calls. The file and its folder are made when missing.
pub fn record_note(file: &Path, workflow: &str, run: u64, sha: &str, items: &[FixItem]) -> Result<Recorded, String> {
    record_note_waiting(file, workflow, run, sha, items, NOTE_LOCK_WAIT)
}

/// The longest the note's lock is waited for: far above one read and one write.
pub const NOTE_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// [`record_note`] with the wait for the note's lock given. The read and the write are one step under the lock (`<note>.lock` beside
/// the file, [`crate::prerequisites::lock_file`]), so two landings of this repository never both read the old text and one lose its bullet.
pub fn record_note_waiting(
    file: &Path,
    workflow: &str,
    run: u64,
    sha: &str,
    items: &[FixItem],
    wait: std::time::Duration,
) -> Result<Recorded, String> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{} cannot be made ({e})", dir.display()))?;
    }
    let lock = file.with_extension("lock");
    let _held = crate::waiting_lock::lock_file(
        &lock,
        wait,
        || {},
        || {
            format!(
                "another landing holds {} and did not finish within {} s: run it again",
                lock.display(),
                wait.as_secs()
            )
        },
    )?;
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{} cannot be read ({e})", file.display())),
    };
    if items.is_empty() || recorded(&text, workflow, run, items) {
        return Ok(Recorded::Already);
    }
    let next = append_note(&text, &lessons_entry(workflow, run, sha, items), NOTE_CAP_BYTES);
    paddock_env::write_atomic(file, next.as_bytes(), false).map_err(|e| format!("{} cannot be written ({e})", file.display()))?;
    Ok(Recorded::Added)
}

/// What [`record`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Recorded {
    /// The entry was added to the lessons file.
    Added,
    /// Every item was in it already; nothing was written.
    Already,
}

/// Records the fix items in the lessons file of the checkout at `root`.
pub fn record(root: &Path, workflow: &str, run: u64, sha: &str, items: &[FixItem]) -> Result<Recorded, String> {
    let file = root.join(LESSONS);
    let text = std::fs::read_to_string(&file)
        .map_err(|e| format!("{} cannot be read ({e}): run it in a checkout of the repository", file.display()))?;
    match add_to_lessons(&text, workflow, run, sha, items) {
        None => Ok(Recorded::Already),
        Some(next) => {
            std::fs::write(&file, next).map_err(|e| format!("{} cannot be written ({e})", file.display()))?;
            Ok(Recorded::Added)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u64, test: &str) -> FixItem {
        FixItem {
            job: "crate (windows-latest)".into(),
            job_id: id,
            test: test.into(),
            url: format!("https://gitea.invalid/example/paddock/actions/runs/8610/jobs/{id}"),
            measured: String::new(),
        }
    }

    const SHA: &str = "b3c254a2d50f1f21e4ce1be3721994e8070e6be5";

    #[test]
    fn a_note_is_read_back_as_it_was_written_and_a_damaged_line_is_named() {
        let mut text = append_note("", &lessons_entry("ci.yml", 7, SHA, &[item(1, "p a::b"), item(2, "p c::d")]), 4096);
        text = append_note(&text, &lessons_entry("debrief.yml", 8, SHA, &[item(3, "p a::b")]), 4096);
        let test = |name: &str, run| (name.to_string(), run);
        let all = [test("p a::b", 7), test("p c::d", 7), test("p a::b", 8)];
        assert_eq!(
            noted(&text),
            Noted {
                tests: all.to_vec(),
                unread: vec![]
            }
        );
        assert_eq!(noted(""), Noted::default());
        // Its beginning was lost: the first tests have no run.
        let (_, cut) = text.split_once("\n  `").unwrap();
        let read = noted(&format!("  `{cut}written by hand\n"));
        assert_eq!(read.tests, all[2..]);
        assert_eq!(read.unread.len(), 3, "{read:?}");
        assert!(read.unread[0].starts_with("line 1 of the note"), "{read:?}");
    }

    #[test]
    fn the_entry_has_the_shape_of_the_earlier_fix_item_blocks_and_is_added_once() {
        let items = [
            item(44761, "paddock-chromium::it real_browser::a_test"),
            item(44768, "spotter-render::real_browser b_test"),
        ];
        // The end of a list: a bullet continues it, the file stays whole, and C145's rule (a blank line before a heading) holds.
        let lessons = "# Lessons\n\n## A section\n- **From train 18:** `x` (job 1).\n  Next: a failing reproduction for each first.\n";
        let once = add_to_lessons(lessons, "ci.yml", 8610, SHA, &items).expect("added");
        assert!(
            once.starts_with(lessons) && once.contains("- **From the full ci.yml run 8610 (b3c254a2d)"),
            "{once}"
        );
        assert!(
            once.contains("`paddock-chromium::it real_browser::a_test` (job 44761, crate (windows-latest); log https://gitea.invalid/")
        );
        assert!(once.ends_with("  Next: a failing reproduction for each first.\n"));
        assert!(!once.contains("\n\n- **From the full"), "it continues the list: {once}");
        assert!(crate::check::c145::lessons_sites(&once).iter().all(|s| s.kind != "glued"));
        // Idempotent: the same run again adds nothing; another run adds its own.
        assert_eq!(add_to_lessons(&once, "ci.yml", 8610, SHA, &items), None);
        assert!(add_to_lessons(&once, "ci.yml", 8611, SHA, &items).is_some());
        // After a paragraph the bullet gets its blank line.
        let para = add_to_lessons("# L\n\nA paragraph.\n", "ci.yml", 8610, SHA, &items[..1]).unwrap();
        assert!(para.contains("A paragraph.\n\n- **From the full"), "{para}");
    }

    #[test]
    fn record_writes_the_file_once_and_names_a_missing_one() {
        let dir = tempfile::tempdir().unwrap();
        let items = [item(44761, "t::a")];
        let e = record(dir.path(), "ci.yml", 8610, SHA, &items).unwrap_err();
        assert!(e.contains("cannot be read"), "{e}");
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join(LESSONS), "# Lessons\n").unwrap();
        assert_eq!(record(dir.path(), "ci.yml", 8610, SHA, &items), Ok(Recorded::Added));
        assert_eq!(record(dir.path(), "ci.yml", 8610, SHA, &items), Ok(Recorded::Already));
        let text = std::fs::read_to_string(dir.path().join(LESSONS)).unwrap();
        assert_eq!(text.matches("run 8610").count(), 1, "{text}");
    }

    #[test]
    fn the_note_is_added_once_made_with_its_folder_and_cut_from_the_start_past_its_cap() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("fix-notes").join("fix-items.md");
        let items = [item(44761, "t::a")];
        assert_eq!(record_note(&file, "ci.yml", 8610, SHA, &items), Ok(Recorded::Added));
        assert_eq!(record_note(&file, "ci.yml", 8610, SHA, &items), Ok(Recorded::Already));
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text.matches("run 8610").count(), 1, "{text}");
        // Past the cap the oldest bullet goes and the newest stays.
        let one = lessons_entry("ci.yml", 1, SHA, &items);
        let two = lessons_entry("ci.yml", 2, SHA, &items);
        let both = append_note(&one, &two, one.len() + two.len() - 1);
        assert!(!both.contains("run 1 ") && both.contains("run 2 "), "{both}");
        // The note says so, once however often it is cut, and so does its reader.
        let three = append_note(&both, &lessons_entry("ci.yml", 3, SHA, &items), one.len() + two.len() - 1);
        assert!(
            three.starts_with(CUT) && three.matches(CUT).count() == 1 && !three.contains("run 2 "),
            "{three}"
        );
        let read = noted(&three);
        assert_eq!(read.tests, [("t::a".to_string(), 3)]);
        assert_eq!(read.unread, ["older entries were left out of the note"]);
        assert!(CUT.contains(&format!("{} KiB", NOTE_CAP_BYTES >> 10)));
        assert_eq!(append_note(&one, &two, usize::MAX), crate::registers::append_entry(&one, &two));
    }

    #[test]
    fn the_note_is_read_and_written_under_its_lock_so_two_landings_never_lose_a_bullet() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("fix-notes").join("fix-items.md");
        let items = [item(44761, "t::a")];
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let held = crate::waiting_lock::lock_file(&file.with_extension("lock"), std::time::Duration::ZERO, || {}, String::new).unwrap();
        let e = record_note_waiting(&file, "ci.yml", 8610, SHA, &items, std::time::Duration::ZERO).unwrap_err();
        assert!(e.contains("fix-items.lock") && e.contains("another landing holds"), "{e}");
        assert!(
            !file.try_exists().unwrap(),
            "nothing was written while another landing held the lock"
        );
        held.release().unwrap();
        assert_eq!(
            record_note_waiting(&file, "ci.yml", 8610, SHA, &items, std::time::Duration::ZERO),
            Ok(Recorded::Added)
        );
    }

    #[test]
    fn a_comment_already_on_the_pull_request_is_not_written_again() {
        let text = format!("queue: x\n{}", lines("ci.yml", 8610, &[item(44761, "t::a")]).join("\n"));
        assert!(already_commented(&["other".into(), format!("{text}\n")], &text));
        assert!(!already_commented(&["other".into()], &text));
    }

    #[test]
    fn a_local_item_is_filed_once_per_test_and_commit_in_the_shape_of_the_earlier_blocks() {
        let items = [
            LocalItem {
                row: "tests crates".into(),
                test: "paddock-ipc::it peer::tests::a".into(),
                log: Some("/runs/x.log".into()),
            },
            LocalItem {
                row: "tests crates".into(),
                test: "paddock-chromium launch::tests::b".into(),
                log: None,
            },
        ];
        let lessons = "# Lessons\n\n## A section\n- **From train 18:** `x` (job 1).\n  Next: a failing reproduction for each first.\n";
        let once = add_local_to_lessons(lessons, SHA, &items).expect("added");
        assert!(
            once.starts_with(lessons) && once.contains("- **From the local gates on b3c254a2d"),
            "{once}"
        );
        assert!(
            once.contains("`paddock-ipc::it peer::tests::a` (gate row tests crates, commit b3c254a2d); log /runs/x.log.\n"),
            "{once}"
        );
        assert!(!once.contains("\n\n- **From the local"), "it continues the list: {once}");
        assert!(crate::check::c145::lessons_sites(&once).iter().all(|s| s.kind != "glued"));
        // Idempotent for the same commit; another commit files again; a partly filed run adds only the new test.
        assert_eq!(add_local_to_lessons(&once, SHA, &items), None);
        assert!(add_local_to_lessons(&once, "0123456789abcdef", &items).is_some());
        let more = [
            items[0].clone(),
            LocalItem {
                row: "tests crates".into(),
                test: "c d".into(),
                log: None,
            },
        ];
        let part = add_local_to_lessons(&once, SHA, &more).expect("the new test");
        assert_eq!(part.matches("`paddock-ipc::it peer::tests::a` (gate row").count(), 1, "{part}");
        assert!(part.contains("`c d` (gate row"));
        assert_eq!(add_local_to_lessons(lessons, SHA, &[]), None);
    }

    #[test]
    fn record_local_writes_the_file_once_and_names_a_missing_one() {
        let dir = tempfile::tempdir().unwrap();
        let items = [LocalItem {
            row: "tests crates".into(),
            test: "t a".into(),
            log: None,
        }];
        assert!(record_local(dir.path(), SHA, &items).unwrap_err().contains("cannot be read"));
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join(LESSONS), "# Lessons\n").unwrap();
        assert_eq!(record_local(dir.path(), SHA, &items), Ok(Recorded::Added));
        assert_eq!(record_local(dir.path(), SHA, &items), Ok(Recorded::Already));
    }
}
