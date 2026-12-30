//! The owner record: a small `.paddock-owner.toml` in every folder the tooling makes, the source of truth for who the folder
//! belongs to. It lives next to the data, so it survives a move or a copy; the SQLite index ([`super::index`]) is only a
//! cache that can be rebuilt from the records.

use crate::worktree::note::{format_utc, now_secs, parse_utc};
use paddock_env::{There, there};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The record's file name.
pub const FILE: &str = ".paddock-owner.toml";
/// A touch within this many seconds of the last one is skipped (the record is rewritten at most once a minute).
pub const TOUCH_EVERY_SECS: u64 = 60;

/// What the folder is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A git worktree made by `./dev worktree add`.
    Worktree,
    /// A build folder (`CARGO_TARGET_DIR`).
    Build,
    /// A CI slot's kept folder (the CI kit sweeps these itself; `clean` never removes them).
    Slot,
    /// Review or test scratch made by a tool.
    Scratch,
}

impl Kind {
    /// The word stored in the record and shown in the report.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Worktree => "worktree",
            Kind::Build => "build",
            Kind::Slot => "slot",
            Kind::Scratch => "scratch",
        }
    }

    /// Reads the word back.
    pub fn parse(word: &str) -> Option<Kind> {
        Some(match word {
            "worktree" => Kind::Worktree,
            "build" => Kind::Build,
            "slot" => Kind::Slot,
            "scratch" => Kind::Scratch,
            _ => return None,
        })
    }
}

/// A size the folder had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Measured {
    /// Bytes on disk.
    pub bytes: u64,
    /// When, seconds since the epoch.
    pub at: u64,
}

/// The contents of `.paddock-owner.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// What the folder is.
    pub kind: Kind,
    /// Who made it: an agent id (`implementer:task`) or a job (`ci:<run>/<job>`).
    pub owner: String,
    /// The branch it was made for (empty when none).
    pub branch: String,
    /// The head commit when it was made or last recorded (empty when none).
    pub head: String,
    /// Seconds since the epoch.
    pub created: u64,
    /// Seconds since the epoch; [`touch`] moves it.
    pub last_used: u64,
    /// For a worktree, its git common dir (the repository it belongs to).
    pub repo: String,
    /// For a build folder, the worktree it serves (empty when none).
    pub link: String,
    /// Its size when it was last measured whole ([`super::grown`]); `None` when it never was.
    pub measured: Option<Measured>,
}

impl Record {
    /// A new record, created and last used now.
    pub fn new(kind: Kind, owner: &str) -> Record {
        let now = now_secs();
        Record {
            kind,
            owner: owner.to_string(),
            branch: String::new(),
            head: String::new(),
            created: now,
            last_used: now,
            repo: String::new(),
            link: String::new(),
            measured: None,
        }
    }

    /// The file text.
    pub fn render(&self) -> String {
        let q = |s: &str| {
            let mut out = String::from("\"");
            for c in s.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    // Not left out: `link` would name another folder, which is not there, and what belongs to this one would be deleted.
                    c if c.is_control() => out.push_str(&format!("\\u{:04x}", u32::from(c))),
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        };
        let measured = self.measured.map_or_else(String::new, |m| {
            format!("bytes = {}\nmeasured = {}\n", m.bytes, q(&format_utc(m.at)))
        });
        format!(
            "# Written by `./dev` (disk tracking). Safe to delete; `./dev disk adopt` can write it again.\n\
             version = 1\nkind = {}\nowner = {}\nbranch = {}\nhead = {}\ncreated = {}\nlast_used = {}\nrepo = {}\nlink = {}\n{measured}",
            q(self.kind.word()),
            q(&self.owner),
            q(&self.branch),
            q(&self.head),
            q(&format_utc(self.created)),
            q(&format_utc(self.last_used)),
            q(&self.repo),
            q(&self.link),
        )
    }

