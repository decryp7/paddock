//! The causes of a slow computer: how each looks, and where it leads to. The engine finds them.

use crate::pages::words;
use dyno_core::diagnosis::{Cause, CauseKind, Hint, HintLink};
use gpui::component::IconName;
use gpui::number::Region;

/// The icon of this kind.
pub(crate) fn icon(kind: CauseKind) -> IconName {
    match kind {
        CauseKind::NothingWrong => IconName::CircleCheck,
        CauseKind::CpuHog | CauseKind::GpuBusy => IconName::Cpu,
        CauseKind::MemoryPressure => IconName::MemoryStick,
        CauseKind::DiskQueue | CauseKind::LowDiskSpace => IconName::HardDrive,
        CauseKind::ThermalThrottling => IconName::Sun,
        CauseKind::OsUpdate => IconName::RefreshCw,
        CauseKind::AntivirusScan => IconName::TriangleAlert,
        CauseKind::Indexing => IconName::Search,
    }
}

/// The page that a hint leads to. One without is only words.
pub(crate) fn leads_to(hint: &Hint) -> Option<&'static str> {
    hint.link.map(|link| match link {
        HintLink::TaskManager => "processes",
        HintLink::Startup => "health",
    })
}

/// How sure the engine is of it.
pub(crate) fn sure(cause: &Cause, region: &Region) -> String {
    words::percent((f64::from(cause.confidence) * 100.0).round(), region)
}
