//! The app ↔ agent protocol: requests, replies and pushed events. Carried as postcard bodies in `paddock-ipc` frames
//! between the processes, and as camelCase JSON for whoever reads text (the recorded shapes are in `apps/dyno/contract/`).
//! Append new variants at the end; anything else is a new [`PROTOCOL_VERSION`]. An appended value inside a request (a new
//! `LiveDetail` in `Subscribe`) still makes an older agent lose the whole request ("could not read that request"), so the
//! sender needs a fallback for it (the link asks for `Summary` when `Tray` is refused).

use crate::activity::ActivityEntry;
use crate::alerts::Alert;
use crate::anomaly::Anomaly;
use crate::diagnosis::Diagnosis;
use crate::forecast::DiskTrend;
use crate::grouping::AppGroup;
use crate::health::HealthReport;
use crate::history::{Consumer, HistoryPoint, HistoryRange};
use crate::issues::Counted;
use crate::metrics::{MemoryPressure, Reading, SystemSample};
use crate::others::OtherUsers;
use crate::process::{Measured, ProcessDetails, ProcessRef, ProcessSample};
use crate::read_at::{ReadAt, Wants};
use crate::report::WeeklyReport;
use crate::settings::Settings;
use crate::snapshot::{SnapshotDiff, SnapshotInfo};
use crate::startup::StartupEntry;
use crate::time::Timestamp;
use serde::{Deserialize, Serialize};

/// Bumped on any incompatible change.
///
/// 3: `Settings` lost `tray` and `tray_items` and holds the dashboard, menu bar and popup layouts as `paddock-widgets`
/// layouts (family ADR 0035); `WidgetLayout`, `EditWidgetLayout`, `PopoverValues` and `WidgetLayoutChanged` are new.
///
/// 5: the problem report replaced the agent's own bundle. `Request::{DiagnosticsPreview, SaveDiagnostics}` and
///   `Reply::{DiagnosticsPreview, DiagnosticsSaved}` are gone and `Request::DiagnosticsFiles` / `Reply::DiagnosticsFiles` took their
///   place at the end of the diagnostics group, so every variant after them moved (positional postcard: an agent built before this
///   change reads the app's requests wrongly, which the handshake now refuses).
///
/// 4 (unreleased; one bump for everything below; the protocol is positional postcard, so an older peer reads these wrongly):
/// - learning: `baseline::Learning::Learning` holds `day`, `days_needed`, `since` and `ready_at` (was `days_done`, `days_needed`);
/// - saved disk maps (ADR 0029): `DiskScanStatus` gained `origin`, `changed_bytes`, `replaces` and `not_saved`, `StartDiskScan`
///   gained `replaces`; `ForgetSavedDiskMap` and `ForgetSavedDiskMaps` are new;
/// - benchmarks (ADR 0030): `StartBenchmark` gained `allow_battery`; `BenchMetric` gained `samples`, `min`, `max`, `cv`,
///   `unsteady`; `KindResult` gained `method`; `BenchRun` gained `old_way` and `limited`; `BenchProgress` gained `phase`,
///   `liveness`, `limited`; `BenchOverview` gained `disk_test_enabled`; `MetricDelta` gained the spreads and `unsteady`;
///   `ErrorCode::NeedsConsent` is new; the disk test (WP-B3): `StartBenchmark` gained `disk_volumes`, `allow_network_drives`,
///   `sustained_minutes` and `sustained_write_gib`, `KindResult` gained `device` and `trace`, `BenchProgress` gained `trace`, and the
///   runner's `Line` gained `Sample`;
/// - helper (ADR 0027): `Request::HelperStatus`, `Reply::HelperStatus`, `JobSpec::Helper` and `JobOutput::Helper` are new;
/// - network features (ADR 0031): `Request::{IntelStatus, IntelEdit, GeoSummary, Firewall, ToolOffer, RemoveTool}`,
///   `Reply::{Intel, IntelEdited, Geo, Firewall, ToolOffer}`, `JobSpec::{UpdateList, UpdateGeo, RebuildIntel, InstallTool}` and
///   `JobOutput::{Intel, Tool}` are new;
/// - widget grid (ADR 0044): `EditWidgetLayout` gained `base_revision`; `ErrorCode::Stale` is new (the layout views travel as JSON
///   on the link);
/// - benchmarks B3-B8: `Request::{SaveBenchmarks, BenchGpuAdapters, BenchEstimate}` and `Reply::{GpuAdapters, BenchEstimate}` are new,
///   `StartBenchmark` also gained `disk_folders` and `gpu_adapter`;
/// - power (ADR 0032): `Request::{PowerState, PowerKeepAwake, PowerStopKeepAwake, PowerIdleCancel, PowerIdleSnooze, EnergyReport}`,
///   `Reply::{Power, Energy}` and `Message::PowerChanged` are new; later (unreleased, so no bump) `Request::{PowerCountdownShown,
///   PowerCountdownEnds}` and `PowerView.timed`;
/// - Wake-on-LAN (ADR 0032): `Request::{WolDevices, WolCandidates, WolSave, WolRemove, WolWake, WolReadiness}`,
///   `Reply::{Wol, WolCandidates, WolReadiness}`, `Message::WolChanged`, `JobSpec::WolWake` and `JobOutput::Wol` are new;
/// - scheduled wake (ADR 0032 section 5): `Request::{PowerWakes, PowerSetWake, PowerCancelWake}`, `Reply::PowerWakes` and
///   `Message::WakesChanged` are new;
/// - disk-health tool: `ToolOffer` gained `source` (which copy of smartmontools Dyno uses); the helper's `Info` now lists its tools;
/// - tray: `AlertSettings` gained `tray_alert_percent`. (`MenuBarItem::Number` also gained `format`, but it travels inside the
///   JSON widget layouts, not positionally.)
/// - helper wiring (unreleased, so no bump): the reply types of the readings the helper can give carry a `via: ReadVia` (`read_via`):
///   `FirewallSource`, `StartupOverview.btm_via`, `NetworkSnapshot.{traffic_via, owners_via}`, `Locker`, `SystemInventory.memory_via`,
///   `SleepReport.blockers_via`, `LiveUpdate.via`.
///
/// Version 6 (1.1.0) removed backup health: `Request::Backup`, `Reply::Backup`, `JobSpec::RefreshBackup`, `JobOutput::Backup`
/// and `DynoJob::BackupCheck` are gone, which moves the variants after them.
///
/// Version 7 (the limits registry, package 1.4b; positional postcard again): `paddock_jobs::wire::WireState::Failed(String)` became
/// `Failed { message, limit }` (`limit: Option<LimitExceeded>`), inside `Message::Job` and `Reply::Job`. The bytes are pinned by
/// `tests/protocol_golden.rs`.
///
/// Version 8 (Health says what it could not check, ADR 0033 section 4.5; positional postcard): `HealthReport` gained `not_checked`
/// (`NotChecked { what, why, kind }`). It is not persisted: the report exists only in `Reply::Health`, and the app, agent and
/// command line ship in one installer. (`SystemFacts` gained `not_read_here` and `not_read_yet` too, but it never crosses the wire.)
/// The bytes are pinned by `tests/wire/health.rs`.
/// `LiveVia` (inside `LiveUpdate.via`, `Message::Live`) also gained `processes_hint: Option<String>` at the end, always sent (postcard
/// has no skipped fields); like the other `via` fields it is unreleased and pinned by `tests/wire/read_via.rs` and `read-via.wire.json`.
///
/// Also in version 8 (still unreleased, so no further bump; Dyno ADR 0034): `Settings` gained `revision` (last field) and
/// `Request::SaveSettings` gained `base_revision`; a save that names an older revision is refused as `ErrorCode::Stale`.
///
/// Also in version 8 (still unreleased, so no further bump; ADR 0033, WP-4): `StartupOverview` gained `coverage`, and
/// `StartupLocation` gained `UserRunOnceKey`, `MachineRunOnceKey` and `PackagedApp` appended after `LoginItem`. `tests/wire/startup.rs` pins both.
///
/// Also in version 8 (still unreleased, so no further bump): `Settings` lost `web_api`, which nothing ever read.
///
/// Also in version 8 (still unreleased, so no further bump): `Reply::Diagnosis` holds a `Reading`, and `LockerList` gained `out_of_sight`.
///
/// Also in version 8 (still unreleased, so no further bump): `AppGroup` gained `started`, inside `Message::Live`.
///
/// Also in version 8 (still unreleased, so no further bump; roadmap 937): fields where nothing had more than one meaning say which. They are
/// `Reading<T>`, or `Reading<Option<T>>` where "there is none" is an answer too, and lists are `ListOrReason`: the firewall's types,
/// `ProcessDetails`, `History.crashes`, `HostName`, `Neighbour`, `SystemInventory`, `SleepReport.wakes` and
/// `DiskVolumes`. `UnusualItem.signing` and `SoftwareInventory.left_out` take the place of a bare "none". What nobody ever filled is gone:
/// `StartupEntry.publisher` with `hide_signed`, `signed_count` and `signer_read`.
///
/// Also there: what the agent keeps for a while goes out as a [`ReadAt`], with its time. `Message::Request` carries what the asker wants
/// ([`Wants`]) beside the request, `NetworkQuery.retry_helper` is gone, and `NetworkSnapshot.traffic` holds rows, source and time in one.
/// `HealthReport.facts_at`, `SleepReport.at`, `WakeLog.since`, `WakeEvent.at` and `BootReport.started` are times that were missing.
/// `SystemSample.battery` tells "no battery" from "could not be read", `SystemSample.uptime_secs` is a `Reading`, `PowerSource` gained
/// `NotKnown`, and `SleepReport.blockers` holds the list or why there is none.
///
/// Also there: the score, its change, the load and the crashes of a `WeeklyReport` are `Reading`s, and `ThrottleOverview` says whether a
/// slowdown would be noticed at all (`tells`) and holds the earlier ones as a `Reading` with their number and their sum (`past`).
/// The `alerts` and `issues` of a `WeeklyReport` became `alarms`, a `Reading` with the number of all alarms, and `newest_alarms`.
/// `StartupEntry.impact` is gone: nothing ever measured what a start costs.
/// `Reply::AlarmList` holds the alarms that were asked for, and why some may be missing. `Reply::WolCandidates` says what it left out.
/// `Overhead.agent` says that the agent did not measure itself, or why, where it said 0 before.
pub const PROTOCOL_VERSION: u32 = 8;

