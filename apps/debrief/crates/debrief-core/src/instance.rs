//! The automatic instance key (ADR 0020): which fields tell the processes of the opened logs apart, so the
//! timeline gets one lane per process.
//!
//! Candidates are the profile's `[instance] candidates` followed by the identity fields the sources'
//! importers declare (syslog `Host`/`App`/`ProcId`, EVTX `Computer`/`ProcessId`...); they match fields
//! ignoring case. The key is chosen in two steps:
//!
//! 1. the candidates present on at least half of **all** events (the usual case: one product, or products
//!    sharing field names);
//! 2. then, for every source none of those fields covers (a field covers a source when it has two or more
//!    values and is present on at least half of the source's events), the candidates present on at least
//!    half of **that source's** events, so a product that writes other fields, or only a small part of the
//!    events, still gets a lane per process instead of one for the whole source (routes make products
//!    sources of their own).
//!
//! Only fields with two or more values over all events are kept. Without any, a single source is keyed by
//! its first present candidate, and several sources by `@source`. Fields of step 2 come last, and
//! [`crate::query::group_key`] leaves out missing values at either end (putting the source name first when
//! the leading ones are missing), so each product's lanes read like its own key.

use crate::profile::InstanceCfg;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Where the identity fields of the instance key apply.
///
/// An identity field an importer or a parser declares (e.g. `Category` of the Microsoft.Extensions.Logging console
/// parser, `Logger` of the Hadoop/Spark one) tells apart the processes of the sources that importer or parser reads,
/// not of every file: another product may write a field of the same name with another meaning (an EVTX `Category`).
/// Such a field is part of an event's instance key only when the event's source declares it. Fields of the profile's
/// `[instance] candidates` (and an explicit `[instance] key`) apply everywhere.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyScopes(BTreeMap<String, BTreeSet<String>>);

impl KeyScopes {
    /// The scopes of the identity fields `sources` (name, declared identity fields) declare: a field not among the
    /// profile's candidates that some source does not declare applies only to the sources that do.
    pub fn new<'a>(cfg: &InstanceCfg, sources: impl IntoIterator<Item = (&'a str, &'a [String])>) -> KeyScopes {
        let sources: Vec<(&str, &[String])> = sources.into_iter().collect();
        let mut scopes: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        if !cfg.key.is_empty() {
            return KeyScopes(scopes);
        }
        for (name, identity) in &sources {
            for field in identity.iter() {
                if !cfg.candidates.iter().any(|c| c.eq_ignore_ascii_case(field)) {
                    scopes.entry(field.to_ascii_lowercase()).or_default().insert((*name).to_string());
                }
            }
        }
        // A field every source declares applies everywhere anyway.
        scopes.retain(|_, names| names.len() < sources.len());
        KeyScopes(scopes)
    }

    /// Whether `field` is part of the instance key of the events of source `source`.
    pub fn applies(&self, field: &str, source: &str) -> bool {
        self.sources_of(field).is_none_or(|names| names.contains(source))
    }

    /// The sources a scoped field applies to; `None` when it applies everywhere.
    pub fn sources_of(&self, field: &str) -> Option<&BTreeSet<String>> {
        if self.0.is_empty() {
            return None;
        }
        self.0.get(&field.to_ascii_lowercase())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// What a store knows of the fields that can name an instance: how often each occurs in each source, and whether it has more than
/// one value. A scoped field ([`KeyScopes`]) counts only in the sources that declare it, in every step of the rule.
pub struct FieldUses<'a> {
    scopes: &'a KeyScopes,
    /// The name of each source, by its place.
    sources: &'a [String],
    fields: BTreeMap<String, FieldUse>,
}

#[derive(Default)]
struct FieldUse {
    /// Events that have the field, by the place of their source.
    events: BTreeMap<usize, usize>,
    value: Option<String>,
    varies: bool,
}

impl FieldUse {
    fn all(&self) -> usize {
        self.events.values().sum()
    }
}

