//! The rule that makes a lane from an event's fields (`debrief_core::instance`, ADR 0020), and what it has to know of the logs.
//!
//! That comes from the writers that each segment counted ([`crate::counts`]). A segment that didn't count one of the candidates is
//! read once for it, and what it says is kept as long as its file is there. So no log that grows is read again.

use super::counting;
use crate::counts::Instances;
use crate::sql::text_expr;
use crate::tallies::Use;
use crate::{engine, lock, Inner};
use debrief_core::instance::{FieldUses, KeyScopes};
use debrief_core::ports::StoreResult;
use duckdb::Connection;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// The fields that make a lane, and the logs in which each counts.
#[derive(Debug, Clone)]
pub(crate) struct Rule {
    pub group_by: Vec<String>,
    pub scopes: Arc<KeyScopes>,
}

impl Inner {
    /// The rule for the current events (cached per generation).
    pub(crate) fn lane_rule(&self, conn: &Connection) -> StoreResult<Arc<Rule>> {
        let generation = self.generation.load(Ordering::SeqCst);
        if let Some((_, rule)) = lock(&self.rule).as_ref().filter(|(of, _)| *of == generation) {
            return Ok(rule.clone());
        }
        let rule = Arc::new(self.pick_rule(conn)?);
        *lock(&self.rule) = Some((generation, rule.clone()));
        Ok(rule)
    }