    /// Reads a record from its text; the error says what is wrong.
    pub fn parse(text: &str) -> Result<Record, String> {
        let table: toml::Table = text.parse().map_err(|e: toml::de::Error| {
            // On one line, because it goes into `::warning::` lines: where it is, and what is wrong.
            let whole = e.to_string();
            format!("not TOML: {}: {}", whole.lines().next().unwrap_or_default(), e.message())
        })?;
        let s = |k: &str| table.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let kind = Kind::parse(&s("kind")).ok_or_else(|| format!("unknown kind `{}`", s("kind")))?;
        let time = |k: &str| parse_utc(&s(k)).ok_or_else(|| format!("`{k}` is not a UTC time"));
        Ok(Record {
            kind,
            owner: s("owner"),
            branch: s("branch"),
            head: s("head"),
            created: time("created")?,
            last_used: time("last_used")?,
            repo: s("repo"),
            link: s("link"),
            // A size is only a comparison: one that cannot be read is none, and the record stays good.
            measured: table
                .get("bytes")
                .and_then(toml::Value::as_integer)
                .and_then(|b| u64::try_from(b).ok())
                .zip(parse_utc(&s("measured")))
                .map(|(bytes, at)| Measured { bytes, at }),
        })
    }
}

/// The record file of a folder.
pub fn path_of(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

/// Reads a folder's record: `Ok(None)` when it has none, `Err` when the file is unreadable or malformed (the folder then
/// counts as an orphan, and the report says why).
pub fn read(dir: &Path) -> Result<Option<Record>, String> {
    match std::fs::read_to_string(path_of(dir)) {
        Ok(text) => Record::parse(&text).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path_of(dir).display())),
    }
}

/// Writes a folder's record atomically (a temp file, then rename).
pub fn write(dir: &Path, r: &Record) -> Result<(), String> {
    let target = path_of(dir);
    paddock_env::write_atomic(&target, r.render().as_bytes(), false).map_err(|e| format!("cannot write {}: {e}", target.display()))
}

/// Marks the folder as used now. A folder without a record, or one touched in the last minute, is left alone. Returns whether
/// the record was rewritten.
///
/// # Errors
/// The record can't be read or written: the folder doesn't count as used now.
pub fn touch(dir: &Path) -> Result<bool, String> {
    let Some(mut r) = read(dir)? else { return Ok(false) };
    let now = now_secs();
    if now.saturating_sub(r.last_used) < TOUCH_EVERY_SECS {
        return Ok(false);
    }
    r.last_used = now;
    write(dir, &r).map(|()| true)
}

