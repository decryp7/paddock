//! Live tail and restore on the store: appended lines are read again into new segments (and searchable),
//! new files under an opened folder are picked up, a truncated file is read from its start, and a saved
//! workspace state imports its roots without the files it removed.

use crate::common;

use common::{store_with, TempDir};
use debrief_core::api::WorkspaceState;
use debrief_core::ingest::ProblemKind;
use debrief_core::ports::in_logs::{in_logs, InLogs};
use debrief_core::ports::{Diagnostics, Ingest, Query, ReadQuery, Search, SearchRequest, Tail, TailAppend, TailRead, WhoWrote};
use debrief_core::Profile;
use debrief_store_duck::DuckStore;
use std::io::Write;
use std::time::Duration;

fn append(path: &std::path::Path, text: &str) {
    let mut f = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

/// Each program that wrote, as "name new read".
fn writers(r: &TailAppend) -> Vec<String> {
    match &r.wrote {
        WhoWrote::Programs { programs, .. } => {
            assert!(programs.is_complete());
            let of = programs.parts().0.iter().map(|w| format!("{} {} {}", w.who, w.new, w.read));
            of.collect()
        }
        WhoWrote::Nobody => vec![],
        WhoWrote::NotKnown { why } => panic!("{why}"),
    }
}

/// 2380: whom the events of a refresh are from says the store, whatever stands on their clocks.
#[test]
fn a_refresh_says_whom_its_events_are_from() {
    let event = |day: u32, second: u32, who: &str| {
        format!("{{\"@t\":\"2026-10-{day}T10:00:{second:02}Z\",\"@m\":\"m{second}\",\"MachineName\":\"{who}\"}}")
    };
    let lines = |of: &[(u32, u32, &str)]| of.iter().map(|(d, s, who)| event(*d, *s, who) + "\n").collect::<String>();
    let document = |of: &[(u32, u32, &str)]| {
        format!(
            "[{}]",
            of.iter().map(|(d, s, who)| event(*d, *s, who)).collect::<Vec<_>>().join(",")
        )
    };
    let logs = TempDir::new("writers-logs");
    let (a, doc, c) = (logs.0.join("a.clef"), logs.0.join("doc.json"), logs.0.join("c.clef"));
    std::fs::write(&a, lines(&[(14, 1, "A"), (14, 2, "B")])).unwrap();
    std::fs::write(&doc, document(&[(14, 1, "D"), (14, 2, "D"), (14, 3, "E")])).unwrap();
    let dir = TempDir::new("writers-store");
    let profile = Profile::from_toml("[instance]\nkey = [\"MachineName\"]\n").unwrap();
    let (store, _) = store_with(&dir, profile, std::slice::from_ref(&logs.0)).unwrap();
    let refresh = |path: &std::path::PathBuf| store.append_tail(std::slice::from_ref(path)).unwrap();
    // A clock that is set back, and one that is a day ahead.
    append(&a, &lines(&[(13, 1, "A"), (15, 1, "A"), (14, 3, "B")]));
    assert_eq!(writers(&refresh(&a)), ["A 2 0", "B 1 0"]);
    // A file that is read again whole, and dropped its oldest event.
    std::fs::write(&doc, document(&[(14, 2, "D"), (14, 3, "E"), (14, 4, "D"), (14, 5, "D")])).unwrap();
    let r = refresh(&doc);
    assert_eq!((r.reimported.len(), r.appended), (1, 4), "{r:?}");
    assert_eq!(writers(&r), ["D 2 0"]);
    // The same event once more, and the file is as long as before.
    std::fs::write(&doc, document(&[(14, 3, "E"), (14, 3, "E"), (14, 4, "D"), (14, 5, "D")])).unwrap();
    assert_eq!(writers(&refresh(&doc)), ["E 1 0"]);
    // A new file, and one that begins anew.
    std::fs::write(&c, lines(&[(14, 5, "C"), (14, 6, "C")])).unwrap();
    assert_eq!(writers(&refresh(&c)), ["C 0 2"]);
    std::fs::write(&a, lines(&[(14, 9, "A")])).unwrap();
    assert_eq!(writers(&refresh(&a)), ["A 0 1"]);
    assert_eq!(refresh(&a).wrote, WhoWrote::Nobody);
}

/// 2393: a file that is read whole is not read again because a file beside it changed.
#[test]
fn a_file_read_whole_is_left_alone_while_only_its_neighbour_changes() {
    let logs = TempDir::new("beside-logs");
    let (a, doc) = (logs.0.join("a.log"), logs.0.join("doc.json"));
    let document = |messages: &[&str]| {
        let events = messages
            .iter()
            .map(|m| format!("{{\"@t\":\"2026-10-14T10:00:00Z\",\"@m\":\"{m}\"}}"));
        format!("[{}]", events.collect::<Vec<_>>().join(","))
    };
    let write = |messages: &[&str], minutes_ago: u64| {
        std::fs::write(&doc, document(messages)).unwrap();
        let file = std::fs::File::options().write(true).open(&doc).unwrap();
        file.set_modified(std::time::SystemTime::now() - Duration::from_secs(60 * minutes_ago))
            .unwrap();
    };
    std::fs::write(&a, "2026-10-14 10:00:00 INFO first\n").unwrap();
    write(&["one"], 9);
    let dir = TempDir::new("beside-store");
    let (store, _) = store_with(&dir, Profile::default_profile(), std::slice::from_ref(&logs.0)).unwrap();
    let folder = || store.append_tail(std::slice::from_ref(&logs.0)).unwrap().reimported.len();
    write(&["one", "two"], 8);
    assert_eq!(folder(), 1, "it grew");
    append(&a, "2026-10-14 10:00:01 INFO second\n");
    assert_eq!(folder(), 0, "only its neighbour changed");
    write(&["one", "six"], 7);
    assert_eq!(folder(), 1, "as long as before, and written later");
    // Whoever names the file itself has seen it change.
    let named = store.append_tail(std::slice::from_ref(&doc)).unwrap();
    assert_eq!(named.reimported.len(), 1);
}

#[test]
fn appended_lines_new_files_and_truncation_are_followed() {
    let logs = TempDir::new("tail-logs");
    let a = logs.0.join("a.log");
    std::fs::write(&a, "2026-10-14 10:00:00 INFO first\n").unwrap();
    let dir = TempDir::new("tail-store");
    let (store, _) = store_with(&dir, Profile::default_profile(), std::slice::from_ref(&logs.0)).unwrap();
    assert_eq!(store.summary().unwrap().total, 1);
    let first_id = store.read(&ReadQuery::first(Default::default(), 5)).unwrap().rows[0].id;

    // Plain text events may continue on the next lines: the last one is held back until the file is idle.
    append(
        &a,
        "2026-10-14 10:00:01 ERROR second with zebrafish\n2026-10-14 10:00:02 INFO third\n",
    );
    let r = store.append_tail(std::slice::from_ref(&a)).unwrap();
    assert_eq!((r.appended, r.held.len()), (1, 1), "{r:?}");
    assert_eq!(store.summary().unwrap().total, 2);
    // Naming the file again does not write the held event (the file may still be growing); asking for the held
    // events (no paths, after the caller waited for the file to stop growing) does.
    let again = store.append_tail(std::slice::from_ref(&a)).unwrap();
    assert_eq!((again.appended, again.held.len()), (0, 1), "{again:?}");
    let r = store.append_tail(&[]).unwrap();
    assert_eq!((r.appended, r.held.len()), (1, 0), "{r:?}");
    assert_eq!(store.summary().unwrap().total, 3);
    // Ids are stable: the first event kept its id; positions follow the new events.
    let page = store.read(&ReadQuery::first(Default::default(), 10)).unwrap();
    assert_eq!(page.rows[0].id, first_id);
    assert_eq!(
        page.rows.iter().map(|r| r.message.as_str()).collect::<Vec<_>>(),
        ["first", "second with zebrafish", "third"]
    );
    assert_eq!(store.positioned().unwrap(), 3);
    store.wait_for_index(Duration::from_secs(60)).unwrap();
    let hits = store
        .search(&SearchRequest {
            text: "zebrafish".into(),
            limit: 5,
        })
        .unwrap();
    assert_eq!(hits.parts().0.len(), 1, "appended events are searchable");

    // The file's tail state.
    let files = store.tail_files().unwrap().into_parts().0;
    assert_eq!(files.len(), 1);
    assert_eq!(
        (files[0].read, files[0].lines, files[0].offset == files[0].size),
        (TailRead::Append, 3, true)
    );
    assert!(files[0].changed_ms.is_some());

    // A new file in the opened folder.
    let b = logs.0.join("b.log");
    std::fs::write(&b, "2026-10-14 10:00:03 WARN fourth\n").unwrap();
    let r = store.append_tail(std::slice::from_ref(&b)).unwrap();
    assert_eq!((r.appended, r.added.len()), (1, 1), "{r:?}");
    assert_eq!(store.summary().unwrap().sources.len(), 2);

    // A file that disappeared keeps its events.
    std::fs::remove_file(&b).unwrap();
    let r = store.append_tail(std::slice::from_ref(&b)).unwrap();
    assert_eq!((r.deleted.len(), r.appended), (1, 0));
    assert_eq!(store.summary().unwrap().total, 4);

    // Truncated (copy-truncate rotation): read again from its start as a new source.
    let old_source = store
        .summary()
        .unwrap()
        .sources
        .iter()
        .find(|s| s.path.ends_with("a.log"))
        .unwrap()
        .id;
    std::fs::write(&a, "2026-10-14 11:00:00 INFO fresh\n").unwrap();
    let r = store.append_tail(std::slice::from_ref(&a)).unwrap();
    assert_eq!((r.truncated.len(), r.appended), (1, 1), "{r:?}");
    assert_ne!(r.truncated[0], old_source);
    assert_eq!(
        store.summary().unwrap().total,
        2,
        "a's three events were replaced by its one (and b's stays)"
    );

    // Nothing changed: nothing added.
    assert!(store.append_tail(&[]).unwrap().is_empty());
}

#[test]
fn a_saved_state_is_restored_without_its_removed_files() {
    let logs = TempDir::new("restore-logs");
    std::fs::write(logs.0.join("a.log"), "2026-10-14 10:00:00 INFO a\n").unwrap();
    std::fs::write(logs.0.join("b.log"), "2026-10-14 10:00:00 INFO b\n2026-10-14 10:00:01 INFO b2\n").unwrap();
    let dir = TempDir::new("restore-store");
    let (store, _) = store_with(&dir, Profile::default_profile(), &[]).unwrap();
    let removed = std::fs::canonicalize(logs.0.join("b.log")).unwrap();
    let state = WorkspaceState {
        roots: vec![logs.0.to_string_lossy().into_owned()],
        removed: vec![removed.to_string_lossy().into_owned()],
        offsets: Default::default(),
    };
    store.restore(&state).unwrap().wait().unwrap();
    let s = store.summary().unwrap();
    assert_eq!((s.total, s.sources.len()), (1, 1));
}

fn clef(n: u32) -> String {
    format!("{{\"@t\":\"2026-10-14T10:00:{n:02}Z\",\"@m\":\"event {n}\",\"@l\":\"Information\"}}\n")
}

/// A file that can't be read at the moment is not a deleted one: its events stay, the answer is "not known" with the reason, and the next
/// refresh that can read it goes on by itself. In the place of the file stands first a folder, which opens but can't be read, and then a
/// link to itself, of which the system can't say what it is.
#[cfg(unix)]
#[test]
fn planted_gone_any() {
    a_followed_file_that_cannot_be_read_is_no_deleted_one();
}

#[test]
fn planted_not_retried() {
    a_followed_file_that_cannot_be_read_is_no_deleted_one();
}

#[test]
fn planted_not_asked() {
    a_followed_file_that_cannot_be_read_is_no_deleted_one();
}

#[test]
fn planted_gone_noted() {
    a_followed_file_that_cannot_be_read_is_no_deleted_one();
}

#[test]
fn planted_note_forgotten() {
    a_followed_file_that_cannot_be_read_is_no_deleted_one();
}

#[test]
fn a_followed_file_that_cannot_be_read_is_no_deleted_one() {
    let logs = TempDir::new("unreadable-logs");
    let folder = std::fs::canonicalize(&logs.0).unwrap();
    let (a, aside) = (folder.join("a.clef"), folder.join("aside"));
    std::fs::write(&a, clef(0)).unwrap();
    let dir = TempDir::new("unreadable-store");
    let (store, _) = store_with(&dir, Profile::default_profile(), std::slice::from_ref(&logs.0)).unwrap();
    std::fs::rename(&a, &aside).unwrap();
    // As many names as a folder needs to be longer than the file, on every file system.
    let busy = folder.join("busy");
    std::fs::create_dir(&busy).unwrap();
    for n in 0..40 {
        std::fs::write(busy.join(format!("{n}-{}", "n".repeat(100))), "").unwrap();
    }
    std::os::unix::fs::symlink("a.clef", folder.join("loop")).unwrap();
    for (n, stand_in) in [(1, "busy"), (2, "loop")] {
        std::fs::rename(folder.join(stand_in), &a).unwrap();
        let r = store.append_tail(std::slice::from_ref(&a)).unwrap();
        assert_eq!(
            (r.deleted.len(), r.reimported.len(), r.truncated.len()),
            (0, 0, 0),
            "{stand_in}: {r:?}"
        );
        let s = store.summary().unwrap();
        assert_eq!((s.total, s.sources.len()), (n, 1), "{stand_in}: its events stay");
        let [note] = &s.unrecognized[..] else {
            panic!("{stand_in}: {:?}", s.unrecognized)
        };
        assert!(
            note.name == "a.clef" && note.reason.starts_with("the file can't be read at the moment"),
            "{note:?}"
        );
        assert!(matches!(in_logs(&store, "nothing of this"), InLogs::NotKnown(_)), "{stand_in}");
        // The file is back with one line more. Nothing names it: a file with such a note is looked at each time.
        std::fs::rename(&a, folder.join(stand_in)).unwrap();
        append(&aside, &clef(n as u32));
        std::fs::rename(&aside, &a).unwrap();
        store.append_tail(&[]).unwrap();
        let s = store.summary().unwrap();
        assert_eq!((s.total, s.unrecognized.len()), (n + 1, 0), "{stand_in}: {:?}", s.unrecognized);
        assert!(matches!(in_logs(&store, "nothing of this"), InLogs::NotInLogs(_)), "{stand_in}");
        std::fs::rename(&a, &aside).unwrap();
    }
    // One that is really gone afterwards keeps no note.
    std::fs::rename(&busy, &a).unwrap();
    store.append_tail(std::slice::from_ref(&a)).unwrap();
    drop(store);
    let store = DuckStore::open(&dir.0, Profile::default_profile(), debrief_core::PluginRegistry::new()).unwrap();
    assert_eq!(store.summary().unwrap().unrecognized.len(), 1, "also after opening the store again");
    std::fs::rename(&a, &busy).unwrap();
    let r = store.append_tail(&[]).unwrap();
    assert_eq!((r.deleted.len(), store.summary().unwrap().unrecognized.len()), (1, 0), "{r:?}");
}

/// The last line may go on, so it is not among the events yet. Until then nobody says that it is in no log.
#[test]
fn planted_held_unsaid() {
    a_line_that_is_held_back_is_not_known_yet();
}

#[test]
fn a_line_that_is_held_back_is_not_known_yet() {
    let logs = TempDir::new("held-logs");
    let a = logs.0.join("a.log");
    std::fs::write(&a, "2026-10-14 10:00:00 INFO first\n").unwrap();
    let dir = TempDir::new("held-store");
    let (store, _) = store_with(&dir, Profile::default_profile(), std::slice::from_ref(&logs.0)).unwrap();
    append(&a, "2026-10-14 10:00:01 INFO second\n2026-10-14 10:00:02 INFO third\n");
    let r = store.append_tail(std::slice::from_ref(&a)).unwrap();
    assert_eq!(r.held.len(), 1, "{r:?}");
    assert!(matches!(in_logs(&store, "second"), InLogs::Found));
    match in_logs(&store, "third") {
        InLogs::NotKnown(why) => assert!(why.contains("held back until it is sure"), "{why}"),
        other => panic!("{other:?}"),
    }
    store.append_tail(&[]).unwrap();
    assert!(matches!(in_logs(&store, "third"), InLogs::Found));
    assert!(matches!(in_logs(&store, "nothing of this"), InLogs::NotInLogs(_)));
}

/// A folder that can't be listed is a file not read, also after the store was opened again. A name that no system takes stands for a
/// folder without rights: an administrator may list those.
#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_listed_is_known_as_not_read() {
    let logs = TempDir::new("unlisted-logs");
    std::fs::write(logs.0.join("a.clef"), clef(0)).unwrap();
    let dir = TempDir::new("unlisted-store");
    let (store, _) = store_with(&dir, Profile::default_profile(), std::slice::from_ref(&logs.0)).unwrap();
    assert!(matches!(in_logs(&store, "nothing of this"), InLogs::NotInLogs(_)));
    let refused = logs.0.join("x".repeat(300));
    let version = || store.read(&ReadQuery::first(Default::default(), 1)).unwrap().version;
    store.append_tail(std::slice::from_ref(&refused)).unwrap();
    let after = version();
    // Told once, and the next look that finds the same changes nothing.
    store.append_tail(std::slice::from_ref(&refused)).unwrap();
    assert_eq!(version(), after);
    let check = |store: &DuckStore| {
        let unread = store.summary().unwrap().unrecognized;
        let [folder] = &unread[..] else { panic!("{unread:?}") };
        assert!(
            folder.unlisted && folder.reason.starts_with("the folder can't be listed"),
            "{folder:?}"
        );
        match in_logs(store, "nothing of this") {
            InLogs::NotKnown(why) => assert!(why.contains("files that were not read: 1"), "{why}"),
            other => panic!("{other:?}"),
        }
    };
    check(&store);
    drop(store);
    check(&DuckStore::open(&dir.0, Profile::default_profile(), debrief_core::PluginRegistry::new()).unwrap());
}

