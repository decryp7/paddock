//! The values of one field with their counts.

use super::for_each_batch;
use crate::sql::{group_key_expr, rows_sql, text_expr, FROM};
use crate::{engine, Inner};
use debrief_core::api::{Facet, FacetRequest, FacetValue};
use debrief_core::ports::StoreResult;
use debrief_core::row::{FieldKeys, RowRef};
use std::collections::HashMap;
use std::ops::ControlFlow;

impl Inner {
    pub(super) fn facet(&self, req: &FacetRequest) -> StoreResult<Facet> {
        let conn = self.conn()?;
        let ctx = self.ctx(&conn)?;
        let (f, cq) = self.compile(&ctx, &req.query)?;
        let needle = req.needle();
        let expr = if req.field == "@group" {
            group_key_expr(&cq.group_by, cq.key_scopes(), &ctx.fields)
        } else {
            text_expr(&req.field, &ctx.fields)
        };
        if let (true, Some(expr)) = (f.exact, expr) {
            let inner = format!("SELECT {expr} AS v FROM {FROM} WHERE {}", f.all_sql());
            // One scan: the groups, with the totals over all groups alongside the top ones.
            let mut stmt = conn.prepare(&facet_sql(&inner, req.most(), needle.is_some())).map_err(engine)?;
            let (mut total, mut distinct) = (0u64, 0u64);
            let rows = stmt
                .query_map(duckdb::params_from_iter(needle.as_deref()), |r| {
                    Ok((
                        FacetValue {
                            value: r.get(0)?,
                            count: r.get::<_, u64>(1)? as usize,
                        },
                        r.get::<_, u64>(2)?,
                        r.get::<_, u64>(3)?,
                    ))
                })
                .map_err(engine)?;
            let mut values = Vec::new();
            for row in rows {
                let (v, t, d) = row.map_err(engine)?;
                (total, distinct) = (t, d);
                values.push(v);
            }
            if values.is_empty() && needle.is_some() {
                // No value holds the text, so no row told how many events have the field.
                let sql = format!("SELECT CAST(count(v) AS UBIGINT) FROM ({inner})");
                total = conn.query_row(&sql, [], |r| r.get(0)).map_err(engine)?;
            }
            return Ok(Facet::new(&req.field, values, distinct, total as usize));
        }
        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut total = 0;
        // Counts only: no order needed.
        let sql = format!("SELECT {} FROM {FROM} WHERE {}", rows_sql(&self.schema), f.all_sql());
        let key = FieldKeys::new().key(&req.field);
        for_each_batch(&conn, &sql, &self.schema, &mut |batch| {
            ctx.each_match(&batch, &cq, f.exact, &mut |row| {
                let value = if req.field == "@group" {
                    Some(cq.group_key_of(row))
                } else {
                    row.text(&key).map(|c| c.into_owned())
                };
                if let Some(v) = value {
                    total += 1;
                    *counts.entry(v).or_default() += 1;
                }
            });
            ControlFlow::Continue(())
        })?;
        Ok(Facet::of_counts(req, counts, total))
    }
}

/// The values in the rows `v` of `inner`, counted in one scan. With `searching`, the text is the one bound parameter, and
/// `contains` knows no wildcards. The events are added up before that filter and the values are counted after it.
fn facet_sql(inner: &str, limit: usize, searching: bool) -> String {
    let search = if searching { " WHERE contains(lower(v), ?)" } else { "" };
    format!(
        "SELECT v, n, total, count(*) OVER () AS distinct_values FROM (SELECT v, n, CAST(sum(n) OVER () AS UBIGINT) AS total FROM (SELECT v, count(*) AS n FROM ({inner}) WHERE v IS NOT NULL GROUP BY v)){search} ORDER BY n DESC, v LIMIT {limit}"
    )
}
