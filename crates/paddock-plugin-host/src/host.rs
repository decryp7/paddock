//! The set of an app's plugins: discovered from the plugins folder, one [`Supervisor`] each, with the operations the
//! Plugins view needs (list with status, install and update, enable, grant, remove, re-enable after a quarantine).

use crate::config::HostConfig;
use crate::grants::Grants;
use crate::installed::{Inspection, Installed, PluginsDir};
use crate::services::RunningTask;
use crate::status::Status;
use crate::supervisor::Supervisor;
use paddock_ipc::Leftover;
use paddock_plugin_package::{PackageError, PermissionRequest, TrustPolicy};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// One line of the Plugins view.
#[derive(Debug, Clone)]
pub struct PluginInfo {
    /// The plugin's id.
    pub id: String,
    /// Display name (the id when the manifest cannot be read).
    pub name: String,
    /// Version (empty when the manifest cannot be read).
    pub version: String,
    /// The status, with the reason for a refusal or quarantine.
    pub status: Status,
    /// What it asks for.
    pub requested: Vec<PermissionRequest>,
    /// What the user granted.
    pub grants: Grants,
    /// What it contributes (`tool:collector`, `view:findings`, `extension:debrief.import`).
    pub contributions: Vec<String>,
    /// Its running background tasks.
    pub tasks: Vec<RunningTask>,
}

/// An app's plugins.
pub struct PluginHost {
    dir: PluginsDir,
    cfg: Arc<HostConfig>,
    plugins: Mutex<BTreeMap<String, Supervisor>>,
    unreadable: Mutex<BTreeMap<String, String>>,
}

impl PluginHost {
    /// Discovers the plugins in `dir`. Nothing is started; one that cannot be read is listed as refused with the reason.
    pub fn load(dir: PluginsDir, cfg: Arc<HostConfig>) -> PluginHost {
        let host = PluginHost {
            dir,
            cfg,
            plugins: Mutex::default(),
            unreadable: Mutex::default(),
        };
        host.rescan();
        host
    }

    /// Reads the plugins folder again, keeping the supervisors of plugins that did not change, and all of them when the folder cannot be
    /// read.
    pub fn rescan(&self) {
        let mut plugins = lock(&self.plugins);
        let mut unreadable = lock(&self.unreadable);
        unreadable.clear();
        let mut seen = Vec::new();
        let listed = self.dir.list();
        for entry in listed.plugins {
            match entry {
                Ok(installed) => {
                    let id = installed.manifest.id.to_string();
                    seen.push(id.clone());
                    plugins
                        .entry(id)
                        .or_insert_with(|| Supervisor::new(self.cfg.clone(), installed));
                }
                Err((id, e)) => {
                    seen.push(id.clone());
                    plugins.remove(&id);
                    unreadable.insert(id, e.to_string());
                }
            }
        }
        if let Some(why) = listed.unread {
            // A plugin that is missing in this list may still be installed: it goes on.
            let folder = self.dir.root().display().to_string();
            log::warn!("The plugins folder {folder} could not be read to its end: {why}");
            unreadable.insert(folder, why.to_string());
            return;
        }
        plugins.retain(|id, sup| {
            let keep = seen.contains(id);
            if !keep {
                sup.stop();
            }
            keep
        });
    }

    /// The supervisor of `id`.
    pub fn get(&self, id: &str) -> Option<Supervisor> {
        lock(&self.plugins).get(id).cloned()
    }

