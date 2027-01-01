//! The library as `tests/it` loads it into .NET: the same code as the one that ships, and with the planted faults inside. It is an example because
//! cargo puts an example at a fixed place, where the checks find it. Nobody ships it.
#[cfg(feature = "runtime")]
pub use debrief_exact::runtime::DllGetClassObject;
