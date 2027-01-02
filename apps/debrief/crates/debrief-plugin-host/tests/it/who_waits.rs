//! Every place that starts a plugin or the store's worker, or waits for one, and what a Cancel does there. The places come from a search
//! in the source, so a new one fails here until somebody has said what a Cancel does there.

use std::collections::BTreeSet;
use std::path::Path;

const HEARS: &str = "the call ends, also while the process starts";
const ITS_CALLER: &str = "as its caller says";
const NOBODY: &str = "nobody can cancel it: it ends with the answer, or when the process no longer works";

const PLACES: &[(&str, &str)] = &[
    // The plugins.
    (
        "plugin-host/builtins.rs a_missing_binary_means_no_plugins_with_a_reason",
        "a test: nothing starts",
    ),
    ("plugin-host/builtins.rs load_manifests", NOBODY),
    ("plugin-host/builtins.rs load", NOBODY),
    ("plugin-host/builtins.rs load_with", NOBODY),
    ("plugin-host/builtins.rs warm_up", "nobody waits; the end of Debrief ends the start"),
    ("plugin-host/document.rs sniff", NOBODY),
    ("plugin-host/document.rs import", HEARS),
    ("plugin-host/document.rs resymbolise", NOBODY),
    ("plugin-host/installed.rs probe", NOBODY),
    ("plugin-host/output.rs save_output", "the plugin's own call ends it"),
    ("plugin-host/process.rs answer", HEARS),
    ("plugin-host/process.rs ask", ITS_CALLER),
    ("plugin-host/process.rs asked", ITS_CALLER),
    ("plugin-host/process.rs begun", "only sends the call"),
    ("plugin-host/process.rs call", NOBODY),
    ("plugin-host/process.rs held", HEARS),
    ("plugin-host/process.rs settings_applied", "belongs to the start, and ends with it"),
    ("plugin-host/process.rs warm_up", "nobody waits; the end of Debrief ends the start"),
    ("plugin-host/profile.rs run_import", NOBODY),
    ("plugin-host/profile.rs sniff", NOBODY),
    ("plugin-host/remote.rs annotate", NOBODY),
    ("plugin-host/remote.rs call", "the import's, where it is for one"),
    ("plugin-host/remote.rs import_call", HEARS),
    ("plugin-host/remote.rs invoke", HEARS),
    ("plugin-host/remote.rs stop", HEARS),
    // The store's worker.
    ("store-client/client.rs ask", ITS_CALLER),
    ("store-client/client.rs call", NOBODY),
    ("store-client/client.rs call_controlled", HEARS),
    ("store-client/client.rs on_lease", ITS_CALLER),
    ("store-client/client.rs open_project", NOBODY),
    ("store-client/client.rs open_with_files", NOBODY),
    ("store-client/client.rs set_third_party", NOBODY),
    ("store-client/client.rs warm_up", "nobody waits; the end of Debrief ends the start"),
    ("store-client/client.rs worker_status", NOBODY),
    ("store-client/remote_ports.rs remote_close", NOBODY),
    ("store-client/remote_ports.rs remote_scan", HEARS),
    ("store-worker/plugins.rs builtins", NOBODY),
];

/// What starts a process or waits for one.
const WAITS: &[&str] = &[
    ".lease()",
    ".running()",
    ".sup.call(",
    "lease_while(",
    ".stream_request(",
    ".request(&",
    "waiting::answer(",
    ".call_lending(",
    ".asked(req",
    ".ask(req",
    ".on_lease(",
    "PluginRequest::Manifest, ",
    "load_manifests(",
    "load_manifests_within(",
    "Builtins::load",
    ".warm_up()",
];

/// The functions of `source` that have one of [`WAITS`].
fn places(name: &str, source: &str, found: &mut BTreeSet<String>) {
    let mut function = String::new();
    for line in source.lines().filter(|l| !l.trim_start().starts_with("//")) {
        // A function inside another one belongs to it, except a method of a type.
        let indent = line.len() - line.trim_start().len();
        let declared = line
            .split_once("fn ")
            .filter(|(before, _)| indent <= 4 && before.split_whitespace().all(|w| matches!(w, "pub" | "pub(crate)" | "pub(super)")));
        if let Some((_, rest)) = declared {
            function = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        } else if WAITS.iter().any(|w| line.contains(w)) {
            found.insert(format!("{name} {function}"));
        }
    }
}

#[test]
fn whoever_waits_for_a_process_says_what_a_cancel_does() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut found = BTreeSet::new();
    for package in ["plugin-host", "store-client", "store-worker"] {
        for entry in std::fs::read_dir(crates.join(format!("debrief-{package}")).join("src")).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                let file = path.file_name().unwrap().to_string_lossy().into_owned();
                places(&format!("{package}/{file}"), &std::fs::read_to_string(&path).unwrap(), &mut found);
            }
        }
    }
    let said: BTreeSet<String> = PLACES.iter().map(|(place, _)| (*place).to_string()).collect();
    assert_eq!(said.len(), PLACES.len(), "a place stands in the table once");
    assert_eq!(found, said);
}

/// The search sees a new place.
#[test]
fn the_search_finds_a_planted_place() {
    let mut found = BTreeSet::new();
    let source =
        "impl A {\n    pub fn new_way(&self) {\n        self.sup.lease();\n    }\n}\n\nmod tests {\n    fn t() { x.lease(); }\n}\n";
    places("x.rs", source, &mut found);
    assert_eq!(found, BTreeSet::from(["x.rs new_way".to_string()]));
}
