//! C91: the per-machine installer contract (family ADR 0053 section 8). An app whose Windows installer is `perMachine`
//! (`bundle.windows.nsis.installMode`, read from tauri.windows.conf.json over tauri.conf.json) must use the shared include:
//! its installer hooks include paddock-per-machine.nsh and call the include's macros from the hooks the ADR names; its updater
//! runs `passive` (`quiet` cannot elevate); the generated stop list, the include copy and the exclusions file are there (their
//! content is checked by paddock-service's `per_machine` test, which runs with this check: ./dev plan PER_MACHINE_INPUT); and the
//! app's release workflow stages paddock-setup.exe before the bundle (scripts/stage-paddock-setup.mjs), without which the include's
//! `File` has nothing to embed.
//! Not checked yet, because they land with their own work packages: the app declares InstallScope::PerMachine (S6), the compiled
//! update key equals plugins.updater.pubkey (S7) and no tauri-plugin-autostart on the Windows target (S5, PM-b).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C91-per-machine.mjs`, retired with decision 371): its answers are recorded
//! in `tests/fixtures/check/recorded/c91-*.json` and `tests/it/check_c91.rs` holds this check to them.

use super::finding::Finding;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Needs};
use serde_json::{Map, Value};

const RULE: u32 = 42;
const INCLUDE: &str = "paddock-per-machine.nsh";

/// The macros each hook must call (ADR 0053 section 2).
const REQUIRED: [(&str, &[&str]); 4] = [
    (
        "NSIS_HOOK_PREINSTALL",
        &[
            "PADDOCK_INSTALLING",
            "PADDOCK_CHECK_DIR",
            "PADDOCK_GUARD_PER_USER",
            "PADDOCK_STOP_ALL",
        ],
    ),
    (
        "NSIS_HOOK_POSTINSTALL",
        &["PADDOCK_INSTALL_SETUP", "PADDOCK_CLEAN_RUN_VALUES", "PADDOCK_FINISH_INSTALL"],
    ),
    (
        "NSIS_HOOK_PREUNINSTALL",
        &[
            "PADDOCK_INSTALLING",
            "PADDOCK_REINSTALL_AS_UPDATE",
            "PADDOCK_STOP_ALL",
            "PADDOCK_CLEAN_RUN_VALUES",
            "PADDOCK_REMOVE_PROGRAM_FILES",
        ],
    ),
    ("NSIS_HOOK_POSTUNINSTALL", &["PADDOCK_FINISH_UNINSTALL"]),
];

/// The text of one hook macro, or `None` when the hooks file does not define it.
fn hook_body<'a>(hooks: &'a str, name: &str) -> Option<&'a str> {
    let start = hooks.find(&format!("!macro {name}"))?;
    let end = hooks[start..].find("!macroend").map(|e| start + e);
    Some(&hooks[start..end.unwrap_or(hooks.len())])
}

fn json(ctx: &Ctx, path: &str) -> Option<Value> {
    serde_json::from_str(&ctx.read(path)?).ok()
}

/// `value[a][b]..` as an object (empty when a step is missing or not an object): the JavaScript `{ ...x?.a?.b }`.
fn object_at(value: Option<&Value>, path: &[&str]) -> Map<String, Value> {
    let mut at = value;
    for key in path {
        at = at.and_then(|v| v.get(key));
    }
    at.and_then(Value::as_object).cloned().unwrap_or_default()
}

/// `{ ...base, ...over }`.
fn merged(base: Option<&Value>, over: Option<&Value>, path: &[&str]) -> Map<String, Value> {
    let mut out = object_at(base, path);
    out.extend(object_at(over, path));
    out
}

