//! What starts at login on Linux: XDG autostart `.desktop` files (the user's own and the system's) and enabled
//! systemd **user** services. Read-only: nothing here writes a file or runs `systemctl enable`.

use super::paths::{home_dir, read_text};
use super::tools::Tools;
use crate::parse::desktop_entry::{self, DesktopEntry};
use crate::parse::linux_tools::unit_files;
use dyno_core::ports::{PlatformError, StartupItems, Unread};
use dyno_core::startup::{exe_of_command, StartupEntry, StartupLocation, StartupState};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Most files read from one autostart folder.
const MAX_FILES: usize = 1_000;
/// How long `systemctl` may take.
const SYSTEMCTL_TIMEOUT: Duration = Duration::from_secs(10);

const USER_PREFIX: &str = "autostart:";
const SYSTEM_PREFIX: &str = "autostart-system:";
const UNIT_PREFIX: &str = "systemd-user:";

/// A file name that is a `.desktop` file directly in a folder (no separators, no dot-files, no `..`).
fn plain_desktop_name(name: &str) -> Option<&str> {
    let ok = name.len() <= 255
        && name.ends_with(".desktop")
        && name.len() > ".desktop".len()
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0']);
    ok.then_some(name)
}

/// A systemd service name: letters, digits and `:_.@\-`, ending in `.service`, not starting with `-` or `.`.
fn plain_unit_name(name: &str) -> bool {
    name.ends_with(".service")
        && name.len() <= 256
        && !name.starts_with(['-', '.'])
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '.' | '@' | '\\' | '-'))
}

/// The per-user config folder: `$XDG_CONFIG_HOME` when absolute, else `~/.config`; `None` when neither is known. There is no
/// shared fallback such as the temp folder: another user could own it.
fn config_dir(xdg: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    xdg.filter(|p| p.is_absolute()).or_else(|| home.map(|h| h.join(".config")))
}

/// Startup items for Linux.
pub struct LinuxStartup {
    /// `None` when no per-user config folder is known: there are then no user items (never a shared folder instead).
    user_dir: Option<PathBuf>,
    system_dirs: Vec<PathBuf>,
    tools: Arc<dyn Tools>,
    /// Is there while systemd runs the computer.
    systemd: PathBuf,
    /// What the last `list` could not read.
    unavailable: Vec<Unread>,
}

impl LinuxStartup {
    /// Startup items with explicit folders (tests use temporary ones).
    pub fn new(user_dir: PathBuf, system_dirs: Vec<PathBuf>, tools: Arc<dyn Tools>) -> Self {
        LinuxStartup {
            user_dir: Some(user_dir),
            system_dirs,
            tools,
            systemd: PathBuf::from("/run/systemd/system"),
            unavailable: Vec::new(),
        }
    }