    fn pick_rule(&self, conn: &Connection) -> StoreResult<Rule> {
        let profile = self.profile();
        let cfg = &profile.profile.instance;
        if !cfg.key.is_empty() {
            return Ok(Rule {
                group_by: cfg.key.clone(),
                scopes: Arc::default(),
            });
        }
        // The identity fields each source's importer and parser (ADR 0026) declare, by source id.
        let mut declared: Vec<(u32, String, Vec<String>)> = Vec::new();
        {
            let mut stmt = conn
                .prepare("SELECT id, name, importer, parser_id FROM sources WHERE ready ORDER BY id")
                .map_err(engine)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, u32>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                })
                .map_err(engine)?;
            let importers = self.registry().importers();
            let set = self.parser_set();
            for row in rows {
                let (id, name, importer, parser) = row.map_err(engine)?;
                let mut fields = match importer.as_deref() {
                    Some(i) => match importers.find(i) {
                        Some(imp) => imp.identity_fields(),
                        None => importers
                            .binary_importers()
                            .find(|b| b.id() == i)
                            .map(|b| b.identity_fields())
                            .unwrap_or_default(),
                    },
                    None => Vec::new(),
                };
                if let Some(p) = parser {
                    for f in set.identity_of(&p) {
                        if !fields.contains(f) {
                            fields.push(f.clone());
                        }
                    }
                }
                declared.push((id, name, fields));
            }
        }
        let mut identity: Vec<String> = Vec::new();
        for f in declared.iter().flat_map(|(_, _, fields)| fields) {
            if !identity.contains(f) {
                identity.push(f.clone());
            }
        }
        let scopes = KeyScopes::new(cfg, declared.iter().map(|(_, name, fields)| (name.as_str(), fields.as_slice())));
        let candidates = debrief_core::instance::candidates(cfg, &identity);
        let names: Vec<String> = declared.iter().map(|(_, name, _)| name.clone()).collect();
        let place: HashMap<u32, usize> = declared.iter().enumerate().map(|(i, (id, _, _))| (*id, i)).collect();
        let mut events = vec![0; names.len()];
        let mut uses = FieldUses::new(&scopes, &names);
        for of in self.uses(conn, &candidates)? {
            let Some(&i) = place.get(&of.source) else { continue };
            match &of.field {
                None => events[i] += of.events,
                Some(field) => uses.add(field, i, of.events, of.values.each_ref().map(String::as_str)),
            }
        }
        let group_by = debrief_core::instance::instance_key(cfg, &identity, &uses, &events);
        Ok(Rule {
            group_by,
            scopes: Arc::new(scopes),
        })
    }

    /// How often the sources have these fields, whatever their case, from every segment.
    fn uses(&self, conn: &Connection, candidates: &[String]) -> StoreResult<Vec<Use>> {
        let segments = counting::listed(conn)?;
        let fits = |counted: &Instances| candidates.iter().all(|c| counted.names(c));
        let lacking: Vec<&str> = segments
            .iter()
            .filter(|s| !std::env::args().any(|a| a.ends_with("planted_lacking")) && !fits(&s.counted))
            .map(|s| s.file.as_str())
            .collect();
        let files: Vec<String> = lacking.iter().map(|f| format!("'{f}'")).collect();
        let writers = match files.is_empty() {
            true => "writers".to_string(),
            false => format!("(SELECT * FROM writers WHERE file NOT IN ({}))", files.join(", ")),
        };
        let mut uses = Vec::new();
        let sql = format!(
            "SELECT source, NULL, sum(n)::UBIGINT, '', '' FROM {writers} GROUP BY source
             UNION ALL SELECT source, one.key, sum(n)::UBIGINT, min(one.value), max(one.value)
             FROM (SELECT source, n, unnest(map_entries(who)) AS one FROM {writers}) GROUP BY source, one.key"
        );
        read_uses(conn, &sql, &mut uses)?;
        uses.retain(|u| {
            u.field
                .as_ref()
                .is_none_or(|f| candidates.iter().any(|c| c.eq_ignore_ascii_case(f)))
        });
        if lacking.is_empty() {
            return Ok(uses);
        }
        let all: HashSet<&str> = segments.iter().map(|s| s.file.as_str()).collect();
        let (epoch, known) = lock(&self.tallies).uses(candidates, |file| all.contains(file));
        let fields = self.fields(conn)?;
        for file in lacking {
            let of_file = match known
                .get(file)
                .filter(|_| !std::env::args().any(|a| a.ends_with("planted_uses_read_again")))
            {
                Some(of_file) => of_file.clone(),
                None => {
                    let of_file = Arc::new(self.uses_in(conn, file, candidates, &fields)?);
                    lock(&self.tallies).keep_uses(epoch, candidates, file, &of_file);
                    of_file
                }
            };
            uses.extend(of_file.iter().cloned());
        }
        Ok(uses)
    }

    /// The same of one segment, from its events.
    // conformance: per-item — a segment is read once as long as it lives, and few lack a field
    fn uses_in(&self, conn: &Connection, file: &str, candidates: &[String], fields: &crate::sql::Fields) -> StoreResult<Vec<Use>> {
        let mut stmt = conn.prepare("SELECT key FROM segment_fields WHERE file = ?").map_err(engine)?;
        let names = stmt.query_map([file], |r| r.get::<_, String>(0)).map_err(engine)?;
        let names: Vec<String> = names.collect::<Result<_, _>>().map_err(engine)?;
        let from = counting::one_file(&self.segment_path(file), fields);
        let mut sql = format!("SELECT e.source, NULL, count(*), '', '' FROM {from} GROUP BY e.source");
        for name in names.iter().filter(|n| candidates.iter().any(|c| c.eq_ignore_ascii_case(n))) {
            let (Some(text), Some(name)) = (text_expr(name, fields), crate::sql::lit(name)) else {
                continue;
            };
            sql.push_str(&format!(
                " UNION ALL SELECT e.source, {name}, count(*), min({text}), max({text}) FROM {from} WHERE {text} <> '' GROUP BY e.source"
            ));
        }
        self.segments_tallied.fetch_add(1, Ordering::Relaxed);
        let mut uses = Vec::new();
        read_uses(conn, &sql, &mut uses)?;
        Ok(uses)
    }
}

fn read_uses(conn: &Connection, sql: &str, uses: &mut Vec<Use>) -> StoreResult<()> {
    let mut stmt = conn.prepare(sql).map_err(engine)?;
    let of = |r: &duckdb::Row| {
        Ok(Use {
            source: r.get(0)?,
            field: r.get(1)?,
            events: r.get::<_, u64>(2)? as usize,
            values: [r.get(3)?, r.get(4)?],
        })
    };
    let rows = stmt.query_map([], of).map_err(engine)?;
    for row in rows {
        uses.push(row.map_err(engine)?);
    }
    Ok(())
}
