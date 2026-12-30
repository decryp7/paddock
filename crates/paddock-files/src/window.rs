//! The grants of one window: what the user chose for it, asked by every operation that opens a path for that window.

use crate::{Access, Files, GrantSource, GrantedPath};
use paddock_commands::CommandError;
use std::path::PathBuf;
use std::sync::Arc;

/// The grant key of a window: a dialog or pop-out uses its host's.
pub fn key(label: &str) -> &str {
    paddock_commands::labels::resolve(label)
}

/// What the user allowed one window to open: a dialog or pop-out has the grants of its host.
pub struct WindowGrants {
    files: Arc<Files>,
    window: String,
}

impl WindowGrants {
    /// The grants of the window labelled `label`.
    pub fn of(files: Arc<Files>, label: &str) -> WindowGrants {
        WindowGrants {
            files,
            window: key(label).to_string(),
        }
    }

    /// An existing file or folder the user chose, to read.
    pub fn read(&self, raw: &str, extensions: &[&str]) -> Result<GrantedPath, CommandError> {
        self.files
            .grants()
            .check(&self.window, raw, Access::Read, extensions)
    }

    /// An existing file the user chose, to read.
    pub fn read_file(&self, raw: &str, extensions: &[&str]) -> Result<GrantedPath, CommandError> {
        let g = self.read(raw, extensions)?;
        if !crate::path::metadata(g.path())?.is_file() {
            return Err(CommandError::invalid(format!(
                "{} is not a file",
                g.path().display()
            )));
        }
        Ok(g)
    }

    /// An existing folder the user chose, to read.
    pub fn read_dir(&self, raw: &str) -> Result<GrantedPath, CommandError> {
        let g = self.read(raw, &[])?;
        if !crate::path::metadata(g.path())?.is_dir() {
            return Err(CommandError::invalid(format!(
                "{} is not a folder",
                g.path().display()
            )));
        }
        Ok(g)
    }

    /// A file the user chose to write (it may not exist yet).
    pub fn write(&self, raw: &str, extensions: &[&str]) -> Result<GrantedPath, CommandError> {
        self.files
            .grants()
            .check(&self.window, raw, Access::Write, extensions)
    }

    /// A file the user chose to read, or to write.
    pub fn read_or_write(
        &self,
        raw: &str,
        extensions: &[&str],
    ) -> Result<GrantedPath, CommandError> {
        self.read(raw, extensions)
            .or_else(|e| self.write(raw, extensions).map_err(|_| e))
    }

    /// Grants a path to this window (the project file it opened or saved, a file the app produced).
    pub fn grant(
        &self,
        path: &std::path::Path,
        access: Access,
        source: GrantSource,
    ) -> Result<GrantedPath, CommandError> {
        self.files
            .grants()
            .grant(&self.window, path, access, source)
    }

    /// Grants the paths among `args` (a command line, or a second start of the app) that exist to this window, for reading;
    /// returns the granted ones.
    pub fn grant_command_line(&self, args: &[String]) -> Vec<GrantedPath> {
        let paths: Vec<PathBuf> = args.iter().map(PathBuf::from).collect();
        self.files
            .grant_read(&self.window, &paths, GrantSource::CommandLine)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recent::{FILES, Recents};

    fn grants(label: &str, files: &Arc<Files>) -> WindowGrants {
        WindowGrants::of(files.clone(), label)
    }

    fn text(p: &std::path::Path) -> String {
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn the_command_line_grants_what_exists_to_the_host_window_and_only_for_reading() {
        let t = tempfile::tempdir().unwrap();
        let log = t.path().join("a.log");
        std::fs::write(&log, "x").unwrap();
        let files = Arc::new(Files::new(Recents::open(None, &[FILES])));
        let raw = text(&log);
        assert!(grants("w-2", &files).read_file(&raw, &[]).is_err());
        let granted =
            grants("p-w-2-1", &files).grant_command_line(&[raw.clone(), "not-a-path".into()]);
        assert_eq!(granted.len(), 1);
        assert!(grants("w-2", &files).read_file(&raw, &["log"]).is_ok());
        assert!(
            grants("w-2", &files).read_file(&raw, &["txt"]).is_err(),
            "another kind of file"
        );
        assert!(
            grants("w-2", &files).write(&raw, &[]).is_err(),
            "never for writing"
        );
        assert!(
            grants("w-3", &files).read_file(&raw, &[]).is_err(),
            "another window"
        );
    }

    #[test]
    fn a_window_reads_and_writes_only_what_was_granted_and_a_file_is_no_folder() {
        let t = tempfile::tempdir().unwrap();
        let (log, out) = (t.path().join("a.log"), t.path().join("out.csv"));
        std::fs::write(&log, "x").unwrap();
        let files = Arc::new(Files::new(Recents::open(None, &[FILES])));
        let g = grants("d-main-3", &files);
        g.grant(t.path(), Access::Read, GrantSource::Dialog)
            .unwrap();
        assert!(g.read_file(&text(&log), &[]).is_ok() && g.read_dir(&text(t.path())).is_ok());
        let not_a_folder = g.read_dir(&text(&log)).unwrap_err().message;
        assert!(not_a_folder.contains("not a folder"), "{not_a_folder}");
        let not_a_file = g.read_file(&text(t.path()), &[]).unwrap_err().message;
        assert!(not_a_file.contains("not a file"), "{not_a_file}");
        assert!(g.write(&text(&out), &[]).is_err() && g.read_or_write(&text(&out), &[]).is_err());
        g.grant(&out, Access::Write, GrantSource::Dialog).unwrap();
        assert!(
            g.write(&text(&out), &["csv"]).is_ok() && g.read_or_write(&text(&out), &[]).is_ok()
        );
        assert!(g.write(&text(&out), &["txt"]).is_err());
    }
}