/// The major version the IPC handshake carries between the app (or the command line) and the agent: [`PROTOCOL_VERSION`], so a
/// client of another protocol is refused at the handshake with "update the older one" (the minor stays 0: new variants go at the
/// end of the enums and need no check).
pub const WIRE_MAJOR: u16 = {
    assert!(PROTOCOL_VERSION <= u16::MAX as u32);
    PROTOCOL_VERSION as u16
};

/// The largest frame between the app and the agent, in bytes. A reply over it fails that one call (disk-map pages and history
/// are paged to stay far below).
pub const MAX_FRAME: usize = 4 * 1024 * 1024;

/// How much a live subscriber wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum LiveDetail {
    /// System sample, top apps, overhead.
    #[default]
    Summary,
    /// Also every process and group (the task manager is open).
    Processes,
    /// Only what the menu bar icons draw: no window shows live data. The agent keeps the user's system interval (the
    /// icons stay live) but reads the process table at its unwatched pace, and sends no process list.
    Tray,
}

impl LiveDetail {
    /// How much this detail asks of the sampler: `Tray` < `Summary` < `Processes`. The sampler serves the most any
    /// subscriber wants.
    pub fn rank(self) -> u8 {
        match self {
            LiveDetail::Tray => 1,
            LiveDetail::Summary => 2,
            LiveDetail::Processes => 3,
        }
    }
}

