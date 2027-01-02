//! Tests of the managed centre, ported from Debrief's `notification_centre` tests (without its sources and actions).

use super::centre::{NoticeAction, NoticeSeverity};
use super::*;
use crate::FakeClock;
use serde_json::json;

fn alert(n: u32) -> NewNotice {
    NewNotice::new(
        format!("live:spike:WEB0{n}"),
        "liveAlert",
        NoticeSeverity::Error,
        format!("ERROR spike on WEB0{n}"),
        NoticeScope::Project,
    )
}

#[test]
fn app_and_project_lists_are_kept_apart_and_saved_where_they_belong() {
    crate::tests::capture_logs();
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("notifications.json");
    let clock = Arc::new(FakeClock::default());
    let c = NotificationCentre::new(Some(file.clone()), clock.clone());
    c.post(Some("main"), alert(1));
    clock.advance_ms(10);
    c.post(Some("main"), alert(1));
    c.post(Some("w-2"), alert(2));
    let update = c.post(
        Some("main"),
        NewNotice::new(
            "update:2.0",
            "update",
            NoticeSeverity::Info,
            "Version 2.0 is available",
            NoticeScope::App,
        )
        .primary(NoticeAction::new("installUpdate")),
    );
    c.post(
        None,
        NewNotice::new(
            "job:model",
            "job",
            NoticeSeverity::Success,
            "Model downloaded",
            NoticeScope::Project,
        ),
    );
    let main = c.snapshot("main");
    assert_eq!(
        main.notices.len(),
        3,
        "its project message and the two app messages"
    );
    assert_eq!(main.unread, 3);
    assert_eq!(
        main.notices
            .iter()
            .find(|n| n.source.as_str() == "liveAlert")
            .unwrap()
            .count,
        2
    );
    assert_eq!(c.snapshot("w-2").notices.len(), 3);
    // App messages are in the data file; project ones are not.
    assert!(c.flush());
    let saved = persist::AppFile::new(&file).load();
    assert_eq!(saved.len(), 2);
    assert!(saved.iter().all(|n| n.scope == NoticeScope::App));
    assert!(
        c.mark_read("main", update.notice.id),
        "app messages are reachable from any window"
    );
    assert_eq!(c.snapshot("w-2").unread, 2);
    assert_eq!(c.mark_all_read("main"), 2);
    assert_eq!(c.mark_all_read("main"), 0);
    assert!(c.flush());
    assert!(persist::AppFile::new(&file).load().iter().all(|n| n.read));
    assert!(c.dismiss("w-2", update.notice.id));
    assert!(!c.dismiss("w-2", update.notice.id));
    assert!(!c.mark_read("main", NoticeId(999)));
    assert!(c.flush());
    // A restart reads the app file back, with fresh ids after the saved ones.
    let again = NotificationCentre::new(Some(file), clock);
    assert_eq!(again.snapshot("main").notices.len(), 1);
    assert!(again.post(None, alert(3)).notice.id.0 > update.notice.id.0);
}

#[test]
fn a_once_message_posted_again_is_not_saved_or_logged_again() {
    let c = NotificationCentre::new(None, Arc::new(FakeClock::default()));
    let offer = || {
        NewNotice::new(
            "update:3",
            "update",
            NoticeSeverity::Info,
            "Version 3",
            NoticeScope::App,
        )
        .once()
    };
    assert!(!c.post(None, offer()).unchanged);
    assert!(c.post(None, offer()).unchanged);
    assert_eq!(c.snapshot("main").notices[0].count, 1);
    assert!(c.flush(), "in memory: nothing to write");
}

#[test]
fn a_resolved_cause_goes_from_every_list() {
    let c = NotificationCentre::new(None, Arc::new(FakeClock::default()));
    let health = |scope| {
        NewNotice::new(
            "health:store",
            "health",
            NoticeSeverity::Error,
            "stopped",
            scope,
        )
    };
    c.post(Some("main"), health(NoticeScope::Project));
    c.post(Some("w-2"), health(NoticeScope::Project));
    assert!(c.resolve("health:store"));
    assert!(c.snapshot("main").notices.is_empty() && c.snapshot("w-2").notices.is_empty());
    c.post(None, health(NoticeScope::App));
    assert!(c.resolve("health:store"));
    assert!(!c.resolve("health:store"), "nothing left");
}

