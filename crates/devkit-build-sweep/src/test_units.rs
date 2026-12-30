//! Units for the tests of this crate, written by hand.

use paddock_env::file_time::set_modified;
use std::path::Path;
use std::time::SystemTime;

/// A finished unit without dependencies whose fingerprint folder is `dir`.
pub(crate) fn unit(dir: &Path, marked: SystemTime, built: SystemTime) {
    unit_on(dir, 1, &[], marked, built);
}

/// A finished unit with the fingerprint `own` that was built on units with the fingerprints `deps`.
pub(crate) fn unit_on(dir: &Path, own: u64, deps: &[u64], marked: SystemTime, built: SystemTime) {
    std::fs::create_dir_all(dir).unwrap();
    let deps: Vec<_> = deps
        .iter()
        .map(|d| serde_json::json!([7, "dep", false, d]))
        .collect();
    let json = serde_json::json!({ "deps": deps }).to_string();
    let mark: String = own
        .to_le_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    for (file, text, time) in [("lib-a", mark, marked), ("lib-a.json", json, built)] {
        std::fs::write(dir.join(file), text).unwrap();
        set_modified(&dir.join(file), time).unwrap();
    }
    for ancestor in dir.ancestors().take(2) {
        set_modified(ancestor, built).unwrap();
    }
}
