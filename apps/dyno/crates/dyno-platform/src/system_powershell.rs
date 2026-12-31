//! Windows' own PowerShell, for the readers that the helper runs with all rights. The program lies in the system's folder, named with its
//! whole path, and it takes its modules only from its own folder, whatever `PSModulePath` the service was started with.

use crate::runner::Tool;
use dyno_core::ports::PlatformError;
use paddock_service::privileged::{KnownFolders, OsKnownFolders};
use std::path::{Path, PathBuf};

/// A run of `script`. `system` is the system's folder ([`system_folder`]).
pub fn system_powershell(system: &Path, script: &str) -> Tool {
    // Joined as text: a Windows path, also in a test on another system.
    let system = system.to_string_lossy();
    let home = format!(r"{}\WindowsPowerShell\v1.0", system.trim_end_matches(['\\', '/']));
    Tool {
        program: format!(r"{home}\powershell.exe"),
        args: ["-NoProfile", "-NonInteractive", "-Command", script].map(String::from).to_vec(),
        env: vec![("PSModulePath".into(), format!(r"{home}\Modules"))],
        at_stop: crate::running_tools::AtStop::Ended,
    }
}

/// The folder of Windows' own tools, usually `C:\Windows\System32`.
///
/// # Errors
/// Windows didn't name it. Then no PowerShell is started.
pub fn system_folder() -> Result<PathBuf, PlatformError> {
    let folder = OsKnownFolders.system_directory();
    folder.map_err(|e| {
        PlatformError::Failed(format!(
            "Windows did not name its system folder, so PowerShell was not started: {e}"
        ))
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::runner::{ToolOutput, ToolRunner};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// Notes what it is asked to run, and answers with an empty list.
    #[derive(Clone, Default)]
    pub(crate) struct Notes(pub Arc<Mutex<Vec<Tool>>>);

    impl ToolRunner for Notes {
        fn run_tool(&self, tool: &Tool, _: Duration) -> Result<ToolOutput, PlatformError> {
            self.0.lock().unwrap().push(tool.clone());
            Ok(ToolOutput {
                ok: true,
                stdout: "[]".into(),
                error: String::new(),
            })
        }
    }

    impl Notes {
        /// `count` runs, each of the PowerShell in this system folder and with its own modules only.
        pub(crate) fn are_the_systems_own(&self, count: usize, system: &str) {
            let ran = self.0.lock().unwrap();
            assert_eq!(ran.len(), count);
            for tool in ran.iter() {
                assert_eq!(tool.program, format!(r"{system}\WindowsPowerShell\v1.0\powershell.exe"));
                let modules = format!(r"{system}\WindowsPowerShell\v1.0\Modules");
                assert_eq!(tool.env, [("PSModulePath".to_string(), modules)]);
            }
        }
    }

    #[test]
    fn the_program_and_its_modules_come_from_the_systems_folder() {
        let tool = system_powershell(Path::new(r"E:\Win\System32\"), "Get-Date");
        assert_eq!(tool.program, r"E:\Win\System32\WindowsPowerShell\v1.0\powershell.exe");
        assert_eq!(tool.args, ["-NoProfile", "-NonInteractive", "-Command", "Get-Date"]);
        let modules = r"E:\Win\System32\WindowsPowerShell\v1.0\Modules".to_string();
        assert_eq!(tool.env, [("PSModulePath".to_string(), modules)]);
    }
}