#[test]
fn project_records_round_trip_and_damage_gives_an_empty_list() {
    let c = NotificationCentre::with_caps(
        None,
        Arc::new(FakeClock::default()),
        Caps { app: 5, project: 5 },
    );
    c.post(Some("main"), alert(1));
    assert!(
        c.mark_read("main", c.snapshot("main").notices[0].id),
        "a project message"
    );
    let record = serde_json::to_value(c.record("main")).unwrap();
    assert_eq!(record["version"], 1);
    assert_eq!(c.restore("w-2", Some(&record)), None);
    let restored = c.snapshot("w-2");
    assert_eq!(restored.notices[0].link.window.as_deref(), Some("w-2"));
    assert_ne!(
        restored.notices[0].id,
        c.snapshot("main").notices[0].id,
        "renumbered"
    );
    assert!(
        c.restore("w-2", Some(&json!({"version": "x"})))
            .unwrap()
            .contains("damaged")
    );
    assert!(c.snapshot("w-2").notices.is_empty());
    c.forget_window("main");
    assert!(c.record("main").notices.is_empty());
    assert_eq!(
        Caps::default(),
        Caps {
            app: APP_CAP,
            project: PROJECT_CAP
        }
    );
}

#[test]
fn a_clicked_os_notification_opens_its_message_once_and_only_soon_after() {
    let clock = Arc::new(FakeClock::default());
    let c = NotificationCentre::new(None, clock.clone());
    c.note_shown(NoticeId(4), Some("main"));
    assert_eq!(
        c.take_pending(),
        Some((NoticeId(4), Some("main".to_string())))
    );
    assert_eq!(c.take_pending(), None, "once");
    c.note_shown(NoticeId(5), None);
    clock.advance_ms(OPEN_WITHIN_MS as u64 + 1);
    assert_eq!(c.take_pending(), None, "too late: an ordinary focus");
}

#[test]
fn a_file_that_cannot_be_written_is_logged_and_the_list_keeps_working() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("blocked"), "a file").unwrap();
    let c = NotificationCentre::new(
        Some(tmp.path().join("blocked/notifications.json")),
        Arc::new(FakeClock::default()),
    );
    c.post(None, alert(1));
    assert!(c.flush());
    assert_eq!(c.snapshot("main").notices.len(), 1);
}

#[test]
fn the_events_are_spelled_like_the_ui() {
    let c = NotificationCentre::new(None, Arc::new(FakeClock::default()));
    let posted = c.post(Some("main"), alert(1)).notice;
    let event = NoticesEvent {
        snapshot: c.snapshot("main"),
        posted: Some(posted),
    };
    let v = serde_json::to_value(&event).unwrap();
    assert_eq!(v["unread"], 1);
    assert_eq!(v["revision"], 1);
    assert_eq!(v["notices"].as_array().unwrap().len(), 1);
    assert_eq!(v["posted"]["count"], 1);
    let restored = serde_json::to_value(RestoredNotices {
        snapshot: c.snapshot("w-9"),
        warning: Some("w".into()),
    })
    .unwrap();
    assert_eq!(
        restored,
        json!({"snapshot": {"revision": 1, "notices": [], "unread": 0}, "warning": "w"})
    );
}

#[test]
fn a_poisoned_centre_keeps_working() {
    let c = NotificationCentre::new(None, Arc::new(FakeClock::default()));
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _a = c.app.lock().unwrap();
        let _p = c.projects.lock().unwrap();
        let _o = c.pending.lock().unwrap();
        panic!("poison the centre");
    }));
    assert!(c.app.is_poisoned() && c.projects.is_poisoned() && c.pending.is_poisoned());
    c.post(Some("main"), alert(1));
    c.note_shown(NoticeId(1), None);
    assert_eq!(c.snapshot("main").notices.len(), 1);
    assert!(c.take_pending().is_some());
}

#[test]
fn every_change_of_any_list_raises_the_revision_and_nothing_else_does() {
    let clock = Arc::new(FakeClock::default());
    let c = NotificationCentre::new(None, clock.clone());
    let rev = |c: &NotificationCentre| c.snapshot("main").revision;
    assert_eq!(rev(&c), 0);
    let first = c.post(Some("main"), alert(1)).notice;
    assert_eq!(rev(&c), 1, "a project post");
    let app = NewNotice::new(
        "update:2.0",
        "update",
        NoticeSeverity::Info,
        "Version 2.0",
        NoticeScope::App,
    );
    c.post(None, app);
    assert_eq!(rev(&c), 2, "an app post");
    // A once message posted again changes nothing.
    let once = NewNotice::new(
        "tip:1",
        "tip",
        NoticeSeverity::Info,
        "A tip",
        NoticeScope::App,
    )
    .once();
    c.post(None, once.clone());
    let before = rev(&c);
    c.post(None, once);
    assert_eq!(rev(&c), before, "an unchanged post");
    assert!(c.mark_read("main", first.id));
    assert_eq!(rev(&c), before + 1, "marked read (project list)");
    assert!(!c.mark_read("main", NoticeId(999)));
    assert!(!c.dismiss("main", NoticeId(999)));
    assert!(!c.resolve("nothing:here"));
    assert_eq!(rev(&c), before + 1, "nothing found, nothing changed");
    assert!(c.mark_all_read("main") > 0);
    assert_eq!(rev(&c), before + 2);
    assert_eq!(c.mark_all_read("main"), 0);
    assert_eq!(rev(&c), before + 2, "nothing unread");
    assert!(c.resolve("live:spike:WEB01"));
    assert_eq!(rev(&c), before + 3, "resolved in a project list");
    assert!(c.resolve("update:2.0"));
    assert_eq!(rev(&c), before + 4, "resolved in the app list");
    let tip = c.snapshot("main").notices[0].id;
    assert!(c.dismiss("main", tip));
    assert_eq!(rev(&c), before + 5, "dismissed (app list)");
    assert!(c.restore("w-2", None).is_none());
    assert_eq!(rev(&c), before + 6, "restored");
    c.forget_window("w-2");
    assert_eq!(rev(&c), before + 7, "forgotten");
    c.forget_window("w-9");
    assert_eq!(rev(&c), before + 7, "an unknown window");
    // Every window reads the same counter.
    assert_eq!(c.snapshot("w-3").revision, before + 7);
}

