//! What the command palette offers of the pages. Each command shows its page and does what a button there does, with the same refusals.

use super::{alarms, dashboard, issues, place, recorder, reports, why_slow, Place};
use crate::data;
use gpui::{AnyView, App, Context, EventEmitter, Render, Window};
use paddock_desktop::menus::{self, Entry};

/// A button of a page that the palette can press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    RefreshHistory,
    RunWhySlow,
    ReadSystemLogs,
    ExportIssues,
    AddAlarmRule,
    ExportReport,
    Capture,
}

impl Act {
    pub const ALL: [Act; 7] = [
        Act::RefreshHistory,
        Act::RunWhySlow,
        Act::ReadSystemLogs,
        Act::ExportIssues,
        Act::AddAlarmRule,
        Act::ExportReport,
        Act::Capture,
    ];

    /// The id of its page, its own id and its words.
    const fn facts(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Act::RefreshHistory => ("dashboard", "refresh-history", "Refresh history"),
            Act::RunWhySlow => ("why-slow", "run-why-slow", "Run again"),
            // now: what the command does.
            Act::ReadSystemLogs => ("issues", "rescan-issues", "Read the system logs now"),
            Act::ExportIssues => ("issues", "export-issues", "Export for Debrief..."),
            Act::AddAlarmRule => ("alarms", "add-alarm-rule", "Add rule..."),
            Act::ExportReport => ("reports", "export-report", "Export Markdown..."),
            Act::Capture => ("recorder", "capture", "Capture the last ten minutes"),
        }
    }

    /// Its page. `None` only for a wrong id.
    pub fn place(self) -> Option<&'static Place> {
        place(self.facts().0)
    }

    fn command(self) -> menus::Command {
        let (_, id, label) = self.facts();
        let command = menus::Command::new(id, label, move |cx| tell(self, cx));
        match self {
            Act::RunWhySlow => command.off_while(why_slow::checks::is_asking),
            _ => command,
        }
    }

    /// Does it on its page.
    pub fn on(self, page: &AnyView, window: &mut Window, cx: &mut App) {
        match self {
            Act::RefreshHistory => with(page, cx, dashboard::Dashboard::renews_the_history),
            Act::RunWhySlow => why_slow::checks(cx).update(cx, why_slow::checks::Checks::run),
            Act::Capture => with(page, cx, recorder::Recorder::captures),
            Act::ExportReport => with(page, cx, reports::Reports::exports),
            Act::AddAlarmRule => with(page, cx, |page: &mut alarms::Alarms, cx| page.adds_rule(window, cx)),
            Act::ReadSystemLogs => with(page, cx, issues::Issues::reads_the_logs),
            Act::ExportIssues => with(page, cx, issues::Issues::exports_once_read),
        }
    }
}

fn with<P: Render>(page: &AnyView, cx: &mut App, act: impl FnOnce(&mut P, &mut Context<P>)) {
    match page.clone().downcast::<P>() {
        Ok(page) => page.update(cx, act),
        Err(_) => log::error!("another page is open"),
    }
}

/// Tells it to the main window.
fn tell(act: Act, cx: &mut App) {
    data::link(cx).clone().update(cx, |_, cx| cx.emit(act));
}

impl EventEmitter<Act> for data::Link {}

