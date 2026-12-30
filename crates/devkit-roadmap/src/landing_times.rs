//! How long finished work took from its start to its landing, and in which steps. It is read from two sources: the entry says when it
//! was begun and closed, and the commits of the roadmap say what happened between. A step that is missing makes the steps "not known";
//! it is never guessed from the others.

use crate::beside::{Change, Merge};
use crate::cards::RECENT_DAYS;
use crate::changes::landed_as;
use crate::entry::{Entry, State};
use crate::roadmap::Roadmap;
use crate::sight::Seen;
use crate::store::MOST_IN_A_SUBJECT;
use crate::time::{DAY, Now, seconds};

/// One entry whose work landed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Landed<'a> {
    pub entry: &'a Entry,
    /// When it landed, in seconds since the Unix epoch.
    pub at: i64,
    /// From its start until then.
    pub whole: Seen<i64>,
    /// What it was in that time.
    pub steps: Seen<Steps>,
    /// How many files both sides had changed in the same lines when main was merged in.
    pub conflicts: Seen<usize>,
}

/// The time in each step, in seconds, and how often the work was handed back for review.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Steps {
    pub building: i64,
    /// In review, and waiting for the place in it.
    pub review: i64,
    /// Work on what a review or a landing found.
    pub repairs: i64,
    /// From the clearance until it was on main.
    pub landing: i64,
    pub rounds: usize,
}

/// The entries whose work landed in the time that is listed, the newest first. Second, those of which nobody wrote down when they landed.
pub(crate) fn landed<'a>(
    map: &'a Roadmap,
    changes: &Seen<Vec<Change>>,
    merges: &Seen<Vec<Merge>>,
    now: &Now,
) -> (Vec<Landed<'a>>, Vec<u32>) {
    let told = told_since(changes);
    let (mut all, mut without) = (Vec::new(), Vec::new());
    for entry in map.all().filter(|e| e.state == State::Done) {
        let mut landings: Vec<_> = landed_as(entry.evidence.as_deref().unwrap_or("")).collect();
        let Some(&(branch, commit)) = landings.last() else {
            continue;
        };
        landings.sort_unstable();
        landings.dedup();
        let when = |at: &Option<_>| at.as_ref().and_then(|at| seconds(at, now.offset));
        let Some(at) = when(&entry.moved) else {
            without.push(entry.id);
            continue;
        };
        if now.secs - at >= RECENT_DAYS * DAY {
            continue;
        }
        let began = when(&entry.started).ok_or("nobody wrote down when it began");
        let whole = match began {
            Ok(began) if began <= at => Ok(began),
            Ok(_) => Err("it began after it landed, by its own entry".to_string()),
            Err(why) => Err(why.to_string()),
        };
        let steps = whole.clone().and_then(|began| {
            if told.clone()? > began {
                return Err("it began before its steps were written down".into());
            }
            // What was reviewed again after the first of them, no commit says.
            if landings.len() > 1 {
                return Err(format!("it landed in {} parts", landings.len()));
            }
            let changes = changes.as_ref().map_err(Clone::clone)?;
            steps((entry, branch), began, at, changes)
        });
        all.push(Landed {
            entry,
            at,
            whole: whole.map(|began| at - began),
            steps,
            conflicts: conflicts(merges, branch, commit),
        });
    }
    all.sort_by_key(|l| std::cmp::Reverse((l.at, l.entry.id)));
    (all, without)
}

fn conflicts(merges: &Seen<Vec<Merge>>, branch: &str, commit: &str) -> Seen<usize> {
    let same = |m: &Merge| {
        let (a, b) = (m.commit.as_str(), commit);
        m.branch == branch && !a.is_empty() && (a.starts_with(b) || b.starts_with(a))
    };
    let merges = merges.as_ref().map_err(Clone::clone)?;
    let merge = merges.iter().find(|m| same(m));
    let merge = merge.ok_or("its merge is not among those that were read")?;
    merge.conflicts.as_ref().map(Vec::len).map_err(Clone::clone)
}