#[test]
fn events_of_one_line_are_not_held_back_and_a_file_opened_at_its_end_follows_from_there() {
    let logs = TempDir::new("tail-end-logs");
    let a = logs.0.join("a.clef");
    std::fs::write(&a, format!("{}{}", clef(0), clef(1))).unwrap();
    let dir = TempDir::new("tail-end-store");
    let (store, _) = store_with(&dir, Profile::default_profile(), &[]).unwrap();
    // Opened at its end: the source is there, with no events yet.
    let report = store.open_at_end(std::slice::from_ref(&logs.0)).unwrap().wait().unwrap();
    assert_eq!((report.events, report.sources.len()), (0, 1));
    let s = store.summary().unwrap();
    assert_eq!((s.total, s.sources.len()), (0, 1));
    let files = store.tail_files().unwrap().into_parts().0;
    assert_eq!(
        (files[0].read, files[0].lines, files[0].offset),
        (TailRead::Append, 2, std::fs::metadata(&a).unwrap().len())
    );
    assert_eq!(files[0].note.as_deref(), Some("opened at its end"));
    // What stood in it before is not read, and the store says so.
    let problems = store.problems().unwrap().into_parts().0;
    let left_out: Vec<_> = problems.iter().map(|p| (p.kind, p.count, p.detail.as_deref().unwrap())).collect();
    let words = format!(
        "the first {} bytes of the file stood in it before it was opened at its end",
        files[0].offset
    );
    assert!(
        matches!(left_out[..], [(ProblemKind::LeftOut, 0, why)] if why.starts_with(&words)),
        "{left_out:?}"
    );
    match in_logs(&store, "event 1") {
        InLogs::NotKnown(why) => assert!(why.contains(&words), "{why}"),
        other => panic!("{other:?}"),
    }
    // Lines written from now on are the events; a one-line format needs no holding back.
    append(&a, &format!("{}{}", clef(2), clef(3)));
    let r = store.append_tail(std::slice::from_ref(&a)).unwrap();
    assert_eq!((r.appended, r.held.len()), (2, 0), "{r:?}");
    let page = store.read(&ReadQuery::first(Default::default(), 10)).unwrap();
    assert_eq!(
        page.rows.iter().map(|r| (r.message.as_str(), r.line)).collect::<Vec<_>>(),
        [("event 2", 3), ("event 3", 4)]
    );
    // Opening the same file again reads nothing new: it is known.
    let again = store.open_at_end(std::slice::from_ref(&a)).unwrap().wait().unwrap();
    assert_eq!(again.sources.len(), 0);

    // What cannot be followed from the middle is read in full, and again in full when it changes.
    let doc = logs.0.join("doc.json");
    std::fs::write(&doc, "[{\"@t\":\"2026-10-14T10:00:00Z\",\"@m\":\"x\"}]").unwrap();
    let report = store.open_at_end(std::slice::from_ref(&doc)).unwrap().wait().unwrap();
    assert_eq!(report.events, 1);
    let tracked = store.tail_files().unwrap().into_parts().0;
    let t = tracked.iter().find(|f| f.path.ends_with("doc.json")).unwrap();
    assert_eq!(t.read, TailRead::Whole);
    assert!(t.note.as_deref().unwrap().contains("JSON document"), "{t:?}");
    std::fs::write(
        &doc,
        "[{\"@t\":\"2026-10-14T10:00:00Z\",\"@m\":\"x\"},{\"@t\":\"2026-10-14T10:00:01Z\",\"@m\":\"y\"}]",
    )
    .unwrap();
    let r = store.append_tail(std::slice::from_ref(&doc)).unwrap();
    assert_eq!((r.reimported.len(), r.appended), (1, 2), "{r:?}");
}

