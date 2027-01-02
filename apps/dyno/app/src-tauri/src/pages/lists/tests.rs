use super::model::{counts, example, first_lines, goes, index, places, removes, source, updated, waits, Reader};
use super::{turned, Online};
use dyno_core::intel_lists::{DedupePreview, GeoStatus, IntelStatus, ListSource, ListStatus, NetSwitches};
use dyno_core::intel_sub::{Hours, Schedule, SubscriptionStatus};
use dyno_core::time::{Timestamp, DAY, HOUR, MINUTE};
use gpui::number::Region;
use jiff::tz::TimeZone;

static UTC: TimeZone = TimeZone::UTC;
const NOW: i64 = 100 * DAY + 10 * HOUR;

fn by(region: &Region) -> Reader<'_> {
    Reader {
        time: Timestamp(NOW),
        zone: &UTC,
        region,
    }
}

fn british() -> Region {
    Region::new("en-GB").unwrap()
}

/// Without the spaces that don't break a line.
fn plain(text: &str) -> String {
    text.replace('\u{a0}', " ")
}

fn fetched(schedule: Schedule) -> ListSource {
    ListSource::Url {
        url: "https://lists.example/bad.txt".into(),
        schedule,
    }
}

fn list_of(source: ListSource) -> ListStatus {
    ListStatus {
        id: "list-1".into(),
        name: "Work".into(),
        enabled: true,
        source,
        counts: SubscriptionStatus::default(),
        next_allowed_ms: None,
        text: None,
    }
}

#[test]
fn counts_leave_out_what_is_zero() {
    let of = |entries, duplicates, covered, skipped| SubscriptionStatus {
        entries,
        duplicates,
        covered,
        skipped,
        ..Default::default()
    };
    for (c, says) in [
        (of(1, 0, 0, 0), "1 entry"),
        (of(0, 0, 0, 1), "0 entries, 1 line not taken"),
        (
            of(12_400, 300, 40, 2),
            "12,400 entries, 300 duplicates removed, 40 covered by a wider range, 2 lines not taken",
        ),
    ] {
        assert_eq!(plain(&counts(&c, &british())), says);
    }
}

#[test]
fn a_list_says_what_it_is_and_when_it_is_updated() {
    let every = |hours| fetched(Schedule::Automatic { every: Hours::new(hours) });
    for (of, says) in [
        (ListSource::Manual, "Typed by you"),
        (ListSource::File { name: "bad.txt".into() }, "Imported from bad.txt"),
        (every(1), "https://lists.example/bad.txt, updated every hour"),
        (every(6), "https://lists.example/bad.txt, updated every 6 hours"),
        (every(24), "https://lists.example/bad.txt, updated every day"),
        (every(168), "https://lists.example/bad.txt, updated every week"),
        (
            fetched(Schedule::Manual),
            "https://lists.example/bad.txt, updated only when you ask",
        ),
    ] {
        assert_eq!(source(&of), says);
    }
}

#[test]
fn an_update_that_failed_keeps_the_old_time_and_says_why() {
    let region = british();
    let of = |fetched: Option<i64>, tried: Option<i64>, error: Option<&str>, note: Option<&str>| SubscriptionStatus {
        last_fetched_ms: fetched.map(|past| NOW - past),
        last_attempt_ms: tried.map(|past| NOW - past),
        error: error.map(Into::into),
        note: note.map(Into::into),
        ..Default::default()
    };
    let why = Some("The server answered 404.");
    for (c, says) in [
        (of(None, None, None, None), vec!["Not fetched yet."]),
        (
            of(Some(5 * MINUTE), Some(5 * MINUTE), None, None),
            vec!["Last updated 5 minutes ago."],
        ),
        (
            of(Some(2 * DAY), Some(HOUR), why, None),
            vec!["Last updated 2 days ago.", "The update at 09:00 failed: The server answered 404."],
        ),
        (
            of(None, Some(HOUR), why, None),
            vec!["Not fetched yet.", "The update at 09:00 failed: The server answered 404."],
        ),
        (
            of(Some(3 * HOUR), Some(HOUR), None, Some("Kept the previous one.")),
            vec!["Last updated 3 hours ago.", "Kept the previous one."],
        ),
    ] {
        assert_eq!(updated(&c, &by(&region)), says);
    }
}

