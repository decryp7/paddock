//! The entry with the system that this program runs on. No test calls it: it would change the login items of the computer.

use super::{Item, State};
use paddock_service::launch::refuse_unstable_location;
use std::ffi::OsString;
use std::path::PathBuf;

#[cfg(not(target_os = "macos"))]
use {paddock_service::login::Autostart, paddock_service::system::RealSystem};
#[cfg(target_os = "macos")]
use {
    paddock_service::login::{AppServiceAutostart, Autostart},
    paddock_service::native::SmAppService,
    paddock_service::port::{AppService, AppServiceStatus},
};

#[cfg(windows)]
type Entry = Result<paddock_service::login::UserRunEntry, String>;
#[cfg(target_os = "linux")]
type Entry = Result<paddock_service::login::XdgAutostart, String>;

/// The program's entry with this system: a login item on macOS, the person's own `Run` value on Windows, an autostart file on Linux.
pub struct Native {
    name: &'static str,
    exe: Result<PathBuf, String>,
    #[cfg(not(target_os = "macos"))]
    entry: Entry,
}

impl Native {
    /// The entry of the program with this name. `id` names the entry itself where the system wants a name: one that no other program has, such
    /// as `net.example.program`.
    #[cfg_attr(target_os = "macos", expect(unused_variables, reason = "macOS knows the program by its bundle"))]
    pub fn new(name: &'static str, id: &'static str) -> Self {
        let exe = std::env::current_exe().map(|exe| program(exe, &|name| std::env::var_os(name)));
        #[cfg(not(target_os = "macos"))]
        let item = paddock_service::login::AppItem {
            name,
            file_stem: id,
            run_value: id,
            args: &["--hidden"],
        };
        Self {
            name,
            exe: exe.as_ref().map(Clone::clone).map_err(ToString::to_string),
            #[cfg(windows)]
            entry: item.windows_run(exe, Box::new(RealSystem::new()), Box::new(paddock_service::login::ProcessElevation)),
            #[cfg(target_os = "linux")]
            entry: item.xdg(
                paddock_service::login::xdg_config_dir(std::env::var_os("XDG_CONFIG_HOME"), std::env::var_os("HOME")),
                exe,
                Box::new(RealSystem::new()),
            ),
        }
    }
}

impl Item for Native {
    #[cfg(target_os = "macos")]
    fn state(&mut self) -> Result<State, String> {
        Ok(match SmAppService::main_app().status() {
            AppServiceStatus::Enabled => State::On,
            AppServiceStatus::RequiresApproval => State::Waits,
            // macOS doesn't know a program that was never registered.
            AppServiceStatus::NotRegistered | AppServiceStatus::NotFound => State::Off,
        })
    }

    #[cfg(not(target_os = "macos"))]
    fn state(&mut self) -> Result<State, String> {
        let on = self.entry.as_mut().map_err(|why| why.clone())?.is_on()?;
        Ok(if on { State::On } else { State::Off })
    }

    fn set(&mut self, on: bool) -> Result<(), String> {
        if on {
            refuse_unstable_location(self.exe.as_ref().map_err(Clone::clone)?, self.name)?;
        }
        #[cfg(target_os = "macos")]
        return AppServiceAutostart::new(Box::new(SmAppService::main_app())).set(on);
        #[cfg(not(target_os = "macos"))]
        self.entry.as_mut().map_err(|why| why.clone())?.set(on)
    }

    #[cfg(target_os = "macos")]
    fn open_system_settings(&mut self) {
        SmAppService::main_app().open_login_items();
    }
}

/// Whether this program runs from an `AppImage`.
pub(crate) fn is_appimage() -> bool {
    std::env::current_exe().is_ok_and(|exe| program(exe.clone(), &|name| std::env::var_os(name)) != exe)
}

/// The file that starts this program again. An `AppImage` runs from a folder that goes when it ends; the file itself is in `APPIMAGE`. A
/// program that was started by an `AppImage` inherits the variable, so its own place decides.
fn program(exe: PathBuf, env: &dyn Fn(&str) -> Option<OsString>) -> PathBuf {
    let inside = env("APPDIR").is_some_and(|dir| !dir.is_empty() && exe.starts_with(dir));
    env("APPIMAGE").filter(|_| inside).map_or(exe, PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_appimage_is_started_by_its_file() {
        let started = |exe: &str, dir: Option<&str>| {
            let env = |name: &str| match name {
                "APPDIR" => dir.map(OsString::from),
                _ => Some("/home/a/Sample.AppImage".into()),
            };
            program(exe.into(), &env)
        };
        let mounted = Some("/tmp/.mount_x");
        assert_eq!(
            started("/tmp/.mount_x/usr/bin/sample", mounted),
            PathBuf::from("/home/a/Sample.AppImage")
        );
        // Another program's AppImage started this one.
        for dir in [mounted, None, Some("")] {
            assert_eq!(started("/usr/bin/sample", dir), PathBuf::from("/usr/bin/sample"));
        }
    }
}