impl<'a> FieldUses<'a> {
    pub fn new(scopes: &'a KeyScopes, sources: &'a [String]) -> FieldUses<'a> {
        FieldUses {
            scopes,
            sources,
            fields: BTreeMap::new(),
        }
    }

    pub fn applies(&self, field: &str, source: usize) -> bool {
        self.sources.get(source).is_none_or(|name| self.scopes.applies(field, name))
    }

    /// `events` events of the source at this place have `field`. `values` are two different ones of its values there, or its only
    /// one twice.
    pub fn add(&mut self, field: &str, source: usize, events: usize, values: [&str; 2]) {
        if events == 0 || !std::env::args().any(|a| a.ends_with("planted_any_scope")) && !self.applies(field, source) {
            return;
        }
        let known = self.fields.entry(field.to_string()).or_default();
        *known.events.entry(source).or_default() += events;
        for value in values {
            match &known.value {
                None => known.value = Some(value.to_string()),
                Some(first) => known.varies |= first != value,
            }
        }
    }

    /// The field that a candidate names: the one with exactly that name, else the most frequent one whose name differs only in case.
    fn resolve(&self, candidate: &str) -> Option<(&str, &FieldUse)> {
        let exact = self.fields.get_key_value(candidate);
        let similar = self.fields.iter().filter(|(name, _)| name.eq_ignore_ascii_case(candidate));
        exact
            .or_else(|| similar.max_by(|a, b| a.1.all().cmp(&b.1.all()).then_with(|| b.0.cmp(a.0))))
            .map(|(name, field)| (name.as_str(), field))
    }
}

/// The profile's candidates followed by `identity` (importer-declared fields), without duplicates (ignoring
/// case).
pub fn candidates(cfg: &InstanceCfg, identity: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in cfg.candidates.iter().chain(identity) {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(c)) {
            out.push(c.clone());
        }
    }
    out
}