#[test]
fn a_file_whose_last_line_was_unfinished_when_opened_is_read_in_full_when_it_grows() {
    let logs = TempDir::new("tail-partial-logs");
    let a = logs.0.join("a.log");
    std::fs::write(&a, "2026-10-14 10:00:00 INFO one\n2026-10-14 10:00:01 INFO tw").unwrap();
    let dir = TempDir::new("tail-partial-store");
    let (store, _) = store_with(&dir, Profile::default_profile(), std::slice::from_ref(&logs.0)).unwrap();
    assert_eq!(store.summary().unwrap().total, 2);
    append(&a, "o\n");
    let r = store.append_tail(std::slice::from_ref(&a)).unwrap();
    assert_eq!((r.reimported.len(), r.appended), (1, 2), "{r:?}");
    let messages: Vec<String> = store
        .read(&ReadQuery::first(Default::default(), 10))
        .unwrap()
        .rows
        .iter()
        .map(|r| r.message.clone())
        .collect();
    assert_eq!(messages, ["one", "two"], "no duplicate of the half line");
    let t = &store.tail_files().unwrap().into_parts().0[0];
    assert_eq!(t.read, TailRead::Whole);
    assert!(t.note.as_deref().unwrap().contains("not finished"), "{t:?}");
}

#[test]
fn an_unreadable_or_garbage_appendix_does_not_stop_the_other_files() {
    let logs = TempDir::new("tail-robust-logs");
    let (a, b) = (logs.0.join("a.clef"), logs.0.join("b.clef"));
    std::fs::write(&a, clef(0)).unwrap();
    std::fs::write(&b, clef(0)).unwrap();
    let dir = TempDir::new("tail-robust-store");
    let (store, _) = store_with(&dir, Profile::default_profile(), std::slice::from_ref(&logs.0)).unwrap();
    // Garbage bytes and an unterminated half line in one file, a good line in the other.
    let mut f = std::fs::OpenOptions::new().append(true).open(&a).unwrap();
    f.write_all(&[0xff, 0xfe, 0x00, b'\n', 0x80, 0x81, b'{', b'"', b'@']).unwrap();
    drop(f);
    append(&b, &clef(5));
    let r = store.append_tail(&[a.clone(), b.clone()]).unwrap();
    assert!(r.appended >= 1, "{r:?}");
    let total = store.summary().unwrap().total;
    assert!(total >= 3, "b's line was read ({total})");
    // The store still answers and the next change is read.
    append(&b, &clef(6));
    let r = store.append_tail(std::slice::from_ref(&b)).unwrap();
    assert_eq!(r.appended, 1);
    assert_eq!(store.positioned().unwrap(), store.summary().unwrap().total as u64);
}

