//! The command-line contract as the installer include and the app rely on it: arguments in, exit codes out.

use paddock_setup::apply::Refusal;
use paddock_setup::args::{Command, parse};
use paddock_setup::exit::Exit;

fn words(line: &str) -> Vec<String> {
    line.split_whitespace().map(String::from).collect()
}

#[test]
fn the_include_can_call_every_command() {
    // The lines `paddock-per-machine.nsh` builds (ADR 0053 section 2); a change here is a change of the contract.
    for line in [
        r#"check-dir --dir C:\Program-Files\Dyno"#,
        "guard --product Dyno --main dyno.exe --update --restart",
        "stop-all --dir D --images dyno.exe,dyno-agent.exe",
        "same-folder --a A --b B",
        "clean-run --dir D --scope machine",
        "clean-run --dir D --scope all",
        "clean-staging --dir D",
        r"clean-staging --dir D --keep C:\a\updates\run-1-a",
        r"apply-update --file C:\t\u.exe --signature c2ln --version 1.2.3 --size 10 --restart",
        "hold-installing",
        "hold-installing --dir D",
        "clean-files --dir D",
        r"add-files --dir D --list C:\t\installed-files.txt",
        "remove-data --dir D --folder Dyno",
        "remove-my-data --folder Dyno",
        r"clean-files --dir D --keep C:\t\installed-files.txt",
        "not-older --installed 1.3.0 --version 1.2.0",
        r"start-as-user --dir C:\Program-Files\Dyno --program C:\Program-Files\Dyno\dyno.exe",
        "self-test",
    ] {
        assert!(parse(&words(line)).is_ok(), "{line}");
    }
}

#[test]
fn the_apply_update_command_keeps_its_version_as_a_semver() {
    let Ok(Command::ApplyUpdate { version, .. }) = parse(&words(
        r"apply-update --file C:\t\u.exe --signature c2ln --version 1.2.3-beta.1 --restart",
    )) else {
        panic!("not parsed");
    };
    assert!(version < semver::Version::new(1, 2, 3));
}

#[test]
fn every_exit_code_the_app_may_see_has_a_sentence() {
    for r in Refusal::ALL.into_iter().filter(|r| r.code() < 40) {
        let exit = Exit::from_code(r.code()).expect("known code");
        assert_eq!(exit, Exit::Refused(r));
        assert!(!exit.sentence().is_empty());
    }
}

#[test]
fn documented_codes_never_change() {
    let table = [
        (Exit::Ok, 0),
        (Exit::NotSame, 1),
        (Exit::Blocked, 2),
        (Exit::BadDir, 3),
        (Exit::Usage, 4),
        (Exit::Failed, 5),
        (Exit::UpdatesUnsafe, 6),
        (Exit::StillRunning, 11),
        (Exit::VersionMismatch, 12),
        (Exit::NewerInstalled, 13),
        (Exit::NotAsked, 14),
        (Exit::Refused(Refusal::NoKey), 20),
        (Exit::Refused(Refusal::Busy), 21),
        (Exit::Refused(Refusal::InstallDir), 22),
        (Exit::Refused(Refusal::SourceNotLocal), 23),
        (Exit::Refused(Refusal::TooLarge), 24),
        (Exit::Refused(Refusal::Io), 25),
        (Exit::Refused(Refusal::SignatureInvalid), 26),
        (Exit::Refused(Refusal::NotNewer), 27),
        (Exit::Refused(Refusal::StartFailed), 28),
        (Exit::Refused(Refusal::WrongProduct), 29),
        (Exit::Refused(Refusal::Squatted), 30),
        (Exit::Refused(Refusal::InstallerEnded), 31),
        (Exit::Refused(Refusal::UpdatesFolder), 32),
        (Exit::Refused(Refusal::LockUnknown), 33),
        (Exit::Refused(Refusal::DiskFull), 34),
        (Exit::Refused(Refusal::PackagesBusy), 35),
        (Exit::Refused(Refusal::NoPackage), 36),
        (Exit::Refused(Refusal::NoFolder), 37),
    ];
    for (exit, code) in table {
        assert_eq!(exit.code(), code, "{exit:?}");
    }
}

/// Conformance C36: a parser never panics on any input.
#[test]
fn never_panics() {
    let inputs: Vec<Vec<String>> = vec![
        vec![],
        vec!["".into()],
        vec!["\u{0}".into(), "--dir".into(), "\u{ffff}".into()],
        vec![
            "apply-update".into(),
            "--version".into(),
            "99999999999999999999.0.0".into(),
        ],
        vec!["apply-update".into(), "--size".into(), "-1".into()],
        vec!["stop-all".into(), "--images".into(), ",,,,".into()],
        vec!["guard".into(), "--update".into(), "--update".into()],
        (0..500).map(|i| format!("--x{i}")).collect(),
    ];
    for i in inputs {
        let _ = parse(&i);
    }
}

