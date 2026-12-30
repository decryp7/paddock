//! `clean-files`: takes away what an older version of the app brought and the new one doesn't. Each installer leaves the list of the
//! app's files ([`LIST`]) in the app's folder; the next one compares it with its own. The uninstaller uses it for a file that stayed
//! at such an update because a program held it.
//!
//! Only files that the list names go, and the folders that are empty then. Nothing outside the app's folder goes, and no link is followed.

use crate::log::Sink;
use paddock_env::{There, there};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::path::Path;

/// The list in the app's folder: one path a line, from that folder, with `/`.
pub const LIST: &str = "installed-files.txt";
/// What the app's folder has besides the app's own files. No file of an app may be called so.
pub const NOT_THE_APPS: [&str; 4] = [LIST, "paddock-setup.exe", "uninstall.exe", "updates"];
const MAX_BYTES: u64 = 1024 * 1024;
const MAX_PATH: usize = 200;

/// The files of an app: how Windows compares each path (without case), and how it is written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppFiles(BTreeMap<String, String>);

impl AppFiles {
    /// Reads a list.
    ///
    /// # Errors
    /// One of the paths could lead out of the folder, or means something else to Windows than it says. Then the whole list is refused.
    pub fn parse(text: &str) -> Result<AppFiles, String> {
        let mut files = AppFiles::default();
        for path in text.lines() {
            let refused = |why: &str| Err(format!("{path:?} can't be a file of the app: {why}"));
            if path.len() > MAX_PATH {
                return refused("its path is too long");
            }
            if path.contains(|c: char| c.is_control() || r#"\:*?"<>|$`'"#.contains(c)) {
                return refused(r#"leave out \ : * ? " < > | $ ` and '"#);
            }
            // Windows takes dots and spaces off the end of a name.
            let steps = |step: &str| !step.is_empty() && !step.ends_with(['.', ' ']);
            if !path.split('/').all(steps) {
                return refused("a name in it is empty or ends with a dot or a space");
            }
            let first = path.split('/').next().unwrap_or(path);
            if NOT_THE_APPS
                .iter()
                .any(|own| own.eq_ignore_ascii_case(first))
            {
                return refused("the installer has a file or folder of that name");
            }
            if files.0.insert(path.to_lowercase(), path.into()).is_some() {
                return refused("it is there twice");
            }
        }
        Ok(files)
    }

    /// The list as a file.
    pub fn text(&self) -> String {
        self.0.values().map(|path| format!("{path}\n")).collect()
    }

    /// The file names of the programs, for the one who has to end them.
    pub fn programs(&self) -> Vec<String> {
        let names = self.0.values().filter_map(|path| path.rsplit('/').next());
        let is_program = |name: &&str| name.to_ascii_lowercase().ends_with(".exe");
        names.filter(is_program).map(String::from).collect()
    }
}

/// What is known of the list in a folder.
#[derive(Debug, PartialEq, Eq)]
pub enum Listed {
    /// There is none: a first install.
    Nothing,
    /// The list.
    Files(AppFiles),
    /// It is damaged. Nobody can say any more what it named.
    Damaged(String),
}

/// Reads a list from `path`.
///
/// # Errors
/// It is not known whether there is one, or it can't be read.
pub fn read(path: &Path) -> Result<Listed, String> {
    let unread = |e: std::io::Error| format!("{}: {e}", path.display());
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Listed::Nothing),
        Err(e) => return Err(unread(e)),
    };
    let mut bytes = Vec::new();
    let mut part = file.take(MAX_BYTES + 1);
    part.read_to_end(&mut bytes).map_err(unread)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Ok(Listed::Damaged("it is too long".into()));
    }
    let text = String::from_utf8(bytes).map_err(|e| e.to_string());
    Ok(match text.and_then(|text| AppFiles::parse(&text)) {
        Ok(files) => Listed::Files(files),
        Err(why) => Listed::Damaged(why),
    })
}