#[test]
fn events_out_of_time_order_renumber_the_positions() {
    let logs = TempDir::new("tail-order-logs");
    let a = logs.0.join("a.clef");
    std::fs::write(&a, format!("{}{}", clef(10), clef(20))).unwrap();
    let dir = TempDir::new("tail-order-store");
    let (store, _) = store_with(&dir, Profile::default_profile(), std::slice::from_ref(&logs.0)).unwrap();
    append(&a, &format!("{}{}", clef(5), clef(30)));
    store.append_tail(std::slice::from_ref(&a)).unwrap();
    let page = store.read(&ReadQuery::first(Default::default(), 10)).unwrap();
    assert_eq!(
        page.rows.iter().map(|r| r.message.as_str()).collect::<Vec<_>>(),
        ["event 5", "event 10", "event 20", "event 30"]
    );
    assert_eq!(store.positioned().unwrap(), 4);
    let ids = store.ids_at(0, 4).unwrap();
    assert_eq!(
        ids,
        page.rows.iter().map(|r| r.id).collect::<Vec<_>>(),
        "positions follow the page order"
    );
}

fn messages(store: &DuckStore) -> Vec<String> {
    store
        .read(&ReadQuery::first(Default::default(), 50))
        .unwrap()
        .rows
        .iter()
        .map(|r| r.message.clone())
        .collect()
}

