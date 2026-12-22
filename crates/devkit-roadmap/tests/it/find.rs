//! The search before a question, and the question itself.

use crate::common::{decision, entry, map, now, titled};
use devkit_roadmap::{
    Filter, Kind, Record, Seen, Settings, Sight, State, Text, about_record, find, overview,
};

/// A question that was asked although it had been decided two days before, in the words of both sides.
const QUESTION: &str = "The build jobs on the server can reach the container socket. Should we take the socket away before the next tool, or later?";

fn decided() -> devkit_roadmap::Entry {
    let mut d = decision(54);
    d.title = "Container socket out of the build jobs: check who needs it, write the steps".into();
    d.note = Some(
        "Agreed: first the new image, then the setting once, before the first release.".into(),
    );
    d
}

fn notes() -> Vec<Text> {
    let text = "# Setup of the server\n\nThe machine has two lanes.\n\n- 2026-02-27: the container socket is reachable from every build job on the\n  \
                server; it stays until the next tool is there\n- the lamp is green\n";
    vec![Text {
        file: "setup.md".into(),
        text: text.into(),
    }]
}

#[test]
fn a_question_that_was_decided_is_found_and_without_the_answer_it_is_not() {
    let m = map(vec![entry(1, State::Next), decided()]);
    let found = find(&m, &notes(), QUESTION).unwrap();
    let places: Vec<&str> = found.hits.iter().map(|h| h.place.as_str()).collect();
    assert!(
        places.contains(&"54 (next)") && places.contains(&"setup.md:5"),
        "{found:?}"
    );
    assert_eq!(
        places.len(),
        2,
        "nothing that is about something else: {found:?}"
    );
    let note = found.hits.iter().find(|h| h.place == "setup.md:5").unwrap();
    assert_eq!(note.day.as_deref(), Some("2026-02-27"));
    // The control: with the answer taken out nothing is said to be decided or undecided.
    let without = find(&map(vec![entry(1, State::Next)]), &[], QUESTION).unwrap();
    assert!(without.hits.is_empty());
    assert!(
        without
            .text()
            .starts_with("nothing found with these words: build, jobs"),
        "{}",
        without.text()
    );
}

#[test]
fn a_hit_has_half_of_the_words_and_the_best_is_first() {
    let mut m = map(vec![]);
    for title in [
        "alpha beta gamma delta",
        "alpha beta",
        "alpha",
        "deltas and alphabets, and the betas",
    ] {
        m.add(titled(title), State::Next, &now()).unwrap();
    }
    m.done(4, "seen", &now()).unwrap();
    let found = find(&m, &[], "Alpha, beta; GAMMA or the delta?").unwrap();
    assert_eq!(
        found.words,
        ["alpha", "beta", "gamma", "delta"],
        "short words do not count"
    );
    let got: Vec<(&str, usize)> = found
        .hits
        .iter()
        .map(|h| (h.place.as_str(), h.has))
        .collect();
    assert_eq!(got, [("1 (next)", 4), ("4 (done)", 3), ("2 (next)", 2)]);
    assert!(find(&m, &[], "is it so?").is_err());
}

#[test]
fn ten_hits_are_shown_and_the_rest_is_a_number() {
    let long = "lantern ".repeat(60);
    let m = map((1..=13)
        .map(|id| {
            let mut e = entry(id, State::Next);
            e.title = long.clone();
            e
        })
        .collect());
    let found = find(&m, &[], "lantern").unwrap();
    assert_eq!((found.hits.len(), found.more), (10, 3));
    assert!(found.hits.iter().all(|h| h.wording.chars().count() == 160));
    assert!(found.text().ends_with("and 3 more"), "{}", found.text());
}