#[test]
fn update_now_waits_for_the_hour_and_says_until_when() {
    let region = british();
    let of = |next: Option<i64>| ListStatus {
        next_allowed_ms: next,
        ..list_of(fetched(Schedule::Manual))
    };
    let at = |next| waits(&of(next), &by(&region));
    assert_eq!(
        at(Some(NOW + 30 * MINUTE)).unwrap(),
        "It can be updated again at 10:30: a list is fetched once an hour at most."
    );
    assert_eq!((at(None), at(Some(NOW)), at(Some(NOW - 1))), (None, None, None));
}

#[test]
fn what_is_lost_with_a_list_is_said_before() {
    let of = |source| goes(&list_of(source));
    assert!(of(ListSource::Manual).contains("can't be brought back"));
    assert!(of(ListSource::File { name: "bad.txt".into() }).starts_with("The file it came from stays."));
    assert!(of(fetched(Schedule::Manual)).contains("no longer fetches it"));
}

#[test]
fn duplicates_are_counted_before_they_go() {
    let of = |before, after, duplicates, covered| DedupePreview {
        before,
        after,
        duplicates,
        covered,
        examples: Vec::new(),
    };
    let region = british();
    assert_eq!(
        plain(&removes(&of(1_000, 998, 1, 1), &region)),
        "Of 1,000 entries, these go with their notes: 1 duplicate and 1 entry covered by a wider range. 998 entries stay."
    );
    assert_eq!(
        plain(&removes(&of(3, 1, 2, 0), &region)),
        "Of 3 entries, these go with their notes: 2 duplicates. 1 entry stays."
    );
    assert!(removes(&of(3, 3, 0, 0), &region).starts_with("Nothing to remove"));
    let pair = |a: &str, b: &str| example(&(a.into(), b.into()));
    assert_eq!(pair("9.9.9.9", "9.9.9.9"), "9.9.9.9 stands there more than once");
    assert_eq!(pair("9.9.9.9", "9.9.9.0/24"), "9.9.9.9 is covered by 9.9.9.0/24");
}

#[test]
fn the_state_of_the_databases_names_what_failed() {
    let region = british();
    let mut geo = GeoStatus {
        home_source: "Your location: from your region setting".into(),
        ..Default::default()
    };
    assert_eq!(
        places(&geo, &by(&region)),
        ["There is no location database yet.", "Your location: from your region setting."]
    );
    geo.database_on = true;
    geo.db_date = Some("2026-12-01".into());
    geo.country.error = Some("No answer.".into());
    geo.country.last_attempt_ms = Some(NOW - HOUR);
    geo.home_source.clear();
    assert_eq!(
        places(&geo, &by(&region)),
        [
            "Location database of 2026-12-01.",
            "The download of the country database at 09:00 failed: No answer."
        ]
    );
}

#[test]
fn the_page_shows_the_beginning_of_a_long_allow_list() {
    let region = british();
    let text = (1..=10).map(|n| format!("9.9.9.{n}\n\n")).collect::<String>();
    let (lines, more) = first_lines(&text, &region);
    assert_eq!(
        (lines.len(), lines[0].as_str(), more.map(|m| plain(&m)).as_deref()),
        (8, "9.9.9.1", Some("and 2 more lines"))
    );
    assert_eq!(first_lines(" \n", &region), (Vec::new(), None));
    assert!(first_lines(&"a".repeat(1 << 20), &region).0[0].chars().count() <= 120);
    let status = IntelStatus {
        index_ranges: 1_204,
        index_bytes: 96 << 10,
        ..Default::default()
    };
    assert!(plain(&index(&status, &region)).starts_with("Match index: 1,204 ranges, 96"));
}

