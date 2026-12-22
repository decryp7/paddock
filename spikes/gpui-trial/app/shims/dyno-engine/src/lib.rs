//! See Cargo.toml. The modules `time`, `protocol` and `CounterReading` are the few lines of the originals that the included
//! files name.

pub mod time {
    /// Milliseconds since the Unix epoch (UTC).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize, Default)]
    #[serde(transparent)]
    pub struct Timestamp(pub i64);
}

#[path = "../../../../../../apps/dyno/crates/dyno-core/src/metrics.rs"]
pub mod metrics;

pub mod counters;

pub mod protocol {
    use crate::metrics::{MemoryPressure, SystemSample};

    /// One app's use, as the mock's groups carry it.
    #[derive(Debug, Clone, PartialEq, serde::Deserialize)]
    pub struct AppGroup {
        pub id: String,
        pub name: String,
        pub cpu: Measured,
        pub memory: Measured,
    }
    #[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
    pub struct Measured {
        pub value: f64,
    }
    impl AppGroup {
        pub fn cpu_read(&self) -> f32 {
            self.cpu.value as f32
        }
    }

    #[derive(Debug, Clone, PartialEq, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct LiveUpdate {
        pub system: SystemSample,
        #[serde(default = "normal")]
        pub pressure: MemoryPressure,
        pub top_cpu: Vec<AppGroup>,
        pub top_memory: Vec<AppGroup>,
    }
    fn normal() -> MemoryPressure {
        MemoryPressure::Normal
    }
}

pub mod widgets;
