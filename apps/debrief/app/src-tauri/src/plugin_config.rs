//! Which plugins run (ADR 0002, ADR 0017: each in its own process): the section "Plugins" of the settings is the one place where that is
//! kept. It is read when Debrief starts, and changed in the settings and by `plugin_set_enabled`; `plugin_reset` lifts a quarantine.

use crate::windows::Windows;
use crate::{AppState, CmdResult};
use debrief_core::{Plugin, PluginRegistry};
use std::sync::Arc;

/// Installs `all` and resolves them. A plugin that fails to install does not
/// stop Debrief: the error is logged, and a plugin whose registration failed is
/// listed as inactive with the reason (so are its dependents).
pub(crate) fn install(all: Vec<Arc<dyn Plugin>>, safe_mode: bool, disabled: &[String]) -> anyhow::Result<PluginRegistry> {
    let mut registry = PluginRegistry::new();
    if safe_mode {
        return Ok(registry);
    }
    registry.disable(disabled.iter().cloned());
    for plugin in all {
        let id = plugin.id().to_string();
        if let Err(e) = registry.install_shared(plugin) {
            log::error!(Plugin = id.as_str(); "Plugin not installed: {e:#}");
        }
    }
    registry.resolve();
    for p in registry.plugins() {
        if let Some(reason) = &p.inactive_reason {
            log::warn!(Plugin = p.id.as_str(); "Plugin inactive: {reason}");
        }
        for w in &p.warnings {
            log::info!(Plugin = p.id.as_str(); "Plugin note: {w}");
        }
    }
    Ok(registry)
}

/// Lifts plugin `id`'s quarantine in its process and in every window's registry, and tells service health.
pub(crate) fn reset_plugin_everywhere(windows: &Windows, state: &AppState, id: &str) {
    // Its process may be quarantined too.
    if let Some(p) = state.plugins.process(id) {
        p.reset();
    }
    for w in windows.all() {
        w.host.registry.reset_plugin(id);
    }
    crate::health::hub::report_plugin_reset(id);
    log::info!(Plugin = id; "Plugin re-enabled after quarantine");
}

/// Lifts a plugin's quarantine (after repeated crashes) immediately, in every window.
pub async fn plugin_reset(windows: &Windows, state: &AppState, op: crate::activity::OpId, id: String) -> CmdResult<()> {
    reset_plugin_everywhere(windows, state, &id);
    crate::activity::domain_event("plugin.reset", op.as_deref(), &[("Plugin", &id)]);
    Ok(())
}

/// Enables or disables a plugin from the next start (returns `true`: restart needed).
pub async fn plugin_set_enabled(state: &AppState, id: String, enabled: bool) -> CmdResult<bool> {
    let change = serde_json::json!({ id.as_str(): enabled });
    let set = state.settings.set(crate::settings::PLUGINS_SECTION, &change)?;
    match set.errors.first() {
        Some(e) => Err(e.message.clone().into()),
        None if set.values.get(&id).is_none() => Err(format!("there is no plugin \"{id}\"").into()),
        None => Ok(true),
    }
}