/// Something the app asks the agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Request {
    /// Live updates at this detail.
    Subscribe {
        /// Detail.
        detail: LiveDetail,
    },
    /// One process's details.
    ProcessDetails {
        /// The process.
        target: ProcessRef,
    },
    /// Who holds a file open.
    Lockers {
        /// The file.
        path: String,
    },
    /// Show the executable in the file manager.
    OpenLocation {
        /// The process.
        target: ProcessRef,
    },
    /// Take a snapshot.
    TakeSnapshot {
        /// Its label.
        label: String,
    },
    /// List snapshots.
    Snapshots,
    /// Compare two snapshots.
    DiffSnapshots {
        /// Earlier id.
        before: String,
        /// Later id.
        after: String,
    },
    /// Why is it slow?
    WhySlow,
    /// Current anomalies.
    Anomalies,
    /// History for a range.
    History {
        /// The range.
        range: HistoryRange,
        /// Its end (now when absent).
        end: Option<Timestamp>,
    },
    /// The activity log, newest first.
    Activity {
        /// At most this many.
        limit: u32,
    },
    /// The health report.
    Health,
    /// Startup entries.
    StartupEntries,
    /// The weekly report for the seven days ending `weeks_ago` weeks before now (0 = the last seven days; at most 52).
    WeeklyReport {
        /// How many weeks back the week ends.
        weeks_ago: u32,
    },
    /// Recent alerts, newest first.
    Alerts {
        /// At most this many.
        limit: u32,
    },
    /// Settings.
    Settings,
    /// Save settings.
    SaveSettings {
        /// The new settings.
        settings: Box<Settings>,
        /// The `revision` of the settings the window's copy was taken from. When it is not the agent's current one the save is
        /// refused as [`ErrorCode::Stale`] (something changed them meanwhile) and the window reloads. `None`: saved as is.
        base_revision: Option<u64>,
    },
    /// Plugins.
    Plugins,
    /// Asks the agent to exit (the app does this to restart an agent from an older build). Appended; answers `Ok`.
    Shutdown,
    /// The hardware inventory (memory slots, CPU, disks); read once and cached by the agent. Appended.
    Inventory,
    /// Alarms matching a filter, newest first. Appended.
    Alarms {
        /// Which alarms.
        filter: crate::alarms::AlarmFilter,
    },
    /// Alarm statistics (noisiest rules, time to acknowledge, suggestions). Appended.
    AlarmStats,
    /// Acknowledge alarms; answers the changed alarms. Appended.
    AcknowledgeAlarms {
        /// The alarm ids.
        ids: Vec<u64>,
    },
    /// Shelve an alarm; answers the changed alarm. Appended.
    ShelveAlarm {
        /// The alarm.
        id: u64,
        /// For how long.
        until: crate::alarms::ShelveFor,
    },
    /// Bring a shelved alarm back. Appended.
    UnshelveAlarm {
        /// The alarm.
        id: u64,
    },
    /// Mute or unmute every alarm of a rule. Appended.
    MuteRule {
        /// The rule.
        rule: String,
        /// Muted (true) or not.
        muted: bool,
    },
    /// Attach a note to an alarm. Appended.
    NoteAlarm {
        /// The alarm.
        id: u64,
        /// The text.
        text: String,
    },
    /// The change log of an alarm (all alarms when absent), newest first. Appended.
    AlarmHistory {
        /// The alarm.
        alarm_id: Option<u64>,
        /// At most this many (1-500).
        limit: u32,
    },
    /// Save the flight recorder's last ten minutes as a snapshot now; answers the snapshot's info. Appended.
    Capture,
    /// The saved flight recorder snapshots, newest first. Appended.
    RecorderSnapshots,
    /// One saved snapshot with its samples. Appended.
    RecorderSnapshot {
        /// Its id.
        id: u64,
    },
    /// The agent's data files for a problem report (inventory, alarms, sockets, activity, alerts, the recorder, the helper's
    /// log), as plain text; the app's report redacts, previews and zips them. Appended.
    DiagnosticsFiles,
    /// Open ports and connections per process, filtered (observe-only). Appended.
    Network {
        /// What to show.
        query: crate::network::NetworkQuery,
    },
    /// The URL "Look up IP" opens for an address, built from the saved template (or `template` when testing one that is
    /// not saved yet). The shell opens it in the default browser; Dyno never fetches it. Appended.
    LookupIp {
        /// The address as the page shows it.
        ip: String,
        /// A template to test instead of the saved one.
        template: Option<String>,
    },
    /// The benchmark runs and the one in progress. Appended.
    Benchmarks,
    /// Starts a benchmark run (answers the overview; refused with `Busy` while one runs). Never automatic. Appended.
    StartBenchmark {
        /// What to measure.
        kinds: Vec<crate::bench::BenchKind>,
        /// The user's name for the run.
        label: String,
        /// The change this run brackets (shared by its before and after runs).
        group: Option<String>,
        /// Before or after that change.
        phase: Option<crate::bench::BenchPhase>,
        /// Scratch file size for the disk test, MiB (default and cap in `bench`).
        disk_mib: Option<u32>,
        /// The person agreed to run on battery, for this run only (ADR 0030 D6). Without it a run on battery answers `NeedsConsent`.
        #[serde(default)]
        allow_battery: bool,
        /// The volumes the disk test measures, each with its own identity; empty means the system drive.
        #[serde(default)]
        disk_volumes: Vec<crate::bench::ChosenDrive>,
        /// Network drives may be tested in this run (the person ticked it); their results are marked network.
        #[serde(default)]
        allow_network_drives: bool,
        /// Folders chosen for drives whose top is not writable (the shell's folder dialog gave them).
        #[serde(default)]
        disk_folders: Vec<crate::bench::DiskFolder>,
        /// The graphics adapter to measure, by its index in [`Reply::GpuAdapters`]; the default is the discrete one.
        #[serde(default)]
        gpu_adapter: Option<u32>,
        /// Run the CPU kind as a sustained run of this many minutes (2, 5, 10 or 20) instead of the short test.
        #[serde(default)]
        sustained_minutes: Option<u32>,
        /// Also run the sustained disk write (past the drive's cache), up to this many GiB per drive; the person confirmed the amount.
        #[serde(default)]
        sustained_write_gib: Option<u32>,
    },
    /// Stops the run in progress after the current kind (that kind is stopped at once). Appended.
    CancelBenchmark,
    /// Deletes a saved run. Appended.
    DeleteBenchmark {
        /// The run id.
        id: String,
    },
    /// Compares two saved runs. Appended.
    CompareBenchmarks {
        /// The earlier run.
        before: String,
        /// The later run.
        after: String,
    },
    /// Reverse DNS names for up to 64 addresses, through the OS resolver (answers `HostNames`; cached by the agent).
    /// Sent only when the user asks for names, never in the background. Appended.
    ResolveHosts {
        /// Literal IP addresses.
        addresses: Vec<String>,
    },

    // ---- weekly report export (WP-08) ----
    /// Writes a weekly report as Markdown or HTML to a path the user picked in the OS save dialog (answers `ReportSaved`).
    /// Appended.
    SaveReport {
        /// Where (absolute, ending in the format's extension, in an existing folder).
        path: String,
        /// The file format.
        format: crate::report::ReportFormat,
        /// Which week, as for `WeeklyReport`.
        weeks_ago: u32,
    },

    // ---- performance counters browser (WP-12) ----
    /// The counter objects the OS offers, with sizes only (answers `CounterObjects`). Appended.
    CounterObjects,
    /// One object with its counters and instances (answers `CounterObject`). Appended.
    CounterObject {
        /// The object's name.
        name: String,
    },
    /// Counters matching the words typed, best first (answers `CounterHits`). Appended.
    CounterSearch {
        /// The words; every one must match.
        query: String,
        /// At most this many (1-200).
        limit: u32,
    },
    /// Reads up to 32 counters now (answers `CounterValues`) and adds them to their charts. Appended.
    CounterValues {
        /// The paths, as `\Object(Instance)\Counter`.
        paths: Vec<String>,
    },
    /// The readings kept for counters over the last minutes, with the app's events in the same window (answers
    /// `CounterHistory`). Appended.
    CounterHistory {
        /// The paths (up to 32).
        paths: Vec<String>,
        /// How far back, 1-60 minutes.
        minutes: u32,
    },
    // ---- throttling, lifespan and baselines (WP-23, WP-24, WP-25) ----
    /// Is the CPU throttled, why, and the recent episodes. Appended.
    Throttling,
    /// Life forecasts for SSDs and the battery. Appended.
    Lifespan,
    /// What is usual for this time of the week, and how the current values compare. Appended.
    Baselines,

    // ---- issues and unusual programs (WP-06, WP-07) ----
    /// The Issues page: crashes, hangs and other problems the OS recorded, with the stability score, leaderboards and how
    /// each log source was read. A query: it reads what the agent stored. Appended.
    Issues {
        /// The window.
        query: crate::issues::IssuesQuery,
    },
    /// Writes the issues of the last `days` as JSON lines (for Debrief) to a path the user picked in the OS save dialog;
    /// answers `IssuesSaved`. Appended.
    SaveIssues {
        /// Where (absolute, ending in `.jsonl`, in an existing folder).
        path: String,
        /// How many days back (1 to 90).
        days: u32,
    },
    /// New and unusual programs. A query. Appended.
    Unusual,
    /// Forgets the baseline of programs; learning starts again. Appended.
    ForgetBaseline,

    // ---- right-click search, hash search, startup filter, watched folders (WP-09, WP-33, WP-34, WP-10) ----
    /// The redacted starting text of a web search for `text` (home folders, user and computer names, addresses, GUIDs,
    /// serial numbers removed) and what was removed. A query; nothing is sent anywhere. Appended.
    SearchSeed {
        /// What the person right-clicked (a process name, an issue title, ...).
        text: String,
    },
    /// The address of a web search for exactly this text (answers `Url`; the shell opens it in the default browser on the
    /// click, Dyno never fetches it). Appended.
    WebSearch {
        /// The text the person confirmed.
        query: String,
    },
    /// The VirusTotal page of a hash (answers `Url`; the shell opens it in the default browser). Appended.
    VirusTotalUrl {
        /// 64 hexadecimal digits.
        sha256: String,
    },
    /// The startup entries after hiding the operating system's and signed ones, with the counts. A query. Appended.
    StartupOverview {
        /// What to hide.
        filter: crate::startup::StartupFilter,
    },
    // ---- extras and taming proof (WP-13, WP-14, WP-36) ----
    /// "What changed": installs, updates, new startup items and setting changes in a window. A query. Appended.
    Changes {
        /// The window.
        query: crate::extras::changes::ChangesQuery,
    },
    /// GPU use per process. A query. Appended.
    GpuProcesses,
    /// Writes the inventory report (hardware and software) to a path the user picked in the OS save dialog; answers
    /// `InventorySaved`. Appended.
    SaveInventoryReport {
        /// Where (absolute, ending in the format's extension, in an existing folder).
        path: String,
        /// The file format.
        format: crate::extras::software::InventoryFormat,
    },
    /// The maintenance windows' state now. A query. Appended.
    Maintenance,

    // ---- long operations as jobs (ER-17, ER-18, ER-19): every request below answers at once ----
    /// Starts a long read-only operation (find files, read the OS logs, hash a file) in the
    /// background and answers its status at once. A second start of a kind that is running answers the running job.
    StartJob {
        /// What to run.
        spec: crate::jobs::JobSpec,
    },
    /// The status of every running job and of the last few that ended (what a window that opens late needs). A query.
    Jobs,
    /// Asks a job to stop and returns at once (answers `JobCancelled`); what it was building is dropped and nothing else changes.
    CancelJob {
        /// The job.
        id: u64,
    },
    /// What a done job produced; `NotFound` when the job is unknown, not done, or too old to be kept.
    JobResult {
        /// The job.
        id: u64,
    },

    // ---- the disk map (ADR 0024 job: pushed `Message::DiskScan` events, no polling) ----
    /// The volumes mounted now: internal, external and network, with capacity. Appended.
    DiskVolumes,
    /// Starts a scan of a volume or a folder and answers its status at once; a second start of the same target answers
    /// the running scan. Appended.
    StartDiskScan {
        /// What to scan.
        target: crate::disk::scan::DiskTarget,
        /// The kept scan of the same target this one replaces (Rescan, ADR 0029): the old map stays readable until the new
        /// pass is done. `None` for a first scan.
        replaces: Option<u64>,
    },
    /// Stops a scan and returns at once; what was counted stays. Appended.
    CancelDiskScan {
        /// The scan.
        scan: u64,
    },
    /// The status of every kept scan (what a window that opens late needs). Appended.
    DiskScans,
    /// One page of one level of a scan: the children of a folder, biggest first, the small ones folded into "other". Appended.
    DiskChildren {
        /// The scan.
        scan: u64,
        /// The folder (the scan's root when absent).
        node: Option<u32>,
        /// Where the page starts.
        offset: u32,
        /// How many children at most (1 to 256).
        limit: u32,
        /// Children below this share of the folder (0 to 1) are folded into "other"; 0 shows all.
        min_fraction: f64,
    },
    /// The full path of a node, for Reveal and Copy path. Appended.
    DiskPath {
        /// The scan.
        scan: u64,
        /// The node.
        node: u32,
    },
    /// Several levels of a scan under a folder in one answer: the nested children down to `rings` deep (1 to 6), those with at
    /// least `min_share` of the folder (0 to 1) shown and the rest folded into each level's "other", at most `max_nodes` nodes
    /// (1 to 2000) in all. Appended.
    DiskRings {
        /// The scan.
        scan: u64,
        /// The centre (the scan's root when absent).
        node: Option<u32>,
        /// How many levels.
        rings: u8,
        /// The smallest share of the centre a child may have to be shown.
        min_share: f64,
        /// The most nodes in the answer.
        max_nodes: u32,
    },
    /// Reads the folders a finished scan could not open once more, and only those; answers the scan's status at once. The
    /// scan runs again as a job (same id, new events). Appended.
    RetryDiskScan {
        /// The scan.
        scan: u64,
    },
    /// Opens the system's privacy pane where Full Disk Access is given (macOS; other systems answer `Unsupported` with the
    /// reason). Appended.
    OpenFullDiskAccessSettings,
    /// Shows a node in Finder, Explorer or the file manager. The path comes from the scan, never from the caller. Appended.
    DiskReveal {
        /// The scan.
        scan: u64,
        /// The node.
        node: u32,
    },
    /// Adds a custom alert rule, or replaces the one with the same id; answers the settings. The rule is validated by
    /// the agent. Appended.
    UpsertAlertRule {
        /// The rule.
        rule: crate::alarms::custom::CustomAlertRule,
    },
    /// Deletes the custom alert rule with this id; answers the settings. Appended.
    DeleteAlertRule {
        /// The rule's id.
        id: String,
    },
    /// One surface's layout, with its catalogue, built-in presets, notes and whether it can be edited (ADR 0035).
    /// Answers [`Reply::WidgetLayout`].
    WidgetLayout {
        /// Which surface.
        surface: crate::widgets::DynoSurface,
    },
    /// Edits one surface's layout; the agent validates the whole result, saves it and answers the new view
    /// ([`Reply::WidgetLayout`]) or the reason it was refused (`BadRequest`, the message says what to change). Pushes
    /// [`Message::WidgetLayoutChanged`] to every app.
    EditWidgetLayout {
        /// The edit; its variant names the surface.
        edit: crate::widgets::SurfaceEdit,
        /// The revision of the view the edit was computed on (`LayoutView.revision`). When it is not the layout's current
        /// one the edit is refused (another window edited meanwhile) and the app reloads the view. `None`: applied as is.
        base_revision: Option<u64>,
    },
    /// The popup's values for the widgets that are not live (alarms, disk space, last issue, pinned counters),
    /// from state the agent already keeps. Placements that are not in the popup layout, or are live, are left out.
    /// Answers [`Reply::PopoverValues`].
    PopoverValues {
        /// Which placements.
        placements: Vec<paddock_widgets::PlacementId>,
    },
    /// Forgets one saved disk map (ADR 0029): its row is deleted and its pages overwritten. A map that is also scanning or
    /// finished in this run stays in memory. Answers [`Reply::Ok`].
    ForgetSavedDiskMap {
        /// The scan.
        scan: u64,
    },
    /// Forgets every saved disk map: the cache files are deleted outright. Answers [`Reply::Ok`].
    ForgetSavedDiskMaps,
    /// Whether the privileged helper is off, running, outdated and so on, with the audit entries this account may read
    /// (ADR 0027). A query; answers [`Reply::HelperStatus`]. Appended (needs the protocol bump the steward makes).
    HelperStatus,

    // ---- IP lists and the connections map (ADR 0031 and its amendments) ----
    /// The user's lists with their counts and state, the allow list, the network switches and the location databases'
    /// state (answers [`Reply::Intel`]). Appended.
    IntelStatus,
    /// Changes the lists, the allow list or the switches (answers [`Reply::IntelEdited`]); the agent validates, saves and
    /// starts the index rebuild job when matching changed. A "Remove duplicates" preview changes nothing. Appended.
    IntelEdit {
        /// The change.
        edit: crate::intel_lists::IntelEdit,
    },
    /// The map's data for the connections now, aggregated before any page cap (answers [`Reply::Geo`]). Appended.
    GeoSummary,
    /// The firewall of this computer, read-only (answers [`Reply::Firewall`]); sources only the helper can read say so. Appended.
    Firewall,
    /// What Settings offers for the disk-health tool (answers [`Reply::ToolOffer`]). Appended (the steward's protocol bump covers it).
    ToolOffer,
    /// Removes Dyno's own copy of the disk-health tool (macOS); answers [`Reply::Ok`]. Appended.
    RemoveTool,
    /// Writes saved benchmark runs as JSON or CSV to a path the user picked in the OS save dialog (answers `ReportSaved`). Appended.
    SaveBenchmarks {
        /// Where (absolute, ending in the format's extension).
        path: String,
        /// The file format.
        format: crate::bench::export::ExportFormat,
        /// The runs to write, by id (at most 200); an id that no longer exists is skipped.
        ids: Vec<String>,
    },
    /// The graphics adapters the GPU runner sees (answers [`Reply::GpuAdapters`]); starts the runner briefly. Appended.
    BenchGpuAdapters,
    /// About how long a chosen run takes and what it writes to each drive (answers [`Reply::BenchEstimate`]; `null` while a drive
    /// is still to be chosen). Appended.
    BenchEstimate {
        /// What is chosen.
        request: crate::bench::estimate::EstimateRequest,
    },
    /// The power view: keep-awake state and what works here (ADR 0032). Answers [`Reply::Power`]; also pushed as
    /// [`Message::PowerChanged`] on every change.
    PowerState,
    /// Holds the computer awake as `spec` says, replacing a hold already taken. Answers [`Reply::Power`] or `BadRequest`
    /// (the message says what to fix).
    PowerKeepAwake {
        /// The request.
        spec: crate::power::awake::AwakeSpec,
    },
    /// Releases the keep-awake hold (and clears a notice that it ended). Answers [`Reply::Power`].
    PowerStopKeepAwake,
    /// Cancels the idle or timed countdown, or the wait after the system was asked (the rule acts again only after new
    /// activity). Answers [`Reply::Power`]. Appended.
    PowerIdleCancel,
    /// Snoozes the countdown for this many minutes (1 to 1440). Answers [`Reply::Power`]. Appended.
    PowerIdleSnooze {
        /// Minutes.
        minutes: u32,
    },
    /// The energy report for the last `days` local days (1 to 366). Answers [`Reply::Energy`]. Appended.
    EnergyReport {
        /// How many days.
        days: u32,
    },
    /// The saved Wake-on-LAN computers. Answers [`Reply::Wol`].
    WolDevices,
    /// The neighbour-table entries not yet saved, for "Add from network" (read on demand, only when the setting allows it).
    /// Answers [`Reply::WolCandidates`].
    WolCandidates,
    /// Adds a computer or changes one (a name, an address, a SecureOn password). Answers [`Reply::Wol`] or `BadRequest`
    /// (the message says what to fix).
    WolSave {
        /// What the person typed or picked.
        device: crate::wol::WolDeviceInput,
    },
    /// Removes a saved computer and its SecureOn password. Answers [`Reply::Wol`].
    WolRemove {
        /// Which.
        id: u64,
    },
    /// Wakes a saved computer as a job (answers [`Reply::Job`] at once); `test` also waits for an answer.
    WolWake {
        /// Which.
        id: u64,
        /// Wait for an answer and say whether it woke.
        test: bool,
    },
    /// This PC's Wake-on-LAN readiness. Answers [`Reply::WolReadiness`].
    WolReadiness,
    /// The scheduled wakes and who sets the OS wake here (ADR 0032 section 5). Answers [`Reply::PowerWakes`].
    PowerWakes,
    /// Adds a scheduled wake or changes one. Answers [`Reply::PowerWakes`] or `BadRequest` (the message says what to fix).
    PowerSetWake {
        /// What the person chose.
        entry: crate::power::schedule::WakeInput,
    },
    /// Cancels a scheduled wake (its OS wake too). Answers [`Reply::PowerWakes`].
    PowerCancelWake {
        /// Which.
        id: u32,
    },
    /// What became of the history of the Dyno that was installed before. Appended.
    OldHistory,
    /// The user has seen what stayed behind or is switched off. Answers [`Reply::OldHistory`], or `BadRequest` when nothing was copied.
    /// Appended.
    OldHistorySeen,
    /// The countdown that ends at `deadline` stands in an open window of Dyno. Without this no action is carried out by which open work can
    /// be lost. Answers [`Reply::Power`]. Appended.
    PowerCountdownShown {
        /// The end of the countdown that is shown.
        deadline: Timestamp,
    },
    /// The person quits Dyno, so nobody could cancel the countdown any more: one that runs ends and is told as not carried out. What isn't
    /// counting down yet stays planned. Answers [`Reply::Power`]. Appended.
    PowerCountdownEnds,
    /// Adds a list from a text file that the user picked (answers [`Reply::IntelEdited`]). The agent reads the file, because it may be
    /// larger than [`MAX_FRAME`]. Appended.
    ImportList {
        /// The list's name.
        name: String,
        /// The file's whole path.
        path: String,
    },
}