/// Makes git ignore the record in every worktree of the repository, so it never shows as an untracked file: one line in
/// `<common-dir>/info/exclude`. The file is the user's: the line is added at its end in one write, so what is there stays whatever happens,
/// and so do a link in its place and its rights. One that cannot be read is left alone.
pub fn exclude_in_repo(common_dir: &Path) -> Result<(), String> {
    let file = common_dir.join("info").join("exclude");
    let line = format!("/{FILE}");
    let current = match there(std::fs::read(&file)) {
        There::Yes(bytes) => bytes,
        There::No => Vec::new(),
        There::NotKnown(e) => {
            return Err(format!(
                "cannot read {}: {e}; it is left as it is. Next step: make it a file that this user may read",
                file.display()
            ));
        }
    };
    if current.split(|b| *b == b'\n').any(|l| l.trim_ascii() == line.as_bytes()) {
        return Ok(());
    }
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let gap = if current.is_empty() || current.ends_with(b"\n") { "" } else { "\n" };
    let end = std::fs::OpenOptions::new().append(true).create(true).open(&file);
    end.and_then(|mut f| f.write_all(format!("{gap}{line}\n").as_bytes()))
        .map_err(|e| format!("cannot write {}: {e}", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Record {
        Record {
            kind: Kind::Worktree,
            owner: "implementer:dev-disk".into(),
            branch: "feat/\"x\"".into(),
            head: "abc123".into(),
            created: 1_700_000_000,
            last_used: 1_700_000_500,
            repo: "/r/.git".into(),
            link: String::new(),
            measured: Some(Measured { bytes: 7, at: 86_400 }),
        }
    }

    #[test]
    fn a_record_survives_its_own_text_including_quotes_backslashes_and_control_characters() {
        let mut r = sample();
        r.owner = "a\\b\"c".into();
        r.link = "/wt/a\0b\u{1b}\n\u{85}".into();
        assert_eq!(Record::parse(&r.render()).unwrap(), r);
    }

    #[test]
    fn a_malformed_record_is_an_error_not_an_empty_record() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(path_of(dir.path()), "kind = \"nonsense\"\n").unwrap();
        assert!(read(dir.path()).unwrap_err().contains("unknown kind"));
        std::fs::write(path_of(dir.path()), "= = =").unwrap();
        assert!(read(dir.path()).unwrap_err().contains("not TOML"));
    }

    #[test]
    fn a_folder_without_a_record_has_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read(dir.path()).unwrap(), None);
        assert!(!touch(dir.path()).unwrap(), "nothing to touch");
    }

    #[test]
    fn touch_moves_last_used_but_at_most_once_a_minute() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = sample();
        write(dir.path(), &r).unwrap();
        assert!(touch(dir.path()).unwrap());
        let after = read(dir.path()).unwrap().unwrap();
        assert!(after.last_used > r.last_used);
        assert_eq!(after.created, r.created, "created never moves");
        assert!(!touch(dir.path()).unwrap(), "a second touch inside a minute is skipped");
        r.last_used = after.last_used;
        assert_eq!(read(dir.path()).unwrap().unwrap(), r);
    }

    /// Something else where the record should be (a folder, which nobody can read as a file, root neither): not "nothing to touch".
    #[test]
    fn a_touch_that_cannot_read_the_record_says_so() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(path_of(dir.path())).unwrap();
        assert!(std::fs::read_to_string(path_of(dir.path())).is_err(), "the look fails here");
        assert!(touch(dir.path()).unwrap_err().contains("cannot read"));
    }

    #[test]
    fn the_exclude_line_is_added_once() {
        let dir = tempfile::tempdir().unwrap();
        exclude_in_repo(dir.path()).unwrap();
        exclude_in_repo(dir.path()).unwrap();
        let text = std::fs::read_to_string(dir.path().join("info/exclude")).unwrap();
        assert_eq!(text.matches(FILE).count(), 1);
    }

    /// The user's own lines stay, byte for byte, also those that are not UTF-8 (git takes them), and a second call adds nothing.
    #[test]
    fn the_exclude_line_goes_below_the_users_lines() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("info/exclude");
        std::fs::create_dir(dir.path().join("info")).unwrap();
        for (before, gap) in [(&b"mine\n/caf\xe9"[..], "\n"), (b"mine\n", ""), (b"", "")] {
            std::fs::write(&file, before).unwrap();
            for _ in 0..2 {
                exclude_in_repo(dir.path()).unwrap();
                let want = [before, format!("{gap}/{FILE}\n").as_bytes()].concat();
                assert_eq!(std::fs::read(&file).unwrap(), want);
            }
        }
    }

    /// Something that cannot be read where the file should be is no empty file. A folder there does it on every system.
    #[test]
    fn an_exclude_file_that_cannot_be_read_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("info/exclude")).unwrap();
        let why = exclude_in_repo(dir.path()).unwrap_err();
        assert!(
            why.contains("cannot read") && why.contains("make it a file that this user may read"),
            "{why}"
        );
        // The step that the text names works.
        std::fs::rename(dir.path().join("info/exclude"), dir.path().join("elsewhere")).unwrap();
        std::fs::write(dir.path().join("info/exclude"), "mine\n").unwrap();
        exclude_in_repo(dir.path()).unwrap();
    }

    /// The same with a file that this user may write and not read: before, its lines went.
    #[cfg(unix)]
    #[test]
    fn an_exclude_file_that_may_only_be_written_keeps_its_lines() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may read a file without rights", "run it as another user");
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("info/exclude");
        std::fs::create_dir(dir.path().join("info")).unwrap();
        std::fs::write(&file, "mine\n").unwrap();
        let shut = paddock_testkit::shut_folder(&file, 0o200);
        let said = exclude_in_repo(dir.path());
        drop(shut);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine\n");
        assert!(said.unwrap_err().contains("cannot read"));
    }
}