/// Adds `new`, the files that are about to be written, to the list in the app's `folder`. What the list names already stays in it.
///
/// # Errors
/// The list can't be read or written. Then no file may be written: nobody would know it when the install stops half way.
pub fn add(folder: &Path, new: &AppFiles, log: &mut dyn Sink) -> Result<(), String> {
    let list = folder.join(LIST);
    let mut all = match read(&list)? {
        Listed::Files(files) => files,
        Listed::Nothing => AppFiles::default(),
        Listed::Damaged(why) => {
            log.line(
                "add-files",
                &format!("the list of the installed files is damaged, so files of an older version may stay: {why}"),
            );
            AppFiles::default()
        }
    };
    all.0.extend(new.0.clone());
    paddock_env::write_atomic(&list, all.text().as_bytes(), false)
        .map_err(|e| format!("{}: {e}", list.display()))
}

/// Removes from the app's `folder` what its list names and `keep` doesn't, and leaves `keep` there as the new list. A file that can't be
/// removed now stays in the list, so the next install or the uninstall tries again. Without `keep` everything of the list goes, and the
/// list too. True when nothing is left to do.
pub fn clean(folder: &Path, keep: Option<&AppFiles>, log: &mut dyn Sink) -> bool {
    let mut say = |text: String| log.line("clean-files", &text);
    let list = folder.join(LIST);
    let old = match read(&list) {
        Ok(Listed::Files(files)) => files,
        Ok(Listed::Nothing) => AppFiles::default(),
        Ok(Listed::Damaged(why)) => {
            say(format!(
                "the list of the installed files is damaged, so files of an older version may stay: {why}"
            ));
            AppFiles::default()
        }
        Err(why) => {
            say(format!(
                "nothing is removed, the list of the installed files can't be read. The next install tries again: {why}"
            ));
            return false;
        }
    };
    let mut new = keep.cloned().unwrap_or_default();
    let (mut done, mut above) = (true, BTreeSet::new());
    for (key, path) in &old.0 {
        if new.0.contains_key(key) {
            continue;
        }
        match remove(folder, path) {
            Ok(was_there) => {
                if was_there {
                    say(format!("removed {path}"));
                }
                above.extend(path.match_indices('/').map(|(at, _)| &path[..at]));
            }
            Err(why) => {
                say(format!(
                    "{path} stays. The next install or the uninstall tries again: {why}"
                ));
                new.0.insert(key.clone(), path.clone());
                done = false;
            }
        }
    }
    // A folder stands before what is in it, so backwards.
    for path in above.iter().rev() {
        let inside = folder.join(path);
        match there(std::fs::read_dir(&inside).map(|mut inside| inside.next().is_none())) {
            There::Yes(true) => {
                if let Err(why) = std::fs::remove_dir(&inside) {
                    say(format!("the empty folder {path} stays: {why}"));
                }
            }
            There::Yes(false) | There::No => {}
            There::NotKnown(why) => {
                say(format!(
                    "the folder {path} stays, whether it is empty is not known: {why}"
                ));
            }
        }
    }
    let written = if new.0.is_empty() {
        std::fs::remove_file(&list).or_else(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(e.to_string()),
        })
    } else {
        paddock_env::write_atomic(&list, new.text().as_bytes(), false).map_err(|e| e.to_string())
    };
    if let Err(why) = written {
        say(format!(
            "the new list of the installed files could not be written: {why}"
        ));
        done = false;
    }
    done
}