#[test]
fn an_edit_of_a_switch_changes_only_that_switch() {
    let all = |location_databases, own_location| NetSwitches {
        location_databases,
        own_location,
        first_run_note_seen: true,
    };
    let fresh = NetSwitches::default();
    assert_eq!(turned(fresh, Online::Databases, false), all(false, true));
    assert_eq!(turned(fresh, Online::OwnPlace, false), all(true, false));
    assert_eq!(turned(all(false, false), Online::OwnPlace, true), all(false, true));
}

mod in_a_window {
    use super::super::model::{updated, waits, Reader};
    use super::super::EACH;
    use crate::app::tests::Stage;
    use crate::data::{news, standing, Answer, Asked};
    use dyno_core::intel_lists::{EditOutcome, IntelEdit, IntelStatus, ListSource, NewSource};
    use dyno_core::jobs::{JobKind, JobSpec};
    use dyno_core::protocol::{Reply, Request};
    use gpui::number::Region;
    use gpui::test_support::Page;
    use gpui::{AppContext as _, Entity, Subscription, TestAppContext};
    use jiff::tz::TimeZone;
    use paddock_desktop::dialogs;
    use paddock_desktop::jobs::JobSnapshot;

    /// The jobs whose end the windows have heard of.
    struct Ended {
        ids: Vec<u64>,
        _hears: Subscription,
    }

    /// Listens from now on.
    fn listens(stage: &Stage) -> Entity<Ended> {
        stage.cx.update(|cx| {
            cx.new(|cx| Ended {
                ids: Vec::new(),
                _hears: news(cx, |ended: &mut Ended, answer: Answer<JobSnapshot>, _| {
                    let heard = answer.and_then(|job| {
                        ended.ids.extend(job.state.is_terminal().then_some(job.id.0));
                        Ok(())
                    });
                    assert!(heard.problem().is_none(), "{:?}", heard.problem());
                }),
            })
        })
    }

    /// Prepares the lists once more, and waits until the windows have heard that it ended.
    fn prepares(stage: &Stage) {
        let ended = listens(stage);
        let begun = stage.link().call(Request::StartJob {
            spec: JobSpec::RebuildIntel,
        });
        let Ok(Reply::Job(job)) = begun else { panic!("{begun:?}") };
        stage.until("the windows have heard the end of it", || {
            stage.cx.read(|cx| ended.read(cx).ids.contains(&job.id))
        });
    }

    fn stage(cx: &TestAppContext, lists: &[(&str, &str)]) -> (Stage, Page) {
        let stage = Stage::new(cx);
        // The agent prepares its lists by itself at its start, and the page asks anew when it hears of the end. On a busy computer that is late,
        // in the middle of a test.
        stage.until("the agent has prepared its lists", || {
            let all = stage.agent.shared().jobs.statuses();
            all.iter().any(|job| job.kind == JobKind::RebuildIntel.slug() && job.is_terminal())
        });
        // The agent knows of the end before the windows do. The news come in their order, so with the end of a second job the windows have heard
        // of the first one's too. To wait for the first one's own news would not do: it may have come before this listened.
        prepares(&stage);
        stage.rests();
        for (name, text) in lists {
            typed(&stage, name, text);
        }
        let main = stage.main();
        main.resize(1200.0, 1600.0);
        main.click("lists");
        stage.until("the lists are there", || main.shows("What goes online"));
        (stage, main)
    }

    fn edit(stage: &Stage, edit: IntelEdit) -> EditOutcome {
        stage.agent.shared().intel.edit(edit).unwrap()
    }

    fn typed(stage: &Stage, name: &str, text: &str) {
        let source = NewSource::Manual { text: text.into() };
        edit(stage, IntelEdit::AddList { name: name.into(), source });
    }

    fn status(stage: &Stage) -> IntelStatus {
        stage.agent.shared().intel.status()
    }

    fn dialog(stage: &Stage) -> Option<Page> {
        let main = stage.main().window().window_id();
        let window = stage.cx.read(|cx| dialogs::blocking(main, cx))?;
        Some(Page::new("dialog", window, &stage.cx))
    }