    /// Every plugin for the Plugins view, by id.
    pub fn list(&self) -> Vec<PluginInfo> {
        let mut out: Vec<PluginInfo> = lock(&self.plugins)
            .values()
            .map(|s| {
                let m = s.manifest();
                PluginInfo {
                    id: s.id().into(),
                    name: m.name.clone(),
                    version: m.version.to_string(),
                    status: s.status(),
                    requested: m.permissions.clone(),
                    grants: s.grants(),
                    contributions: m.contribution_keys(),
                    tasks: s.tasks(),
                }
            })
            .collect();
        out.extend(lock(&self.unreadable).iter().map(|(id, why)| PluginInfo {
            id: id.clone(),
            name: id.clone(),
            version: String::new(),
            status: Status::Refused(why.clone()),
            requested: Vec::new(),
            grants: Grants::none(),
            contributions: Vec::new(),
            tasks: Vec::new(),
        }));
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// What installing the package at `path` would do.
    pub fn inspect(&self, path: &Path, trust: &TrustPolicy) -> Result<Inspection, PackageError> {
        self.dir.inspect(path, trust, &self.cfg.info)
    }

    /// Installs or updates from the package at `path` that the user reviewed as `digest`. The old process is stopped first, and nothing is
    /// installed when one of the old processes may still run; the new program is verified again before its first start.
    pub fn install(
        &self,
        path: &Path,
        trust: &TrustPolicy,
        digest: &str,
        grants: Grants,
    ) -> Result<Installed, PackageError> {
        let package = self.inspect(path, trust)?;
        // One that cannot be installed is refused below, and stops nobody.
        if package.digest == digest && package.installable().is_ok() {
            self.end_or_refuse(package.manifest.id.as_str())?;
        }
        let installed = self
            .dir
            .install(path, trust, &self.cfg.info, digest, grants)?;
        let id = installed.manifest.id.to_string();
        let new = Supervisor::new(self.cfg.clone(), installed.clone());
        let old = lock(&self.plugins).remove(&id);
        if let Some(old) = old {
            // A call since then may have started the old version again. A later removal asks about its processes, too.
            new.also_left(old.end());
        }
        lock(&self.unreadable).remove(&id);
        lock(&self.plugins).insert(id, new);
        Ok(installed)
    }

    /// Switches a plugin on or off (kept in its record).
    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<(), PackageError> {
        self.dir.set_enabled(id, enabled)?;
        if let Some(s) = self.get(id) {
            s.set_enabled(enabled);
        }
        Ok(())
    }

    /// Changes what the user granted (kept in its record).
    pub fn set_grants(&self, id: &str, grants: Grants) -> Result<(), PackageError> {
        self.dir.set_grants(id, grants.clone())?;
        if let Some(s) = self.get(id) {
            s.set_grants(grants);
        }
        Ok(())
    }

    /// Re-enables a quarantined plugin.
    pub fn release(&self, id: &str) {
        if let Some(s) = self.get(id) {
            s.release();
        }
    }

    /// Ends the processes of `id`, before its files are deleted or replaced. An error when one of them may still run.
    fn end_or_refuse(&self, id: &str) -> Result<(), PackageError> {
        let left = self.get(id).map_or(Leftover::Nobody, |s| s.end());
        if left == Leftover::Nobody {
            return Ok(());
        }
        left.logged(&format!("plugin {id}, whose files are to be deleted,"));
        Err(PackageError::Io(format!(
            "Plugin {id} was stopped, but one of its programs may still run, so its files stay as they are. Try again later, or after a \
             restart of the computer."
        )))
    }

    /// Removes a plugin: its process is stopped and its folders deleted (its data too unless `keep_data`). The plugin stays, stopped, when
    /// one of its processes may still run.
    pub fn remove(&self, id: &str, keep_data: bool) -> Result<(), PackageError> {
        self.end_or_refuse(id)?;
        lock(&self.plugins).remove(id);
        self.cfg.quarantine.release(id);
        self.dir.remove(id, keep_data)
    }

    /// Stops every plugin process (the app is closing).
    pub fn stop_all(&self) {
        for s in lock(&self.plugins).values() {
            s.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_that_may_still_run_keeps_its_files() {
        let (s, _, dir) = crate::supervisor::tests::supervisor();
        let id = s.id().to_string();
        let files = dir.path().join("plugins").join(&id);
        std::fs::create_dir_all(&files).unwrap();
        let host = PluginHost {
            dir: PluginsDir::new(dir.path().join("plugins"), s.config().clock.clone()),
            cfg: s.config(),
            plugins: Mutex::new(BTreeMap::from([(id.clone(), s.clone())])),
            unreadable: Mutex::default(),
        };
        s.also_left(Leftover::NotKnown("a test says so".into()));
        for _ in 0..2 {
            let why = host.remove(&id, false).unwrap_err().to_string();
            assert!(why.contains("may still run"), "{why}");
            assert!(files.try_exists().unwrap() && host.get(&id).is_some());
        }
        s.forget_left();
        host.remove(&id, false).unwrap();
        assert!(!files.try_exists().unwrap() && host.get(&id).is_none());
    }
}