/// What the commits begin with that a command of the roadmap makes.
pub(crate) const BY_COMMAND: &str = "chore(roadmap): ";

/// What it says of a change that a person made in the files. Behind it stands `7 (note, state), 12 added`, cut at
/// [`MOST_IN_A_SUBJECT`].
pub(crate) const HAND_EDIT: &str = "hand edit: ";
const STATE_KEPT: &str = ", state kept";

/// What the commit of `edit` says: the state that it put the entry into, or that it kept the one it had.
pub fn edit_says(id: u32, state: Option<State>) -> String {
    match state {
        Some(state) => format!("edit {id} to {}", state.word()),
        None => format!("edit {id}{STATE_KEPT}"),
    }
}

/// What it says when a landing closed an entry.
const CLOSED_BY_LANDING: [&str; 2] = ["the end of a landing", "close what landed"];

/// The first moment that the commits tell about: what landed or happened before it may be missing.
pub(crate) fn told_since(changes: &Seen<Vec<Change>>) -> Seen<i64> {
    let changes = changes.as_ref().map_err(Clone::clone)?;
    let mut own = changes.iter().filter(|c| c.subject.starts_with(BY_COMMAND));
    let first = own
        .next()
        .ok_or("no commit of a roadmap command was read")?;
    Ok(first.at)
}

/// What a commit of the roadmap says about one entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Start,
    HandBack,
    Cleared,
    Back,
    PutBack,
    /// Into a state that nobody works in.
    Aside,
    /// A change that doesn't say whether it did that: the commits of an older command.
    PerhapsAside,
    /// A person changed its state in the file. From when to when it was in which, nobody wrote down.
    ByHand,
}

/// The step of `entry` in the first line of a commit, when it is one. Its landing took `branch` out of it.
fn step_of(subject: &str, (entry, branch): (&Entry, &str)) -> Option<Step> {
    let said = subject.strip_prefix(BY_COMMAND)?;
    if let Some(edit) = said.strip_prefix(HAND_EDIT) {
        return by_hand(edit, entry.id);
    }
    if let Some(edit) = said.strip_prefix(&format!("edit {}", entry.id)) {
        return match edit {
            STATE_KEPT => None,
            "" => Some(Step::PerhapsAside),
            _ => edit.starts_with(" to ").then_some(Step::Aside),
        };
    }
    let (step, of) = [
        ("start ", Step::Start),
        ("hand back ", Step::HandBack),
        ("cleared ", Step::Cleared),
        ("back ", Step::Back),
        ("put back ", Step::PutBack),
    ]
    .into_iter()
    .find_map(|(word, step)| Some((step, said.strip_prefix(word)?.trim())))?;
    let own = of == entry.id.to_string() || of == branch || entry.branch.iter().any(|b| b == of);
    own.then_some(step)
}

/// What a change by hand did to the entry `id`, as [`HAND_EDIT`] says.
fn by_hand(edit: &str, id: u32) -> Option<Step> {
    let begin = format!("{id} (");
    let own = edit
        .split("), ")
        .flat_map(|one| one.split(" added, "))
        .find_map(|one| one.strip_prefix(&begin));
    let state = |fields: &str| {
        fields
            .trim_end_matches(')')
            .split(", ")
            .any(|f| f == "state")
    };
    if own.is_some_and(state) {
        return Some(Step::ByHand);
    }
    let whole = HAND_EDIT.len() + edit.chars().count() < MOST_IN_A_SUBJECT;
    (!whole || edit.ends_with("not known")).then_some(Step::PerhapsAside)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Building,
    Review,
    Repairs,
    Landing,
}

