//! What the time on the way to the end went into.

use super::super::report::{Kind, Report, Time, look};
use super::{NOT_KNOWN, not_known, paragraph, with, words};
use crate::shown::{Shown, length, said};
use devkit_roadmap::{Attribute, Html};

/// The section.
pub fn section(report: &Report) -> Html {
    let inner = match &report.time {
        Ok(time) => drawn(time),
        // says-none: a job of the run still goes, and the head of the page says so
        Err(_) if report.is_open() => paragraph(words("The run is not over yet, so this can't be said.")),
        Err(why) => paragraph([words("What the time went into is "), not_known(why)]),
    };
    let quiet = with("span", look::QUIET, words("Only of the jobs that decided the end."));
    let head = with("div", look::SECTION_HEAD, [Html::fixed("<h2>Where the time went</h2>"), quiet]);
    [Html::element("section", &[], [head, inner]), Html::fixed("\n")].into()
}

fn drawn(time: &Time) -> Html {
    let whole = time.length.max(1);
    let line = |part: &super::super::report::TimePart| -> Html {
        let share = (part.took * 100 + whole / 2) / whole;
        let wide = format!("width:{}%", share.clamp(0, 100));
        let waits = matches!(part.kind, Kind::WaitedForMachine | Kind::WaitedForJob | Kind::EarlierTry);
        let class = if waits { "bar w" } else { "bar" };
        let bar = Html::element("i", &[(Attribute::Class, class), (Attribute::Style, &wide)], Html::new());
        let longest = part
            .longest_step
            .as_ref()
            .map(|s| -> Html { with("small", look::QUIET, [words("longest step: "), step(s)]) });
        let name = Html::element("span", &[], [kind(&part.kind), longest.unwrap_or_default()]);
        let took = with("span", "r", words(length(part.took)));
        let share = with(
            "span",
            "r mut",
            words(if share < 1 { "< 1 %".into() } else { format!("{share} %") }),
        );
        Html::element("li", &[], [name, with("span", "lane", bar), took, share])
    };
    let mut out = with("ul", "times", time.parts.iter().map(line).collect::<Html>());
    let left = time.left_over();
    if left != 0 {
        let text = match left {
            // The whole is what was measured; the parts are what explains it.
            l if l > 0 => format!(
                "The parts are {} shorter than the whole: nobody knows what that time went into.",
                length(l)
            ),
            l => format!(
                "The parts are {} longer than the whole, so at least one of them is wrong.",
                length(-l)
            ),
        };
        out.push(with("p", look::BOX_NOT_KNOWN, words(text)));
    }
    out
}

/// The kinds of work of the settings in words for a person. Another one is shown as the settings name it.
const WORDS: [(&str, &str); 5] = [
    ("setup", "getting ready"),
    ("compile", "compiling"),
    ("test", "tests"),
    ("installer", "building installers"),
    ("records", "keeping records"),
];

/// The step's name; of one that only runs an action (`Run ./.gitea/actions/kept-clone`, `Run actions/checkout@v4`) the action's.
pub(super) fn step(name: &Shown) -> Html {
    let action = name
        .as_str()
        .strip_prefix("Run ")
        .filter(|a| a.contains("actions/") && !a.contains(char::is_whitespace));
    match action.map(|a| a.split('@').next().unwrap_or(a)).and_then(|a| a.rsplit('/').next()) {
        Some(action) if !action.is_empty() => Html::element("bdi", &[], words(action)),
        _ => said(name),
    }
}

fn kind(of: &Kind) -> Html {
    match of {
        Kind::WaitedForMachine => words("waited for a machine"),
        Kind::WaitedForJob => words("waited for another job"),
        Kind::EarlierTry => words("an earlier try, and the time after it"),
        Kind::Work(name) => WORDS
            .iter()
            .find(|(kind, _)| *kind == name.as_str())
            .map_or_else(|| said(name), |(_, text)| words(text)),
        Kind::Other => words("other work"),
        Kind::NotKnown => Html::fixed(NOT_KNOWN),
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::report::Outcome;
    use super::super::sample::{drawn, job, read, report};
    use super::*;

    #[test]
    fn every_kind_of_the_settings_has_words() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let phases = crate::run_settings::Settings::read(&root).unwrap().phases;
        assert!(phases.len() > 3, "control: the settings have kinds: {phases:?}");
        for (kind, _) in phases {
            assert!(WORDS.iter().any(|(k, _)| *k == kind), "{kind}");
        }
    }

    #[test]
    fn a_run_that_still_goes_has_a_plain_sentence_and_any_other_gap_its_reason() {
        let of = |outcome| read(&section(&report(vec![job("one", outcome)])));
        assert!(of(Outcome::Open).contains("The run is not over yet, so this can"));
        assert!(!of(Outcome::Open).contains("not known"));
        assert!(of(Outcome::Passed).contains("What the time went into is not known: "));
    }

    #[test]
    fn a_step_that_runs_an_action_is_called_by_it() {
        for (name, want) in [
            ("Run ./.gitea/actions/kept-clone", "kept-clone"),
            ("Run actions/checkout@11d5960a", "checkout"),
            ("Tests", "Tests"),
            ("Run ./dev plan actions/x", "Run ./dev plan actions/x"),
            ("Run ./.gitea/actions/", "Run ./.gitea/actions/"),
        ] {
            assert_eq!(drawn(&step(&name.into())), format!("<bdi>{want}</bdi>"));
        }
    }
}
