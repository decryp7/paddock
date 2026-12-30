//! The files that the installers ship beside the programs: the launch agent of the macOS bundle and the hooks of the Windows installer.

/// The launch agent the bundle ships (under `Library/LaunchAgents`) is generated from the service's spec, so the app, the shared manager's
/// "is the registered definition current" check and the file cannot disagree; `PADDOCK_WRITE_TS=1` rewrites it.
#[test]
fn the_bundled_launch_agent_is_generated_from_the_services_spec() {
    let name = format!("{}.plist", pitwall_app_lib::service_manager::LABEL);
    paddock_commands::testing::sync_generated(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("macos").join(&name),
        &pitwall_app_lib::service_manager::bundled_plist(),
        paddock_commands::testing::WriteMode::from_env(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
}

/// The launch agent restarts the server (KeepAlive), runs the bundled program and marks it supervised.
#[test]
fn the_launch_agent_plist_keeps_the_bundled_server_alive() {
    let plist = include_str!("../../macos/net.decryptology.pitwall.service.plist");
    assert!(plist.contains("<key>BundleProgram</key>\n    <string>Contents/MacOS/pitwall-server</string>"));
    assert!(plist.contains("<key>KeepAlive</key>\n    <true/>"));
    assert!(plist.contains("<key>PITWALL_SERVICE</key>"));
    assert!(plist.contains("<string>net.decryptology.pitwall.service</string>"));
}

/// The installer registers the service with the server program's own verbs.
#[test]
fn the_installer_registers_and_removes_the_service() {
    let hooks = include_str!("../../windows/installer-hooks.nsh");
    assert!(hooks.contains("pitwall-server.exe\" install") && hooks.contains("pitwall-server.exe\" uninstall"));
    // The install verb refuses a folder outside Program Files, one users can write and another copy's registration
    // (plan B6): the installer shows the program's own words, which say what to do, not only its exit code.
    let post = hook_body(hooks, "NSIS_HOOK_POSTINSTALL");
    assert!(
        post.contains("PADDOCK_INSTALL_SETUP") && post.contains("_PITWALL_REGISTER_SERVICE"),
        "{post}"
    );
    let register = macro_body(hooks, "_PITWALL_REGISTER_SERVICE");
    assert!(
        register.contains("nsExec::ExecToStack '\"$INSTDIR\\pitwall-server.exe\" install'"),
        "{register}"
    );
    assert!(
        register.contains("Pop $1") && register.contains("$1") && register.contains("pitwall-server.exe\" check-install'"),
        "the refusal's words are shown: {register}"
    );
}

fn macro_body<'a>(hooks: &'a str, name: &str) -> &'a str {
    hooks
        .split(&format!("!macro {name}"))
        .nth(1)
        .and_then(|m| m.split("!macroend").next())
        .unwrap_or_else(|| panic!("no macro {name}"))
}

fn hook_body<'a>(hooks: &'a str, name: &str) -> &'a str {
    macro_body(hooks, name)
}

/// Plan B6b, the security review of B6 (P2-4): the installer never runs a program of the install folder before the folder
/// is checked. In the installer `check-dir` (and the per-user guard) come before the service's `uninstall`, and both come
/// before any program is ended; in the uninstaller the service step asks `check-dir` itself.
#[test]
fn the_installer_checks_the_folder_before_it_runs_any_program_of_it() {
    let hooks = include_str!("../../windows/installer-hooks.nsh");
    let pre = hook_body(hooks, "NSIS_HOOK_PREINSTALL");
    let at = |m: &str| pre.find(m).unwrap_or_else(|| panic!("PREINSTALL does not call {m}: {pre}"));
    assert!(at("PADDOCK_INSTALLING") < at("PADDOCK_CHECK_DIR"));
    assert!(at("PADDOCK_CHECK_DIR") < at("PADDOCK_GUARD_PER_USER"));
    assert!(at("PADDOCK_GUARD_PER_USER") < at("_PITWALL_UNREGISTER_SERVICE"));
    assert!(at("_PITWALL_UNREGISTER_SERVICE") < at("PADDOCK_STOP_ALL"));
    assert!(
        !pre.contains("pitwall-server.exe"),
        "PREINSTALL runs the server program only through the guarded macro: {pre}"
    );
    let unreg = macro_body(hooks, "_PITWALL_UNREGISTER_SERVICE");
    assert!(!unreg.contains("_PADDOCK_"), "only the include's public macros: {unreg}");
    let check = unreg.find("PADDOCK_DIR_ACCEPTED").expect("the uninstaller asks check-dir");
    let run = unreg.find("pitwall-server.exe\" uninstall").expect("the verb runs");
    assert!(check < run, "{unreg}");
    // The installer aborts when the service cannot be removed (it must not be left to restart the server); the uninstaller, which
    // cannot abort, removes it with sc.exe only when the include trusts the folder and paddock-setup.exe is missing.
    assert!(unreg.contains("PADDOCK_LEVEL_TOOL_FAILED"), "{unreg}");
    // It aborts only while the service is still registered: `sc query` answering 1060 (does not exist) lets the install go on.
    let (_, installer) = unreg.split_once("!else").expect("an installer branch");
    let query = installer
        .find("sc.exe\" query Pitwall")
        .expect("the installer asks sc query after a failed removal");
    assert!(
        query < installer.find("PADDOCK_ABORT").unwrap() && installer.contains("1060"),
        "{installer}"
    );
    assert!(installer.contains("or uninstall Pitwall first"), "{installer}");
    assert!(
        unreg.contains("$PaddockTrusted == 1") && unreg.contains("sc.exe\" delete Pitwall"),
        "{unreg}"
    );
    let pre_un = hook_body(hooks, "NSIS_HOOK_PREUNINSTALL");
    assert!(!pre_un.contains("pitwall-server.exe"), "{pre_un}");
    assert!(pre_un.contains("_PITWALL_UNREGISTER_SERVICE"));
}