/// The commands, each under the name of its page.
pub fn menu() -> menus::Menu {
    let one = |act: Act| Some(Entry::Submenu(act.place()?.name.into(), vec![act.command().into()]));
    menus::Menu::new("pages", "Pages", Act::ALL.into_iter().filter_map(one)).in_palette()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::app::tests::Stage;
    use dyno_core::protocol::{Reply, Request};
    use gpui::test_support::Page;
    use gpui::TestAppContext;

    /// Each command is of a page that there is.
    #[test]
    fn each_command_has_its_page() {
        for act in Act::ALL {
            assert!(act.place().is_some(), "{act:?}");
            // Only names keep their capital behind the first word.
            let mut words = act.facts().2.split(' ');
            let capital = |word: &str| word.starts_with(char::is_uppercase);
            assert!(words.next().is_some_and(capital), "{act:?}");
            assert!(
                words.all(|word| !capital(word) || ["Debrief...", "Markdown..."].contains(&word)),
                "{act:?}"
            );
        }
    }

    pub(crate) fn runs(stage: &Stage, main: &Page, words: &str) {
        stage
            .cx
            .update(|cx| main.window().update(cx, |_, w, _| w.activate_window()))
            .unwrap();
        stage.cx.run_until_parked();
        // The palette opens in the window in front.
        main.press("secondary-shift-p");
        assert!(main.shows("palette"));
        main.type_text(words).press("enter");
    }

    fn checks(stage: &Stage) -> (usize, bool) {
        stage.cx.update(|cx| {
            let checks = why_slow::checks(cx).read(cx);
            (checks.count(), checks.is_asking())
        })
    }

    #[gpui::test]
    fn a_check_runs_again_from_any_page(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let main = stage.main();
        // The page checks by itself when it comes, and one check at a time is enough.
        runs(&stage, &main, "why slow");
        assert!(main.shows("page-why-slow"));
        stage.until("the first check ended", || checks(&stage) == (1, false));
        main.click("dashboard");
        runs(&stage, &main, "why slow");
        assert!(main.shows("page-why-slow"));
        stage.until("the second ended", || checks(&stage) == (2, false));
        // The keyboard stands on the page: the next Tab leads to its first button.
        main.press("tab");
        let (ring, page) = (main.bounds("focus-ring").unwrap(), main.bounds("page-why-slow").unwrap());
        assert!(page.contains(&ring.center()), "{ring:?} {page:?}");
        // While one runs the command is off. The agent can't answer as long as somebody else has its readings.
        let shared = stage.agent.shared();
        let held = shared.core.lock().unwrap();
        stage.cx.update(|cx| why_slow::checks(cx).update(cx, why_slow::checks::Checks::run));
        stage.meanwhile(&held, || main.click("dashboard"));
        assert!(stage.cx.read(why_slow::checks::is_asking), "it still runs");
        stage.meanwhile(&held, || runs(&stage, &main, "why slow"));
        assert!(main.shows("page-dashboard"));
        drop(held);
    }

    #[gpui::test]
    fn the_week_is_exported_from_any_page_once_it_is_read(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let main = stage.main();
        // The agent can't answer as long as somebody else has its readings.
        let shared = stage.agent.shared();
        stage.rests();
        let held = shared.core.lock().unwrap();
        stage.meanwhile(&held, || runs(&stage, &main, "export markdown"));
        assert!(main.shows("page-reports") && !main.shows("report-time"));
        assert!(!stage.cx.did_prompt_for_new_path(), "nothing is exported that is not there");
        drop(held);
        stage.until("the system is asked where", || stage.cx.did_prompt_for_new_path());
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let wanted = tmp.path().join("week.md");
        stage.chooses(|cx| cx.simulate_new_path_selection(|_| Some(wanted.clone())));
        stage.until("it is said where it is", || main.shows("file-saved"));
        assert!(std::fs::read_to_string(&wanted).unwrap().starts_with("# "));
        // Neither a later answer on the same page nor a later look at it exports by itself.
        let is_read_again = || {
            stage.until("the week is read again", || {
                main.shows("report-time") && !main.shows("report-reads")
            });
            // The button says it at once, before the system is asked.
            assert!(main.shows("Export…") && !main.shows("Saving…"));
        };
        main.click("read-report");
        is_read_again();
        main.click("dashboard").click("reports").click("read-report");
        is_read_again();
    }

    #[gpui::test]
    fn a_rule_is_added_from_any_page(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let main = stage.main();
        runs(&stage, &main, "add rule");
        stage.until("the rules are known", || main.shows("page-alarms") && main.shows("add-rule"));
        let of = main.window().window_id();
        let form = stage
            .cx
            .read(|cx| paddock_desktop::dialogs::blocking(of, cx))
            .expect("the form of a rule");
        let form = Page::new("form", form, &stage.cx);
        assert!(form.shows("rule-name"));
        form.press("escape");
    }

    #[gpui::test]
    fn the_issues_are_exported_from_any_page_once_they_are_read(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let main = stage.main();
        // The agent can't answer as long as somebody else has its readings.
        let shared = stage.agent.shared();
        stage.rests();
        let held = shared.core.lock().unwrap();
        stage.meanwhile(&held, || runs(&stage, &main, "export for debrief"));
        assert!(main.shows("page-issues") && !stage.cx.did_prompt_for_new_path());
        drop(held);
        stage.until("the system is asked where", || stage.cx.did_prompt_for_new_path());
        stage.chooses(|cx| cx.simulate_new_path_selection(|_| None));
        let export = "Export for Debrief…";
        stage.until("nobody chose a place", || main.shows(export));
        // Neither a later answer on the same page nor a later look at it exports by itself. The button says it at once, before the system is asked.
        let is_read_again = || {
            stage.until("the issues are read again", || {
                main.shows("range-7") && !main.shows("issues-read-reads")
            });
            assert!(main.shows(export) && !main.shows("Saving…"));
        };
        main.click("range-7");
        is_read_again();
        main.click("dashboard").click("issues");
        is_read_again();
    }

    #[gpui::test]
    fn the_logs_are_read_from_any_page(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let main = stage.main();
        runs(&stage, &main, "read the system logs");
        assert!(main.shows("page-issues"));
        stage.until("the agent has the job", || match stage.link().call(Request::Jobs) {
            Ok(Reply::Jobs(jobs)) => !jobs.is_empty(),
            other => panic!("{other:?}"),
        });
        stage.until("the page says how it ended", || main.shows("issues-say"));
        main.click("dismiss");
    }

    #[gpui::test]
    fn a_capture_is_saved_from_any_page(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let main = stage.main();
        stage.until("something is recorded", || stage.link().call(Request::Capture).is_ok());
        let saved = || match stage.link().call(Request::RecorderSnapshots).unwrap() {
            Reply::RecorderSnapshots(list) => list.len(),
            other => panic!("{other:?}"),
        };
        let before = saved();
        runs(&stage, &main, "capture");
        assert!(main.shows("page-recorder"));
        stage.until("it is saved", || saved() == before + 1);
    }
}
