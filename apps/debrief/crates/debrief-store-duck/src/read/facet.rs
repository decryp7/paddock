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
        let limit = req.limit.clamp(1, 1000);
        let expr = if req.field == "@group" {
            group_key_expr(&cq.group_by, cq.key_scopes(), &ctx.fields)
        } else {
            text_expr(&req.field, &ctx.fields)
        };
        if let (true, Some(expr)) = (f.exact, expr) {
            let inner = format!("SELECT {expr} AS v FROM {FROM} WHERE {}", f.all_sql());
            // One scan: the groups, with the totals over all groups alongside the top ones.
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT v, n, CAST(sum(n) OVER () AS UBIGINT) AS total, count(*) OVER () AS distinct_values FROM (SELECT v, count(*) AS n FROM ({inner}) WHERE v IS NOT NULL GROUP BY v) ORDER BY n DESC, v LIMIT {limit}"
                ))
                .map_err(engine)?;
            let (mut total, mut distinct) = (0u64, 0u64);
            let rows = stmt
                .query_map([], |r| {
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
            return Ok(Facet {
                field: req.field.clone(),
                values,
                distinct: distinct as usize,
                total: total as usize,
            });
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
        let distinct = counts.len();
        let mut values: Vec<FacetValue> = counts.into_iter().map(|(value, count)| FacetValue { value, count }).collect();
        values.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value)));
        values.truncate(limit);
        Ok(Facet {
            field: req.field.clone(),
            values,
            distinct,
            total,
        })
    }
}