fn steps(of: (&Entry, &str), began: i64, ended: i64, changes: &[Change]) -> Seen<Steps> {
    let mut all = Steps::default();
    let (mut phase, mut since) = (Phase::Building, began);
    let mut close = |phase: Phase, since: i64, at: i64| {
        let of = match phase {
            Phase::Building => &mut all.building,
            Phase::Review => &mut all.review,
            Phase::Repairs => &mut all.repairs,
            Phase::Landing => &mut all.landing,
        };
        *of += at - since;
    };
    let mut rounds = 0;
    // A command that refuses work set aside shows that it was not. A start doesn't, nor does putting back what a start did.
    let mut unsure = false;
    let unsaid = || Err("its commits don't say whether it was set aside in between".into());
    let between = changes.iter().filter(|c| (began..=ended).contains(&c.at));
    for (at, step) in between.filter_map(|c| Some((c.at, step_of(&c.subject, of)?))) {
        if step == Step::Start && unsure {
            return unsaid();
        }
        unsure = step == Step::PerhapsAside || unsure && step == Step::PutBack;
        let to = match (phase, step) {
            (_, Step::PerhapsAside) => phase,
            (_, Step::ByHand) => return Err("its state was changed by hand".into()),
            (_, Step::Aside) => return Err("it was set aside in between".into()),
            (Phase::Building | Phase::Repairs, Step::Start)
            | (Phase::Building, Step::PutBack)
            | (Phase::Landing, Step::Cleared) => phase,
            (Phase::Building | Phase::Repairs, Step::HandBack) => {
                rounds += 1;
                Phase::Review
            }
            (Phase::Review, Step::Cleared) => Phase::Landing,
            (Phase::Review | Phase::Landing, Step::Start | Step::Back) => Phase::Repairs,
            // Two such steps can't follow each other: one between them was not written down.
            _ => return Err("a step between was not written down".into()),
        };
        if to != phase {
            close(phase, since, at);
            (phase, since) = (to, at);
        }
    }
    if phase != Phase::Landing {
        return Err("no clearance before its landing was written down".into());
    }
    // The commit that closed it. A landing closes only what somebody works on, so nothing was set aside then.
    let closed = changes.iter().find(|c| c.at >= ended);
    let by_landing = |c: &Change| {
        let said = c.subject.strip_prefix(BY_COMMAND);
        said.is_some_and(|said| CLOSED_BY_LANDING.contains(&said))
    };
    if unsure && !closed.is_some_and(by_landing) {
        return unsaid();
    }
    close(phase, since, ended);
    all.rounds = rounds;
    Ok(all)
}