/// The lines of a macro of the installer include, without comments and indentation.
fn include_macro(name: &str) -> Vec<String> {
    let include = include_str!("../../nsis/paddock-per-machine.nsh");
    let mut lines = include
        .lines()
        .map(str::trim)
        .skip_while(|l| l.split_whitespace().take(2).ne(["!macro", name]));
    assert!(lines.next().is_some(), "the include has no macro {name}");
    lines
        .take_while(|l| *l != "!macroend")
        .filter(|l| !l.is_empty() && !l.starts_with(';'))
        .map(String::from)
        .collect()
}

fn position(lines: &[String], start: &str) -> usize {
    lines
        .iter()
        .position(|l| l.starts_with(start))
        .unwrap_or_else(|| panic!("no line `{start}` in {lines:#?}"))
}

// These read the include's text. crates/paddock-bundle/tests/it/installer.rs builds an installer from it when PADDOCK_MAKENSIS names the
// program for that. The older harness for a Windows test VM went with the web apps (roadmap 1706; it stands at commit d4a3f7b985,
// crates/paddock-setup/nsis/test).

#[test]
fn an_unsafe_updates_folder_does_not_keep_an_uninstall_from_removing_the_service() {
    let lines = include_macro("PADDOCK_DIR_ACCEPTED");
    let at = position(&lines, "${If} $0 == 6");
    let branch: Vec<&str> = lines[at + 1..at + 4].iter().map(|l| &**l).collect();
    assert!(branch[0].starts_with("DetailPrint "), "{lines:#?}");
    assert_eq!(branch[1..], ["StrCpy $0 0", "${ElseIf} $0 != 0"]);
    let other = lines[at + 4..].iter().find(|l| l.starts_with("StrCpy"));
    assert_eq!(other, None, "no other code is turned into a yes");
}

/// An install, unlike an uninstall, stops when its updates folder could not be made safe.
#[test]
fn an_unsafe_updates_folder_stops_an_install() {
    let lines = include_macro("PADDOCK_CHECK_DIR");
    let at = position(&lines, "${If} $0 != 0");
    let end = at + position(&lines[at..], "!insertmacro PADDOCK_ABORT \"$1\"");
    let skips = ["${If}", "${ElseIf}", "${Else}"];
    let on_the_way = &lines[at + 1..end];
    assert!(
        on_the_way
            .iter()
            .filter(|l| skips.iter().any(|s| l.starts_with(s)))
            .eq(["${If} $1 == \"\""])
            && lines[end - 1] == "${EndIf}",
        "every code but 0 ends the install, with the tool's words: {lines:#?}"
    );
    assert!(
        !lines
            .iter()
            .any(|l| l.contains("PADDOCK_DIR_ACCEPTED") || *l == "StrCpy $0 0"),
        "nothing turns the answer into a yes: {lines:#?}"
    );
}

/// "Run this installer again" helps nobody who uninstalls.
#[test]
fn a_program_that_still_runs_is_told_with_the_step_that_fits() {
    let lines = include_macro("PADDOCK_STOP_ALL");
    let at = position(&lines, "${ElseIf} $0 == 11");
    assert_eq!(
        lines[at + 1..at + 7],
        [
            r#"StrCpy $3 "run this installer again""#,
            "!ifdef __UNINSTALL__",
            "${If} $UpdateMode <> 1",
            r#"StrCpy $3 "uninstall ${PRODUCTNAME} again""#,
            "${EndIf}",
            "!endif"
        ]
    );
    assert!(lines[at + 7].contains("then $3."), "{}", lines[at + 7]);
}

#[test]
fn a_folder_compare_without_an_answer_is_made_by_the_include_itself() {
    let lines = include_macro("PADDOCK_REINSTALL_AS_UPDATE");
    let at = position(&lines, "${If} $0 != 0");
    assert_eq!(
        lines[at..at + 4],
        [
            "${If} $0 != 0",
            "${AndIf} $0 != 1",
            "${If} $EXEDIR == $INSTDIR",
            "StrCpy $UpdateMode 1"
        ]
    );
}

#[test]
fn a_real_uninstall_goes_on_when_nobody_can_say_what_runs_and_an_update_stops() {
    let mut lines = include_macro("PADDOCK_STOP_ALL");
    lines.drain(..position(&lines, "${ElseIf} $0 != 0"));
    let from = position(&lines, "!ifdef __UNINSTALL__");
    let real = position(&lines, "${If} $UpdateMode <> 1");
    let stops: Vec<usize> = (0..lines.len())
        .filter(|i| lines[*i] == "!insertmacro _PADDOCK_STOP_UNKNOWN")
        .collect();
    let [in_place, installer] = stops[..] else {
        panic!("{lines:#?}")
    };
    let otherwise = from + position(&lines[from..], "${Else}");
    assert!(from < real && real < otherwise && otherwise < in_place);
    assert!(in_place < position(&lines, "!else") && position(&lines, "!else") < installer);
    // The branch of a real uninstall asks Restart Manager and never ends the uninstaller.
    let branch = lines[real..otherwise].join("\n");
    assert!(branch.contains("_PADDOCK_STOP_FALLBACK"), "{branch}");
    assert!(
        !branch.contains("ABORT") && !branch.contains("Quit"),
        "{branch}"
    );
    assert!(
        include_macro("_PADDOCK_STOP_UNKNOWN")
            .join("\n")
            .contains("PADDOCK_ABORT")
    );
}
