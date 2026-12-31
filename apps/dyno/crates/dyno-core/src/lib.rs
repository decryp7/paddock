//! Dyno's pure core: the metrics and process model, grouping, diagnosis, anomaly detection,
//! health, alarms, history downsampling and the agent protocol. No I/O and no clock: the agent
//! passes measurements and time in as values (ADR 0001).
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::field_reassign_with_default))]

pub mod activity;
pub mod alarms;
pub mod alerts;
pub mod anomaly;
pub mod baseline;
pub mod bench;
pub mod btm;
pub mod counters;
pub mod diagnosis;
pub mod diagnostics;
pub mod disk;
pub mod extras;
pub mod facts;
pub mod firewall;
pub mod forecast;
pub mod geo;
pub mod grouping;
pub mod hardware;
pub mod health;
pub mod helper;
pub mod helper_counters;
pub mod helper_extras;
pub mod helper_holders;
pub mod helper_memory;
pub mod helper_paths;
pub mod helper_policy;
pub mod helper_processes;
pub mod helper_requests;
pub mod helper_wire;
pub mod history;
pub mod intel;
pub mod intel_lists;
pub mod intel_sub;
pub mod intel_text;
pub mod inventory;
pub mod ip_lookup;
pub mod issues;
pub mod jobs;
pub mod lifespan;
pub mod metrics;
pub mod names;
pub mod netchange;
pub mod network;
pub mod network_alerts;
pub mod network_names;
pub mod network_traffic;
pub mod newer;
pub mod old_history;
pub mod os;
pub mod others;
pub mod ports;
pub mod power;
pub mod process;
pub mod protocol;
pub mod read_at;
pub mod read_via;
pub mod recorder;
pub mod refused;
pub mod region;
pub mod report;
pub mod sampling;
pub mod settings;
pub mod smart;
pub mod snapshot;
pub mod startup;
pub mod stats;
pub mod threads;
pub mod throttle;
pub mod time;
pub mod tool_offer;
pub mod tray;
pub mod tray_host;
pub mod units;
pub mod unusual;
pub mod wake;
pub mod weblinks;
pub mod widgets;
pub mod wol;

/// Whether this round leaves out guard number `n`.
pub fn left_out(n: u32) -> bool {
    std::env::var("NEXTEST_STRESS_CURRENT").is_ok_and(|r| r.parse() == Ok(n))
}
