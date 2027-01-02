//! Reads the text of our installer and of the steps that it shares, on every system: what the installer does not say itself, nobody hears.
//! A failure that was told as a success came three times.

use crate::exe::program;
use crate::support::{MANIFEST, Try, drawing, ico};
use paddock_bundle::installer::{Harness, make, prepare};
use paddock_updater::packaging::Packaging;

const PART: &str = "[windows]\nicon = \"icon.ico\"\n";

/// An app for Windows whose name needs care in an NSIS text, with a file in two folders.
fn app() -> Try {
    let app = Try::new();
    let more = "[[files]]\nfrom = \"NOTICES.md\"\nto = \"data/more/a.txt\"\n";
    app.put("bundle.toml", format!("{MANIFEST}{more}{PART}"));
    app.put("icon.ico", ico(&[&drawing(0..32)]));
    for name in ["try", "try-agent"] {
        std::fs::write(app.built(name), program(&[], &[], &[])).unwrap();
    }
    std::fs::write(app.built("paddock-setup"), setup()).unwrap();
    app
}

/// It has a version of its own.
fn setup() -> Vec<u8> {
    program(&[], &[], &[("ProductVersion", "1.2.3")])
}

/// What makensis reads about the app.
#[test]
fn what_the_installer_knows_about_the_app() {
    let app = app();
    let work = app.out().with_file_name("work");
    prepare(&app.source(), &app.programs(), &work, None).unwrap();
    let text = std::fs::read_to_string(work.join("app.nsh")).unwrap();
    // Without the mark NSIS would read it in the letters of the machine.
    let text = text.strip_prefix('\u{feff}').unwrap();
    let mut size = 2 * program(&[], &[], &[]).len() + setup().len();
    size += 2 * "All licences\n".len() + Packaging::Setup.note().len();
    size += include_str!("../../licences/nsis.txt").len();
    let expected = r#"!define PADDOCK_BUNDLER "1"
!define PRODUCTNAME "Try App"
!define MAINBINARYNAME "try"
!define BUNDLEID "net.example.try"
!define PUBLISHER "example.net"
!define SUMMARY "Tries the bundler"
!define VERSION "1.2.3"
!define VERSION_NUMBERS "1.2.3.0"
!define SIZE_KIB "SIZE"
!define PACKAGE_FILE "Try App_1.2.3_x64-setup.exe"
!define PADDOCK_STOP_IMAGES "try.exe,try-agent.exe"
!define PADDOCK_SETUP_VERSION "1.2.3"
!define APP_LIST "installed-files.txt"
!macro APP_FILES
  !insertmacro PUT "$INSTDIR\data\more" "a.txt" "files\data\more\a.txt"
  !insertmacro PUT "$INSTDIR\legal" "NOTICES.md" "files\legal\NOTICES.md"
  !insertmacro PUT "$INSTDIR" "nsis.txt" "files\nsis.txt"
  !insertmacro PUT "$INSTDIR" "packaged-as" "files\packaged-as"
  !insertmacro PUT "$INSTDIR" "try-agent.exe" "files\try-agent.exe"
  !insertmacro PUT "$INSTDIR" "try.exe" "files\try.exe"
!macroend
!macro APP_FILES_GONE
  !insertmacro TAKE "$INSTDIR\data\more\a.txt"
  !insertmacro TAKE "$INSTDIR\legal\NOTICES.md"
  !insertmacro TAKE "$INSTDIR\nsis.txt"
  !insertmacro TAKE "$INSTDIR\packaged-as"
  !insertmacro TAKE "$INSTDIR\try-agent.exe"
  !insertmacro TAKE "$INSTDIR\try.exe"
  RMDir "$INSTDIR\legal"
  RMDir "$INSTDIR\data\more"
  RMDir "$INSTDIR\data"
!macroend
!macro APP_ENTRIES
  !insertmacro FILE_TYPE try "Try report"
  !insertmacro LINK try-app
!macroend
!macro APP_ENTRIES_GONE
  !insertmacro FILE_TYPE_GONE try
  !insertmacro LINK_GONE try-app
!macroend
"#;
    let expected = expected.replace("SIZE\"", &format!("{}\"", size.div_ceil(1024)));
    assert_eq!(text, expected);
    let list = std::fs::read_to_string(work.join("installed-files.txt")).unwrap();
    assert_eq!(
        list,
        "data/more/a.txt\nlegal/NOTICES.md\nnsis.txt\npackaged-as\ntry-agent.exe\ntry.exe\n"
    );
    for file in [
        "installer.nsi",
        "paddock-per-machine.nsh",
        "app.ico",
        "paddock-setup.exe",
    ] {
        assert!(work.join(file).metadata().unwrap().len() > 0, "{file}");
    }
}

