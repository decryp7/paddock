//! The one place that turns what a removal did ([`Did`]) into the words and numbers of a report: every command that removes says it alike,
//! and a folder that is set aside or only partly deleted is never counted as free space.

use super::config::gib;
use crate::safe_remove::{Did, Fate};
use serde_json::{Value, json};

/// What a dry run says about a folder that would go.
pub fn would(fate: Fate) -> Did {
    match fate {
        Fate::Deleted => Did::Deleted,
        Fate::SetAside => Did::SetAside(String::new()),
    }
}

/// The word in a report's data.
pub fn word(did: &Did) -> &'static str {
    match did {
        Did::Deleted => "deleted",
        Did::Partly(_) => "partly deleted",
        Did::SetAside(_) => "set aside",
    }
}

/// The verb of a report's line.
pub fn verb(did: &Did, apply: bool) -> String {
    match (did, apply) {
        (Did::Deleted, false) => "would delete".into(),
        (Did::SetAside(_), false) => "would set aside".into(),
        (did, _) => word(did).into(),
    }
}

/// What a line says after the folder: the name that brings it back, or what a stopped delete left.
pub fn after(did: &Did) -> String {
    match did {
        Did::SetAside(id) if !id.is_empty() => format!(" as {id}"),
        Did::Partly(rest) => format!(": {rest}"),
        _ => String::new(),
    }
}

/// `row` with what was done: `fate`, the name of what was set `aside`, and where the `rest` of a stopped delete is.
pub fn row(did: &Did, mut row: Value) -> Value {
    row["fate"] = json!(word(did));
    match did {
        Did::SetAside(id) if !id.is_empty() => row["aside"] = json!(id),
        Did::Partly(rest) => row["rest"] = json!({"at": rest.at.display().to_string(), "reason": rest.why}),
        _ => {}
    }
    row
}

/// The numbers of a report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    /// How many folders went, whole or in part.
    pub count: usize,
    /// The bytes that are free at once.
    pub free: u64,
    /// The bytes that wait a week.
    pub waits: u64,
    /// How many deletes stopped, and what those folders held.
    pub stopped: (usize, u64),
}

impl Tally {
    /// Counts one folder that held `bytes`.
    pub fn add(&mut self, did: &Did, bytes: u64) {
        self.count += 1;
        match did {
            Did::Deleted => self.free += bytes,
            Did::SetAside(_) => self.waits += bytes,
            // How much of it is free is not known, so none is claimed.
            Did::Partly(_) => self.stopped = (self.stopped.0 + 1, self.stopped.1 + bytes),
        }
    }

    /// What all of them held, whatever became of it.
    pub fn held(&self) -> u64 {
        self.free + self.waits + self.stopped.1
    }

    /// Counts what another pass did.
    pub fn and(&mut self, other: Tally) {
        self.count += other.count;
        self.free += other.free;
        self.waits += other.waits;
        self.stopped = (self.stopped.0 + other.stopped.0, self.stopped.1 + other.stopped.1);
    }

    /// The sentence at the end of a report.
    pub fn line(&self, apply: bool) -> String {
        let stopped = match self.stopped {
            (0, _) => String::new(),
            (n, bytes) => format!(", {n} not all deleted (they held {})", gib(bytes)),
        };
        format!(
            "{} {} folder(s): {} free at once, {} set aside for a week{stopped}",
            if apply { "Removed" } else { "Would remove" },
            self.count,
            gib(self.free),
            gib(self.waits)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safe_remove::Rest;

    #[test]
    fn only_what_is_all_gone_counts_as_free() {
        const GIB: u64 = 1 << 30;
        let partly = Did::Partly(Rest {
            at: "/x/.going".into(),
            why: "denied".into(),
        });
        let rows = [
            (Did::Deleted, (GIB, 0, (0, 0)), "deleted", ""),
            (Did::SetAside("a-1".into()), (0, GIB, (0, 0)), "set aside", " as a-1"),
            (partly.clone(), (0, 0, (1, GIB)), "partly deleted", "/x/.going"),
        ];
        for (did, (free, waits, stopped), said, tail) in rows {
            let mut t = Tally::default();
            t.add(&did, GIB);
            assert_eq!((t.count, t.free, t.waits, t.stopped), (1, free, waits, stopped), "{did:?}");
            assert_eq!(verb(&did, true), said);
            assert!(after(&did).contains(tail), "{did:?}");
            assert_eq!(row(&did, json!({}))["fate"], said);
        }
        let mut t = Tally::default();
        t.add(&Did::Deleted, GIB);
        let mut all = t;
        t.add(&partly, GIB);
        all.and(t);
        let line = all.line(true);
        assert!(
            line.contains("Removed 3 folder(s): 2.0 GiB free at once") && line.contains("1 not all deleted"),
            "{line}"
        );
        assert!(all.line(false).starts_with("Would remove 3"));
        assert_eq!(verb(&would(Fate::SetAside), false), "would set aside");
    }
}
