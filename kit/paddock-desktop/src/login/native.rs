//! The entry with the system that this program runs on. No test calls it: it would change the login items of the computer.

use super::{Item, State};
use paddock_env::appimage::runs_from;
use paddock_service::launch::refuse_unstable_location;
use paddock_service::login::AppItem;
use std::path::{Path, PathBuf};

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
    pub fn new(name: &'static str, id: &'static str) -> Self {
        Self::of(AppItem {
            name,
            file_stem: id,
            run_value: id,
            args: &["--hidden"],
        })
    }

    /// The entry that is described by `item`, for a program that names its entry itself.
    pub fn of(item: AppItem<'static>) -> Self {
        let name = item.name;
        let exe = std::env::current_exe().map(|exe| from_appimage(&exe).unwrap_or(exe));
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

    #[cfg(windows)]
    fn state(&mut self) -> Result<State, String> {
        use paddock_service::login::RunState;
        Ok(match self.entry.as_mut().map_err(|why| why.clone())?.state()? {
            RunState::On => State::On,
            RunState::Off => State::Off,
            RunState::SwitchedOff => State::SwitchedOff,
        })
    }

    #[cfg(target_os = "linux")]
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

/// Whether this program runs from an `AppImage`: that is there only while it runs, so no service of the system can start a part of it.
pub fn is_appimage() -> bool {
    this_program().is_some_and(|exe| from_appimage(&exe).is_some())
}

/// The file that a restart starts, when the system has to be told: that of the `AppImage` that this program runs from, and else on Linux the
/// program's own file. It has to be asked for at the start: once an update is in its place, Linux calls the running program a deleted one.
pub(crate) fn starts_again() -> Option<PathBuf> {
    let exe = this_program()?;
    from_appimage(&exe).or_else(|| cfg!(target_os = "linux").then_some(exe))
}

fn this_program() -> Option<PathBuf> {
    std::env::current_exe()
        .inspect_err(|e| log::error!("the program doesn't know its own file: {e}"))
        // conformance: dropped-error — said in the log above; the switch then says that it is not known
        .ok()
}

fn from_appimage(exe: &Path) -> Option<PathBuf> {
    runs_from(exe, &|name| std::env::var_os(name))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;

    /// Only looked at: neither `state` nor `set` is called, so nothing of this computer is read or changed.
    #[test]
    fn a_program_names_its_entry_itself() {
        let entry = Native::of(AppItem {
            name: "Sample",
            file_stem: "sample-file",
            run_value: "sample-value",
            args: &["--quiet"],
        });
        assert_eq!(entry.name, "Sample");
        #[cfg(windows)]
        assert!(entry.entry.unwrap().command().ends_with("\" --quiet"));
        #[cfg(target_os = "linux")]
        {
            let text = entry.entry.unwrap().definition();
            assert!(text.contains("\nName=Sample\n") && text.contains(" \"--quiet\"\n"), "{text}");
        }
    }
}