/// Its own service ends it and starts it, so nobody else ends the helper: it may be about to install or to remove itself.
#[test]
fn an_app_with_a_helper_names_it_and_does_not_end_it() {
    let app = app();
    let helper = "[windows.helper]\nprogram = \"try-agent\"\nservice = \"TryHelper\"\n";
    app.put("bundle.toml", format!("{MANIFEST}{PART}{helper}"));
    let work = app.out().with_file_name("work");
    prepare(&app.source(), &app.programs(), &work, None).unwrap();
    let text = std::fs::read_to_string(work.join("app.nsh")).unwrap();
    for line in [
        r#"!define PADDOCK_STOP_IMAGES "try.exe""#,
        r#"!define HELPER "try-agent.exe""#,
        r#"!define HELPER_SERVICE "TryHelper""#,
    ] {
        assert!(text.lines().any(|there| there == line), "{line}: {text}");
    }
}

/// The installer asks the service to stop, so nobody else ends it.
#[test]
fn an_app_with_a_service_names_it_and_does_not_end_it() {
    let app = app();
    let service = "[windows.service]\nprogram = \"try-agent\"\nname = \"TryService\"\n";
    app.put("bundle.toml", format!("{MANIFEST}{PART}{service}"));
    let work = app.out().with_file_name("work");
    prepare(&app.source(), &app.programs(), &work, None).unwrap();
    let text = std::fs::read_to_string(work.join("app.nsh")).unwrap();
    for line in [
        r#"!define PADDOCK_STOP_IMAGES "try.exe""#,
        r#"!define SERVICE_PROGRAM "try-agent.exe""#,
        r#"!define SERVICE_NAME "TryService""#,
    ] {
        assert!(text.lines().any(|there| there == line), "{line}: {text}");
    }
    assert!(!text.contains("!define HELPER"), "{text}");
}

/// The helper is updated when the new files lie there. The service stops before the first file is written and runs again after the last one.
/// Both are removed while the app's files are still there and nobody holds them.
#[test]
fn the_helper_and_the_service_have_their_place_in_the_installer() {
    let lines = lines(include_str!("../../nsis/installer.nsi"));
    let order = |section: &str, steps: &[&str]| {
        let at = |step: &&str| {
            let mut found = lines
                .iter()
                .enumerate()
                .filter(|(_, (place, line))| place == section && line == step);
            let (at, _) = found.next().unwrap_or_else(|| panic!("{section}: {step}"));
            assert!(
                found.next().is_none(),
                "{section}: {step} stands there twice"
            );
            at
        };
        let places: Vec<usize> = steps.iter().map(at).collect();
        assert!(places.is_sorted(), "{section}: {steps:?} at {places:?}");
    };
    order(
        "Install",
        &[
            "!insertmacro PADDOCK_CHECK_DIR",
            "!insertmacro PADDOCK_NOT_OLDER \"${VERSION}\"",
            "!insertmacro PADDOCK_STOP_ALL",
            "!insertmacro SERVICE_STOPPED",
            "!insertmacro APP_FILES",
            "!insertmacro HELPER_REFRESHED",
            "!insertmacro SERVICE_RUNS",
            "!insertmacro PADDOCK_FINISH_INSTALL",
        ],
    );
    order(
        "Uninstall",
        &[
            "!insertmacro PADDOCK_DIR_ACCEPTED",
            "!insertmacro PADDOCK_STOP_ALL",
            "!insertmacro SERVICE_GONE \"service\" \"${SERVICE_PROGRAM}\" \"${SERVICE_NAME}\"",
            "!insertmacro SERVICE_GONE \"helper\" \"${HELPER}\" \"${HELPER_SERVICE}\"",
            "!insertmacro APP_FILES_GONE",
        ],
    );
}

/// Only an installer for a test says so, and that is what refuses it as a finished one.
#[test]
fn only_a_test_gets_a_harness() {
    let app = app();
    let harness = Harness {
        key: "Software\\Paddock test $1 \"x\"".into(),
        setup_version: "9.8.7".into(),
        without: None,
    };
    let work = app.out().with_file_name("work");
    prepare(&app.source(), &app.programs(), &work, Some(&harness)).unwrap();
    let text = std::fs::read_to_string(work.join("app.nsh")).unwrap();
    for line in [
        "!define PADDOCK_TEST_HARNESS \"1\"",
        "!define PADDOCK_SETUP_VERSION \"9.8.7\"",
        // Nothing of a name is a variable or ends the text.
        r#"!define PADDOCK_TEST_KEY "Software\Paddock test $$1 $\"x$\"""#,
    ] {
        assert!(text.lines().any(|there| there == line), "{line}");
    }
}

