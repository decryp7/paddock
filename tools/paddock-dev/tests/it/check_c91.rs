//! C91 (per-machine installers use the shared include), ported from the JavaScript host (decision 371): the Rust check against the
//! JavaScript check's answers, on fixture trees and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_runs, tree_of};

const CONF: &str = "app/src-tauri/tauri.conf.json";
const WIN: &str = "app/src-tauri/tauri.windows.conf.json";
const HOOKS: &str = "app/src-tauri/windows/hooks.nsh";
const PER_MACHINE: &str = "{\"bundle\": {\"windows\": {\"nsis\": {\"installMode\": \"perMachine\", \"installerHooks\": \"./windows/hooks.nsh\"}}}, \"plugins\": {\"updater\": {\"windows\": {\"installMode\": \"passive\"}}}}";
const GOOD_HOOKS: &str = "!include \"${__FILEDIR__}\\paddock-per-machine.nsh\"\n!macro NSIS_HOOK_PREINSTALL\n  !insertmacro PADDOCK_INSTALLING\n  !insertmacro PADDOCK_CHECK_DIR\n  !insertmacro PADDOCK_GUARD_PER_USER\n  !insertmacro PADDOCK_STOP_ALL\n!macroend\n!macro NSIS_HOOK_POSTINSTALL\n  !insertmacro PADDOCK_INSTALL_SETUP\n  !insertmacro PADDOCK_CLEAN_RUN_VALUES\n  !insertmacro PADDOCK_FINISH_INSTALL\n!macroend\n!macro NSIS_HOOK_PREUNINSTALL\n  !insertmacro PADDOCK_INSTALLING\n  !insertmacro PADDOCK_REINSTALL_AS_UPDATE\n  !insertmacro PADDOCK_STOP_ALL\n  !insertmacro PADDOCK_CLEAN_RUN_VALUES\n  !insertmacro PADDOCK_REMOVE_PROGRAM_FILES\n!macroend\n!macro NSIS_HOOK_POSTUNINSTALL\n  !insertmacro PADDOCK_FINISH_UNINSTALL\n!macroend\n";

#[test]
fn c91_a_per_machine_app_that_uses_the_include_fully_is_clean_and_a_per_user_app_is_not_read() {
    let good = tree_of(&[
        (CONF, PER_MACHINE),
        (HOOKS, GOOD_HOOKS),
        ("app/src-tauri/windows/paddock-per-machine.nsh", "x"),
        ("app/src-tauri/windows/paddock-per-machine.generated.nsh", "x"),
        ("app/src-tauri/windows/per-machine.json", "{}"),
        (
            ".gitea/workflows/fixture-release.yml",
            "jobs:\n  bundle:\n    steps:\n      - run: node scripts/stage-paddock-setup.mjs --app x\n",
        ),
    ]);
    hold("c91-good", "C91", good.path());
    let per_user = tree_of(&[(CONF, "{\"bundle\": {\"windows\": {\"nsis\": {\"installMode\": \"currentUser\"}}}}")]);
    hold("c91-per-user", "C91", per_user.path());
    hold("c91-none", "C91", tree_of(&[("a.txt", "x")]).path());
}

#[test]
fn c91_every_missing_piece_of_the_contract_is_an_error_at_its_file() {
    // No hooks at all, the updater quiet, no include files, no release workflow; the windows config overrides the base.
    let nothing = tree_of(&[
        (
            CONF,
            "{\"bundle\": {\"windows\": {\"nsis\": {\"installMode\": \"perMachine\"}}}, \"plugins\": {\"updater\": {\"windows\": {\"installMode\": \"quiet\"}}}}",
        ),
        (WIN, "{\"plugins\": {\"updater\": {\"windows\": {}}}}"),
    ]);
    hold("c91-nothing", "C91", nothing.path());
    // Hooks file named but absent; the third form: hooks without the include and one hook short of macros.
    let absent = tree_of(&[(CONF, PER_MACHINE)]);
    hold("c91-hooks-absent", "C91", absent.path());
    let short = tree_of(&[
        (CONF, PER_MACHINE),
        (
            HOOKS,
            "!macro NSIS_HOOK_PREINSTALL\n  !insertmacro PADDOCK_INSTALLING\n!macroend\n!macro NSIS_HOOK_POSTINSTALL\n",
        ),
        (
            ".gitea/workflows/fixture-release.yml",
            "jobs:\n  bundle:\n    steps:\n      - run: build\n",
        ),
    ]);
    hold("c91-hooks-short", "C91", short.path());
    let without_include = tree_of(&[(CONF, PER_MACHINE), (HOOKS, "!macro NSIS_HOOK_PREINSTALL\n!macroend\n")]);
    hold("c91-no-include", "C91", without_include.path());
    // A hooks name with no folder: the JavaScript folder rule leaves the name whole.
    let flat = tree_of(&[(
        CONF,
        "{\"bundle\": {\"windows\": {\"nsis\": {\"installMode\": \"perMachine\", \"installerHooks\": \"hooks.nsh\"}}}}",
    )]);
    hold("c91-flat", "C91", flat.path());
}

#[test]
fn c91_files_that_are_not_json_are_read_as_absent() {
    hold("c91-broken-json", "C91", tree_of(&[(CONF, "{not json"), (WIN, "[1,")]).path());
}

#[test]
fn live_c91_tree_run_completes() {
    live_tree_runs("C91", "", "paddock");
}