/// What the agent needs, from the list of processes. What was not read is never `0`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnCost {
    /// Its CPU, percent of one core.
    pub cpu: Measured<f32>,
    /// Its memory, bytes.
    pub memory: Measured<u64>,
}

/// Dyno's own cost.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Overhead {
    /// What the agent itself needs. `None`: it did not find itself in the list of processes, or read none yet.
    pub agent: Option<OwnCost>,
    /// The current system sampling interval.
    pub sampling_interval_ms: u32,
    /// The current process sampling interval.
    pub process_interval_ms: u32,
}

impl Overhead {
    /// The agent's CPU, percent of one core, when it was read.
    pub fn agent_cpu(&self) -> Option<f32> {
        self.agent?.cpu.value().copied()
    }

    /// The agent's memory, bytes, when it was read.
    pub fn agent_memory(&self) -> Option<u64> {
        self.agent?.memory.value().copied()
    }
}

/// Pushed every tick.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveUpdate {
    /// The sample.
    pub system: SystemSample,
    /// Memory pressure (the OS's or derived).
    pub pressure: MemoryPressure,
    /// Busiest apps by CPU.
    pub top_cpu: Vec<AppGroup>,
    /// Biggest apps by memory.
    pub top_memory: Vec<AppGroup>,
    /// Dyno's cost.
    pub overhead: Overhead,
    /// Every process, when a subscriber asked for them.
    pub processes: Option<Vec<ProcessSample>>,
    /// Every group, likewise.
    pub groups: Option<Vec<AppGroup>>,
    /// Other users' processes folded into one row; `processes` and `groups` leave them out. `None` when there are none.
    pub other_users: Option<OtherUsers>,
    /// Who read the processes, the "Other users" total and the temperatures. Appended to protocol 4 (unreleased: no bump).
    #[serde(default)]
    pub via: crate::read_via::LiveVia,
}

/// A marker on the history timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineEvent {
    /// When.
    pub at: Timestamp,
    /// Kind.
    pub kind: TimelineEventKind,
    /// Label.
    pub label: String,
}

/// Timeline marker kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimelineEventKind {
    /// An alert.
    Alert,
    /// The machine started.
    Boot,
    /// A Wi-Fi join or leave, a VPN coming up or going down, or an IP address change. Appended.
    Network,
}

/// One boot.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootRecord {
    /// When the machine started.
    pub at: Timestamp,
    /// Boot to the login session starting, seconds.
    pub boot_secs: Option<f32>,
    /// Login to the desktop settling, seconds. `None`: it has not settled yet, it never did while Dyno looked, or the agent was ended before.
    pub ready_secs: Option<f32>,
}

/// Crashes and restarts in one day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DayCount {
    /// Day start.
    pub day: Timestamp,
    /// App crashes.
    pub crashes: u32,
    /// App restarts after an exit.
    pub restarts: u32,
}

/// The history of a range.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    /// The range.
    pub range: HistoryRange,
    /// Start.
    pub from: Timestamp,
    /// End.
    pub to: Timestamp,
    /// Point spacing.
    pub resolution_ms: i64,
    /// Points.
    pub points: Vec<HistoryPoint>,
    /// Timeline markers.
    pub events: Vec<TimelineEvent>,
    /// Biggest consumers.
    pub top_consumers: Vec<Consumer>,
    /// Free space per disk with forecasts.
    pub disk_trends: Vec<DiskTrend>,
    /// Boots.
    pub boots: Vec<BootRecord>,
    /// Crashes per day, one entry for each day.
    pub crashes: Reading<Counted<Vec<DayCount>>>,
    /// Per-core load per bucket (same tier and resolution as `points`); empty when the range has none.
    #[serde(default)]
    pub core_points: Vec<crate::history::CoreBucket>,
}

/// A plugin's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PluginState {
    /// Running.
    Running,
    /// Stopped.
    Stopped,
    /// Failed (will be retried).
    Failed,
    /// Failed too often; off until the user clears it.
    Quarantined,
}

/// A plugin as the UI lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    /// Id.
    pub id: String,
    /// Name.
    pub name: String,
    /// Version.
    pub version: String,
    /// State.
    pub state: PluginState,
    /// The last error.
    pub error: Option<String>,
    /// What it contributes ("sensors").
    pub contributes: Vec<String>,
}