    /// The dialog that this button opens.
    fn opened(stage: &Stage, button: &str) -> Page {
        stage.main().click(button);
        stage.until("the dialog is open", || dialog(stage).is_some());
        dialog(stage).unwrap()
    }

    fn closes(stage: &Stage) {
        stage.until("the dialog is closed", || dialog(stage).is_none());
    }

    /// Nothing can be saved from here on: a folder stands where the file with the lists was.
    fn refuses_to_save(stage: &Stage) {
        let file = stage.agent.shared().dirs.intel_lists();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
    }

    #[gpui::test]
    fn without_a_list_the_page_says_how_to_add_one(cx: &mut TestAppContext) {
        let (_stage, main) = stage(cx, &[]);
        assert!(main.shows("You have no lists yet. Add one: type addresses, import a text file, or give the address of a list."));
        assert!(main.shows("The allow list is empty.") && main.shows("There is no location database yet."));
        let shared = _stage.agent.shared();
        let seen = shared.intel.status();
        assert!(main.shows(&seen.first_run_note) && main.shows(&seen.geo.attribution));
    }

    #[gpui::test]
    fn a_typed_list_is_added_and_its_name_is_taken_from_then_on(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, &[]);
        let page = opened(&stage, "add-list");
        page.press("enter");
        assert!(dialog(&stage).is_some(), "there is no name yet");
        page.type_text("Work").click("add-entries").type_text("9.9.9.9 # made up");
        page.click("add-go");
        closes(&stage);
        stage.until("the list is there", || main.shows("Typed by you"));
        assert!(main.shows("Work") && main.shows("1\u{a0}entry"));
        let page = opened(&stage, "add-list");
        page.type_text("work");
        assert!(page.shows("add-name-wrong"));
        page.click_off("add-go");
        assert_eq!(status(&stage).lists.len(), 1);
        page.click("add-cancel");
        closes(&stage);
    }

    #[gpui::test]
    fn a_file_is_imported_by_the_agent_and_one_it_refuses_stays_chosen(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, &[]);
        let folder = paddock_testkit::private_tempdir().unwrap();
        let file = folder.path().join("bad.txt");
        std::fs::write(&file, "9.9.9.9\n9.9.9.10\n").unwrap();
        let page = opened(&stage, "add-list");
        page.type_text("Work").click("add-kind").click("entry-file");
        page.click_off("add-go");
        assert!(page.shows("No file is chosen.") && status(&stage).lists.is_empty());
        page.click("add-file");
        stage.chooses(|cx| cx.simulate_path_prompt_response(|_| Some(vec![file.clone()])));
        stage.until("the file stands there", || page.shows(file.to_str().unwrap()));
        std::fs::File::options().write(true).open(&file).unwrap().set_len(20 << 20).unwrap();
        page.click("add-go");
        let large = "The file has 20.0 MB, and a list can have at most 16 MB. Split it into several files.";
        stage.until("it is refused with its size", || page.shows(large));
        std::fs::write(&file, "9.9.9.9\n9.9.9.10\n").unwrap();
        page.click("add-go");
        closes(&stage);
        stage.until("the list is there", || main.shows("Imported from bad.txt"));
        assert!(main.shows("2\u{a0}entries"));
    }

    #[gpui::test]
    fn the_page_does_not_start_the_update_that_the_agent_starts(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, &[]);
        // The dialog opens over the middle of the window, and has room below it only on the display.
        main.resize(1200.0, 800.0);
        let page = opened(&stage, "add-list");
        page.type_text("Made up").click("add-kind").click("entry-address");
        assert!(page.shows("add-terms") && page.shows(&status(&stage).terms_notice));
        page.click("add-address").type_text("http://lists.example/bad.txt");
        assert!(page.shows("add-address-wrong"));
        page.click_off("add-go");
        assert!(status(&stage).lists.is_empty());
        page.press("secondary-a").type_text("https://lists.example/bad.txt");
        page.click("add-often").click("entry-6");
        page.click("add-go");
        closes(&stage);
        main.resize(1200.0, 1600.0);
        stage.until("the agent has tried it", || {
            main.shows("https://lists.example/bad.txt, updated every 6 hours") && status(&stage).lists[0].counts.last_attempt_ms.is_some()
        });
        let list = status(&stage).lists.remove(0);
        let (says, waits) = stage.cx.read(|cx| {
            let by = Reader {
                time: standing(cx).time(),
                zone: &TimeZone::system(),
                region: Region::get(cx),
            };
            (updated(&list.counts, &by), waits(&list, &by).unwrap())
        });
        assert!(says[1].ends_with("This agent doesn't go online."), "{says:?}");
        stage.until("the page says why it failed, and until when it waits", || {
            main.shows(&says[1]) && main.shows(&waits)
        });
        main.click_off("update-list-1");
        stage.rests();
        assert!(main.shows("Update now"), "it waits for the hour");
        let Ok(Reply::Jobs(jobs)) = stage.link().call(Request::Jobs) else {
            panic!("the jobs")
        };
        let updates = jobs.iter().filter(|j| j.kind == JobKind::UpdateList.slug()).count();
        assert_eq!(updates, 1);
    }

    /// The hour is over: one click, and the agent has one more job (758).
    #[gpui::test]
    fn update_now_updates_this_list(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, &[]);
        let url = "https://lists.example/bad.txt".to_owned();
        let source = NewSource::Url { url, every_hours: None };
        edit(
            &stage,
            IntelEdit::AddList {
                name: "Made up".into(),
                source,
            },
        );
        stage.cx.update(|cx| {
            super::super::Asked::<super::super::Status>::kept(cx).update(cx, |read, cx| {
                let mut then = status(&stage);
                then.lists[0].next_allowed_ms = None;
                read.answer(Ok(then), cx);
            });
        });
        stage.cx.run_until_parked();
        let updates = || {
            let shared = stage.agent.shared();
            shared
                .jobs
                .statuses()
                .iter()
                .filter(|j| j.kind == JobKind::UpdateList.slug())
                .count()
        };
        let before = updates();
        main.click("update-list-1");
        stage.until("the update has begun", || updates() > before);
        stage.until("it has ended", || main.shows("Update now"));
        assert_eq!(updates(), before + 1);
    }

    /// Each switch has its own thing that goes online (759).
    #[gpui::test]
    fn the_own_place_has_a_switch_of_its_own(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, &[]);
        let before = status(&stage).geo.switches;
        assert!(before.own_location && before.location_databases);
        main.click("online-place");
        stage.until("it is off", || !status(&stage).geo.switches.own_location);
        let mut wanted = before;
        wanted.own_location = false;
        wanted.first_run_note_seen = status(&stage).geo.switches.first_run_note_seen;
        assert_eq!(status(&stage).geo.switches, wanted);
    }

    #[gpui::test]
    fn text_that_was_typed_stays_after_a_refused_save(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, &[("Work", "9.9.9.9")]);
        let page = opened(&stage, "text-list-1");
        refuses_to_save(&stage);
        page.press("secondary-a").type_text("9.9.9.10");
        page.click("text-save");
        stage.until("the reason is there", || page.shows("dialog-failed"));
        assert_eq!(status(&stage).lists[0].text.as_deref(), Some("9.9.9.9"));
        std::fs::remove_dir(stage.agent.shared().dirs.intel_lists()).unwrap();
        page.click("text-save");
        closes(&stage);
        assert_eq!(status(&stage).lists[0].text.as_deref(), Some("9.9.9.10"));
        stage.until("the lists are there", || main.shows("1\u{a0}entry"));
    }

    #[gpui::test]
    fn a_text_that_was_changed_elsewhere_is_not_saved_over_without_a_word(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, &[]);
        let page = opened(&stage, "edit-allow");
        edit(&stage, IntelEdit::SetAllow { text: "9.9.9.1".into() });
        page.type_text("9.9.9.2").click("text-save");
        stage.until("the person hears of it", || page.shows("text-elsewhere"));
        assert_eq!(status(&stage).allow, "9.9.9.1");
        // Once more changed: the person has not seen that one either.
        edit(&stage, IntelEdit::SetAllow { text: "9.9.9.3".into() });
        page.click("text-save");
        stage.until("it is refused again", || stage.cx.read(crate::pages::told::at_rest));
        assert!(page.shows("Save over it"));
        assert_eq!(status(&stage).allow, "9.9.9.3");
        page.click("text-save");
        closes(&stage);
        assert_eq!(status(&stage).allow, "9.9.9.2", "it is saved over the one that was named");
        stage.until("the page shows it", || main.shows("9.9.9.2"));
    }

    #[gpui::test]
    fn a_text_of_a_list_that_is_gone_stays_in_the_dialog(cx: &mut TestAppContext) {
        let (stage, _) = stage(cx, &[("Work", "9.9.9.9")]);
        let page = opened(&stage, "text-list-1");
        edit(&stage, IntelEdit::RemoveList { id: "list-1".into() });
        page.click("text-save");
        let why = "This list was removed meanwhile. Copy your text, and add it as a new list.";
        stage.until("the reason is there", || page.shows(why));
        page.click("text-cancel");
        closes(&stage);
    }

    #[gpui::test]
    fn duplicates_go_only_as_the_person_has_seen_them(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, &[("Work", "9.9.9.9\n9.9.9.9\n9.9.9.0/24\n1.1.1.1")]);
        assert!(main.shows("4\u{a0}entries"));
        let page = opened(&stage, "duplicates-list-1");
        stage.until("it says what would go", || page.shows("duplicates-remove"));
        assert_eq!(status(&stage).lists[0].counts.entries, 4, "nothing went yet");
        let id = String::from("list-1");
        let text = String::from("8.8.8.8\n8.8.8.8");
        edit(&stage, IntelEdit::SetText { id, text: text.clone() });
        page.click("duplicates-remove");
        stage.until("the list is another one now", || page.shows("duplicates-other"));
        assert_eq!(status(&stage).lists[0].text.as_ref(), Some(&text));
        assert!(page.shows("8.8.8.8 stands there more than once"));
        page.click("duplicates-remove");
        closes(&stage);
        assert_eq!(status(&stage).lists[0].counts.entries, 1);
        stage.until("the page shows it", || main.shows("1\u{a0}entry"));
        let page = opened(&stage, "duplicates-list-1");
        stage.until("there is nothing more", || page.shows("Close"));
        assert!(!page.shows("duplicates-remove"));
        page.click("duplicates-close");
        closes(&stage);
    }

    #[gpui::test]
    fn a_list_goes_only_after_the_question_and_only_that_one(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, &[("Work", "9.9.9.9"), ("Home", "1.1.1.1\n1.1.1.2")]);
        let page = opened(&stage, "remove-list-1");
        assert!(page.shows("Remove"));
        page.press("escape");
        closes(&stage);
        stage.rests();
        assert_eq!(status(&stage).lists.len(), 2);
        opened(&stage, "remove-list-1").click("remove");
        closes(&stage);
        stage.until("it is gone", || !main.shows("Work") && main.shows("Home"));
        assert_eq!(status(&stage).lists[0].name, "Home");
        // Another one that was removed elsewhere meanwhile: the page says so.
        let page = opened(&stage, "remove-list-2");
        edit(&stage, IntelEdit::RemoveList { id: "list-2".into() });
        page.click("remove");
        stage.until("the reason is there", || main.shows("lists-says"));
        main.click("dismiss");
        assert!(!main.shows("lists-says"));
    }

    #[gpui::test]
    fn a_list_gets_another_name_and_can_be_switched_off(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, &[("Work", "9.9.9.9"), ("Home", "1.1.1.1")]);
        let page = opened(&stage, "rename-list-1");
        page.press("secondary-a").type_text("Home");
        assert!(page.shows("rename-to-wrong"));
        page.press("enter");
        assert_eq!(status(&stage).lists[0].name, "Work");
        page.press("secondary-a").type_text("Office").press("enter");
        closes(&stage);
        stage.until("the new name is there", || main.shows("Office") && !main.shows("Work"));
        main.click("on-list-1");
        stage.until("it is off", || main.shows("Off"));
        let lists = status(&stage).lists;
        assert_eq!((lists[0].enabled, lists[1].enabled), (false, true));
    }

    /// The page still shows both switches on when another window has turned one off.
    #[gpui::test]
    fn a_switch_leaves_the_other_one_as_it_is_by_then(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, &[]);
        let mut switches = status(&stage).geo.switches;
        switches.own_location = false;
        edit(&stage, IntelEdit::SetSwitches { switches });
        main.click("online-databases");
        stage.until("it is off", || !status(&stage).geo.switches.location_databases);
        let now = status(&stage).geo.switches;
        assert!(!now.own_location && now.first_run_note_seen);
        // One that can't be saved is said.
        refuses_to_save(&stage);
        main.click("online-databases");
        stage.until("the reason is there", || main.shows("lists-says"));
        assert!(!status(&stage).geo.switches.location_databases);
    }

    /// A switch is off while its change is on its way. A look at it lets everything in first, so it never depends on how fast the agent was.
    #[gpui::test]
    fn a_look_at_a_switch_waits_for_its_change(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, &[]);
        main.click("online-databases");
        assert!(main.is_on("online-databases"));
        assert!(!status(&stage).geo.switches.location_databases);
    }

    /// An update can end while the page waits for an answer that the agent gave before. Without a second question the page would show the
    /// list as it was, for up to a minute.
    #[gpui::test]
    fn work_that_ends_while_an_answer_is_on_its_way_is_asked_for_once_more(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, &[("Work", "9.9.9.9")]);
        let held = stage.cx.update(crate::data::asked::hold::<super::super::Status>);
        main.click("online-databases");
        stage.until("the lists are asked for", || held.asked() > 0);
        stage.cx.run_until_parked();
        let before = held.asked();
        let shared = stage.agent.shared();
        shared.jobs.start(&shared, JobSpec::RebuildIntel).unwrap();
        stage.until("they are asked for once more", || held.asked() > before);
    }

    /// The agent has made the change, and the page doesn't know yet how the lists are now.
    #[gpui::test]
    fn what_was_changed_cannot_be_clicked_until_the_page_shows_it(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, &[("Work", "9.9.9.9")]);
        let is_asking = || stage.cx.update(|cx| Asked::<super::super::Status>::kept(cx).read(cx).is_asking());
        stage.until("the page is at rest", || !is_asking());
        let id = status(&stage).lists[0].id.clone();
        let online = ["online-databases".to_owned(), "online-place".to_owned()];
        let list = ["on", "rename", "remove"].map(|what| format!("{what}-{id}"));
        let (online, list) = (online.as_slice(), list.as_slice());
        let all_are = |all: &[String], on: bool| all.iter().all(|one| main.is_on(one) == on);
        let renames: &dyn Fn() = &|| {
            let dialog = opened(&stage, &format!("rename-{id}"));
            dialog.type_text("More").press("enter");
            closes(&stage);
        };
        let turns: &dyn Fn() = &|| {
            main.click("online-databases");
        };
        for (what, change, its, others) in [("a switch", turns, online, list), ("a dialog", renames, list, online)] {
            let are = |on: bool| all_are(its, on);
            let others_are_on = || all_are(others, true) && main.is_on("add-list") && main.is_on("edit-allow");
            assert!(are(true) && others_are_on(), "{what}");
            let held = stage.cx.update(crate::data::asked::hold::<super::super::Status>);
            change();
            stage.until("the change is made, and the lists are asked for", || held.asked() > 0);
            assert!(are(false), "{what}");
            assert!(others_are_on(), "{what} turns off only what it changes");
            drop(held);
            stage.until("they can be used again", || are(true));
            // No answer is an answer, too.
            let held = stage.cx.update(crate::data::asked::hold::<super::super::Status>);
            change();
            stage.until("the lists are asked for", || held.asked() > 0);
            assert!(are(false), "{what}");
            let fails = Err(crate::dto::CommandError::new(crate::dto::ErrorCode::Timeout, "late"));
            stage
                .cx
                .update(|cx| Asked::<super::super::Status>::kept(cx).update(cx, |read, cx| read.answer(fails, cx)));
            assert!(are(true), "{what}: nothing stays off");
            drop(held);
        }
    }

    #[gpui::test]
    fn a_damaged_file_is_named_and_lists_from_elsewhere_come_by_themselves(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, &[("Work", "9.9.9.9")]);
        assert!(!main.shows("lists-lost"));
        let file = stage.agent.shared().dirs.intel_lists();
        stage.agent_goes();
        stage.until("the lists are old", || main.shows("lists-above"));
        main.click_off("rename-list-1");
        stage.rests();
        assert!(dialog(&stage).is_none(), "nobody would save it");
        std::fs::write(&file, "{ nope").unwrap();
        stage.next_agent();
        stage.until("the page says what became of them", || {
            main.shows("lists-lost") && !main.shows("Work")
        });
        typed(&stage, "Home", "1.1.1.1");
        stage.later(EACH);
        stage.until("the new one is there", || main.shows("Home"));
        assert!(matches!(status(&stage).lists[0].source, ListSource::Manual));
    }

    fn holds(what: u8) {
        dyno_agent::jobs::HOLDS.store(what, std::sync::atomic::Ordering::SeqCst);
    }

    /// As the test was: the page is open and "Home" is typed, and only then what is held goes on.
    fn goes_on_after_home(cx: &TestAppContext, what: u8, waits_for_the_agent: bool) {
        holds(what);
        let stage = Stage::new(cx);
        let is_over = || {
            let all = stage.agent.shared().jobs.statuses();
            all.iter().any(|job| job.kind == JobKind::RebuildIntel.slug() && job.is_terminal())
        };
        if waits_for_the_agent {
            stage.until("the agent has prepared its lists", is_over);
        }
        stage.rests();
        typed(&stage, "Work", "9.9.9.9");
        let main = stage.main();
        main.resize(1200.0, 1600.0);
        main.click("lists");
        stage.until("the lists are there", || main.shows("What goes online"));
        typed(&stage, "Home", "1.1.1.1");
        let ended = listens(&stage);
        holds(0);
        stage.until("the windows have heard the end", || {
            !stage.cx.read(|cx| ended.read(cx).ids.is_empty())
        });
        stage.rests();
        assert!(!main.shows("Home"), "nothing has told the page yet");
    }

    #[gpui::test]
    fn red_the_first_work_ends_after_home(cx: &mut TestAppContext) {
        goes_on_after_home(cx, 1, false);
    }

    #[gpui::test]
    fn red_the_end_is_told_after_home(cx: &mut TestAppContext) {
        goes_on_after_home(cx, 2, true);
    }

    #[gpui::test]
    fn green_the_first_work_is_late(cx: &mut TestAppContext) {
        holds(1);
        let lets_go = std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(2));
            holds(0);
        });
        let (stage, main) = stage(cx, &[("Work", "9.9.9.9")]);
        lets_go.join().unwrap();
        typed(&stage, "Home", "1.1.1.1");
        stage.rests();
        assert!(!main.shows("Home"), "nothing has told the page yet");
    }

    #[gpui::test]
    fn green_the_end_is_told_late(cx: &mut TestAppContext) {
        holds(3);
        let (stage, main) = stage(cx, &[("Work", "9.9.9.9")]);
        typed(&stage, "Home", "1.1.1.1");
        stage.rests();
        assert!(!main.shows("Home"), "nothing has told the page yet");
    }

    /// The clock of the test stands still, so the page doesn't ask by itself here.
    #[gpui::test]
    fn what_a_job_has_done_is_there_at_its_end(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, &[("Work", "9.9.9.9")]);
        typed(&stage, "Home", "1.1.1.1");
        stage.rests();
        assert!(!main.shows("Home"), "nothing has told the page yet");
        let begun = stage.link().call(Request::StartJob {
            spec: JobSpec::RebuildIntel,
        });
        assert!(begun.is_ok(), "{begun:?}");
        stage.until("the new list is there", || main.shows("Home"));
    }
}
