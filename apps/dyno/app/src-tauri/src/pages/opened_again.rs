//! A page that is opened again. This holds for all of them.

use super::{extras, go, power, Shows, PLACES};
use crate::app::tests::Stage;
use crate::data::asked::Heard;
use crate::testrig::Tools;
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
const STARTS_TOOLS: &str = "The agent starts programs of the system for it, and the person asks for that.";
const OF_THE_PAST: &str = "It tells of the past, and a table that the person reads doesn't change under them.";

fn asked(stage: &Stage) -> Vec<&'static str> {
    stage.cx.update(|cx| std::mem::take(&mut cx.global_mut::<Heard>().asked))
}

fn opens(stage: &Stage, id: &str) {
    stage.cx.update(|cx| go(id, cx));
    stage.until(id, || stage.cx.update(|cx| cx.global::<Heard>().waiting.is_empty()));
}

/// A person who comes back a day later must not take the old answer for one of now: the page asks again, or says from when its answer is.
#[gpui::test]
fn a_page_that_is_opened_again_asks_again_or_says_from_when_its_answer_is(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.agent.tools("linux", Tools::new([("dpkg-query", "player\t1.0\n")]));
    stage.cx.update(|cx| cx.set_global(Heard::default()));
    let main = stage.main();
    main.resize(1200.0, 1000.0);
    let (mut old, mut kept, mut questions) = (Vec::new(), Vec::new(), 0);
    for place in PLACES.iter().filter(|place| matches!(place.shows, Shows::Page(_))) {
        let elsewhere = if place.id == "dashboard" { "processes" } else { "dashboard" };
        let tabs: Vec<_> = match place.id {
            "extras" => extras::TABS.iter().map(|tab| Some(tab.id)).collect(),
            "power" => power::TABS.iter().map(|tab| Some(tab.id)).collect(),
            _ => vec![None],
        };
        for (number, tab) in tabs.into_iter().enumerate() {
            opens(&stage, elsewhere);
            asked(&stage);
            opens(&stage, place.id);
            // The first tab is open already.
            if let (Some(tab), 1..) = (tab, number) {
                asked(&stage);
                main.click(tab);
                opens(&stage, place.id);
            }
            let mut first = asked(&stage);
            first.sort_unstable();
            first.dedup();
            questions += first.len();
            opens(&stage, elsewhere);
            asked(&stage);
            opens(&stage, place.id);
            let again = asked(&stage);
            for question in first.into_iter().filter(|one| !again.contains(one)) {
                match KEEPS.iter().find(|(of, ..)| question.ends_with(of)) {
                    Some((of, time, _)) if main.shows(time) => kept.push(*of),
                    _ => old.push((tab.unwrap_or(place.id), question)),
                }
            }
        }
    }
    assert!(questions > 0, "a question is seen here");
    assert_eq!(old, [], "of {questions}");
    let named: Vec<_> = KEEPS.iter().map(|(of, ..)| *of).collect();
    assert_eq!(kept, named, "in the order of the pages");
}