#[test]
fn without_makensis_or_a_version_nothing_is_made() {
    let app = app();
    let none = app.programs().join("none");
    let again = app.out().with_file_name("again");
    assert!(make(&app.source(), &app.programs(), &none, &again).is_err());
    // A tool without numbers would be compared with version 0.0.0 later.
    std::fs::write(app.built("paddock-setup"), program(&[], &[], &[])).unwrap();
    let third = app.out().with_file_name("third");
    let why = prepare(&app.source(), &app.programs(), &third, None).unwrap_err();
    assert!(why.to_string().contains("no numbers"), "{why}");
}

/// The lines without comments, each with the macro, function or section that it stands in.
fn lines(text: &str) -> Vec<(String, String)> {
    let mut place = String::new();
    let mut found = Vec::new();
    for line in text.lines().map(str::trim) {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("!macro" | "Function" | "Section") => {
                place = words.next().unwrap_or_default().to_string();
            }
            Some(first) if !first.starts_with(';') => found.push((place.clone(), line.into())),
            _ => {}
        }
    }
    found
}

/// The places that may start a program, or change a file in the app's folder, by themselves. Each reads what came of it.
const MAY: [(&str, &str); 13] = [
    ("_PADDOCK_CALL", "nsExec::${_HOW} "),
    (
        "PADDOCK_INSTALLING",
        "Exec '\"${PADDOCK_SETUP}\" hold-installing'",
    ),
    ("PADDOCK_INSTALLING", "CopyFiles "),
    ("PROGRAM_CALL", "nsExec::ExecToLog /TIMEOUT=120000 "),
    ("TAKE", "!insertmacro UNTIL_DONE `Delete "),
    ("PUT", "!insertmacro UNTIL_DONE `File "),
    // `check-version` stands behind it.
    ("PADDOCK_INSTALL_SETUP", "File "),
    // Only when Tauri's template is around it, which looks at the file itself.
    (
        "PADDOCK_REMOVE_PROGRAM_FILES",
        "Delete \"$INSTDIR\\paddock-setup.exe\"",
    ),
    ("PADDOCK_REMOVE_PROGRAM_FILES", UPDATES[0]),
    ("PADDOCK_REMOVE_PROGRAM_FILES", UPDATES[1]),
    (
        "PADDOCK_FINISH_UNINSTALL",
        "Delete \"$INSTDIR\\uninstall.exe\"",
    ),
    ("PADDOCK_FINISH_UNINSTALL", "RMDir \"$INSTDIR\""),
    // Of an install that was refused; it goes only when it is empty.
    ("PADDOCK_ABORT", "RMDir \"$INSTDIR\""),
];

const UPDATES: [&str; 2] = [
    "RMDir \"$INSTDIR\\updates\"",
    "RMDir /r \"$INSTDIR\\updates\"",
];

/// What acts and doesn't say how it ended. This guards against a slip. What it can't see: a branch with nothing in it, a delete through
/// `System::Call`, and the registry.
fn silent(text: &str) -> Vec<String> {
    let lines = lines(text);
    let mut found = Vec::new();
    for (at, (place, line)) in lines.iter().enumerate() {
        // NSIS doesn't care about capitals, and takes three kinds of quotes.
        let plain = line.to_lowercase().replace(['`', '\''], "\"");
        let step = plain.strip_prefix("!insertmacro until_done \"");
        let step = step.unwrap_or(&plain);
        let acts = [
            "nsexec::",
            "exec ",
            "execwait ",
            "execshell",
            "delete ",
            "rmdir ",
            "rename ",
            "copyfiles ",
            "file ",
        ];
        // The installer's own folder goes by itself.
        let acts = acts.iter().any(|word| step.starts_with(word))
            && !step.starts_with("file \"/oname=$pluginsdir\\");
        let may = |(own, may): &(&str, &str)| place == own && line.starts_with(may);
        if acts && !MAY.iter().any(may) {
            found.push(line.clone());
        }
        // The next line reads this register before anything can change it.
        let read = |register: &str| {
            let next = lines.get(at + 1).filter(|(other, _)| other == place);
            next.is_some_and(|(_, line)| line.starts_with(&format!("${{If}} {register} ")))
        };
        // The next line keeps the answer in another register, and that one is read.
        let at_once = |at: usize, kept: &str, register: &str| {
            let rest = lines[at + 1..]
                .iter()
                .take_while(|(other, _)| other == place);
            let mut rest = rest.map(|(_, line)| line.as_str());
            rest.next() == Some(kept) && rest.any(|line| line == format!("${{If}} {register} != 0"))
        };
        let every_code = || {
            let rest = lines[at + 1..].iter();
            rest.take_while(|(other, line)| {
                other == place && !line.starts_with("!insertmacro _PADDOCK_RUN ")
            })
            .any(|(_, line)| line.contains("$0 != 0"))
        };
        let answered = if plain.starts_with("!insertmacro _paddock_run ") {
            if plain.contains(" answered_below") {
                read("$0") && every_code()
            } else {
                !plain.ends_with("\"\"")
            }
        } else if plain.starts_with("!insertmacro program_call ") {
            // Whether a service stopped says nothing that the delete behind it doesn't.
            plain.contains("\"stop ") || read("$0") || at_once(at, "StrCpy $1 $0", "$1")
        } else if plain.starts_with("!insertmacro _paddock_call ") {
            read(line.rsplit(' ').next().unwrap_or_default())
        } else {
            true
        };
        if !answered {
            found.push(line.clone());
        }
    }
    found
}

