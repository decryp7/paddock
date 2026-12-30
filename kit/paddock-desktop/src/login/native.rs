//! The entry with the system that this program runs on. No test calls it: it would change the login items of the computer.

use super::{Item, State};
use paddock_env::appimage::runs_from;
use paddock_service::launch::refuse_unstable_location;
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
    #[cfg_attr(target_os = "macos", expect(unused_variables, reason = "macOS knows the program by its bundle"))]
    pub fn new(name: &'static str, id: &'static str) -> Self {
        let exe = std::env::current_exe().map(|exe| from_appimage(&exe).unwrap_or(exe));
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
