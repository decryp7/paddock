//! The limits that stop a plugin's work, as rows of a registry (family ADR 0019): which limit, its bounds and what raises it. An
//! error carries the limit as a type ([`crate::guard::OverLimit`]) up to the import's result; its words are made here, at the end.

use debrief_plugin_api::manifest::MAX_MEMORY_LIMIT;
use debrief_plugin_api::sandbox::{DEFAULT_MEMORY_LIMIT, MIN_MEMORY_LIMIT};
use paddock_limits::{LimitExceeded, LimitRow, Quantity, Registry, Remedy, RowValue, SettingLabels, SettingPath};

/// Settings ▸ Performance ▸ Plugin memory cap.
const PLUGIN_MEMORY_SETTING: SettingPath = SettingPath::new("performance.pluginMemoryMb");

/// The memory cap of every plugin that has no cap of its own.
pub const PLUGIN_MEMORY: LimitRow = LimitRow::stop(
    "plugin.memory",
    Quantity::Bytes(DEFAULT_MEMORY_LIMIT),
    Quantity::Bytes(MIN_MEMORY_LIMIT),
    Quantity::Bytes(MAX_MEMORY_LIMIT),
    RowValue::Setting {
        path: PLUGIN_MEMORY_SETTING,
    },
    Remedy::RaiseSetting {
        path: PLUGIN_MEMORY_SETTING,
    },
);

/// The memory cap of one plugin: what the user set for it, or what it asks for in its manifest.
pub const PLUGIN_OWN_MEMORY: LimitRow = LimitRow::stop(
    "plugin.own_memory",
    Quantity::Bytes(DEFAULT_MEMORY_LIMIT),
    Quantity::Bytes(MIN_MEMORY_LIMIT),
    Quantity::Bytes(MAX_MEMORY_LIMIT),
    RowValue::ByRequest,
    Remedy::None,
);

static ROWS: [LimitRow; 2] = [PLUGIN_MEMORY, PLUGIN_OWN_MEMORY];

/// The rows of this crate.
pub const REGISTRY: Registry = Registry::new(&ROWS);

/// The words of the settings page for the paths above (a test of the app compares them with its schema).
pub struct Labels;

impl SettingLabels for Labels {
    fn label(&self, path: SettingPath) -> Option<(&str, &str)> {
        (path == PLUGIN_MEMORY_SETTING).then_some(("Performance", "Plugin memory cap"))
    }
}

/// What a person reads: what stopped, the value it reached, the limit, and a next step that helps.
pub fn message(limit: &LimitExceeded) -> String {
    let at_most = REGISTRY
        .get(limit.id)
        .is_some_and(|row| limit.limit.unit_eq(row.max) && limit.limit.amount() >= row.max.amount());
    if at_most {
        // Nothing raises it any more, so the way out is the file.
        let what = limit.message_with(&Registry::new(&[]), &Labels);
        return format!("{what} That is the most a plugin can get, so use a smaller file.");
    }
    let what = limit.message_with(&REGISTRY, &Labels);
    if limit.id == PLUGIN_OWN_MEMORY.id {
        return format!("{what} Raise this plugin's own cap in the Plugins panel.");
    }
    what
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_limits::{LimitId, Scope};

    fn stopped(id: LimitId, limit_mb: u64) -> LimitExceeded {
        LimitExceeded::new(id, Quantity::Bytes(limit_mb << 20), Scope::Plugin)
            .reaching(Quantity::Bytes((limit_mb + 7) << 20))
            .unwrap()
    }

    #[test]
    fn the_registry_holds_its_rules() {
        REGISTRY.check().unwrap();
    }

    #[test]
    fn the_next_step_raises_the_cap_that_stopped_it() {
        let all = message(&stopped(PLUGIN_MEMORY.id, 128));
        assert!(all.contains("the limit is 128 MiB."), "{all}");
        assert!(
            all.ends_with("Raise it in Settings \u{2192} Performance \u{2192} Plugin memory cap."),
            "{all}"
        );
        let own = message(&stopped(PLUGIN_OWN_MEMORY.id, 128));
        assert!(own.ends_with("Raise this plugin's own cap in the Plugins panel."), "{own}");
        // At the highest value there is nothing to raise.
        for id in [PLUGIN_MEMORY.id, PLUGIN_OWN_MEMORY.id] {
            let most = message(&stopped(id, MAX_MEMORY_LIMIT >> 20));
            assert!(most.ends_with("use a smaller file.") && !most.contains("Raise"), "{most}");
        }
    }
}
