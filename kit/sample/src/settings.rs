//! The sample's settings: one of each kind.

use gpui::{App, Result};
use paddock_desktop::settings::store::{EnumOption, FieldKind, SectionOwner, SettingField, SettingsSection};
use paddock_desktop::settings::{self, appearance};
use paddock_desktop::{logging, login, removal, updates};
use std::sync::Arc;

/// Registers the sections and follows them.
pub fn start(cx: &mut App) -> Result<()> {
    let settings = settings::open(cx);
    let removal = removal::is_needed().then(|| removal::section(crate::NAME));
    for section in [
        appearance(),
        measuring(),
        storage(),
        updates::section(&updates::channels(&crate::SPEC)),
        login::section(),
    ]
    .into_iter()
    .chain(removal)
    {
        settings.register(Arc::new(section))?;
    }
    settings.register(logging::section(None, cx))?;
    settings::start(Arc::new(settings), App::restart, cx);
    Ok(())
}

fn measuring() -> SettingsSection {
    let every = FieldKind::Duration {
        min_ms: 1000,
        max_ms: 60_000,
        zero: None,
    };
    let limit = FieldKind::Float {
        min: 40.0,
        max: 110.0,
        step: 0.5,
        unit: Some("°C".into()),
    };
    let readers = FieldKind::Int {
        min: 1,
        max: 16,
        step: 1,
        unit: Some("threads".into()),
    };
    SettingsSection::new("measuring", "Measuring", SectionOwner::App)
        .describe("What is read, and how often.")
        .field(SettingField::new("every", "Read again after", every, 2000).describe("A shorter time needs more of the processor."))
        .field(SettingField::new("limit", "Warn above", limit, 85.0).describe("The temperature of the hottest core."))
        .field(SettingField::new("disks", "Read sleeping disks", FieldKind::Bool, false).describe("This wakes them."))
        .field(SettingField::new("readers", "Readers", readers, 4).needs_restart())
        .field(SettingField::new("raw", "Keep raw values", FieldKind::Bool, false).as_advanced())
}

fn storage() -> SettingsSection {
    let most = FieldKind::Size {
        min_bytes: 1 << 20,
        max_bytes: 1 << 30,
    };
    let format = FieldKind::Enum {
        options: vec![EnumOption::new("csv", "Table (CSV)"), EnumOption::new("json", "JSON")],
    };
    SettingsSection::new("storage", "Storage", SectionOwner::App)
        .describe("Where measurements go.")
        .field(SettingField::new("folder", "Folder", FieldKind::Path { dir: true }, "").describe("Without one, the program's own folder."))
        .field(SettingField::new("most", "Most space", most, 100 << 20))
        .field(SettingField::new("format", "Format of an export", format, "csv"))
        .field(
            SettingField::new(
                "skip",
                "Sensors to leave out",
                FieldKind::StringList { max_items: 20 },
                Vec::<String>::new(),
            )
            .describe("By their names."),
        )
}