/// Continuation lines (a stack trace) that arrive after a file was imported and then followed belong to the last
/// imported event: the source is read again so they are not separate untimed events.
#[test]
fn continuation_lines_after_import_then_follow_join_the_last_event() {
    let logs = TempDir::new("tail-cont-logs");
    let a = logs.0.join("a.log");
    std::fs::write(&a, "2026-10-14 10:00:00 INFO first\n2026-10-14 10:00:01 ERROR boom\n").unwrap();
    let dir = TempDir::new("tail-cont-store");
    let (store, _) = store_with(&dir, Profile::default_profile(), std::slice::from_ref(&logs.0)).unwrap();
    assert_eq!(store.summary().unwrap().total, 2);
    append(&a, "   at Foo.Bar() in Foo.cs:line 12\n   at Baz.Run()\n");
    let r = store.append_tail(std::slice::from_ref(&a)).unwrap();
    assert_eq!(r.reimported.len(), 1, "the source was read again: {r:?}");
    let all = messages(&store);
    assert_eq!(all.len(), 2, "no separate untimed events: {all:?}");
    // Following goes on from the new source.
    append(&a, "2026-10-14 10:00:09 INFO later\n");
    store.append_tail(std::slice::from_ref(&a)).unwrap();
    store.append_tail(&[]).unwrap();
    assert_eq!(messages(&store).len(), 3);
}