/// The agent's answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reply {
    /// Done, nothing to return.
    Ok,
    /// Process details.
    Details(Box<ProcessDetails>),
    /// One activity entry.
    Activity(ActivityEntry),
    /// Activity entries.
    Activities(Vec<ActivityEntry>),
    /// Lockers.
    Lockers(crate::process::LockerList),
    /// A snapshot header.
    Snapshot(SnapshotInfo),
    /// Snapshot headers.
    Snapshots(Vec<SnapshotInfo>),
    /// A diff.
    Diff(Box<SnapshotDiff>),
    /// A diagnosis.
    /// Not known before the first sample.
    Diagnosis(Reading<Diagnosis>),
    /// Anomalies.
    Anomalies(Vec<Anomaly>),
    /// History.
    History(Box<History>),
    /// The health report.
    Health(Box<HealthReport>),
    /// Startup entries.
    Startup(Vec<StartupEntry>),
    /// The weekly report.
    Report(Box<WeeklyReport>),
    /// Alerts.
    Alerts(Vec<Alert>),
    /// Settings.
    Settings(Box<Settings>),
    /// Plugins.
    Plugins(Vec<PluginInfo>),
    /// The hardware inventory. Appended.
    Inventory(Box<crate::inventory::SystemInventory>),
    /// The alarms that a request changed, as they are now. Appended.
    Alarms(Vec<crate::alarms::Alarm>),
    /// The alarms that were asked for, and why some may be missing.
    AlarmList(crate::alarms::AlarmList),
    /// Alarm statistics. Appended.
    AlarmStats(Box<crate::alarms::AlarmStats>),
    /// Alarm changes. Appended.
    AlarmChanges(Vec<crate::alarms::AlarmChange>),
    /// A flight recorder snapshot's header (answer to `Capture`). Appended.
    Captured(crate::recorder::RecorderSnapshotInfo),
    /// Flight recorder snapshot headers. Appended.
    RecorderSnapshots(Vec<crate::recorder::RecorderSnapshotInfo>),
    /// A flight recorder snapshot with its samples. Appended.
    RecorderSnapshot(Box<crate::recorder::RecorderSnapshot>),
    /// The agent's data files for a problem report. Appended.
    DiagnosticsFiles(Box<crate::diagnostics::DiagnosticsFiles>),
    /// A web address for the shell to open in the browser (https only). Appended.
    Url(String),
    /// Open ports and connections. Appended.
    Network(Box<crate::network::NetworkSnapshot>),
    /// The benchmark overview. Appended.
    Benchmarks(Box<crate::bench::BenchOverview>),
    /// Two runs compared. Appended.
    BenchComparison(Box<crate::bench::Comparison>),
    /// Host names for the addresses asked about. Appended.
    HostNames(Vec<crate::network_names::HostName>),

    // ---- weekly report export (WP-08) ----
    /// The report file was written. Appended.
    ReportSaved(crate::report::SavedReport),

    // ---- performance counters browser (WP-12) ----
    /// The counter objects. Appended.
    CounterObjects(Box<ReadAt<crate::counters::CounterObjectList>>),
    /// One counter object. Appended.
    CounterObject(Box<ReadAt<crate::counters::CounterObject>>),
    /// Counters found by search. Appended.
    CounterHits(ReadAt<Vec<crate::counters::CounterHit>>),
    /// Counter readings. Appended.
    CounterValues(Vec<crate::counters::CounterReading>),
    /// Counter history with events. Appended.
    CounterHistory(Box<crate::counters::CounterHistory>),
    // ---- throttling, lifespan and baselines (WP-23, WP-24, WP-25) ----
    /// The throttling overview. Appended.
    Throttling(Box<crate::throttle::ThrottleOverview>),
    /// The life forecasts. Appended.
    Lifespan(Box<crate::lifespan::LifespanOverview>),
    /// The baseline comparison. Appended.
    Baselines(Box<crate::baseline::BaselineOverview>),

    // ---- issues and unusual programs (WP-06, WP-07) ----
    /// The Issues page. Appended.
    Issues(Box<crate::issues::IssuesOverview>),
    /// The issues file was written. Appended.
    IssuesSaved(crate::issues::SavedIssues),
    /// New and unusual programs. Appended.
    Unusual(Box<crate::unusual::UnusualOverview>),

    // ---- right-click search, hash search, startup filter, watched folders ----
    /// The starting text of a search. Appended.
    SearchSeed(crate::weblinks::SearchSeed),
    /// The filtered startup list. Appended.
    StartupOverview(Box<crate::startup::StartupOverview>),
    // ---- extras and taming proof (WP-13, WP-14, WP-36) ----
    /// What changed. Appended.
    Changes(Box<crate::extras::changes::ChangeTimeline>),
    /// GPU per process. Appended.
    Gpu(Box<crate::extras::gpu::GpuReport>),
    /// The inventory report was written. Appended.
    InventorySaved(SavedInventory),
    /// The maintenance windows' state. Appended.
    Maintenance(crate::extras::maintenance::MaintenanceStatus),
    /// The volumes. Appended.
    DiskVolumes(crate::process::ListOrReason<crate::disk::volume::Volume>),
    /// One scan's status. Appended.
    DiskScan(Box<crate::disk::scan::DiskScanStatus>),
    /// Every kept scan's status. Appended.
    DiskScans(Vec<crate::disk::scan::DiskScanStatus>),
    /// One page of one level. Appended.
    DiskChildren(Box<crate::disk::index::DiskChildren>),
    /// A node's full path. Appended.
    DiskPath(String),
    /// Several levels of a scan.
    DiskRings(Box<crate::disk::index::DiskRings>),

    // ---- jobs ----
    /// A job's status (the answer to starting one).
    Job(Box<paddock_jobs::wire::WireSnapshot>),
    /// Every running job and the last few that ended.
    Jobs(Vec<paddock_jobs::wire::WireSnapshot>),
    /// Whether `CancelJob` found a running job to stop (false: unknown or already over).
    JobCancelled(bool),
    /// What a done job produced.
    JobOutput(Box<crate::jobs::JobOutput>),

    // ---- widget layouts ----
    /// One surface's layout view.
    WidgetLayout(Box<crate::widgets::SurfaceView>),
    /// The popup's values for the asked placements.
    PopoverValues(crate::widgets::JsonOnLink<Vec<crate::widgets::popover_values::PopoverState>>),
    /// The helper's state. Appended.
    HelperStatus(Box<crate::helper_wire::HelperStatus>),

    // ---- IP lists and the connections map ----
    /// The lists page.
    Intel(Box<crate::intel_lists::IntelStatus>),
    /// What an edit produced.
    IntelEdited(Box<crate::intel_lists::EditOutcome>),
    /// The map's data.
    Geo(Box<crate::geo::GeoSummary>),
    /// The firewall view.
    Firewall(Box<ReadAt<crate::firewall::FirewallView>>),
    /// The disk-health tool as offered.
    ToolOffer(Box<crate::tool_offer::ToolOffer>),
    // ---- benchmarks ----
    /// The graphics adapters, for the picker.
    GpuAdapters(Vec<crate::bench::gpu::GpuAdapter>),
    /// The estimate for a chosen run; `None` until a drive is chosen.
    BenchEstimate(Option<crate::bench::estimate::RunEstimate>),

    // ---- power ----
    /// The power view.
    Power(Box<crate::power::PowerView>),
    /// The energy report. Appended.
    Energy(Box<crate::power::energy::EnergyReport>),
    /// The Wake-on-LAN list.
    Wol(Box<crate::wol::WolView>),
    /// Neighbour-table entries not yet saved.
    WolCandidates(crate::wol::Neighbours),
    /// This PC's Wake-on-LAN readiness.
    WolReadiness(Box<crate::wol::ThisPcWol>),
    /// The scheduled wakes.
    PowerWakes(Box<crate::power::schedule::WakesView>),
    /// The answer to [`Request::OldHistory`] and [`Request::OldHistorySeen`]. Appended.
    OldHistory(Box<crate::old_history::OldHistory>),
}

/// The inventory report that was written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedInventory {
    /// Where.
    pub path: String,
    /// Its size in bytes.
    pub bytes: u64,
}

impl Reply {
    /// The payload as JSON (the variant's content, or `null` for [`Reply::Ok`]).
    pub fn into_json(self) -> Result<serde_json::Value, serde_json::Error> {
        use serde_json::to_value as v;
        match self {
            Reply::Ok => Ok(serde_json::Value::Null),
            Reply::Details(x) => v(x),
            Reply::Activity(x) => v(x),
            Reply::Activities(x) => v(x),
            Reply::Lockers(x) => v(x),
            Reply::Snapshot(x) => v(x),
            Reply::Snapshots(x) => v(x),
            Reply::Diff(x) => v(x),
            Reply::Diagnosis(x) => v(x),
            Reply::Anomalies(x) => v(x),
            Reply::History(x) => v(x),
            Reply::Health(x) => v(x),
            Reply::Startup(x) => v(x),
            Reply::Report(x) => v(x),
            Reply::Alerts(x) => v(x),
            Reply::Settings(x) => v(x),
            Reply::Plugins(x) => v(x),
            Reply::Inventory(x) => v(x),
            Reply::Alarms(x) => v(x),
            Reply::AlarmList(x) => v(x),
            Reply::AlarmStats(x) => v(x),
            Reply::AlarmChanges(x) => v(x),
            Reply::Captured(x) => v(x),
            Reply::RecorderSnapshots(x) => v(x),
            Reply::RecorderSnapshot(x) => v(x),
            Reply::DiagnosticsFiles(x) => v(x),
            Reply::Url(x) => v(x),
            Reply::Network(x) => v(x),
            Reply::Benchmarks(x) => v(x),
            Reply::BenchComparison(x) => v(x),
            Reply::HostNames(x) => v(x),
            Reply::ReportSaved(x) => v(x),
            Reply::CounterObjects(x) => v(x),
            Reply::CounterObject(x) => v(x),
            Reply::CounterHits(x) => v(x),
            Reply::CounterValues(x) => v(x),
            Reply::CounterHistory(x) => v(x),
            Reply::Throttling(x) => v(x),
            Reply::Lifespan(x) => v(x),
            Reply::Baselines(x) => v(x),
            Reply::Issues(x) => v(x),
            Reply::IssuesSaved(x) => v(x),
            Reply::Unusual(x) => v(x),
            Reply::SearchSeed(x) => v(x),
            Reply::StartupOverview(x) => v(x),
            Reply::Changes(x) => v(x),
            Reply::Gpu(x) => v(x),
            Reply::InventorySaved(x) => v(x),
            Reply::Maintenance(x) => v(x),
            Reply::DiskVolumes(x) => v(x),
            Reply::DiskScan(x) => v(x),
            Reply::DiskScans(x) => v(x),
            Reply::DiskChildren(x) => v(x),
            Reply::DiskPath(x) => v(x),
            Reply::DiskRings(x) => v(x),
            // The UI's shape of a job (`paddock_jobs::JobSnapshot`), not the postcard-safe one.
            Reply::Job(x) => v(paddock_jobs::JobSnapshot::from(*x)),
            Reply::Jobs(x) => v(x.into_iter().map(paddock_jobs::JobSnapshot::from).collect::<Vec<_>>()),
            Reply::JobCancelled(x) => v(x),
            Reply::JobOutput(x) => v(x),
            Reply::WidgetLayout(x) => v(x),
            Reply::PopoverValues(x) => v(x),
            Reply::ToolOffer(x) => v(x),
            Reply::HelperStatus(x) => v(x),
            Reply::Intel(x) => v(x),
            Reply::IntelEdited(x) => v(x),
            Reply::Geo(x) => v(x),
            Reply::Firewall(x) => v(x),
            Reply::GpuAdapters(x) => v(x),
            Reply::BenchEstimate(x) => v(x),
            Reply::Power(x) => v(x),
            Reply::Energy(x) => v(x),
            Reply::Wol(x) => v(x),
            Reply::WolCandidates(x) => v(x),
            Reply::WolReadiness(x) => v(x),
            Reply::PowerWakes(x) => v(x),
            Reply::OldHistory(x) => v(x),
        }
    }
}

