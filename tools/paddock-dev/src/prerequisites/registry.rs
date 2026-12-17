//! The prerequisite register `docs/prerequisites.toml` (ADR NEW-worktree-ready, option B): what a worktree needs before its checks can
//! be measured, one entry each, with what it provides, how to tell it is there, the command that makes it and who owns it. Parsed once
//! into typed values at the edge (parse, don't validate); `./dev worktree ready` and the generators' `needs` read only these types.

use std::collections::BTreeSet;
use std::path::Path;

/// Where the register lives, relative to the repository root.
pub const PATH: &str = "docs/prerequisites.toml";

/// Whose it is to make: a worktree's own, a tool of the machine that is named and never installed (ER-14), or a start check that only looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Made by a `./dev` command into the worktree (or a cache that has its own entry in docs/kept-folders.toml).
    Worktree,
    /// A tool outside the repository (cargo-about): checked, and its setup command printed as the next step, never run.
    MachineTool,
    /// What a job needs of its machine before it starts (user decision 688): looked at by `./dev start-check`, never made. Its `setup` is
    /// the next step a person takes when the look fails.
    Start,
}

/// When `./dev worktree add` and `merge sync-member` make it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// By every `worktree add` (cheap: a clone from a cache, a small file).
    Eager,
    /// Only when a caller asks for it by name (a download or a build).
    OnDemand,
}

/// What a step costs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cost {
    /// Seconds.
    Fast,
    /// A download or a build.
    Heavy,
}

/// The fixed set of start checks, each one function in `start_check` (no mini-language: the register names a kind, the code decides how).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The CI server the job reports to (`GITHUB_SERVER_URL`) answers over HTTP, from the job's own environment.
    ServerAnswers,
    /// The results service the job uploads its artifacts through answers a request that carries the job's own token.
    RoundTrip,
    /// The compile-cache store's address (from settings) answers its health look.
    StoreAnswers,
    /// A small signed upload, download and delete of one object in the store (needs its key).
    StoreRoundTrip,
    /// The Actions cache service the runner hands the job answers.
    ActionsCache,
    /// The job has a network of its own: no host network, no other job's interfaces.
    OwnNetwork,
}

impl Kind {
    /// The words the register uses for each kind.
    pub const ALL: [(&'static str, Kind); 6] = [
        ("server-answers", Kind::ServerAnswers),
        ("round-trip", Kind::RoundTrip),
        ("store-answers", Kind::StoreAnswers),
        ("store-round-trip", Kind::StoreRoundTrip),
        ("actions-cache", Kind::ActionsCache),
        ("own-network", Kind::OwnNetwork),
    ];
}

/// What a failed start check does to the run (a `start` entry declares it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnFailure {
    /// The job stops with the typed infrastructure verdict: it cannot do its work without it.
    Stop,
    /// A warning that is counted: the job goes on without it (a build falls back to the local disk cache).
    Warn,
}

/// How to tell the prerequisite is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// A start check of a fixed kind ([`Kind`]); only a `start` entry has one.
    Start(Kind),
    /// Every `provides` file exists and, when `keys` are named, their content is the one the last good setup saw.
    Files,
    /// The setup command is its own check: idempotent and cheap when nothing changed, so it always runs.
    Setup,
    /// A command whose output must contain `expect` (a machine tool's version).
    Command {
        /// The program and its arguments.
        argv: Vec<String>,
        /// What its output must contain.
        expect: String,
    },
}

/// One prerequisite.
#[derive(Debug, Clone)]
pub struct Prerequisite {
    /// Short unique name: `needs` entries, `--needs` and the output use it.
    pub id: String,
    /// What it is, one line.
    pub what: String,
    /// Worktree or machine tool.
    pub scope: Scope,
    /// Eager or on demand.
    pub when: When,
    /// Fast or heavy.
    pub cost: Cost,
    /// Repository-relative files it leaves.
    pub provides: Vec<String>,
    /// Repository-relative files whose content decides whether `provides` is still current (a lockfile, a pin script).
    pub keys: Vec<String>,
    /// How to tell it is there.
    pub check: Check,
    /// Ids that must be ready first (each declared earlier in the file).
    pub requires: Vec<String>,
    /// What a failed start check does ([`OnFailure`]); `Stop` for every other scope.
    pub on_failure: OnFailure,
    /// The command that makes it: a `./dev` command (or an `npm run` script) for a worktree entry, the printed next step for a
    /// machine tool.
    pub setup: String,
    /// The lock held while it is made and what that lock never does (ER-51, ER-43).
    pub lock: String,
    /// Who owns it, and the cache or folder it writes into (ER-51).
    pub owner: String,
}

/// The parsed register, in file order (the order the entries are made in).
#[derive(Debug, Clone, Default)]
pub struct Registry {
    /// The entries.
    pub entries: Vec<Prerequisite>,
}

fn text_of(t: &toml::Table, key: &str) -> String {
    t.get(key).and_then(toml::Value::as_str).unwrap_or_default().trim().to_string()
}