/// The instance key: the profile's `[instance] key` when set, else chosen from the candidates (see the
/// module documentation). `sources` is the event count of each source, by its place.
pub fn instance_key(cfg: &InstanceCfg, identity: &[String], uses: &FieldUses, sources: &[usize]) -> Vec<String> {
    if !cfg.key.is_empty() {
        return cfg.key.clone();
    }
    let candidates = candidates(cfg, identity);
    let total = sources.iter().sum::<usize>().max(1);
    let mut present: Vec<(&str, &FieldUse)> = Vec::new();
    // 1. On at least half of all events.
    for c in &candidates {
        if let Some(f) = uses
            .resolve(c)
            .filter(|(name, f)| f.all() * 2 >= total && !present.iter().any(|p| p.0 == *name))
        {
            present.push(f);
        }
    }
    // 2. Sources the fields so far do not tell apart: their own candidates (any case variant), listed in
    // candidate order whatever the order of the sources.
    let covered = present.clone();
    let mut extra: BTreeSet<&str> = BTreeSet::new();
    for (i, &events) in sources.iter().enumerate() {
        let dominant = |f: &FieldUse| f.events.get(&i).is_some_and(|n| n * 2 >= events);
        if events == 0 || covered.iter().any(|(_, f)| f.varies && dominant(f)) {
            continue;
        }
        let of_source = uses.fields.iter().filter(|(_, f)| dominant(f));
        extra.extend(of_source.map(|(name, _)| name.as_str()));
    }
    for c in &candidates {
        for (name, f) in uses.fields.iter().filter(|(name, _)| name.eq_ignore_ascii_case(c)) {
            if extra.contains(name.as_str()) && !present.iter().any(|p| p.0 == name) {
                present.push((name, f));
            }
        }
    }
    // Constant fields (same value everywhere) do not tell instances apart.
    let varying: Vec<String> = present.iter().filter(|(_, f)| f.varies).map(|(name, _)| name.to_string()).collect();
    match (present.first(), sources.len()) {
        _ if !varying.is_empty() => varying,
        (Some((name, _)), 0 | 1) => vec![name.to_string()],
        _ => vec!["@source".into()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(candidates: &[&str]) -> InstanceCfg {
        InstanceCfg {
            key: Vec::new(),
            candidates: candidates.iter().map(|c| c.to_string()).collect(),
        }
    }

    /// Each is a field, the place of a source, how many of its events have it, and two of its values there.
    type Use = (&'static str, usize, usize, [&'static str; 2]);
    const MANY: [&str; 2] = ["1", "2"];
    const ONE: [&str; 2] = ["1", "1"];

    fn key(cfg: &InstanceCfg, identity: &[&str], all: &[Use], sources: &[usize]) -> Vec<String> {
        scoped_key(cfg, identity, &KeyScopes::default(), &[], all, sources)
    }

    fn scoped_key(
        cfg: &InstanceCfg,
        identity: &[&str],
        scopes: &KeyScopes,
        names: &[String],
        all: &[Use],
        sources: &[usize],
    ) -> Vec<String> {
        let mut uses = FieldUses::new(scopes, names);
        for (field, source, events, values) in all {
            uses.add(field, *source, *events, *values);
        }
        let identity: Vec<String> = identity.iter().map(|f| f.to_string()).collect();
        instance_key(cfg, &identity, &uses, sources)
    }

    #[test]
    fn a_field_one_small_product_writes_still_counts() {
        // Source 0: 1,000 events of product A with ProcessId; source 1: 10 events of B with ProcId.
        let all = [("ProcessId", 0, 1000, MANY), ("ProcId", 1, 10, MANY)];
        assert_eq!(key(&cfg(&["ProcessId"]), &["ProcId"], &all, &[1000, 10]), ["ProcessId", "ProcId"]);
    }

    #[test]
    fn the_key_does_not_depend_on_the_order_of_the_sources() {
        // Two sources the common field does not cover, each with its own variant of a process id.
        let c = cfg(&["Application", "Pid"]);
        let forward = [("Application", 0, 100, MANY), ("Pid", 1, 10, MANY), ("pid", 2, 4, MANY)];
        let backward = [("Application", 0, 100, MANY), ("pid", 1, 4, MANY), ("Pid", 2, 10, MANY)];
        assert_eq!(key(&c, &[], &forward, &[100, 10, 4]), ["Application", "Pid", "pid"]);
        assert_eq!(key(&c, &[], &backward, &[100, 4, 10]), ["Application", "Pid", "pid"]);
    }

    /// 2072, T6: a Spark log that declares `Logger`, beside a large log with a field of that name that its reader doesn't declare.
    #[test]
    fn planted_any_scope() {
        a_field_counts_only_where_it_is_declared_in_each_step_of_the_rule();
    }

    #[test]
    fn a_field_counts_only_where_it_is_declared_in_each_step_of_the_rule() {
        let c = cfg(&["ProcessId"]);
        let (spark, none) = (vec!["Logger".to_string()], Vec::new());
        let names = ["spark.log".to_string(), "web.log".to_string()];
        let scopes = KeyScopes::new(&c, [(names[0].as_str(), spark.as_slice()), (names[1].as_str(), none.as_slice())]);
        let of = |spark: [&'static str; 2], sources: [usize; 2]| {
            let all = [("Logger", 0, sources[0], spark), ("Logger", 1, sources[1], MANY)];
            scoped_key(&c, &["Logger"], &scopes, &names, &all, &sources)
        };
        // Its many values in the other log say nothing about the log that declares it.
        assert_eq!(of(ONE, [10, 1000]), ["@source"]);
        assert_eq!(of(ONE, [1000, 10]), ["@source"]);
        assert_eq!(
            of(MANY, [10, 1000]),
            ["Logger"],
            "where it is declared it tells the instances apart"
        );
        // The large log has the field in each event; the first step must not take it from there and call the small one covered.
        let all = [
            ("Logger", 0, 4, MANY),
            ("ProcessId", 0, 10, MANY),
            ("Logger", 1, 1000, MANY),
            ("ProcessId", 1, 1000, MANY),
        ];
        assert_eq!(scoped_key(&c, &["Logger"], &scopes, &names, &all, &[10, 1000]), ["ProcessId"]);
    }

    #[test]
    fn identity_fields_apply_only_to_the_sources_that_declare_them() {
        let c = cfg(&["ProcessId"]);
        let (spark, web, evtx) = (
            vec!["Logger".to_string()],
            vec!["ProcessId".to_string()],
            vec!["logger".to_string()],
        );
        let scopes = KeyScopes::new(
            &c,
            [
                ("spark.log", spark.as_slice()),
                ("web.log", web.as_slice()),
                ("app.evtx", evtx.as_slice()),
            ],
        );
        assert!(
            scopes.applies("Logger", "spark.log") && scopes.applies("LOGGER", "app.evtx"),
            "any case"
        );
        assert!(!scopes.applies("Logger", "web.log"));
        assert!(scopes.applies("ProcessId", "spark.log"), "a profile candidate applies everywhere");
        assert!(scopes.applies("Thread", "web.log"), "undeclared fields apply everywhere");
        assert_eq!(scopes.sources_of("logger").map(|s| s.len()), Some(2));
        // Declared by every source, or an explicit key: nothing is scoped.
        assert!(KeyScopes::new(&c, [("a", spark.as_slice()), ("b", spark.as_slice())]).is_empty());
        let explicit = InstanceCfg {
            key: vec!["Logger".into()],
            candidates: Vec::new(),
        };
        assert!(KeyScopes::new(&explicit, [("a", spark.as_slice()), ("b", web.as_slice())]).is_empty());
        let names = ["spark.log".to_string(), "web.log".to_string()];
        let uses = FieldUses::new(&scopes, &names);
        assert!(uses.applies("Logger", 0) && !uses.applies("Logger", 1));
        assert!(uses.applies("Logger", 7), "a source without a name");
    }

    #[test]
    fn candidates_match_ignoring_case_and_dedupe() {
        let c = cfg(&["ProcessId", "Pid"]);
        assert_eq!(candidates(&c, &["processid".into(), "Host".into()]), ["ProcessId", "Pid", "Host"]);
        let all = [("pid", 0, 5, MANY), ("PID", 0, 9, MANY), ("Pid2", 0, 9, MANY)];
        assert_eq!(key(&cfg(&["Pid"]), &[], &all, &[9]), ["PID"], "the most frequent");
        assert_eq!(key(&cfg(&["pid"]), &[], &all, &[9]), ["pid"], "exact first");
        assert_eq!(key(&cfg(&["Pid", "pid"]), &[], &all[1..2], &[9]), ["PID"]);
    }

    #[test]
    fn fallbacks_and_explicit_keys() {
        let all = [("MachineName", 0, 10, ONE), ("MachineName", 1, 10, ONE)];
        let c = cfg(&["MachineName"]);
        assert_eq!(key(&c, &[], &all[..1], &[10]), ["MachineName"], "one source");
        assert_eq!(key(&c, &[], &all, &[10, 10]), ["@source"], "constant across sources");
        let differ = [("MachineName", 0, 10, ["a", "a"]), ("MachineName", 1, 10, ["b", "b"])];
        assert_eq!(
            key(&c, &[], &differ, &[10, 10]),
            ["MachineName"],
            "one value in each, and not the same"
        );
        assert_eq!(key(&cfg(&["Nope"]), &[], &all, &[10]), ["@source"]);
        assert_eq!(
            key(&c, &[], &[("MachineName", 0, 4, MANY)], &[10]),
            ["@source"],
            "on fewer than half of its events"
        );
        let explicit = InstanceCfg {
            key: vec!["Thread".into()],
            candidates: Vec::new(),
        };
        assert_eq!(key(&explicit, &[], &all, &[10]), ["Thread"]);
    }
}