/// Why a request failed (the UI's `CommandError`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorCode {
    /// The agent isn't running.
    AgentUnavailable,
    /// The process, file or item is gone.
    NotFound,
    /// The OS refused.
    AccessDenied,
    /// Not possible here.
    Unsupported,
    /// The request is invalid.
    BadRequest,
    /// It took too long.
    Timeout,
    /// Another operation of the kind is running.
    Busy,
    /// A bug.
    Internal,
    /// The person has to agree first (a benchmark on battery); ask, then send the request again with the consent. Appended.
    NeedsConsent,
    /// The edit was computed on an older revision of a layout (another window edited meanwhile): reload the view and try
    /// again.
    Stale,
}

/// A failed request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("{message}")]
pub struct AgentError {
    /// Code.
    pub code: ErrorCode,
    /// Message for the user.
    pub message: String,
}

impl AgentError {
    /// An error.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> AgentError {
        AgentError {
            code,
            message: message.into(),
        }
    }
}

impl From<crate::ports::PlatformError> for AgentError {
    fn from(e: crate::ports::PlatformError) -> AgentError {
        use crate::ports::PlatformError as P;
        let code = match &e {
            P::NotFound(_) => ErrorCode::NotFound,
            P::AccessDenied(_) => ErrorCode::AccessDenied,
            P::Unsupported(_) => ErrorCode::Unsupported,
            P::Timeout(_) => ErrorCode::Timeout,
            P::Failed(_) => ErrorCode::Internal,
        };
        AgentError::new(code, e.to_string())
    }
}

/// How many events one connection missed: the oldest of a bounded queue are given up when an app reads too slowly.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LostEvents {
    /// Activity rows.
    pub activity: u32,
    /// Alerts.
    pub alerts: u32,
    /// Alarm changes.
    pub alarms: u32,
}

/// A body on the app ↔ agent link: a request, its outcome, or a pushed event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Message {
    /// App → agent.
    Request {
        /// What is asked. Rights, limits and the log look at this, whatever the asker wants.
        request: Box<Request>,
        /// Whether a kept answer is good enough.
        wants: Wants,
    },
    /// Agent → app: the answer.
    Reply(Box<Result<Reply, AgentError>>),
    /// Agent → app: a live update.
    Live(Box<LiveUpdate>),
    /// Agent → app: an alert.
    Alert(Alert),
    /// Agent → app: a new activity entry.
    Activity(ActivityEntry),
    /// Agent → app: an alarm changed (raised, acknowledged, cleared...). Appended.
    Alarm(Box<crate::alarms::AlarmChange>),
    /// Agent → app: a disk scan's status changed (at most four per second per scan, a final one at the end). Appended.
    DiskScan(Box<crate::disk::scan::DiskScanStatus>),
    /// Agent → app: the volumes mounted now changed (one came, one went, one stopped answering). Appended.
    DiskVolumes(crate::process::ListOrReason<crate::disk::volume::Volume>),
    /// Agent → app: a job's status changed (the newest of each job wins; a final state is never dropped). Appended.
    Job(Box<paddock_jobs::wire::WireSnapshot>),
    /// Agent -> app: a surface's layout changed (an edit from any window). Appended.
    WidgetLayoutChanged(crate::widgets::DynoSurface),
    /// Agent -> app: the power view changed (a hold started, ended, was ended by the OS). Appended.
    PowerChanged(Box<crate::power::PowerView>),
    /// Agent -> app: the Wake-on-LAN list changed (a save, a remove, or a wake that ended). Appended.
    WolChanged(Box<crate::wol::WolView>),
    /// Agent -> app: the scheduled wakes changed (a save, a cancel, or a schedule that ran). Appended.
    WakesChanged(Box<crate::power::schedule::WakesView>),
    /// Agent -> app: events the agent gave up for this connection because the app read too slowly (its queues are bounded). The app
    /// re-reads the activity log, the alerts and the alarms and logs how many were lost. Appended.
    EventsLost(LostEvents),
}