/// New events after an imported file are appended as before when nothing continued the last one (it is not
/// written twice).
#[test]
fn the_last_imported_event_is_not_written_twice_when_nothing_continued_it() {
    let logs = TempDir::new("tail-once-logs");
    let a = logs.0.join("a.log");
    std::fs::write(&a, "2026-10-14 10:00:00 INFO first\n2026-10-14 10:00:01 INFO second\n").unwrap();
    let dir = TempDir::new("tail-once-store");
    let (store, _) = store_with(&dir, Profile::default_profile(), std::slice::from_ref(&logs.0)).unwrap();
    append(&a, "2026-10-14 10:00:02 INFO third\n2026-10-14 10:00:03 INFO fourth\n");
    store.append_tail(std::slice::from_ref(&a)).unwrap();
    store.append_tail(&[]).unwrap();
    assert_eq!(messages(&store), ["first", "second", "third", "fourth"]);
}

/// A refresh says where the events it added start, so incremental readers (annotators) can pick up from there.
#[test]
fn a_refresh_reports_where_its_new_events_start() {
    let logs = TempDir::new("tail-new-logs");
    let a = logs.0.join("a.log");
    std::fs::write(&a, "2026-10-14 10:00:00 INFO first\n2026-10-14 10:00:01 INFO second\n").unwrap();
    let dir = TempDir::new("tail-new-store");
    let (store, _) = store_with(&dir, Profile::default_profile(), std::slice::from_ref(&logs.0)).unwrap();
    assert_eq!(store.append_tail(&[]).unwrap().first_new, None);
    append(
        &a,
        "2026-10-14 10:00:02 INFO third\n2026-10-14 10:00:03 INFO fourth\n2026-10-14 10:00:04 INFO fifth\n",
    );
    let r = store.append_tail(std::slice::from_ref(&a)).unwrap();
    let new = r.first_new.expect("events were added");
    let held = store.append_tail(&[]).unwrap();
    assert!(new.id >= 2, "ids continue after the imported events: {r:?}");
    assert!(new.ts.is_some_and(|t| t > 0));
    assert!(held.first_new.is_some_and(|n| n.id > new.id), "the held event follows: {held:?}");
}