#[test]
fn a_question_waits_for_its_person_until_a_decision_answers_it() {
    let mut m = map(vec![entry(1, State::Next), decision(2)]);
    let id = m
        .ask(
            "Five or thirty minutes?",
            Some("ann"),
            Some("12 is about something else"),
            &[1],
            &now(),
        )
        .unwrap();
    let q = m.get(id).unwrap();
    assert_eq!(
        (q.kind, q.owner.as_deref(), q.note.as_deref()),
        (
            Kind::Question,
            Some("ann"),
            Some("12 is about something else")
        )
    );
    assert_eq!(
        m.waits_for(m.get(1).unwrap()),
        [id],
        "the work waits for the answer"
    );
    let page = |m: &devkit_roadmap::Roadmap, me: &str| {
        let mut settings = Settings::default();
        settings.me = Some(me.into());
        overview(
            m,
            &settings,
            &devkit_roadmap::Blind,
            &now(),
            &Filter::default(),
            &[],
            None,
        )
        .text
    };
    assert!(page(&m, "ann").contains("FOR YOU (1)   question 3: Five or thirty minutes?  with the answer: `roadmap answered 3 --by <decision>`"), "{}", page(&m, "ann"));
    assert!(
        page(&m, "bob").contains("question 3 (ann): Five"),
        "a question to somebody else does not get lost"
    );
    // What is no answer, and what is no question.
    assert!(m.answered(id, 99, &now()).is_err());
    assert!(m.answered(id, 1, &now()).is_err());
    assert!(m.answered(1, 2, &now()).is_err());
    m.answered(id, 2, &now()).unwrap();
    let q = m.get(id).unwrap();
    assert_eq!(
        (q.state, q.evidence.as_deref()),
        (State::Done, Some("answered by 2"))
    );
    assert!(m.waits_for(m.get(1).unwrap()).is_empty());
    assert!(m.answered(id, 2, &now()).is_err(), "once is enough");
    assert!(
        find(&m, &[], "thirty minutes").unwrap().hits[0]
            .place
            .starts_with("3 (done)")
    );
    assert!(
        m.ask("And now?", None, None, &[id], &now()).is_err(),
        "finished work waits for nothing"
    );
}

struct Records(Seen<Record>);

impl Sight for Records {
    fn record(&self, folder: &str, key: &str) -> Seen<Record> {
        if folder == "docs/adr" && key == "0012" {
            self.0.clone()
        } else {
            Ok(Record::default())
        }
    }
}

#[test]
fn a_record_shows_its_entries_texts_and_branches() {
    let mut settings = Settings::default();
    settings.adr = [
        ("site".to_string(), "docs/adr".to_string()),
        ("app".into(), "app/adr".into()),
    ]
    .into();
    let mut m = map(vec![
        entry(1, State::Next),
        entry(2, State::Next),
        entry(3, State::Next),
    ]);
    for (id, adr) in [
        (1, "site/0012"),
        (2, "site/amend/0012-more"),
        (3, "app/0012"),
    ] {
        let fields = devkit_roadmap::Fields {
            adr: Some(vec![adr.into()]),
            ..Default::default()
        };
        m.edit(id, fields, &settings.limits).unwrap();
    }
    let eyes = Records(Ok(Record {
        files: vec!["docs/adr/0012-two.md".into()],
        branches: vec![("docs/more".into(), "98ecb7f second amendment".into())],
    }));
    let of = |id: &str| about_record(&m, &settings, &eyes, id);
    let site = of("site/0012").unwrap();
    assert_eq!(
        site,
        [
            "site/0012",
            "  entry   1 next      entry 1",
            "  entry   2 next      entry 2",
            "  text    docs/adr/0012-two.md",
            "  branch  docs/more: 98ecb7f second amendment"
        ]
    );
    assert_eq!(
        of("site/amend/0012-other").unwrap(),
        site,
        "an amendment leads to all about its record"
    );
    assert_eq!(
        of("0012").unwrap().len(),
        5 + 2,
        "without a name every folder answers"
    );
    assert_eq!(of("0077").unwrap(), ["There is nothing about 0077"]);
    for wrong in ["none/0012", "site/../0012*", "site/", ""] {
        assert!(of(wrong).is_err(), "{wrong}");
    }
    let blind = about_record(&m, &settings, &Records(Err("no git".into())), "site/0012").unwrap();
    assert!(
        blind
            .last()
            .unwrap()
            .contains("not measured: texts and branches (no git)"),
        "{blind:?}"
    );
}