impl Message {
    /// The request of somebody for whom a kept answer is good enough.
    pub fn request(request: Request) -> Message {
        Message::Request {
            request: Box::new(request),
            wants: Wants::WhatIsKept,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::fixtures::sample;
    use crate::ports::PlatformError;

    /// Dyno ADR 0034: the JSON key for the revision a settings copy was read at. With another name on one side every save would skip the
    /// stale check, so the key is pinned here.
    #[test]
    fn a_save_settings_request_carries_base_revision_under_its_wire_key() {
        let json = r#"{"saveSettings":{"settings":{"revision":3},"baseRevision":3}}"#;
        let Request::SaveSettings { settings, base_revision } = serde_json::from_str(json).unwrap() else {
            panic!("not a save")
        };
        assert_eq!((base_revision, settings.revision), (Some(3), 3));
        let back = serde_json::to_value(Request::SaveSettings { settings, base_revision }).unwrap();
        assert_eq!(back["saveSettings"]["baseRevision"], 3);
    }

    fn round(m: &Message) -> Message {
        postcard::from_bytes(&postcard::to_stdvec(m).unwrap()).unwrap()
    }

    #[test]
    fn requests_have_the_json_shape_of_api_types() {
        assert_eq!(serde_json::to_value(Request::WhySlow).unwrap(), "whySlow");
        let r: Request = serde_json::from_value(serde_json::json!({"weeklyReport": {"weeksAgo": 2}})).unwrap();
        assert_eq!(r, Request::WeeklyReport { weeks_ago: 2 });
        let r: Request =
            serde_json::from_value(serde_json::json!({"saveReport": {"path": "/r.md", "format": "markdown", "weeksAgo": 0}})).unwrap();
        assert!(matches!(
            r,
            Request::SaveReport {
                format: crate::report::ReportFormat::Markdown,
                ..
            }
        ));
        let r: Request = serde_json::from_value(serde_json::json!({"history": {"range": "week", "end": null}})).unwrap();
        assert_eq!(
            r,
            Request::History {
                range: HistoryRange::Week,
                end: None
            }
        );
    }

    #[test]
    fn counter_requests_have_the_json_shape_of_api_types() {
        let r: Request = serde_json::from_value(serde_json::json!({"counterHistory": {"paths": ["\\a\\b"], "minutes": 5}})).unwrap();
        assert_eq!(
            r,
            Request::CounterHistory {
                paths: vec!["\\a\\b".into()],
                minutes: 5
            }
        );
        assert_eq!(serde_json::to_value(Request::CounterObjects).unwrap(), "counterObjects");
        let r: Request = serde_json::from_value(serde_json::json!({"counterSearch": {"query": "pages", "limit": 20}})).unwrap();
        assert!(matches!(r, Request::CounterSearch { limit: 20, .. }));
    }

    #[test]
    fn power_requests_replies_and_pushes_survive_postcard() {
        use crate::power::awake::{AwakeScope, AwakeSpec, AwakeUntil, AwakeView, BusyCond};
        use crate::power::{Capability, PowerCaps, PowerView};
        let spec = |until| AwakeSpec {
            scope: AwakeScope::SystemAndDisplay,
            until,
        };
        let untils = [
            AwakeUntil::Indefinite,
            AwakeUntil::For { minutes: 5 },
            AwakeUntil::At { minute_of_day: 600 },
            AwakeUntil::WhileProcess {
                process: ProcessRef {
                    pid: 1,
                    started: Some(Timestamp(2)),
                },
            },
            AwakeUntil::WhileBusy {
                conds: vec![BusyCond::Cpu { above_pct: 5.0 }, BusyCond::Process { program: "a".into() }],
                grace_secs: 30,
            },
        ];
        for u in untils {
            let m = Message::request(Request::PowerKeepAwake { spec: spec(u.clone()) });
            assert_eq!(round(&m), m);
            let view = |awake| PowerView {
                awake,
                ..Default::default()
            };
            for awake in [
                AwakeView::Off,
                AwakeView::Holding {
                    spec: spec(u.clone()),
                    since: Timestamp(1),
                    ends: None,
                    os_ref: "r".into(),
                    busy: Some(crate::power::awake::BusyNow {
                        active: false,
                        detail: "quiet".into(),
                        quiet_secs: 1,
                        release_in_secs: Some(2),
                    }),
                },
                AwakeView::Waiting {
                    spec: spec(u.clone()),
                    why: "w".into(),
                    since: Timestamp(1),
                    ends: None,
                },
                AwakeView::Ended {
                    why: "w".into(),
                    at: Timestamp(3),
                },
            ] {
                let push = Message::PowerChanged(Box::new(view(awake.clone())));
                assert_eq!(round(&push), push);
                let reply = Message::Reply(Box::new(Ok(Reply::Power(Box::new(view(awake))))));
                assert_eq!(round(&reply), reply);
            }
        }
        let cant = Message::PowerChanged(Box::new(PowerView {
            awake: AwakeView::Off,
            caps: PowerCaps {
                keep_awake: Capability::CantTell { reason: "r".into() },
                ..Default::default()
            },
            ..Default::default()
        }));
        assert_eq!(round(&cant), cant);
        for r in [Request::PowerState, Request::PowerStopKeepAwake, Request::EnergyReport { days: 30 }] {
            let m = Message::request(r);
            assert_eq!(round(&m), m);
        }
    }

    #[test]
    fn wol_requests_and_replies_survive_postcard() {
        use crate::wol::{Mac, Neighbour, NeighbourState, SecureOnEdit, WolDeviceInput, WolView};
        let input = |secure_on| WolDeviceInput {
            id: Some(2),
            name: "Test box".into(),
            mac: "02:00:5e:10:00:01".into(),
            last_ip: Some("192.0.2.40".into()),
            interface: Some("en0".into()),
            secure_on,
        };
        let requests = [
            Request::WolDevices,
            Request::WolCandidates,
            Request::WolReadiness,
            Request::WolRemove { id: 3 },
            Request::WolWake { id: 3, test: true },
            Request::WolSave {
                device: input(SecureOnEdit::Keep),
            },
            Request::WolSave {
                device: input(SecureOnEdit::Clear),
            },
            Request::WolSave {
                device: input(SecureOnEdit::Set {
                    password: "01:02:03:04".into(),
                }),
            },
        ];
        for r in requests {
            let m = Message::request(r);
            assert_eq!(round(&m), m);
        }
        let replies = [
            Reply::Wol(Box::new(WolView {
                enabled: true,
                devices: vec![],
                can_send: crate::power::Capability::Known,
            })),
            Reply::WolCandidates(crate::wol::Neighbours {
                entries: vec![Neighbour {
                    name: Reading::Available(None),
                    mac: Mac([2, 0, 0x5e, 0x10, 0, 1]),
                    ip: "192.0.2.40".into(),
                    interface: "en0".into(),
                    state: NeighbourState::Reachable,
                }],
                left_out: Some("no IPv6".into()),
            }),
            Reply::WolReadiness(Box::default()),
            Reply::JobOutput(Box::new(crate::jobs::JobOutput::Wol(Box::new(crate::wol::WolOutcome {
                sent: vec![],
                answered: Some(crate::wol::Answer {
                    how: crate::wol::AnswerHow::Ping,
                    after_secs: 4,
                    new_ip: None,
                }),
                tested: true,
                elapsed_secs: 4,
                timed_out: false,
                cancelled: false,
                unseen: None,
                message: "Awake after 4 s (answered ping).".into(),
            })))),
        ];
        for r in replies {
            let m = Message::Reply(Box::new(Ok(r)));
            assert_eq!(round(&m), m);
        }
        {
            use crate::power::schedule::{
                DynoJob, Repeat, RowState, WakeInput, WakeRoute, WakeRouteState, WakeRow, WakeSchedule, WakesView,
            };
            let entry = WakeInput {
                id: Some(1),
                name: "Morning".into(),
                minute_of_day: 420,
                repeat: Repeat::Days { mask: 0b101 },
                stay_awake_minutes: Some(30),
                wake_devices: vec![1],
                job: Some(DynoJob::SoftwareInventory),
                enabled: true,
            };
            for r in [
                Request::PowerWakes,
                Request::PowerCancelWake { id: 2 },
                Request::PowerSetWake { entry },
            ] {
                let m = Message::request(r);
                assert_eq!(round(&m), m);
            }
            for state in [
                RowState::Armed { route: WakeRoute::Helper },
                RowState::Off,
                RowState::Paused,
                RowState::NeedsHelper,
                RowState::Failed { why: "w".into() },
            ] {
                let view = WakesView {
                    rows: vec![WakeRow {
                        entry: WakeSchedule::default(),
                        state,
                    }],
                    route: WakeRouteState::HelperReady,
                };
                let m = Message::Reply(Box::new(Ok(Reply::PowerWakes(Box::new(view)))));
                assert_eq!(round(&m), m);
            }
            for route in [
                WakeRouteState::Agent {
                    note: "n".into(),
                    cant_tell: vec!["c".into()],
                },
                WakeRouteState::NeedsHelper { reason: "r".into() },
                WakeRouteState::Unavailable { reason: "r".into() },
            ] {
                let m = Message::Reply(Box::new(Ok(Reply::PowerWakes(Box::new(WakesView { rows: vec![], route })))));
                assert_eq!(round(&m), m);
            }
        }
        let wakes = Message::WakesChanged(Box::new(crate::power::schedule::WakesView {
            rows: vec![],
            route: crate::power::schedule::WakeRouteState::HelperReady,
        }));
        assert_eq!(round(&wakes), wakes);
        let push = Message::WolChanged(Box::new(WolView {
            enabled: false,
            devices: vec![],
            can_send: crate::power::Capability::Known,
        }));
        assert_eq!(round(&push), push);
        let job = Message::request(Request::StartJob {
            spec: crate::jobs::JobSpec::WolWake { id: 1, test: false },
        });
        assert_eq!(round(&job), job);
    }

    #[test]
    fn a_live_update_carries_where_its_parts_came_from_under_the_field_via() {
        use crate::read_via::{LiveVia, ReadVia};
        let live = LiveUpdate {
            system: sample(1),
            pressure: MemoryPressure::Normal,
            top_cpu: vec![],
            top_memory: vec![],
            overhead: Overhead::default(),
            processes: None,
            groups: None,
            other_users: None,
            via: LiveVia {
                processes: ReadVia::Helper,
                ..LiveVia::default()
            },
        };
        let json = serde_json::to_value(&live).unwrap();
        assert_eq!(
            json["via"],
            serde_json::json!({ "processes": "helper", "others": "local", "temperatures": "local", "processesHint": null })
        );
        assert_eq!(round(&Message::Live(Box::new(live.clone()))), Message::Live(Box::new(live)));
    }

    #[test]
    fn messages_survive_postcard() {
        let live = LiveUpdate {
            system: sample(1),
            pressure: MemoryPressure::Normal,
            top_cpu: vec![],
            top_memory: vec![],
            overhead: Overhead::default(),
            processes: None,
            groups: Some(vec![]),
            other_users: None,
            via: Default::default(),
        };
        for m in [
            Message::request(Request::SaveSettings {
                settings: Box::default(),
                base_revision: Some(3),
            }),
            Message::Live(Box::new(live)),
            Message::Reply(Box::new(Ok(Reply::Settings(Box::default())))),
            Message::Reply(Box::new(Err(AgentError::new(ErrorCode::Busy, "no")))),
        ] {
            assert_eq!(round(&m), m);
        }
    }

    #[test]
    fn replies_unwrap_to_their_payload() {
        assert_eq!(Reply::Ok.into_json().unwrap(), serde_json::Value::Null);
        assert_eq!(Reply::Activities(vec![]).into_json().unwrap(), serde_json::json!([]));
        let s = Reply::Settings(Box::default()).into_json().unwrap();
        assert_eq!(s["version"], 1);
        let all = vec![
            Reply::Lockers(crate::process::LockerList::default()),
            Reply::Snapshots(vec![]),
            Reply::Anomalies(vec![]),
            Reply::Startup(vec![]),
            Reply::Alerts(vec![]),
            Reply::Plugins(vec![]),
            Reply::Inventory(Box::new(crate::inventory::SystemInventory::new(
                String::new(),
                None,
                crate::metrics::Reading::unavailable("no"),
                crate::metrics::Reading::Available(crate::inventory::MemoryLayout::unified(1, Default::default(), None)),
                crate::process::ListOrReason::capped(vec![]),
            ))),
            Reply::Alarms(vec![]),
            Reply::AlarmList(Default::default()),
            Reply::AlarmStats(Box::default()),
            Reply::AlarmChanges(vec![]),
            Reply::Benchmarks(Box::default()),
            Reply::Network(Box::default()),
            Reply::Power(Box::new(crate::power::PowerView {
                awake: crate::power::awake::AwakeView::Off,
                caps: crate::power::PowerCaps {
                    keep_awake: crate::power::Capability::Known,
                    ..Default::default()
                },
                ..Default::default()
            })),
            Reply::Energy(Box::new(crate::power::energy::report(
                &[],
                1,
                Timestamp(0),
                &crate::time::FixedZone::UTC,
                &Default::default(),
            ))),
            Reply::HostNames(vec![]),
            Reply::Changes(Box::default()),
            Reply::Gpu(Box::default()),
            Reply::InventorySaved(SavedInventory {
                path: "/x.md".into(),
                bytes: 1,
            }),
            Reply::Maintenance(
                crate::extras::maintenance::MaintenanceSettings::default().status(Timestamp(0), &crate::time::FixedZone::UTC),
            ),
            Reply::CounterObjects(Box::new(ReadAt::new(Default::default(), Timestamp(1)))),
            Reply::CounterHits(ReadAt::new(vec![], Timestamp(1))),
            Reply::CounterValues(vec![]),
            Reply::CounterHistory(Box::default()),
            Reply::CounterObject(Box::new(ReadAt::new(
                crate::counters::CounterObject {
                    name: "Memory".into(),
                    counters: vec![],
                    instances: vec![],
                    instances_total: 0,
                },
                Timestamp(1),
            ))),
            Reply::Url("https://example.com/".into()),
            Reply::RecorderSnapshots(vec![]),
            Reply::ReportSaved(crate::report::SavedReport {
                path: "/x.md".into(),
                bytes: 1,
            }),
            Reply::IssuesSaved(crate::issues::SavedIssues {
                path: "/x.jsonl".into(),
                bytes: 1,
                count: 1,
                left_out: None,
            }),
            Reply::DiagnosticsFiles(Box::default()),
            Reply::RecorderSnapshot(Box::new(crate::recorder::RecorderSnapshot::new(
                Timestamp(0),
                crate::recorder::CaptureReason::Manual,
                vec![],
            ))),
        ];
        for r in all {
            assert!(r.into_json().is_ok());
        }
    }

    fn disk_status() -> crate::disk::scan::DiskScanStatus {
        use crate::disk::scan::*;
        DiskScanStatus {
            scan: 1,
            seq: 1,
            name: "Macintosh HD".into(),
            target: DiskTarget::Folder { path: "/x".into() },
            volume: None,
            state: ScanState::Running,
            phase: ScanPhase::ReadingFolders,
            progress: ScanProgress::default(),
            truncated: false,
            unreadable_first: vec![],
            needs_full_disk_access: false,
            items_per_second: Some(10),
            eta_seconds: None,
            hidden_bytes: None,
            scanned_at: None,
            origin: ScanOrigin::Saved { saved_at: Timestamp(5) },
            changed_bytes: Some(-7),
            replaces: Some(3),
            not_saved: Some(NotSaved::TooBig),
        }
    }

    #[test]
    fn disk_map_requests_replies_and_pushes_survive_postcard_and_json() {
        let index = crate::disk::index::DiskIndex::new("r", crate::disk::index::ScanLimits::default());
        let page = index.children(index.root(), 0, 10, 0.0).unwrap();
        let replies = [
            Reply::DiskVolumes(crate::process::ListOrReason::capped(vec![])),
            Reply::DiskScan(Box::new(disk_status())),
            Reply::DiskScans(vec![disk_status()]),
            Reply::DiskChildren(Box::new(page)),
            Reply::DiskPath("/x".into()),
            Reply::DiskRings(Box::new(index.rings(index.root(), 2, 0.0, 10).unwrap())),
            Reply::Jobs(vec![]),
            Reply::JobCancelled(true),
        ];
        for r in replies {
            let m = Message::Reply(Box::new(Ok(r.clone())));
            assert_eq!(round(&m), m);
            assert!(r.into_json().is_ok());
        }
        let requests = [
            Request::DiskVolumes,
            Request::StartDiskScan {
                target: crate::disk::scan::DiskTarget::Volume { id: "/".into() },
                replaces: Some(2),
            },
            Request::ForgetSavedDiskMap { scan: 1 },
            Request::ForgetSavedDiskMaps,
            Request::CancelDiskScan { scan: 1 },
            Request::DiskScans,
            Request::DiskChildren {
                scan: 1,
                node: Some(2),
                offset: 0,
                limit: 48,
                min_fraction: 0.004,
            },
            Request::DiskPath { scan: 1, node: 2 },
            Request::RetryDiskScan { scan: 1 },
            Request::DiskReveal { scan: 1, node: 2 },
            Request::OpenFullDiskAccessSettings,
            Request::WidgetLayout {
                surface: crate::widgets::DynoSurface::MenuBar,
            },
            Request::EditWidgetLayout {
                edit: crate::widgets::SurfaceEdit::Popover(paddock_widgets::Edit::ResetToDefaults),
                base_revision: Some(3),
            },
            Request::PopoverValues {
                placements: vec![paddock_widgets::PlacementId::new("disk-space").unwrap()],
            },
            Request::ToolOffer,
            Request::RemoveTool,
            Request::DiskRings {
                scan: 1,
                node: Some(2),
                rings: 3,
                min_share: 0.01,
                max_nodes: 500,
            },
            Request::IntelStatus,
            Request::IntelEdit {
                edit: crate::intel_lists::IntelEdit::SetEnabled {
                    id: "list-1".into(),
                    enabled: false,
                },
            },
            Request::GeoSummary,
            Request::Firewall,
        ];
        for r in requests {
            let m = Message::request(r);
            assert_eq!(round(&m), m);
        }
        let push = Message::DiskScan(Box::new(disk_status()));
        assert_eq!(round(&push), push);
        let volumes = Message::DiskVolumes(crate::process::ListOrReason::Unavailable("no".into()));
        assert_eq!(round(&volumes), volumes);
        let changed = Message::WidgetLayoutChanged(crate::widgets::DynoSurface::Popover);
        assert_eq!(round(&changed), changed);
        for reply in [
            Reply::WidgetLayout(Box::new(crate::widgets::layout_view(
                &Settings::default(),
                crate::widgets::DynoSurface::Popover,
            ))),
            Reply::PopoverValues(crate::widgets::JsonOnLink(vec![])),
            Reply::Intel(Box::default()),
            Reply::IntelEdited(Box::new(crate::intel_lists::EditOutcome::Done)),
            Reply::Geo(Box::default()),
            Reply::Firewall(Box::new(ReadAt::new(
                crate::firewall::FirewallView {
                    os: crate::helper::HelperHost::Macos,
                    sources: vec![crate::firewall::FirewallSource::new(crate::firewall::RuleSource::Pf)],
                },
                Timestamp(1),
            ))),
            Reply::ToolOffer(Box::new(crate::tool_offer::smartmontools_offer(
                crate::helper::HelperHost::Linux,
                None,
                false,
                None,
            ))),
            Reply::ToolOffer(Box::new(crate::tool_offer::smartmontools_offer(
                crate::helper::HelperHost::Windows,
                None,
                false,
                Some(crate::tool_offer::InstalledTool {
                    version: "7.5".into(),
                    source: crate::tool_offer::ToolSource::Own("C:\\Example\\smartctl.exe".into()),
                }),
            ))),
        ] {
            let m = Message::Reply(Box::new(Ok(reply)));
            assert_eq!(round(&m), m);
        }
    }

    #[test]
    fn platform_errors_map_to_codes() {
        let cases = [
            (PlatformError::NotFound("a".into()), ErrorCode::NotFound),
            (PlatformError::AccessDenied("a".into()), ErrorCode::AccessDenied),
            (PlatformError::Unsupported("a".into()), ErrorCode::Unsupported),
            (PlatformError::Timeout("a".into()), ErrorCode::Timeout),
            (PlatformError::Failed("a".into()), ErrorCode::Internal),
        ];
        for (p, code) in cases {
            let e: AgentError = p.into();
            assert_eq!(e.code, code);
            assert_eq!(e.to_string(), "a");
        }
        assert_eq!(
            serde_json::to_value(AgentError::new(ErrorCode::BadRequest, "x")).unwrap(),
            serde_json::json!({"code": "badRequest", "message": "x"})
        );
    }

    #[test]
    fn extras_requests_have_the_json_shape_of_api_types() {
        for (name, r) in [
            ("gpuProcesses", Request::GpuProcesses),
            ("maintenance", Request::Maintenance),
            ("jobs", Request::Jobs),
        ] {
            assert_eq!(serde_json::to_value(&r).unwrap(), name);
            assert_eq!(serde_json::from_value::<Request>(serde_json::json!(name)).unwrap(), r);
        }
        let r: Request = serde_json::from_value(serde_json::json!({"changes": {"query": {"around": 5, "hours": 6}}})).unwrap();
        assert!(matches!(r, Request::Changes { query } if query.hours == 6));
        let r: Request = serde_json::from_value(serde_json::json!({"changes": {"query": {}}})).unwrap();
        assert!(matches!(r, Request::Changes { query } if query.around.is_none()));
        let r: Request =
            serde_json::from_value(serde_json::json!({"startJob": {"spec": {"findFiles": {"query": {"folder": "/x", "minBytes": 5}}}}}))
                .unwrap();
        assert!(
            matches!(r, Request::StartJob { spec: crate::jobs::JobSpec::FindFiles { query } } if query.mode == crate::extras::files::FinderMode::Both)
        );
        let r: Request =
            serde_json::from_value(serde_json::json!({"saveInventoryReport": {"path": "/r.md", "format": "markdown"}})).unwrap();
        assert!(matches!(r, Request::SaveInventoryReport { .. }));
    }

    #[test]
    fn hardware_requests_and_replies_have_the_json_shape_of_api_types() {
        for (r, name) in [
            (Request::Throttling, "throttling"),
            (Request::Lifespan, "lifespan"),
            (Request::Baselines, "baselines"),
        ] {
            assert_eq!(serde_json::to_value(&r).unwrap(), name);
            assert_eq!(serde_json::from_value::<Request>(serde_json::json!(name)).unwrap(), r);
            let bytes = postcard::to_stdvec(&Message::request(r.clone())).unwrap();
            assert_eq!(postcard::from_bytes::<Message>(&bytes).unwrap(), Message::request(r));
        }
        let life = Reply::Lifespan(Box::new(crate::lifespan::LifespanOverview {
            at: Timestamp(5),
            forecasts: vec![crate::lifespan::unavailable(
                crate::lifespan::LifeSubject::Battery,
                "Battery",
                "No battery",
            )],
        }));
        let j = life.into_json().unwrap();
        assert_eq!(j["forecasts"][0]["outcome"]["unavailable"]["reason"], "No battery");
        assert_eq!(j["forecasts"][0]["subject"], "battery");
        let base = Reply::Baselines(Box::new(crate::baseline::BaselineOverview {
            at: Timestamp(5),
            learning: crate::baseline::Learning::Learning {
                day: 3,
                days_needed: 7,
                since: Some(Timestamp(1)),
                ready_at: Some(Timestamp(2)),
            },
            items: vec![],
        }));
        let j = base.into_json().unwrap();
        assert_eq!(j["learning"]["learning"]["daysNeeded"], 7);
        assert_eq!(j["learning"]["learning"]["day"], 3);
        assert_eq!(j["learning"]["learning"]["since"], 1);
        assert_eq!(j["learning"]["learning"]["readyAt"], 2);
    }
}

#[cfg(test)]
mod search_watch_tests {
    use super::*;

    fn round<T: Serialize + serde::de::DeserializeOwned>(v: &T) -> T {
        postcard::from_bytes(&postcard::to_stdvec(v).unwrap()).unwrap()
    }

    #[test]
    fn the_new_requests_have_the_json_shape_of_api_types() {
        let j = |r: Request| serde_json::to_value(r).unwrap();
        assert_eq!(
            j(Request::SearchSeed { text: "x".into() }),
            serde_json::json!({"searchSeed": {"text": "x"}})
        );
        assert_eq!(
            j(Request::WebSearch { query: "q".into() }),
            serde_json::json!({"webSearch": {"query": "q"}})
        );
        assert_eq!(
            j(Request::StartJob {
                spec: crate::jobs::JobSpec::FileHash {
                    source: crate::weblinks::HashSource::Path("/a".into())
                }
            }),
            serde_json::json!({"startJob": {"spec": {"fileHash": {"source": {"path": "/a"}}}}})
        );
        assert_eq!(
            j(Request::StartupOverview {
                filter: crate::startup::StartupFilter { hide_os: true }
            }),
            serde_json::json!({"startupOverview": {"filter": {"hideOs": true}}})
        );
        assert_eq!(serde_json::to_value(TimelineEventKind::Network).unwrap(), "network");
    }

    #[test]
    fn the_new_requests_and_replies_survive_the_wire() {
        let reqs = vec![
            Request::SearchSeed { text: "a".into() },
            Request::WebSearch { query: "b".into() },
            Request::StartJob {
                spec: crate::jobs::JobSpec::FileHash {
                    source: crate::weblinks::HashSource::Process(ProcessRef {
                        pid: 3,
                        started: Some(Timestamp(4)),
                    }),
                },
            },
            Request::StartJob {
                spec: crate::jobs::JobSpec::SleepBlockers,
            },
            Request::Jobs,
            Request::CancelJob { id: 9 },
            Request::JobResult { id: 9 },
            Request::VirusTotalUrl { sha256: "0".repeat(64) },
            Request::StartupOverview {
                filter: Default::default(),
            },
        ];
        for r in reqs {
            assert_eq!(round(&r), r);
        }
        let seed = Reply::SearchSeed(crate::weblinks::SearchSeed {
            text: "t".into(),
            removed: vec!["1 IP address".into()],
        });
        assert_eq!(round(&seed), seed);
        assert_eq!(seed.into_json().unwrap()["removed"][0], "1 IP address");
    }
}