/// Removes one file of the app; false when it was gone already.
fn remove(folder: &Path, path: &str) -> Result<bool, String> {
    let mut place = folder.to_path_buf();
    for step in path.split('/') {
        match std::fs::symlink_metadata(&place) {
            Ok(there) if there.is_dir() => {}
            Ok(_) => return Err(format!("{} is a link or no folder", place.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.to_string()),
        }
        place.push(step);
    }
    match std::fs::remove_file(&place) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Said(Vec<String>);
    impl Sink for Said {
        fn line(&mut self, _: &str, message: &str) {
            self.0.push(message.into());
        }
    }

    struct App(tempfile::TempDir);
    impl App {
        fn with(files: &[&str], list: &str) -> App {
            let app = App(tempfile::tempdir().unwrap());
            for file in files {
                let path = app.0.path().join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, "").unwrap();
            }
            std::fs::write(app.0.path().join(LIST), list).unwrap();
            app
        }

        fn has(&self, path: &str) -> bool {
            self.0.path().join(path).symlink_metadata().is_ok()
        }

        fn list(&self) -> String {
            std::fs::read_to_string(self.0.path().join(LIST)).unwrap()
        }
    }

    fn files(text: &str) -> AppFiles {
        AppFiles::parse(text).unwrap()
    }

    #[test]
    fn what_the_new_version_does_not_have_goes() {
        let app = App::with(
            &[
                "app.exe",
                "agent.exe",
                "data/old/a.txt",
                "data/b.txt",
                "mine/note.txt",
                "old/mine.txt",
                "old/c.txt",
            ],
            "app.exe\nagent.exe\ndata/old/a.txt\ndata/b.txt\nold/c.txt\nold/gone.txt\n",
        );
        let new = files("App.exe\ndata/b.txt\nnew.txt\n");
        let mut said = Said::default();
        assert!(clean(app.0.path(), Some(&new), &mut said), "{:?}", said.0);
        for (path, stays) in [
            ("app.exe", true),
            ("agent.exe", false),
            ("data/old", false),
            ("data/b.txt", true),
            ("mine/note.txt", true),
            ("old/c.txt", false),
            ("old/mine.txt", true),
        ] {
            assert_eq!(app.has(path), stays, "{path}");
        }
        assert_eq!(files(&app.list()), new);
        assert!(
            said.0
                .iter()
                .any(|line| line.starts_with("removed agent.exe"))
        );
    }

    /// 1.1 stopped after it had written `new.dll`, and 1.2 doesn't have that file.
    #[test]
    fn a_file_of_an_install_that_stopped_half_way_goes_later() {
        let app = App::with(&["app.exe", "new.dll"], "app.exe\nold.dll\n");
        let mut said = Said::default();
        add(app.0.path(), &files("App.exe\nnew.dll\n"), &mut said).unwrap();
        assert_eq!(app.list(), "App.exe\nnew.dll\nold.dll\n");
        let next = files("app.exe\n");
        add(app.0.path(), &next, &mut said).unwrap();
        assert!(clean(app.0.path(), Some(&next), &mut said));
        assert!(app.has("app.exe") && !app.has("new.dll"));
        assert_eq!(files(&app.list()), next);
    }

    #[test]
    fn a_first_install_and_a_damaged_list_get_a_new_one() {
        let app = App::with(&[], "../strange\n");
        let (new, mut said) = (files("app.exe\n"), Said::default());
        add(app.0.path(), &new, &mut said).unwrap();
        assert_eq!((files(&app.list()), said.0.len()), (new.clone(), 1));
        let list = app.0.path().join(LIST);
        std::fs::remove_file(&list).unwrap();
        add(app.0.path(), &new, &mut said).unwrap();
        assert_eq!((files(&app.list()), said.0.len()), (new.clone(), 1));
        // A list that can't be read may name files that nobody else knows.
        std::fs::remove_file(&list).unwrap();
        std::fs::create_dir(&list).unwrap();
        assert!(add(app.0.path(), &new, &mut said).is_err());
    }

    #[test]
    fn an_uninstall_leaves_no_list() {
        let app = App::with(&["agent.exe", "mine.txt"], "agent.exe\n");
        for _ in 0..2 {
            assert!(clean(app.0.path(), None, &mut Said::default()));
            assert!(!app.has("agent.exe") && !app.has(LIST) && app.has("mine.txt"));
        }
    }

    #[test]
    fn a_file_that_stays_is_tried_again() {
        // A folder of that name can't be removed as a file, whatever the system.
        let app = App::with(&["agent.exe/inside"], "agent.exe\n");
        let new = files("app.exe\n");
        let mut said = Said::default();
        assert!(!clean(app.0.path(), Some(&new), &mut said));
        assert!(
            said.0[0].starts_with("agent.exe stays. The next install"),
            "{:?}",
            said.0
        );
        assert_eq!(files(&app.list()), files("agent.exe\napp.exe\n"));
        assert!(app.has("agent.exe/inside"));
        std::fs::remove_dir_all(app.0.path().join("agent.exe")).unwrap();
        assert!(clean(app.0.path(), Some(&new), &mut said));
        assert_eq!(files(&app.list()), new);
    }

    #[cfg(unix)]
    #[test]
    fn no_link_is_followed() {
        let other = App::with(&["mine.txt"], "");
        let app = App::with(&["app.exe"], "data/mine.txt\nlink.txt\n");
        std::os::unix::fs::symlink(other.0.path(), app.0.path().join("data")).unwrap();
        let mine = other.0.path().join("mine.txt");
        std::os::unix::fs::symlink(mine, app.0.path().join("link.txt")).unwrap();
        let mut said = Said::default();
        assert!(!clean(app.0.path(), Some(&files("app.exe\n")), &mut said));
        assert!(said.0[0].contains("is a link or no folder"), "{:?}", said.0);
        assert!(other.has("mine.txt") && app.has("data") && !app.has("link.txt"));
    }

    /// Whether a folder that can't be read is empty isn't known, so it stays, and the log says why.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_can_not_be_read_stays_and_the_log_says_why() {
        use std::os::unix::fs::PermissionsExt;
        let app = App::with(&["legal/old.txt"], "legal/old.txt\n");
        let legal = app.0.path().join("legal");
        std::fs::set_permissions(&legal, std::fs::Permissions::from_mode(0o300)).unwrap();
        if std::fs::read_dir(&legal).is_ok() {
            paddock_testkit::not_measured!(
                "this user may read every folder",
                "run the test as a user without special rights"
            );
        }
        let mut said = Said::default();
        clean(app.0.path(), None, &mut said);
        assert!(app.has("legal"));
        assert_eq!(said.0.len(), 2, "{:?}", said.0);
        assert!(
            said.0[1].starts_with("the folder legal stays, whether it is empty is not known: "),
            "{:?}",
            said.0
        );
        std::fs::set_permissions(&legal, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn a_list_with_a_strange_path_removes_nothing() {
        for path in [
            "../mine.txt",
            "data/../../mine.txt",
            "/mine.txt",
            "C:/mine.txt",
            r"data\mine.txt",
            "data//a",
            "data/. ",
            "a?",
            "$x",
            "updates/setup.log",
            "UPDATES",
            "Uninstall.exe",
            "paddock-setup.exe",
            "installed-files.txt",
            "",
            "a ",
            "a\u{1}",
            "agent.exe\nAgent.exe",
            &"a".repeat(201),
        ] {
            assert!(
                AppFiles::parse(&format!("app.exe\n{path}\n")).is_err(),
                "{path:?}"
            );
            let app = App::with(&["app.exe", "agent.exe"], &format!("agent.exe\n{path}\n"));
            let (new, mut said) = (files("app.exe\n"), Said::default());
            assert!(clean(app.0.path(), Some(&new), &mut said));
            assert!(said.0[0].contains("is damaged"), "{path:?}: {:?}", said.0);
            assert!(app.has("agent.exe"), "{path:?}");
            assert_eq!(files(&app.list()), new);
        }
        assert_eq!(files("app.exe\nLe\u{301} thé/b c.txt\n").0.len(), 2);
    }

    #[test]
    fn a_list_that_can_not_be_read_stays() {
        let app = App::with(&["agent.exe"], "");
        let list = app.0.path().join(LIST);
        std::fs::remove_file(&list).unwrap();
        std::fs::create_dir(&list).unwrap();
        let mut said = Said::default();
        assert!(!clean(app.0.path(), Some(&files("app.exe\n")), &mut said));
        assert!(app.has("agent.exe") && app.has(LIST), "{:?}", said.0);
    }

    #[test]
    fn a_list_that_is_too_long_is_damaged() {
        let line = format!("{}\n", "a".repeat(200));
        let app = App::with(&["app.exe"], &line.repeat(MAX_BYTES as usize / 200));
        let read = read(&app.0.path().join(LIST)).unwrap();
        assert_eq!(read, Listed::Damaged("it is too long".into()));
    }

    #[test]
    fn the_programs_of_a_list() {
        let list = files("App.exe\nbin/agent.EXE\nreadme.txt\n");
        assert_eq!(list.programs(), ["App.exe", "agent.EXE"]);
    }

    #[test]
    fn never_panics() {
        let bad = paddock_testkit::never_panics(
            &paddock_testkit::corpus(b"app.exe\ndata/a b.txt\n"),
            |text| AppFiles::parse(&String::from_utf8_lossy(text)).map(|files| files.programs()),
        );
        assert!(bad.is_empty(), "{bad:?}");
    }
}
