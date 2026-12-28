//! Work that could go on: cleared entries that lie still, and entries that could begin.

use crate::entry::{Entry, Kind, State};
use crate::roadmap::Roadmap;
use crate::sight::Sight;
use crate::view::{Warning, cards};
use crate::ways::{Stand, to_clear};

/// Cleared work that lies still or was changed after its review, and what could not be measured. Cheap enough to follow every write.
pub fn idle(map: &Roadmap, sight: &dyn Sight) -> (Vec<Warning>, Vec<String>) {
    let (mut found, mut unread) = (Vec::new(), Vec::new());
    let cards = cards(map);
    let landing: Vec<&&Entry> = cards.iter().filter(|e| e.state == State::Landing).collect();
    if !landing.is_empty() {
        let runs = sight.landing();
        if let Err(why) = &runs {
            unread.push(format!("the landing ({why})"));
        }
        for e in landing {
            let Some(cleared) = &e.cleared else { continue };
            let holds: Vec<_> = e
                .branch
                .iter()
                .map(|b| (b, sight.holds(b, &cleared.head)))
                .collect();
            let unknown = holds
                .iter()
                .find_map(|(b, h)| Some((*b, h.as_ref().err()?)));
            if let Some((branch, why)) = unknown {
                unread.push(format!("{branch} against its cleared commit ({why})"));
            }
            let good = holds.iter().find(|(_, h)| *h == Ok(true)).map(|(b, _)| *b);
            // A clearance that could not be compared may still hold, so work that lies still is named all the same.
            if let Some(branch) = good.or(unknown.map(|(b, _)| b)) {
                if runs == Ok(None) {
                    found.push(Warning {
                        rule: "cleared",
                        text: format!(
                            "{} is cleared and no landing runs: {}",
                            e.id,
                            sight.land_command(branch)
                        ),
                    });
                }
            } else if !e.branch.is_empty() {
                found.push(Warning {
                    rule: "cleared",
                    text: format!(
                        "{} is cleared for an older commit ({}): review again, then {}",
                        e.id,
                        cleared.head,
                        to_clear(e.id)
                    ),
                });
            }
        }
    }
    (found, unread)
}

impl Roadmap {
    /// The work that somebody could begin now: wanted, without an owner, without an open need, and no heading of other work.
    pub fn ready_to_start(&self) -> impl Iterator<Item = &Entry> {
        self.open().iter().filter(|e| {
            e.kind == Kind::Work
                && e.owner.is_none()
                && self.stand(e) == Stand::Next
                && self.waits_for(e).is_empty()
        })
    }
}