#[test]
fn every_call_and_every_delete_says_how_it_ended() {
    let template = include_str!("../../nsis/installer.nsi");
    let include = paddock_setup::INSTALLER_INCLUDE;
    for (text, runs) in [(template, 4), (include, 12)] {
        assert_eq!(silent(text), Vec::<String>::new());
        let calls = text.matches("!insertmacro _PADDOCK_RUN ").count();
        assert!(calls >= runs, "{calls} calls were looked at");
    }
}

/// In a folder that somebody else can change, the delete of everything in it could be led to another one.
#[test]
fn everything_in_updates_goes_only_behind_a_yes() {
    let lines = lines(paddock_setup::INSTALLER_INCLUDE);
    let whole = |(_, line): &(String, String)| line.to_lowercase().starts_with("rmdir /r");
    let at = lines.iter().position(whole).unwrap();
    assert_eq!(lines.iter().filter(|line| whole(line)).count(), 1);
    let before: Vec<&str> = lines[at - 4..=at].iter().map(|(_, line)| &**line).collect();
    let [small, whole] = UPDATES;
    let ask = "!insertmacro _PADDOCK_RUN 'check-dir --dir \"$R5\"' ANSWERED_BELOW";
    assert_eq!(before, [ask, "${If} $0 != 0", small, "${Else}", whole]);
}

#[test]
fn a_silent_line_is_found() {
    let run = "!insertmacro _PADDOCK_RUN 'clean-files'";
    for bad in [
        "nsExec::ExecToLog 'x'",
        "nsExec::ExecToStack 'x'",
        "ExecWait 'x'",
        "Delete \"$INSTDIR\\try.exe\"",
        "RMDir /r \"$INSTDIR\\updates\"",
        "Rename a b",
        &format!("{run} \"\""),
        &format!("{run} ANSWERED_BELOW\nDetailPrint x"),
        // The answer of the next call is not one for this.
        &format!("{run} ANSWERED_BELOW\n{run} ANSWERED_BELOW\n${{If}} $0 != 0"),
        &format!("{run} ANSWERED_BELOW\nStrCpy $0 0\n${{If}} $0 != 0"),
        &format!("{run} ANSWERED_BELOW ; why"),
        &format!("{run} ''"),
        "!insertmacro _PADDOCK_CALL ExecToLog 'x' $7",
        "delete x",
        "NSEXEC::Exec x",
        "!insertmacro UNTIL_DONE \"Delete x\" x y",
        "CopyFiles a b",
        "File \"/oname=$INSTDIR\\x\" x",
        "!insertmacro PROGRAM_CALL \"$INSTDIR\\x\" uninstall",
        "!insertmacro PROGRAM_CALL \"$INSTDIR\\x\" uninstall\nStrCpy $1 $0\nDetailPrint $1",
    ] {
        let text = format!("Section Uninstall\n{bad}\nSectionEnd\n!macro OTHER\n${{If}} $0 != 0\n");
        assert_eq!(silent(&text).len(), 1, "{bad}");
    }
    for good in [
        &format!("{run} \"files may be left\""),
        &format!("{run} ANSWERED_BELOW\n${{If}} $0 == 5\n${{ElseIf}} $0 != 0"),
        "; Delete x",
    ] {
        let found = silent(&format!("Section Uninstall\n{good}\n"));
        assert!(found.is_empty(), "{good}: {found:?}");
    }
}

/// In place an uninstaller would leave half an app, and what Windows deletes at the next start may be a new install by then.
#[test]
fn our_template_never_starts_an_old_uninstaller_in_place() {
    for text in [
        include_str!("../../nsis/installer.nsi"),
        paddock_setup::INSTALLER_INCLUDE,
    ] {
        let lines = lines(text);
        assert!(lines.len() > 100, "{} lines", lines.len());
        for never in ["_?=", "/REBOOTOK"] {
            let there = lines.iter().find(|(_, line)| line.contains(never));
            assert_eq!(there, None);
        }
    }
}
