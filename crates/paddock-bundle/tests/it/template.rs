//! Reads the text of our installer and of the steps that it shares, on every system: what the installer does not say itself, nobody hears.
//! A failure that was told as a success came three times.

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

/// The places that may start a program, or delete in the app's folder, by themselves. Each reads what came of it.
const MAY: [(&str, &str); 8] = [
    ("_PADDOCK_CALL", "nsExec::${_HOW} "),
    (
        "PADDOCK_INSTALLING",
        "Exec '\"${PADDOCK_SETUP}\" hold-installing'",
    ),
    ("TAKE", "!insertmacro UNTIL_DONE `Delete "),
    // Only when Tauri's template is around it, which looks at the file itself.
    (
        "PADDOCK_REMOVE_PROGRAM_FILES",
        "Delete \"$INSTDIR\\paddock-setup.exe\"",
    ),
    ("PADDOCK_REMOVE_PROGRAM_FILES", "RMDir "),
    (
        "PADDOCK_FINISH_UNINSTALL",
        "Delete \"$INSTDIR\\uninstall.exe\"",
    ),
    ("PADDOCK_FINISH_UNINSTALL", "RMDir \"$INSTDIR\""),
    // Of an install that was refused; it goes only when it is empty.
    ("PADDOCK_ABORT", "RMDir \"$INSTDIR\""),
];

/// What acts and doesn't say how it ended.
fn silent(text: &str) -> Vec<String> {
    let lines = lines(text);
    let mut found = Vec::new();
    for (at, (place, line)) in lines.iter().enumerate() {
        let acts = [
            "nsExec::",
            "Exec ",
            "ExecWait ",
            "ExecShell",
            "Delete ",
            "RMDir ",
            "Rename ",
        ];
        let acts = line.starts_with("!insertmacro UNTIL_DONE `Delete ")
            || acts.iter().any(|word| line.starts_with(word));
        if acts
            && !MAY
                .iter()
                .any(|(own, may)| place == own && line.starts_with(may))
        {
            found.push(line.clone());
        }
        let below = |wanted: &str| {
            let rest = lines[at + 1..].iter();
            rest.take_while(|(other, line)| {
                other == place && !line.starts_with("!insertmacro _PADDOCK_RUN ")
            })
            .any(|(_, line)| line.contains(wanted))
        };
        let answered = if let Some(call) = line.strip_prefix("!insertmacro _PADDOCK_RUN ") {
            !call.ends_with(" \"\"") && (!call.ends_with(" ANSWERED_BELOW") || below("$0 != 0"))
        } else if line.starts_with("!insertmacro _PADDOCK_CALL ") && place != "_PADDOCK_RUN" {
            let code = line.rsplit(' ').next().unwrap_or_default();
            below(&format!("${{If}} {code} ")) || below(&format!("{code} != 0"))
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
    // What the bundler writes into app.nsh deletes files only in the same way.
    let bundler = include_str!("../../src/installer.rs");
    assert!(bundler.contains("!insertmacro TAKE ") && !bundler.contains("Delete "));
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
        "!insertmacro _PADDOCK_CALL ExecToLog 'x' $7",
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