#[test]
fn dismissals_survive_a_restart_and_dismiss_all_is_app_wide_for_the_window() {
    crate::tests::capture_logs();
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("notifications.json");
    let clock = Arc::new(FakeClock::default());
    let c = NotificationCentre::new(Some(file.clone()), clock.clone());
    let app_msg = |tag: &str| {
        NewNotice::new(
            format!("update:{tag}"),
            "update",
            NoticeSeverity::Info,
            tag,
            NoticeScope::App,
        )
    };
    let a = c.post(Some("main"), app_msg("a")).notice.id;
    let b = c.post(Some("main"), app_msg("b")).notice.id;
    let d = c.post(Some("main"), app_msg("d")).notice.id;
    c.post(Some("main"), alert(1));
    let other = c.post(Some("w-2"), alert(2)).notice.id;
    assert_eq!(c.dismiss_many("main", &[a, NoticeId(999)]), 1);
    assert!(c.flush());
    let again = NotificationCentre::new(Some(file.clone()), clock.clone());
    let ids: Vec<_> = again
        .snapshot("main")
        .notices
        .iter()
        .map(|n| n.id)
        .collect();
    assert!(
        !ids.contains(&a) && ids.contains(&b) && ids.contains(&d),
        "the dismissed message stays gone"
    );
    // "Delete all" from one window removes the app list for every window, but not another window's project messages.
    let seen = c
        .snapshot("main")
        .notices
        .iter()
        .map(|n| n.id)
        .max()
        .unwrap();
    let rev = c.snapshot("main").revision;
    assert_eq!(
        c.dismiss_all("main", |n| n.id <= seen),
        3,
        "two app messages and main's own"
    );
    assert_eq!(c.snapshot("main").revision, rev + 1);
    assert_eq!(c.dismiss_all("main", |n| n.id <= seen), 0);
    assert_eq!(
        c.snapshot("main").revision,
        rev + 1,
        "nothing removed, nothing changed"
    );
    assert_eq!(c.snapshot("w-2").notices.len(), 1);
    assert_eq!(c.snapshot("w-2").notices[0].id, other);
    assert!(c.flush());
    let restarted = NotificationCentre::new(Some(file), clock);
    assert!(
        restarted.snapshot("main").notices.is_empty(),
        "the app list stays empty after a restart"
    );
}

#[test]
fn what_dismiss_all_took_can_be_put_back_once() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("notifications.json");
    let clock = Arc::new(FakeClock::default());
    let c = NotificationCentre::new(Some(file.clone()), clock.clone());
    let own = |n| {
        let mut own = alert(n);
        own.scope = NoticeScope::App;
        own
    };
    let post = |n| c.post(Some("main"), own(n)).notice.id;
    let first = post(1);
    c.post(Some("main"), alert(2));
    let (over, last) = (post(3), post(4));
    assert_eq!(c.put_back("main"), 0, "nothing was removed");
    assert_eq!(c.dismiss_all("main", |n| n.id <= last), 4);
    assert!(!c.resolve(&own(3).cause), "it is in no list");
    let again = post(4);
    assert_eq!(c.put_back("w-2"), 0, "another window removed nothing");
    let before = c.snapshot("main").revision;
    assert_eq!(c.put_back("main"), 2);
    let shown = c.snapshot("main");
    assert_eq!(shown.revision, before + 1);
    let ids: Vec<_> = shown.notices.iter().map(|n| n.id).collect();
    assert!(ids.contains(&first) && ids.contains(&again), "{ids:?}");
    assert!(
        !ids.contains(&over) && !ids.contains(&last) && ids.len() == 3,
        "{ids:?}"
    );
    assert_eq!(c.put_back("main"), 0, "only once");
    assert!(c.flush());
    let restarted = NotificationCentre::new(Some(file), clock);
    assert_eq!(
        restarted.snapshot("main").notices.len(),
        2,
        "the app list is saved again"
    );
}

