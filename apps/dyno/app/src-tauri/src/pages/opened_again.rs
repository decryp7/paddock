//! A page that is opened again, and one that stays open. This holds for all of them.

use super::{extras, go, power, PLACES};
use crate::app::tests::Stage;
use crate::data::asked::Heard;
use crate::data::Counts;
use crate::testrig::Tools;
use gpui::test_support::Page;
use gpui::TestAppContext;

/// The questions that are not asked again when their page is opened again, the time that the page shows with the answer, and why.
const KEEPS: [(&str, &str, &str); 6] = [
    ("changes::Past", "changes-time", OF_THE_PAST),
    ("sleep::Awake", "sleep-time", STARTS_TOOLS),
    ("boot::Starts", "boot-time", OF_THE_PAST),
    ("apps::Usage", "apps-time", OF_THE_PAST),
    ("gpu::OnGpu", "gpu-time", STARTS_TOOLS),
    ("inventory::Installed", "software-time", STARTS_TOOLS),
];
/// So many steps of the clock are the while for which an answer counts.
const STEPS: u32 = 9;
const STARTS_TOOLS: &str = "The agent starts programs of the system for it, and the person asks for that.";
const OF_THE_PAST: &str = "It tells of the past, and a table that the person reads doesn't change under them.";

fn asked(stage: &Stage) -> Vec<&'static str> {
    stage.cx.update(|cx| std::mem::take(&mut cx.global_mut::<Heard>().asked))
}

fn opens(stage: &Stage, id: &str) {
    stage.cx.update(|cx| go(id, cx));
    all_answered(stage, id);
}

/// A question goes with its page, so nobody would ever hear the answer that comes after the page was left.
fn all_answered(stage: &Stage, id: &str) {
    stage.until(id, || stage.cx.update(|cx| cx.global::<Heard>().waiting.is_empty()));
}

pub(super) fn stage(cx: &TestAppContext) -> (Stage, Page) {
    let stage = Stage::new(cx);
    stage.agent.tools("linux", Tools::new([("dpkg-query", "player\t1.0\n")]));
    stage.cx.update(|cx| cx.set_global(Heard::default()));
    let main = stage.main();
    main.resize(1200.0, 1000.0);
    (stage, main)
}

fn elsewhere(page: &str) -> &'static str {
    if page == "dashboard" {
        "processes"
    } else {
        "dashboard"
    }
}

/// The page of this id, which is the one of a page or of a tab.
fn page_of(id: &'static str) -> &'static str {
    let of = |tabs: &[super::tabs::Tab], page| tabs.iter().any(|tab| tab.id == id).then_some(page);
    of(&extras::TABS, "extras").or_else(|| of(&power::TABS, "power")).unwrap_or(id)
}

/// Opens each page and each tab, and hands over its id with what it asked.
pub(super) fn each_page(stage: &Stage, main: &Page, mut looks: impl FnMut(&'static str, Vec<&'static str>)) {
    for place in &PLACES {
        let ids: Vec<_> = match place.id {
            "extras" => extras::TABS.iter().map(|tab| tab.id).collect(),
            "power" => power::TABS.iter().map(|tab| tab.id).collect(),
            id => vec![id],
        };
        for (number, id) in ids.into_iter().enumerate() {
            opens(stage, elsewhere(place.id));
            asked(stage);
            opens(stage, place.id);
            // The first tab is open already.
            if number > 0 {
                asked(stage);
                main.click(id);
                opens(stage, place.id);
            }
            if id == "benchmarks" {
                // Its first choice needs no drive, so it shows none.
                main.click("preset Custom").click("kind disk");
            }
            let mut first = asked(stage);
            first.sort_unstable();
            first.dedup();
            looks(id, first);
        }
    }
}

/// A person who comes back a day later must not take the old answer for one of now: the page asks again, or says from when its answer is.
#[gpui::test]
fn a_page_that_is_opened_again_asks_again_or_says_from_when_its_answer_is(cx: &mut TestAppContext) {
    let (stage, main) = stage(cx);
    let (mut old, mut kept, mut questions) = (Vec::new(), Vec::new(), 0);
    each_page(&stage, &main, |id, first| {
        questions += first.len();
        opens(&stage, elsewhere(page_of(id)));
        asked(&stage);
        opens(&stage, page_of(id));
        let again = asked(&stage);
        for question in first.into_iter().filter(|one| !again.contains(one)) {
            if stage.cx.update(|cx| cx.global::<Heard>().counts[question]) == Counts::Told {
                continue;
            }
            match KEEPS.iter().find(|(of, ..)| question.ends_with(of)) {
                Some((of, time, _)) if main.shows(time) => kept.push(*of),
                _ => old.push((id, question)),
            }
        }
    });
    assert!(questions > 0, "a question is seen here");
    assert_eq!(old, [], "of {questions}");
    let named: Vec<_> = KEEPS.iter().map(|(of, ..)| *of).collect();
    assert_eq!(kept, named, "in the order of the pages");
}

/// A person who leaves a page open reads what is so now: the page asks again before its answer is too old, or says from when it is.
#[gpui::test]
fn a_page_that_stays_open_asks_again_or_says_from_when_its_answer_is(cx: &mut TestAppContext) {
    let (stage, main) = stage(cx);
    let (mut old, mut without, mut again, mut dated) = (Vec::new(), Vec::new(), 0, 0);
    each_page(&stage, &main, |id, first| {
        for question in first {
            // The clock was turned on, and until its next reading the agent counts as silent: then each value is an old one, with the reason.
            stage.until("the agent sends its readings", || {
                stage.cx.read(|cx| crate::data::standing(cx).away().is_none())
            });
            let (counts, drawn) = stage.cx.update(|cx| {
                let heard = cx.global::<Heard>();
                let drawn = heard.drawn.borrow().get(question).copied();
                (heard.counts[question], drawn)
            });
            match (counts, drawn) {
                (Counts::For(long), _) => {
                    asked(&stage);
                    // In steps, because a pause begins anew only when the one before has ended.
                    let asks = (0..STEPS).any(|_| {
                        stage.cx.executor().advance_clock(long / STEPS);
                        stage.cx.run_until_parked();
                        asked(&stage).contains(&question)
                    });
                    all_answered(&stage, id);
                    if asks {
                        again += 1;
                    } else {
                        old.push((id, question));
                    }
                }
                // The agent tells each change of it.
                (Counts::Told, _) => {}
                (Counts::Once, Some((shown, true))) if main.shows(&format!("{shown}-time")) => dated += 1,
                (Counts::Once, Some((_, false))) => without.push(question),
                (Counts::Once, _) => old.push((id, question)),
            }
        }
    });
    assert_eq!(old, [], "beside {again} that were asked again and {dated} with their time");
    assert_eq!(without, [""; 0], "no answer, so nothing was seen of them");
    assert!(again > 0 && dated > 0);
}