    /// The real folders: `$XDG_CONFIG_HOME/autostart` (or `~/.config/autostart`) and `/etc/xdg/autostart`.
    pub fn for_this_user(tools: Arc<dyn Tools>) -> Self {
        match config_dir(std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from), home_dir()) {
            Some(config) => LinuxStartup::new(config.join("autostart"), vec![PathBuf::from("/etc/xdg/autostart")], tools),
            None => {
                log::warn!("No home folder is known; Dyno lists no per-user startup items");
                LinuxStartup {
                    user_dir: None,
                    ..LinuxStartup::new(PathBuf::new(), vec![PathBuf::from("/etc/xdg/autostart")], tools)
                }
            }
        }
    }

    /// The entries of a folder. One that isn't there has none; what can't be read goes to `unread`.
    fn read_entries(dir: &Path, unread: &mut Vec<Unread>) -> Vec<(String, DesktopEntry)> {
        let rd = match std::fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(e) => {
                unread.push(Unread::items(
                    dir.to_string_lossy(),
                    format!("{} could not be read: {e}.", dir.display()),
                ));
                return Vec::new();
            }
        };
        let mut files: Vec<String> = rd
            .flatten()
            .take(MAX_FILES)
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| plain_desktop_name(n).is_some())
            .collect();
        files.sort();
        let mut entries = Vec::new();
        for name in files {
            let path = dir.join(&name);
            match read_text(&path) {
                Some(text) => entries.push((name, desktop_entry::parse(&text))),
                // A link that leads nowhere, for example after its program was removed. Nothing starts from it.
                None if matches!(std::fs::metadata(&path), Err(e) if e.kind() == std::io::ErrorKind::NotFound) => {}
                None => unread.push(Unread::items(
                    path.to_string_lossy(),
                    format!("{} could not be read.", path.display()),
                )),
            }
        }
        entries
    }

    fn entry(id: String, name: String, command: String, location: StartupLocation, enabled: bool) -> StartupEntry {
        StartupEntry {
            id,
            name,
            exe: exe_of_command(&command),
            command,
            location,
            state: if enabled { StartupState::Enabled } else { StartupState::Disabled },
        }
    }

    /// The user's services that systemd starts. On a system without systemd there are none.
    ///
    /// # Errors
    /// systemd runs here, and it did not give its list.
    fn list_units(&self) -> Result<Vec<StartupEntry>, String> {
        // As sd_booted(3) asks.
        if matches!(std::fs::metadata(&self.systemd), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
            return Ok(Vec::new());
        }
        let args = [
            "--user",
            "list-unit-files",
            "--type=service",
            "--state=enabled",
            "--no-legend",
            "--no-pager",
        ];
        let out = self
            .tools
            .run("systemctl", &args, SYSTEMCTL_TIMEOUT)
            .map_err(|e| format!("The services of systemd are missing: {e}"))?;
        // Without a unit it ends with an error too, and says nothing.
        if !out.ok && !out.stderr.trim().is_empty() {
            return Err(format!("The services of systemd are missing: {}", out.first_error_line()));
        }
        let units = unit_files(&out.stdout)?
            .into_iter()
            .filter(|u| plain_unit_name(&u.name))
            .map(|u| {
                let label = u.name.trim_end_matches(".service").to_string();
                Self::entry(
                    format!("{UNIT_PREFIX}{}", u.name),
                    label,
                    format!("systemd user service {}", u.name),
                    StartupLocation::LoginItem,
                    true,
                )
            })
            .collect();
        Ok(units)
    }
}

fn display_name(entry: &DesktopEntry, file: &str) -> String {
    if entry.name.is_empty() {
        file.trim_end_matches(".desktop").to_string()
    } else {
        entry.name.clone()
    }
}

impl StartupItems for LinuxStartup {
    fn list(&mut self) -> Result<Vec<StartupEntry>, PlatformError> {
        let mut out = Vec::new();
        let mut unread = Vec::new();
        let user = match &self.user_dir {
            Some(dir) => Self::read_entries(dir, &mut unread),
            None => {
                let why = "Your own start-up programs are missing: no home folder is known.";
                unread.push(Unread::items("your own", why));
                Vec::new()
            }
        };
        for (file, e) in user.iter().filter(|(_, e)| e.has_exec) {
            out.push(Self::entry(
                format!("{USER_PREFIX}{file}"),
                display_name(e, file),
                e.exec.clone(),
                StartupLocation::UserStartupFolder,
                e.enabled(),
            ));
        }
        let mut listed: Vec<String> = Vec::new();
        for dir in &self.system_dirs {
            for (file, e) in Self::read_entries(dir, &mut unread) {
                let user_file = user.iter().find(|(f, _)| *f == file).map(|(_, u)| u);
                // The same file name with an Exec in the user's folder replaces the system entry entirely.
                if !e.has_exec || listed.contains(&file) || user_file.is_some_and(|u| u.has_exec) {
                    continue;
                }
                listed.push(file.clone());
                // A user file without Exec is an override: it can only switch the entry off.
                let enabled = e.enabled() && user_file.is_none_or(DesktopEntry::enabled);
                out.push(Self::entry(
                    format!("{SYSTEM_PREFIX}{file}"),
                    display_name(&e, &file),
                    e.exec.clone(),
                    StartupLocation::CommonStartupFolder,
                    enabled,
                ));
            }
        }
        match self.list_units() {
            Ok(units) => out.extend(units),
            Err(why) => unread.push(Unread::items("systemd", why)),
        }
        for part in &unread {
            log::warn!("Startup items: {}", part.why);
        }
        self.unavailable = unread;
        // Never an empty list that hides a failed read.
        match self.unavailable.first() {
            Some(part) if out.is_empty() => Err(PlatformError::Failed(part.why.clone())),
            _ => Ok(out),
        }
    }