/// A value as the JavaScript template prints it.
fn shown(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "unset".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn truthy_string(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// The check.
pub struct C91;

impl Check for C91 {
    fn id(&self) -> &'static str {
        "C91"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "Per-machine installers use the shared include"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Apps
    }

    fn needs(&self) -> Needs {
        Needs::Rust
    }

    fn control(&self) -> Control {
        Control {
            files: vec![(
                "app/src-tauri/tauri.conf.json",
                "{\"bundle\": {\"windows\": {\"nsis\": {\"installMode\": \"perMachine\"}}}}\n",
            )],
            expect: vec![
                (".gitea/workflows/paddock-release.yml", 1),
                ("app/src-tauri/tauri.conf.json", 1),
                ("app/src-tauri/tauri.conf.json", 1),
                ("app/src-tauri/windows/paddock-per-machine.generated.nsh", 1),
                ("app/src-tauri/windows/paddock-per-machine.nsh", 1),
                ("app/src-tauri/windows/per-machine.json", 1),
            ],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let dir = ctx.config().str("tauriDir").to_string();
        let app = ctx.config().app().to_string();
        let base = json(ctx, &format!("{dir}/tauri.conf.json"));
        let win = json(ctx, &format!("{dir}/tauri.windows.conf.json"));
        let done = |findings: Vec<Finding>| CheckOutput {
            findings,
            probes: 1,
            completed: true,
            precondition: Precondition {
                met: true,
                detail: "the Tauri configuration was read".into(),
            },
        };
        let nsis = merged(base.as_ref(), win.as_ref(), &["bundle", "windows", "nsis"]);
        if nsis.get("installMode").and_then(Value::as_str) != Some("perMachine") {
            return done(Vec::new());
        }
        let mut f: Vec<Finding> = Vec::new();
        let mut bad = |file: &str, message: String, fix: String| f.push(Finding::error("C91", RULE, file, 1, message, fix));
        let conf_file = if ctx.exists(&format!("{dir}/tauri.windows.conf.json")) {
            format!("{dir}/tauri.windows.conf.json")
        } else {
            format!("{dir}/tauri.conf.json")
        };

        let updater = merged(base.as_ref(), win.as_ref(), &["plugins", "updater", "windows"]);
        if updater.get("installMode").and_then(Value::as_str) != Some("passive") {
            bad(
                &conf_file,
                format!(
                    "the updater's windows.installMode is \"{}\", a per-machine app needs \"passive\" (\"quiet\" cannot elevate)",
                    shown(updater.get("installMode"))
                ),
                "Set plugins.updater.windows.installMode to \"passive\".".into(),
            );
        }
        let hooks_file = truthy_string(nsis.get("installerHooks")).map(str::to_string);
        match &hooks_file {
            None => bad(
                &conf_file,
                "a perMachine app has no bundle.windows.nsis.installerHooks, so nothing calls the shared installer include".into(),
                format!("Set installerHooks to a hooks file that includes {INCLUDE}."),
            ),
            Some(h) => {
                let hooks_path = format!("{dir}/{}", h.strip_prefix("./").unwrap_or(h));
                match ctx.read(&hooks_path) {
                    None => bad(
                        &conf_file,
                        format!("{hooks_path} (installerHooks) does not exist"),
                        "Create the hooks file.".into(),
                    ),
                    Some(hooks) if !hooks.contains(INCLUDE) => bad(
                        &hooks_path,
                        format!("{hooks_path} does not include {INCLUDE}"),
                        format!("!include \"${{__FILEDIR__}}\\{INCLUDE}\" (and the generated stop list before it)."),
                    ),
                    Some(hooks) => {
                        for (hook, macros) in REQUIRED {
                            let body = hook_body(&hooks, hook);
                            for m in macros {
                                if !body.is_some_and(|b| b.contains(m)) {
                                    bad(
                                        &hooks_path,
                                        format!("{hook} does not call {m} (ADR 0053 section 2)"),
                                        format!("Add !insertmacro {m} to {hook}."),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
        let win_dir = match &hooks_file {
            Some(h) => {
                let h = h.strip_prefix("./").unwrap_or(h);
                // The JavaScript `replace(/\/[^/]*$/, '')`: the last path segment goes; a name with no slash stays whole.
                format!("{dir}/{}", h.rfind('/').map_or(h, |i| &h[..i]))
            }
            None => format!("{dir}/windows"),
        };
        for name in ["paddock-per-machine.nsh", "paddock-per-machine.generated.nsh", "per-machine.json"] {
            if !ctx.exists(&format!("{win_dir}/{name}")) {
                bad(
                    &format!("{win_dir}/{name}"),
                    format!("{win_dir}/{name} is missing"),
                    "Run `PADDOCK_WRITE_TS=1 cargo test -p paddock-service --lib per_machine` (the include copy and the stop list); per-machine.json holds the exclusions and the forced-end statements.".into(),
                );
            }
        }
        let workflows = ctx.workflows();
        let wf = workflows.iter().find(|w| w.file.ends_with(&format!("{app}-release.yml")));
        if !wf.is_some_and(|w| w.text.contains("stage-paddock-setup")) {
            bad(
                &wf.map_or_else(
                    || format!("{}/{app}-release.yml", ctx.config().str("workflowsDir")),
                    |w| w.file.clone(),
                ),
                format!("the {app} release workflow does not stage paddock-setup.exe before the bundle (stage-paddock-setup)"),
                "Pass windows-pre-bundle: node scripts/stage-paddock-setup.mjs --app <app> to app-release.yml.".into(),
            );
        }
        done(f)
    }
}