/// The middle one of the values, or the mean of the two in the middle; `None` without any.
pub(crate) fn median(mut values: Vec<i64>) -> Option<i64> {
    values.sort_unstable();
    let high = *values.get(values.len() / 2)?;
    if values.len() % 2 == 1 {
        return Some(high);
    }
    let low = *values.get(values.len() / 2 - 1)?;
    Some(low + (high - low) / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2 March 2026, 00:00 UTC, a Monday.
    const DAY_ONE: i64 = 1_772_409_600;
    const HOUR: i64 = 3_600;

    fn now(hour: i64) -> Now {
        let at = u64::try_from(DAY_ONE + hour * HOUR).unwrap();
        let clock = paddock_env::clock::ManualClock::at_unix(at);
        Now::in_zone(&clock, jiff::tz::TimeZone::UTC).unwrap()
    }

    /// The entry 7, begun at the hour `began` and landed from `work/7` at `ended`. Its landing took the branch out of it.
    fn done(began: Option<i64>, ended: Option<i64>) -> Entry {
        let at = |h: i64| now(h).at;
        let mut e = Entry::new(7, "seven", State::Done, now(0).today);
        e.evidence = Some("work/7 landed as 98ecb7f4f8, run 412".into());
        e.started = began.map(at);
        e.moved = ended.map(at);
        e
    }

    fn change(hour: i64, subject: &str) -> Change {
        Change {
            at: DAY_ONE + hour * HOUR,
            subject: format!("chore(roadmap): {subject}"),
        }
    }

    fn of(entry: Entry, changes: &[(i64, &str)]) -> Seen<Steps> {
        let map = Roadmap::new(vec![], vec![entry]);
        let person = Change {
            subject: "docs: a person wrote this".into(),
            ..change(-9, "")
        };
        let mut all = vec![person, change(0, "add something")];
        all.extend(changes.iter().map(|(h, s)| change(*h, s)));
        let (landed, without) = landed(&map, &Ok(all), &Ok(vec![]), &now(100));
        assert_eq!((landed.len(), without.len()), (1, 0));
        landed[0].steps.clone()
    }

    fn hours([building, review, repairs, landing]: [i64; 4], rounds: usize) -> Seen<Steps> {
        Ok(Steps {
            building: building * HOUR,
            review: review * HOUR,
            repairs: repairs * HOUR,
            landing: landing * HOUR,
            rounds,
        })
    }

    #[test]
    fn the_steps_of_an_item_add_up_from_its_commits() {
        // One branch is still there, and the landing was written down twice.
        let twice = "work/7 landed as 98ecb7f4f8, run 412; work/7 landed as 98ecb7f4f8, run 412";
        let item = || Entry {
            branch: vec!["work/7c".into()],
            evidence: Some(twice.into()),
            ..done(Some(2), Some(30))
        };
        for (name, changes, want) in [
            (
                "one round",
                vec![
                    (2, "start work/7"),
                    (10, "hand back 7"),
                    (13, "cleared 7"),
                    (31, "done 7"),
                ],
                hours([8, 3, 0, 17], 1),
            ),
            (
                "handed back twice",
                vec![
                    (2, "start 7"),
                    (10, "hand back 7"),
                    (12, "back 7"),
                    (15, "hand back 7"),
                    (16, "cleared 7"),
                ],
                hours([8, 3, 3, 14], 2),
            ),
            (
                "taken back from its landing by a start",
                vec![
                    (10, "hand back 7"),
                    (12, "cleared 7"),
                    (14, "start work/7"),
                    (15, "start work/7"),
                    (20, "hand back 7"),
                    (21, "cleared 7"),
                    (22, "cleared 7"),
                ],
                hours([8, 3, 6, 11], 2),
            ),
            (
                "others between",
                vec![
                    (3, "start work/70"),
                    (4, "hand back 77"),
                    (10, "hand back 7"),
                    (11, "edit 7"),
                    (13, "cleared 7"),
                ],
                hours([8, 3, 0, 17], 1),
            ),
            (
                "steps of an earlier time in building",
                vec![(1, "hand back 7"), (10, "hand back 7"), (13, "cleared 7")],
                hours([8, 3, 0, 17], 1),
            ),
            (
                // These commands refuse work that is set aside, so none of the edits did that.
                "changes that a step follows",
                vec![
                    (3, "edit 7"),
                    (10, "hand back 7"),
                    (11, "edit 7"),
                    (12, "back 7"),
                    (13, "edit 70 to parked"),
                    (15, "hand back 7"),
                    (15, "edit 7"),
                    (16, "cleared 7"),
                    (17, "edit 7"),
                    (30, "the end of a landing"),
                ],
                hours([8, 3, 3, 14], 2),
            ),
            (
                "closed by a check, with another branch",
                vec![
                    (3, "edit 7"),
                    (4, "edit 7, state kept"),
                    (10, "hand back 7"),
                    (12, "start work/7c"),
                    (15, "hand back 7"),
                    (16, "cleared 7"),
                    (17, "edit 7"),
                    (30, "close what landed"),
                ],
                hours([8, 3, 3, 14], 2),
            ),
            (
                "a change that kept the state, before a start",
                vec![
                    (10, "hand back 7"),
                    (11, "edit 7, state kept"),
                    (13, "start work/7"),
                    (16, "hand back 7"),
                    (17, "cleared 7"),
                ],
                hours([8, 4, 3, 13], 2),
            ),
        ] {
            assert_eq!(of(item(), &changes), want, "{name}");
        }
    }

    /// Where a step is missing, no step is said: each of them could hold the lost time.
    #[test]
    fn a_missing_step_is_not_guessed() {
        let item = || done(Some(2), Some(30));
        let lost = "a step between was not written down";
        for (name, entry, changes, why) in [
            (
                "two hand-backs in a row",
                item(),
                vec![(10, "hand back 7"), (12, "hand back 7"), (13, "cleared 7")],
                lost,
            ),
            (
                "cleared without a review",
                item(),
                vec![(10, "cleared 7")],
                lost,
            ),
            (
                "taken back twice",
                item(),
                vec![(10, "hand back 7"), (11, "back 7"), (12, "back 7")],
                lost,
            ),
            (
                "no clearance",
                item(),
                vec![(10, "hand back 7")],
                "no clearance before its landing was written down",
            ),
            (
                "nothing",
                item(),
                vec![],
                "no clearance before its landing was written down",
            ),
            (
                "no start",
                done(None, Some(30)),
                vec![(10, "hand back 7")],
                "nobody wrote down when it began",
            ),
            (
                "begun after its end",
                done(Some(31), Some(30)),
                vec![],
                "it began after it landed, by its own entry",
            ),
            (
                "set aside",
                item(),
                vec![
                    (4, "edit 7 to parked"),
                    (9, "start 7"),
                    (10, "hand back 7"),
                    (13, "cleared 7"),
                ],
                "it was set aside in between",
            ),
            (
                "perhaps set aside",
                item(),
                vec![
                    (3, "edit 7"),
                    (4, "put back 7"),
                    (5, "start work/7"),
                    (16, "hand back 7"),
                    (17, "cleared 7"),
                ],
                "its commits don't say whether it was set aside in between",
            ),
            (
                "perhaps set aside before its end",
                item(),
                vec![
                    (10, "hand back 7"),
                    (13, "cleared 7"),
                    (14, "edit 7"),
                    (30, "done 7"),
                    (31, "the end of a landing"),
                ],
                "its commits don't say whether it was set aside in between",
            ),
            (
                "by hand",
                item(),
                vec![
                    (10, "hand back 7"),
                    (11, "hand edit: 5 (note), 7 (moved, state), 9 added"),
                    (12, "start 7"),
                    (13, "hand back 7"),
                    (14, "cleared 7"),
                ],
                "its state was changed by hand",
            ),
            (
                "in two parts",
                Entry {
                    evidence: Some(
                        "work/7 landed as 98ecb7f4f8; work/7b landed as 98ecb7f4f9, run 412".into(),
                    ),
                    ..item()
                },
                vec![(10, "hand back 7"), (13, "cleared 7")],
                "it landed in 2 parts",
            ),
            (
                "older than the history",
                done(Some(-1), Some(30)),
                vec![(10, "hand back 7"), (12, "cleared 7")],
                "it began before its steps were written down",
            ),
        ] {
            assert_eq!(of(entry, &changes), Err(why.into()), "{name}");
        }
        let map = Roadmap::new(vec![], vec![item()]);
        let none = landed(&map, &Ok(vec![]), &Err("no log".into()), &now(40)).0;
        assert_eq!(
            none[0].steps,
            Err("no commit of a roadmap command was read".into())
        );
        assert_eq!(
            (&none[0].whole, &none[0].conflicts),
            (&Ok(28 * HOUR), &Err("no log".into()))
        );
        let blind = landed(&map, &Err("cut".into()), &Ok(vec![]), &now(40)).0;
        assert_eq!(blind[0].steps, Err("cut".into()));
    }

    /// What landed is a finished entry with a branch and a commit; when that was, its entry says.
    #[test]
    fn only_a_landing_with_its_commit_counts() {
        let with = |evidence: &str| Entry {
            evidence: Some(evidence.into()),
            ..done(Some(2), Some(30))
        };
        let listed = |e: Entry, hour: i64| {
            let map = Roadmap::new(vec![], vec![e]);
            let (all, without) = landed(&map, &Ok(vec![]), &Ok(vec![]), &now(hour));
            (all.len(), without)
        };
        for (evidence, want) in [
            ("work/7 landed as 98ecb7f4f8", 1),
            ("seen by ann; work/7 landed as 98ecb7f4f8, run 412", 1),
            ("work/7 landed as 98ecb7f4f8; ann looked at it", 1),
            ("it landed as ADR 0126", 0),
            ("the work landed as 98ecb7f4f8", 0),
            ("work/7 landed as planned", 0),
            ("run 412", 0),
        ] {
            assert_eq!(listed(with(evidence), 40).0, want, "{evidence}");
        }
        assert_eq!(listed(done(Some(2), None), 40), (0, vec![7]));
        let mut dropped = done(Some(2), Some(30));
        dropped.state = State::Dropped;
        assert_eq!(listed(dropped, 40).0, 0);
        assert_eq!(listed(done(Some(2), Some(30)), 29 + 60 * 24).0, 1);
        assert_eq!(
            listed(done(Some(2), Some(30)), 31 + 60 * 24).0,
            0,
            "too long ago to be listed"
        );
    }

    #[test]
    fn the_conflicts_are_those_of_the_same_landing() {
        let map = Roadmap::new(vec![], vec![done(Some(2), Some(30))]);
        let of = |branch: &str, commit: &str, conflicts: Seen<Vec<String>>| {
            let merge = Merge {
                branch: branch.into(),
                commit: commit.into(),
                conflicts,
            };
            landed(&map, &Ok(vec![]), &Ok(vec![merge]), &now(40)).0[0]
                .conflicts
                .clone()
        };
        let other = Err("its merge is not among those that were read".to_string());
        assert_eq!(
            of("work/7", "98ecb7f4f8aa", Ok(vec!["a".into(), "b".into()])),
            Ok(2)
        );
        assert_eq!(of("work/7", "98ecb7f", Ok(vec![])), Ok(0));
        assert_eq!(
            of("work/7", "98ecb7f4f8", Err("no file".into())),
            Err("no file".into())
        );
        assert_eq!(of("work/8", "98ecb7f4f8", Ok(vec![])), other);
        assert_eq!(of("work/7", "98ecb7f5", Ok(vec![])), other);
        assert_eq!(of("work/7", "", Ok(vec![])), other);
    }

    /// `edit` and the hand edit say their words here, and here they are read again.
    #[test]
    fn a_commit_says_whether_work_was_set_aside() {
        let entry = done(Some(2), Some(30));
        let step = |said: &str| step_of(&format!("{BY_COMMAND}{said}"), (&entry, "work/7"));
        for state in [State::Inbox, State::Next, State::Parked, State::Dropped] {
            assert_eq!(step(&edit_says(7, Some(state))), Some(Step::Aside));
            assert_eq!(step(&edit_says(70, Some(state))), None);
        }
        assert_eq!(step(&edit_says(7, None)), None);
        let long = "1873 (note), 1547 (note), 1573 (note), 1276 (adr), 1228 (note), 1230";
        let cut: String = format!("{HAND_EDIT}{long} (state)")
            .chars()
            .take(MOST_IN_A_SUBJECT)
            .collect();
        for (said, want) in [
            ("edit 7", Some(Step::PerhapsAside)),
            ("edit 70", None),
            ("hand edit: 7 (state)", Some(Step::ByHand)),
            ("hand edit: 5 (due), 7 (state, moved)", Some(Step::ByHand)),
            ("hand edit: 5 added, 7 (state)", Some(Step::ByHand)),
            ("hand edit: 7 (note)", None),
            ("hand edit: 70 (state), 5 (state)", None),
            (
                "hand edit: no entry changed (order, settings, notes or landings)",
                None,
            ),
            (
                "hand edit: the last commit was broken, so what changed is not known",
                Some(Step::PerhapsAside),
            ),
            (&cut, Some(Step::PerhapsAside)),
        ] {
            assert_eq!(step(said), want, "{said}");
        }
    }

    #[test]
    fn a_time_under_a_minute_is_said() {
        for (secs, says) in [
            (0, "under a minute, or none"),
            (59, "under a minute"),
            (60, "1 min"),
            (3_600, "1 h"),
            (3_660, "1 h 1 min"),
            (90_000, "1 d 1 h"),
        ] {
            assert_eq!(crate::time::spent(secs), says);
        }
    }

    #[test]
    fn the_middle_of_several_values() {
        for (values, want) in [
            (vec![], None),
            (vec![5], Some(5)),
            (vec![9, 1, 4], Some(4)),
            (vec![9, 1, 4, 5], Some(4)),
        ] {
            assert_eq!(median(values), want);
        }
    }
}