fn strings_of(t: &toml::Table, key: &str) -> Vec<String> {
    t.get(key)
        .and_then(toml::Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str()).map(str::to_string).collect())
        .unwrap_or_default()
}

/// A repository-relative slash path: not absolute, no `..`, no backslash, no drive (ER-62: nothing names a machine).
fn relative_path(p: &str) -> bool {
    !p.is_empty() && !p.starts_with('/') && !p.contains('\\') && !p.contains(':') && !p.split('/').any(|s| s == ".." || s.is_empty())
}

/// Whether `text` holds a URL or an IPv4 address: what a start entry must never carry.
fn names_a_place(text: &str) -> bool {
    text.contains("://")
        || text.split(|c: char| !(c.is_ascii_digit() || c == '.')).any(|w| {
            let parts: Vec<&str> = w.split('.').collect();
            parts.len() == 4
                && parts
                    .iter()
                    .all(|p| !p.is_empty() && p.len() <= 3 && p.chars().all(|c| c.is_ascii_digit()))
        })
}

const KNOWN: [&str; 14] = [
    "id",
    "what",
    "scope",
    "when",
    "cost",
    "provides",
    "keys",
    "check",
    "expect",
    "requires",
    "setup",
    "lock",
    "owner",
    "on_failure",
];

impl Registry {
    /// Parses and validates the register text. Every problem is listed (one run shows them all), none is skipped.
    pub fn parse(text: &str) -> Result<Registry, Vec<String>> {
        let doc: toml::Table = text.parse().map_err(|e| vec![format!("{PATH} is not valid TOML: {e}")])?;
        let mut errors = Vec::new();
        if doc.get("version").and_then(toml::Value::as_integer) != Some(1) {
            errors.push(format!("{PATH}: `version = 1` is required"));
        }
        let rows = doc.get("prerequisite").and_then(toml::Value::as_array).cloned().unwrap_or_default();
        if rows.is_empty() {
            errors.push(format!("{PATH}: no [[prerequisite]] entry"));
        }
        let mut entries: Vec<Prerequisite> = Vec::new();
        for (i, v) in rows.iter().enumerate() {
            let Some(t) = v.as_table() else {
                errors.push(format!("{PATH}: prerequisite #{} is not a table", i + 1));
                continue;
            };
            let id = text_of(t, "id");
            let at = if id.is_empty() {
                format!("prerequisite #{}", i + 1)
            } else {
                format!("prerequisite `{id}`")
            };
            if id.is_empty() || !id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
                errors.push(format!("{at}: `id` must be lower-case letters, digits and `-`"));
            } else if entries.iter().any(|e| e.id == id) {
                errors.push(format!("{at}: the id is used twice"));
            }
            for k in t.keys().filter(|k| !KNOWN.contains(&k.as_str())) {
                errors.push(format!("{at}: unknown key `{k}` (known: {})", KNOWN.join(", ")));
            }
            let scope = match text_of(t, "scope").as_str() {
                "worktree" => Scope::Worktree,
                "machine-tool" => Scope::MachineTool,
                "start" => Scope::Start,
                other => {
                    errors.push(format!(
                        "{at}: `scope` must be \"worktree\", \"machine-tool\" or \"start\", not {other:?}"
                    ));
                    Scope::Worktree
                }
            };
            let when = match text_of(t, "when").as_str() {
                "eager" => When::Eager,
                "on-demand" => When::OnDemand,
                other => {
                    errors.push(format!("{at}: `when` must be \"eager\" or \"on-demand\", not {other:?}"));
                    When::OnDemand
                }
            };
            let cost = match text_of(t, "cost").as_str() {
                "fast" => Cost::Fast,
                "heavy" => Cost::Heavy,
                other => {
                    errors.push(format!("{at}: `cost` must be \"fast\" or \"heavy\", not {other:?}"));
                    Cost::Heavy
                }
            };
            let provides = strings_of(t, "provides");
            let keys = strings_of(t, "keys");
            for p in provides.iter().chain(&keys).filter(|p| !relative_path(p)) {
                errors.push(format!("{at}: the path {p:?} is not a repository-relative slash path (ER-62)"));
            }
            let check = match t.get("check") {
                Some(toml::Value::String(s)) if s == "files" => Check::Files,
                Some(toml::Value::String(s)) if s == "setup" => Check::Setup,
                Some(toml::Value::String(s)) if Kind::ALL.iter().any(|(w, _)| w == s) => {
                    Check::Start(Kind::ALL.iter().find(|(w, _)| w == s).map_or(Kind::OwnNetwork, |(_, k)| *k))
                }
                Some(toml::Value::Array(a)) if !a.is_empty() => {
                    let expect = text_of(t, "expect");
                    if expect.is_empty() {
                        errors.push(format!("{at}: a command `check` needs `expect`, the text its output must contain"));
                    }
                    Check::Command {
                        argv: strings_of(t, "check"),
                        expect,
                    }
                }
                _ => {
                    errors.push(format!(
                        "{at}: `check` must be \"files\", \"setup\", a start kind ({}) or a command array (with `expect`)",
                        Kind::ALL.map(|(w, _)| w).join(", ")
                    ));
                    Check::Setup
                }
            };
            let on_failure = match (text_of(t, "on_failure").as_str(), scope) {
                ("stop", Scope::Start) | ("", Scope::Worktree | Scope::MachineTool) => OnFailure::Stop,
                ("warn", Scope::Start) => OnFailure::Warn,
                (other, Scope::Start) => {
                    errors.push(format!(
                        "{at}: a start entry declares `on_failure` as \"stop\" or \"warn\", not {other:?}"
                    ));
                    OnFailure::Stop
                }
                (_, _) => {
                    errors.push(format!("{at}: `on_failure` belongs to a start entry"));
                    OnFailure::Stop
                }
            };
            let setup = text_of(t, "setup");
            if setup.is_empty() {
                errors.push(format!(
                    "{at}: `setup` is required (the command that makes it, or the next step for a machine tool)"
                ));
            }
            match scope {
                Scope::Start => {
                    if !matches!(check, Check::Start(_) | Check::Command { .. }) {
                        errors.push(format!(
                            "{at}: a start entry is checked by one of the start kinds or a program command"
                        ));
                    }
                    if when == When::Eager {
                        errors.push(format!(
                            "{at}: a start entry is `when = \"on-demand\"`: `./dev start-check` asks for it by id"
                        ));
                    }
                    if !provides.is_empty() || !keys.is_empty() || !strings_of(t, "requires").is_empty() {
                        errors.push(format!("{at}: a start entry provides, keys and requires nothing: it only looks"));
                    }
                }
                Scope::Worktree => {
                    if !(setup.starts_with("./dev ") || setup.starts_with("npm run ")) {
                        errors.push(format!(
                            "{at}: a worktree entry's `setup` is a `./dev` command (the one shared mechanism, ER-22) or an `npm run` script of the repository, never `npm ci` or `npm install` (they bypass the shared cache); not {setup:?}"
                        ));
                    }
                    if matches!(check, Check::Command { .. } | Check::Start(_)) {
                        errors.push(format!("{at}: a worktree entry is checked by \"files\" or \"setup\""));
                    }
                }
                Scope::MachineTool => {
                    if !matches!(check, Check::Command { .. }) {
                        errors.push(format!(
                            "{at}: a machine tool is checked by a command (it is never installed by this tool, ER-14)"
                        ));
                    }
                    if when == When::Eager {
                        errors.push(format!(
                            "{at}: a machine tool is `when = \"on-demand\"`: nothing eager acts on the user's toolchain"
                        ));
                    }
                    if !provides.is_empty() {
                        errors.push(format!("{at}: a machine tool provides no repository file"));
                    }
                }
            }
            if check == Check::Files && provides.is_empty() {
                errors.push(format!("{at}: a \"files\" check needs `provides`"));
            }
            if !keys.is_empty() && check != Check::Files {
                errors.push(format!("{at}: `keys` belong to a \"files\" check"));
            }
            let requires = strings_of(t, "requires");
            for r in &requires {
                if !entries.iter().any(|e| &e.id == r) {
                    errors.push(format!("{at}: `requires` names {r:?}, which is not declared earlier in the file"));
                }
            }
            if scope == Scope::Start {
                for key in ["what", "setup", "lock", "owner"] {
                    if names_a_place(&text_of(t, key)) {
                        errors.push(format!(
                            "{at}: `{key}` names an address (ER-62): addresses and keys come from the machine's settings and the job's environment, never from this file"
                        ));
                    }
                }
            }
            for key in ["what", "lock", "owner"] {
                if text_of(t, key).is_empty() {
                    errors.push(format!("{at}: `{key}` is required (ER-51: who owns it, what lock it takes)"));
                }
            }
            entries.push(Prerequisite {
                id,
                what: text_of(t, "what"),
                scope,
                when,
                cost,
                provides,
                keys,
                check,
                requires,
                on_failure,
                setup,
                lock: text_of(t, "lock"),
                owner: text_of(t, "owner"),
            });
        }
        if errors.is_empty() { Ok(Registry { entries }) } else { Err(errors) }
    }

    /// The entry with this id.
    pub fn get(&self, id: &str) -> Option<&Prerequisite> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// The ids, for validating a `needs` list.
    pub fn ids(&self) -> BTreeSet<String> {
        self.entries.iter().map(|e| e.id.clone()).collect()
    }

    /// The ids of the eager worktree entries, in file order.
    pub fn eager(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|e| e.when == When::Eager && e.scope == Scope::Worktree)
            .map(|e| e.id.clone())
            .collect()
    }
}

/// Reads the register of the tree at `root`: `Ok(None)` when it declares none (another repository, a fixture: nothing to prepare),
/// `Err` when it is there and invalid or unreadable (never silently empty, ER-33).
pub fn load(root: &Path) -> Result<Option<Registry>, String> {
    let path = root.join(PATH);
    match std::fs::read_to_string(&path) {
        Ok(text) => Registry::parse(&text)
            .map(Some)
            .map_err(|errs| format!("{PATH} is invalid:\n  {}", errs.join("\n  "))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{} cannot be read: {e}", path.display())),
    }
}