    fn unavailable(&self) -> Vec<Unread> {
        self.unavailable.clone()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn without_a_config_or_home_folder_there_is_no_user_folder_and_never_the_temp_folder() {
        assert_eq!(config_dir(None, None), None);
        assert_eq!(config_dir(Some("rel".into()), None), None);
        assert_eq!(config_dir(None, Some("/h".into())), Some(PathBuf::from("/h/.config")));
        assert_eq!(config_dir(Some("/x".into()), Some("/h".into())), Some(PathBuf::from("/x")));
    }

    use super::super::tools::fake::FakeTools;
    use super::super::tools::ToolOutput;
    use super::*;

    fn w(dir: &Path, name: &str, text: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), text).unwrap();
    }

    struct Env {
        _dir: paddock_testkit::PrivateTemp,
        user: PathBuf,
        system: PathBuf,
        tools: Arc<FakeTools>,
        startup: LinuxStartup,
    }

    fn env() -> Env {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let user = dir.path().join("home/.config/autostart");
        let system = dir.path().join("etc/xdg/autostart");
        let tools = Arc::new(FakeTools::default());
        let mut startup = LinuxStartup::new(user.clone(), vec![system.clone()], tools.clone());
        startup.systemd = dir.path().to_path_buf();
        Env {
            _dir: dir,
            user,
            system,
            tools,
            startup,
        }
    }

    fn find<'a>(l: &'a [StartupEntry], id: &str) -> &'a StartupEntry {
        l.iter()
            .find(|e| e.id == id)
            .unwrap_or_else(|| panic!("{id} not in {:?}", l.iter().map(|e| &e.id).collect::<Vec<_>>()))
    }

    fn ok(stdout: &str) -> Result<ToolOutput, PlatformError> {
        Ok(ToolOutput {
            ok: true,
            stdout: stdout.into(),
            stderr: String::new(),
        })
    }

    #[test]
    fn lists_user_system_and_unit_entries_with_overrides() {
        let mut e = env();
        w(
            &e.user,
            "mine.desktop",
            "[Desktop Entry]\nName=Mine\nExec=\"/opt/mine/run\" --tray\n",
        );
        w(
            &e.user,
            "paused.desktop",
            "[Desktop Entry]\nName=Paused\nExec=paused\nHidden=true\n",
        );
        w(
            &e.user,
            "gnome.desktop",
            "[Desktop Entry]\nExec=gnome-thing\nX-GNOME-Autostart-enabled=false\n",
        );
        w(&e.user, "cloud.desktop", "[Desktop Entry]\nName=Cloud (mine)\nExec=my-cloud\n");
        w(&e.user, "notes.txt", "ignored");
        w(&e.system, "cloud.desktop", "[Desktop Entry]\nName=Cloud\nExec=cloud-sync\n");
        w(
            &e.system,
            "print.desktop",
            "[Desktop Entry]\nName=Print applet\nExec=print-applet\n",
        );
        w(&e.system, "update.desktop", "[Desktop Entry]\nName=Updater\nExec=updater\n");
        w(
            &e.user,
            "update.desktop",
            "[Desktop Entry]\nType=Application\nName=Updater\nHidden=true\n",
        );
        e.tools
            .answer("systemctl", ok("pipewire.service enabled enabled\nsyncthing.service enabled -\n"));
        let list = e.startup.list().unwrap();
        let mine = find(&list, "autostart:mine.desktop");
        assert_eq!(
            (mine.name.as_str(), mine.state, mine.location.clone()),
            ("Mine", StartupState::Enabled, StartupLocation::UserStartupFolder)
        );
        assert_eq!(mine.exe.as_deref(), Some("/opt/mine/run"));
        assert_eq!(find(&list, "autostart:paused.desktop").state, StartupState::Disabled);
        let gnome = find(&list, "autostart:gnome.desktop");
        assert_eq!((gnome.name.as_str(), gnome.state), ("gnome", StartupState::Disabled));
        assert!(
            list.iter().all(|e| e.id != "autostart-system:cloud.desktop"),
            "the user's file replaces the system one"
        );
        assert_eq!(find(&list, "autostart-system:print.desktop").state, StartupState::Enabled);
        assert_eq!(
            find(&list, "autostart-system:update.desktop").state,
            StartupState::Disabled,
            "disabled by a user override"
        );
        assert!(
            list.iter().all(|e| e.id != "autostart:update.desktop"),
            "an override is not an entry of its own"
        );
        let unit = find(&list, "systemd-user:syncthing.service");
        assert_eq!((unit.name.as_str(), unit.state), ("syncthing", StartupState::Enabled));
        assert_eq!(
            e.tools.calls(),
            ["systemctl --user list-unit-files --type=service --state=enabled --no-legend --no-pager"]
        );
    }

    #[test]
    fn listing_survives_missing_folders_and_systemd() {
        let mut e = env();
        let failed = |stderr: &str| {
            Ok(ToolOutput {
                ok: false,
                stdout: String::new(),
                stderr: stderr.into(),
            })
        };
        // With no unit systemctl ends with an error and says nothing.
        e.tools.answer("systemctl", failed(""));
        assert_eq!(e.startup.list(), Ok(vec![]));
        for unread in [failed("Failed to connect to bus"), ok("Something else happened\n")] {
            e.tools.answer("systemctl", unread);
            assert!(e.startup.list().is_err(), "nothing was read, so it is not none");
            w(&e.user, "mine.desktop", "[Desktop Entry]\nName=Mine\nExec=mine\n");
            assert_eq!(e.startup.list().unwrap().len(), 1);
            assert_eq!(e.startup.unavailable().len(), 1, "the list says that it isn't whole");
            std::fs::remove_file(e.user.join("mine.desktop")).unwrap();
        }
        e.startup.systemd = e.user.join("missing");
        assert_eq!(e.startup.list(), Ok(vec![]), "a system without systemd");
        assert_eq!(e.startup.unavailable(), []);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(e.user.join("removed"), e.user.join("old.desktop")).unwrap();
            assert_eq!(e.startup.list(), Ok(vec![]), "a link that leads nowhere starts nothing");
            assert_eq!(e.startup.unavailable(), []);
        }
        // A file where the folder should be can't be listed, by an administrator either.
        w(e.system.parent().unwrap(), "autostart", "no folder");
        assert!(e.startup.list().is_err());
    }

    #[test]
    fn only_plain_file_and_unit_names_are_listed() {
        assert!(plain_desktop_name("a.desktop").is_some());
        for bad in [".desktop", ".hidden.desktop", "a/b.desktop", "a\\b.desktop", "a.txt", "a\0.desktop"] {
            assert!(plain_desktop_name(bad).is_none(), "{bad}");
        }
        assert!(plain_desktop_name(&format!("{}.desktop", "a".repeat(260))).is_none());
        assert!(plain_unit_name("syncthing.service") && plain_unit_name("app@1.service"));
        for bad in ["-x.service", ".x.service", "x.timer", "a b.service", "a/b.service"] {
            assert!(!plain_unit_name(bad), "{bad}");
        }
        assert!(!plain_unit_name(&format!("{}.service", "a".repeat(260))));
    }
}
