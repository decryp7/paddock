//! The folders of an app's second program (an agent, a service). Two programs never write one file: the window has the app's own folders,
//! the other program a folder below each of them. Whoever looks for that program's files asks here too.

use std::path::{Path, PathBuf};

use super::{AppDirs, Os, ProcessVars, Source, Vars};
use crate::app::AppId;
use crate::error::{EnvError, Result, io};
use crate::private::private_fallback_dir;

/// A program of an app that keeps files of its own.
#[derive(Debug, Clone, Copy)]
pub struct Part<'a> {
    /// The app that it belongs to.
    pub app: &'a AppId,
    /// Its folder below each of the app's.
    pub name: &'a str,
    /// The variable that names another folder for it. Nothing is added to that folder: cache and logs lie in it.
    pub variable: &'a str,
}

impl Part<'_> {
    /// The folders on this computer. Without a home folder it is a private one below the temporary folder ([`private_fallback_dir`]).
    ///
    /// # Errors
    /// No folder of this account is known, and no private one can be made.
    #[expect(
        clippy::disallowed_methods,
        reason = "only the base under which `private_fallback_dir` makes a private folder; it is never used itself"
    )]
    pub fn current(&self) -> Result<AppDirs> {
        let exe = std::env::current_exe().map_err(io("find", Path::new("the running program")))?;
        self.resolve(
            &ProcessVars,
            exe.parent(),
            cfg!(debug_assertions),
            &std::env::temp_dir(),
        )
    }

    /// [`Part::current`] with the environment, the program's folder and the temporary folder handed in.
    ///
    /// # Errors
    /// As [`Part::current`].
    pub fn resolve(
        &self,
        vars: &dyn Vars,
        exe_dir: Option<&Path>,
        allow_override: bool,
        temp: &Path,
    ) -> Result<AppDirs> {
        match self.on(Os::current(), vars, exe_dir, allow_override) {
            Err(EnvError::NoHome(_)) => {
                let folder = private_fallback_dir(temp, self.app.name())?;
                Ok(AppDirs::one_folder(self.app, Source::Fallback, folder))
            }
            known => known,
        }
    }

    /// The rule alone, for `os`; it makes nothing.
    ///
    /// # Errors
    /// As [`AppDirs::resolve`], for a system whose home folder isn't known too.
    pub fn on(
        &self,
        os: Os,
        vars: &dyn Vars,
        exe_dir: Option<&Path>,
        allow_override: bool,
    ) -> Result<AppDirs> {
        if let Some(named) = vars.get(self.variable).filter(|v| !v.is_empty()) {
            return Ok(AppDirs::named(self.app, named));
        }
        Ok(AppDirs::resolve(self.app, os, vars, exe_dir, allow_override)?.below(self.name))
    }
}

impl AppDirs {
    /// Everything in `folder`, which somebody chose for this one program.
    pub fn named(app: &AppId, folder: impl Into<PathBuf>) -> Self {
        Self::one_folder(app, Source::Named, folder.into())
    }

    /// The folders `part` below these.
    #[must_use]
    pub fn below(&self, part: &str) -> Self {
        Self {
            app: self.app.clone(),
            source: self.source,
            data: self.data.join(part),
            config: self.config.join(part),
            cache: self.cache.join(part),
            logs: self.logs.join(part),
            runtime: self.runtime.join(part),
            legacy_roaming: None,
        }
    }

    fn one_folder(app: &AppId, source: Source, folder: PathBuf) -> Self {
        Self {
            app: app.clone(),
            source,
            config: folder.clone(),
            cache: folder.join("cache"),
            logs: folder.join("logs"),
            runtime: folder.join("run"),
            data: folder,
            legacy_roaming: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MapVars;

    fn on(os: Os, vars: &MapVars) -> Result<AppDirs> {
        let app = AppId::new("pitwall", "Pitwall").unwrap();
        let part = Part {
            app: &app,
            name: "agent",
            variable: "PITWALL_AGENT_DIR",
        };
        part.on(os, vars, None, true)
    }

    fn here() -> MapVars {
        MapVars::new()
            .with("HOME", "/home/u")
            .with("USERPROFILE", "C:\\Users\\u")
    }

    #[test]
    fn each_folder_lies_below_the_apps_own_on_every_system() {
        let app = AppId::new("pitwall", "Pitwall").unwrap();
        for os in [Os::MacOs, Os::Windows, Os::Linux] {
            let window = AppDirs::resolve(&app, os, &here(), None, true).unwrap();
            let agent = on(os, &here()).unwrap();
            for (mine, apps) in [
                (agent.data(), window.data()),
                (agent.config(), window.config()),
                (agent.cache(), window.cache()),
                (agent.logs(), window.logs()),
                (agent.runtime(), window.runtime()),
            ] {
                assert_eq!(mine, apps.join("agent"), "{os:?}");
            }
            assert_eq!(agent.source(), Source::Os);
        }
    }

    #[test]
    fn a_named_folder_gets_nothing_added_and_an_empty_name_counts_for_nothing() {
        let named = on(Os::Linux, &here().with("PITWALL_AGENT_DIR", "/named")).unwrap();
        assert_eq!(named.source(), Source::Named);
        assert_eq!(
            (named.data(), named.cache(), named.logs()),
            (
                // conformance: abs-path — a path of another system as text; nothing here asks this system about it
                Path::new("/named"),
                // conformance: abs-path — a path of another system as text; nothing here asks this system about it
                Path::new("/named/cache"),
                // conformance: abs-path — a path of another system as text; nothing here asks this system about it
                Path::new("/named/logs")
            )
        );
        let empty = on(Os::Linux, &here().with("PITWALL_AGENT_DIR", "")).unwrap();
        assert_eq!(empty.source(), Source::Os);
    }

    /// Whoever moves the whole app moves its second program with it.
    #[test]
    fn the_apps_own_override_moves_it_too() {
        let moved = on(Os::Linux, &here().with("PITWALL_HOME", "/moved")).unwrap();
        assert_eq!(moved.source(), Source::Override);
        // conformance: abs-path — a path of another system as text; nothing here asks this system about it
        assert_eq!(moved.data(), Path::new("/moved/data/agent"));
    }

    #[test]
    fn without_a_home_folder_the_rule_knows_none() {
        assert!(matches!(
            on(Os::Linux, &MapVars::new()),
            Err(EnvError::NoHome(_))
        ));
    }
}