/// A centre on `file`, which then gets a message and saves it. What the logs said is in [`crate::tests::logged`].
fn saved_over(file: &std::path::Path) {
    crate::tests::capture_logs();
    let c = NotificationCentre::new(Some(file.to_path_buf()), Arc::new(FakeClock::default()));
    assert!(
        c.snapshot("main").notices.is_empty(),
        "{} can't be used",
        file.display()
    );
    c.post(
        None,
        NewNotice::new(
            "session:crash",
            "session",
            NoticeSeverity::Warning,
            "The app did not close properly",
            NoticeScope::App,
        ),
    );
    assert!(c.flush());
}

#[test]
fn a_damaged_messages_file_is_kept_beside_the_new_one() {
    for damaged in ["{ damaged".to_string(), " ".repeat(4 * 1024 * 1024 + 1)] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notifications.json");
        std::fs::write(&file, &damaged).unwrap();
        saved_over(&file);
        let texts: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .collect();
        assert!(
            texts.contains(&damaged),
            "the damaged one ({} bytes) is gone, {} files are left",
            damaged.len(),
            texts.len()
        );
        let new = std::fs::read_to_string(&file).unwrap();
        assert!(new.contains("session:crash"), "the new one is written");
    }
}

#[test]
fn a_messages_file_that_is_newer_or_cannot_be_read_stays_as_it_is_and_the_save_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let newer = dir.path().join("newer.json");
    let text = r#"{"version":9,"notices":[{"written":"another way"}]}"#;
    std::fs::write(&newer, text).unwrap();
    saved_over(&newer);
    assert_eq!(std::fs::read_to_string(&newer).unwrap(), text);
    assert!(crate::tests::logged(
        log::Level::Warn,
        "newer.json was written by a newer version of the app"
    ));
    // Nobody can read a folder as a file, an administrator neither.
    let folder = dir.path().join("folder.json");
    std::fs::create_dir(&folder).unwrap();
    saved_over(&folder);
    assert!(folder.metadata().unwrap().is_dir());
    assert!(crate::tests::logged(
        log::Level::Warn,
        "it could not be read (it is not a file)"
    ));
}

/// As the version before this one wrote it, in one line, with one damaged message.
#[test]
fn a_messages_file_as_it_is_written_today_reads_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("notifications.json");
    let text = r#"{"version":1,"notices":[{"id":7,"source":"update","severity":"info","title":"Version 1.2 is available","body":"","code":null,"at":5,"firstAt":5,"count":1,"read":true,"primary":{"type":"installUpdate"},"secondary":null,"tertiary":null,"link":{"window":null,"jobId":null,"path":null},"cause":"update:1.2","scope":"app"},{"id":8}]}"#;
    std::fs::write(&file, text).unwrap();
    let c = NotificationCentre::new(Some(file), Arc::new(FakeClock::default()));
    let list = c.snapshot("main").notices;
    assert_eq!(list.len(), 1, "the damaged one alone is left out");
    let n = &list[0];
    assert_eq!((n.id, n.at, n.count, n.read), (NoticeId(7), 5, 1, true));
    assert_eq!(
        (n.title.shown(), n.cause.as_str()),
        ("Version 1.2 is available", "update:1.2")
    );
    assert_eq!(n.primary, Some(NoticeAction::new("installUpdate")));
}

#[test]
fn each_window_takes_back_its_own_and_all_counts_every_list() {
    let c = NotificationCentre::new(None, Arc::new(FakeClock::at_wall_ms(5_000)));
    let of = |cause: &str, window: &str| {
        let new = NewNotice::new(
            cause,
            "app",
            NoticeSeverity::Info,
            cause,
            NoticeScope::Project,
        );
        c.post(Some(window), new).notice
    };
    let (a, b) = (of("a", "main"), of("b", "w-2"));
    assert_eq!(
        (a.scope, a.link.window.as_deref()),
        (NoticeScope::Project, Some("main"))
    );
    assert_eq!(c.all().len(), 2);
    c.dismiss_all("main", |n| n.id <= a.id);
    c.dismiss_all("w-2", |n| n.id <= b.id);
    assert!(c.all().is_empty());
    assert_eq!([c.put_back("main"), c.put_back("w-2")], [1, 1]);
    // What a closed window removed goes with it.
    c.dismiss_all("w-2", |n| n.id <= b.id);
    c.forget_window("w-2");
    assert_eq!(c.put_back("w-2"), 0);
}
