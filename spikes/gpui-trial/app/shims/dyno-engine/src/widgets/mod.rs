//! See Cargo.toml.

/// The largest layout read, in bytes.
pub const MAX_BYTES: usize = 128 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DynoSurface {
    Dashboard,
}

#[path = "../../../../../../../apps/dyno/crates/dyno-core/src/widgets/dashboard.rs"]
pub mod dashboard;
#[path = "../../../../../../../apps/dyno/crates/dyno-core/src/widgets/metric.rs"]
pub mod metric;
#[path = "../../../../../../../apps/dyno/crates/dyno-core/src/widgets/reading.rs"]
pub mod reading;
pub use dashboard::{DashboardCatalogue, DashboardKind, DashboardWidget, Thresholds, WidgetOptions};
pub use metric::Metric;
pub use reading::{MetricReading, read_metric};
