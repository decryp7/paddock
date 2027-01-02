use super::*;
use crate::codes::kept::{NameList, is_in, open, write};
use crate::manifest::AppInfo;
use paddock_env::{AppDirs, AppId, MapVars, Os};

fn codes() -> Codes {
    Codes::new(Some(&[7; 32]), &["demo", "Demo App"])
}

/// `text` with the name behind each code again, as the list would tell it: `(plan.docx)`.
fn names(codes: &Codes, text: &str) -> String {
    let (names, mut text) = (codes.seen().names, text.to_string());
    for (code, name) in names {
        text = text.replace(&code, &format!("({name})"));
    }
    text
}

#[test]
fn a_name_in_a_text_becomes_a_code() {
    for (text, want) in [
        // What the system names so stays, and the ending.
        (
            "open ~/Documents/plan.docx: no",
            "open ~/Documents/(plan.docx): no",
        ),
        (
            r"open C:\Users\<user>\Desktop\Ärger.txt",
            r"open C:\Users\<user>\Desktop\(Ärger.txt)",
        ),
        (
            r#"{"a":"C:\\Work\\plan.docx"}"#,
            r#"{"a":"C:\\(Work)\\(plan.docx)"}"#,
        ),
        (
            r"on \\server\share\plan.docx, no",
            r"on \\(server)\share\<left out: 13 characters>",
        ),
        ("$/Project/src/Main.cs(1)", "$/(Project)/(src)/(Main.cs)(1)"),
        ("file:///srv/plan.docx", "file:///(srv)/(plan.docx)"),
        ("../plan.docx and ./x", "../<left out: 17 characters>"),
        ("(../plan.docx) and ./x", "(../<left out: 18 characters>"),
        (
            "/srv/plan.docx was not found",
            "/(srv)/<left out: 23 characters>",
        ),
        ("at work/plan.docx:12:5 x", "at (work)/(plan.docx):12:5 x"),
        (r"at work\plan x", r"at (work)\(plan) x"),
        ("Dir=/srv", "Dir=/(srv)"),
        // Between quotes nothing has to be guessed.
        (
            "open '/srv/Peter's plan.docx' x",
            "open '/(srv)/(Peter's plan.docx)' x",
        ),
        (
            "open \"/srv/my plan.docx\" x",
            "open \"/(srv)/(my plan.docx)\" x",
        ),
        (r#"open \"C:\\my work\" x"#, r#"open \"C:\\(my work)\" x"#),
        // A whole value.
        (
            r"C:\Program Files\My tools\x.exe",
            r"C:\Program Files\(My tools)\(x.exe)",
        ),
        // It isn't certain which words belong to the name.
        (
            "open /srv/my plan.docx failed",
            "open /(srv)/<left out: 19 characters>",
        ),
        ("/srv/plan: no such file x", "/(srv)/(plan): no such file x"),
        // The program's own names and its logs.
        ("run /opt/Demo App/demo.exe", "run /opt/Demo App/demo.exe"),
        (
            "~/Library/Logs/demo-agent.2027-01-02.log",
            "~/Library/Logs/demo-agent.2027-01-02.log",
        ),
        (
            "~/Library/Logs/demo-work.log",
            "~/Library/Logs/(demo-work.log)",
        ),
        // What is no name of a file.
        (
            "and/or 1/2 on 2/1/2027, a / b",
            "and/or 1/2 on 2/1/2027, a / b",
        ),
        (
            "GET https://host.example/a/b.txt",
            "GET https://host.example/a/b.txt",
        ),
        (
            "panicked at crates/demo/src/x.rs:12:5",
            "panicked at crates/demo/src/x.rs:12:5",
        ),
        ("a </b> c", "a </b> c"),
        ("~/[redacted]/<user>", "~/[redacted]/<user>"),
    ] {
        let codes = codes();
        let (coded, _) = codes.text(text);
        assert_eq!(names(&codes, &coded), want, "{text}");
        assert_eq!(
            codes.text(&coded),
            (coded.clone(), 0),
            "a second pass changes nothing: {text}"
        );
    }
}

#[test]
fn the_same_name_has_the_same_code_and_another_computer_another() {
    let code = |codes: &Codes| codes.value("plan.docx").0;
    // Computed by another program.
    assert_eq!(code(&codes()), "name-112d6a0429c5.docx");
    assert_eq!(code(&codes()), code(&codes()));
    assert!(codes().text("in ~/plan.docx").0.ends_with(&code(&codes())));
    assert_ne!(code(&codes()), code(&Codes::new(Some(&[8; 32]), &[])));
    assert_eq!(code(&Codes::new(None, &[])), "<name>.docx");
}

#[test]
fn a_field_that_holds_a_name_is_told_by_its_own() {
    for field in [
        "Path",
        "LogFile",
        "output_dir",
        "files",
        "workDir",
        "folder",
        "app.cwd",
        "Directories",
    ] {
        assert!(says_name(field), "{field}");
    }
    for field in ["Profile", "FileKind", "Direct", "Message", "", "Outcome"] {
        assert!(!says_name(field), "{field}");
    }
    let codes = codes();
    assert_eq!(
        names(&codes, &codes.value("my plan.docx").0),
        "(my plan.docx)"
    );
    assert_eq!(codes.value("12").0, "12");
}

#[test]
fn a_report_remembers_a_limited_number_of_names() {
    let codes = codes();
    for i in 0..MAX_NAMES + 3 {
        codes.value(&format!("n{i}"));
    }
    codes.value("n0");
    let seen = codes.seen();
    assert_eq!((seen.names.len(), seen.more), (MAX_NAMES, 3));
}

fn computer() -> (tempfile::TempDir, AppInfo, AppDirs) {
    let root = paddock_testkit::tempdir();
    let id = AppId::new("demo", "Demo").unwrap();
    let vars = MapVars::new().with("DEMO_HOME", root.path());
    let dirs = AppDirs::resolve(&id, Os::current(), &vars, None, true).unwrap();
    std::fs::create_dir_all(dirs.logs()).unwrap();
    (root, AppInfo::new("demo", "Demo", "1.0.0", ""), dirs)
}

#[test]
fn a_key_is_kept_and_a_new_one_is_told() {
    let (_root, app, dirs) = computer();
    let code = || {
        let (codes, note) = open(&app, &dirs);
        (codes.value("plan").0, note.unwrap_or_default())
    };
    let first = code();
    assert_eq!(first.1, "", "nobody has an older code");
    assert_eq!(code(), first);
    let key = dirs.data().join("report-key");
    std::fs::write(&key, "short").unwrap();
    let second = code();
    assert!(
        second.0 != first.0 && second.1.contains("was damaged. There is a new one"),
        "{}",
        second.1
    );
    assert_eq!(code(), (second.0.clone(), String::new()));
    let aside = std::fs::read(key.with_extension("damaged")).unwrap();
    assert_eq!(aside, b"short");
    // There was a list, so there was a key.
    write(&open(&app, &dirs).0.seen(), &app, &dirs);
    std::fs::remove_file(&key).unwrap();
    std::fs::write(dirs.logs().join("demo-names.txt"), "").unwrap();
    let third = code();
    assert!(
        third.0 != second.0 && third.1.contains("was gone"),
        "{}",
        third.1
    );
    // The data folder leads nowhere, so there is no key and none can be kept.
    std::fs::remove_dir_all(dirs.data()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("gone/further", dirs.data()).unwrap();
    #[cfg(windows)]
    std::fs::write(dirs.data(), "").unwrap();
    let last = code();
    assert!(last.1.contains("could not be kept"), "{}", last.1);
}

#[test]
fn a_key_that_cannot_be_read_now_stays_and_makes_no_codes() {
    let (_root, app, dirs) = computer();
    let code = || {
        let (codes, note) = open(&app, &dirs);
        (codes.value("plan").0, note.unwrap_or_default())
    };
    let first = code();
    // A folder stands in its place for a while.
    let key = dirs.data().join("report-key");
    let away = key.with_extension("away");
    std::fs::rename(&key, &away).unwrap();
    std::fs::create_dir(&key).unwrap();
    let (name, note) = code();
    assert_eq!(name, "<name>");
    assert!(note.contains("cannot be used now"), "{note}");
    std::fs::remove_dir(&key).unwrap();
    std::fs::rename(&away, &key).unwrap();
    assert_eq!(code(), first);
}

#[test]
fn the_list_holds_the_newest_names_and_is_known_in_a_report() {
    let (_root, app, dirs) = computer();
    let seen = |names: &[&str]| {
        let codes = codes();
        names.iter().for_each(|name| drop(codes.value(name)));
        codes.seen()
    };
    let text = || std::fs::read_to_string(dirs.logs().join("demo-names.txt")).unwrap();
    assert_eq!(write(&seen(&[]), &app, &dirs), NameList::NotNeeded);
    let NameList::Written { path, missing: 0 } =
        write(&seen(&["old.txt", "both.txt"]), &app, &dirs)
    else {
        panic!("not written")
    };
    assert_eq!(path, dirs.logs().join("demo-names.txt").to_string_lossy());
    write(&seen(&["new\n.txt", "both.txt"]), &app, &dirs);
    assert_eq!(text().matches(" stands for ").count(), 3);
    assert!(
        text().contains(" stands for new\u{fffd}.txt\n")
            && text().contains(" stands for old.txt\n")
    );
    assert!(is_in(text().as_bytes()));
    assert!(
        is_in(text().lines().last().unwrap().as_bytes()),
        "one line of it is enough"
    );
    assert!(!is_in(
        b"PDF stands for a format, and name-77b0e3d5a41f.txt is a code"
    ));
    #[cfg(unix)]
    for file in [path.into(), dirs.data().join("report-key")] {
        use std::os::unix::fs::PermissionsExt;
        open(&app, &dirs);
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{file:?}");
    }
    // Full: the names of the newest reports stay, and the oldest go.
    let many: Vec<String> = (0..MAX_NAMES - 2).map(|i| format!("n{i}")).collect();
    write(
        &seen(&many.iter().map(String::as_str).collect::<Vec<_>>()),
        &app,
        &dirs,
    );
    assert_eq!(text().matches(" stands for ").count(), MAX_NAMES);
    let stays = ["new", "both", "old"].map(|name| text().contains(&format!(" stands for {name}")));
    assert_eq!(stays, [true, true, false]);
}
