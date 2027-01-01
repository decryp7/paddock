// Extracted from gates.rs (user decision 417): one file per gate row, so a row changes in one place.
use super::super::skip::{self, NotHere, NotReachedWhat, ReachProof, SkipReason};
use super::{Facts, Need, Planned, build_dir, gate, inactive_app, is_gate_workspace, named_build_dir, workspaces};
use crate::cargo_target;
use crate::kept_folders::WINDOWS_LINT;
use serde_json::Value;

/// The host-target Clippy of a workspace (`cargo clippy`, `-D warnings`): the row of an active app, and of an inactive app the push
/// reaches too (the row table's `Inactive::Runs`, decision 229). A heavy row through sccache that runs beside the others (rank 2).
pub(super) fn host_clippy_row(ws: &str, all_features: bool, facts: &Facts) -> Planned {
    let mut clippy: Vec<&str> = vec!["clippy", "--workspace", "--all-targets"];
    if all_features {
        clippy.push("--all-features");
    }
    clippy.extend(["--locked", "--", "-D", "warnings"]);
    let mut g = gate(
        format!("clippy {ws}"),
        ws,
        "cargo",
        &clippy,
        2,
        "fix the lints it printed (a Clippy that needs `--fix` runs on your own files only)".into(),
    );
    g.heavy = true;
    // The build folder goes in as cargo configuration, never as `CARGO_TARGET_DIR` (sccache hashes it: crate::cargo_target).
    if let Some(dir) = named_build_dir(facts, ws) {
        g.args = cargo_target::with_target_dir(&g.args, &dir);
    }
    g.progress = super::super::progress::Progress::CargoJson;
    g.build_dir = Some(build_dir(facts, ws, None));
    Planned::Run(g)
}

/// The workspaces that are also looked at with their default features, each with all of them in the first look. A program of ours is built
/// without the kit's `test-support`, so a test module that needs it and isn't marked for it compiles in the first look and not in the second
/// (run 15321). Here only for this system: the same form for Windows is CI's, in the job `kit` on its Windows leg.
const ALSO_WITH_DEFAULTS: [&str; 1] = ["kit"];

/// The second look at a workspace of [`ALSO_WITH_DEFAULTS`], in the build folder of the first: 4 s after a change, 93 s the first time.
pub(super) fn default_clippy_row(ws: &str, facts: &Facts) -> Option<Planned> {
    let Planned::Run(mut g) = ALSO_WITH_DEFAULTS.contains(&ws).then(|| host_clippy_row(ws, false, facts))? else {
        return None;
    };
    g.id = format!("clippy-default {ws}");
    g.next = "what only a test needs is marked for its feature, such as `cfg(all(test, feature = \"test-support\"))`".into();
    Some(Planned::Run(g))
}

/// The Windows Clippy of a workspace (`cargo xwin clippy`, `-D warnings`), or the skip that says why it has none: it exists for `crates`,
/// an app that opts in with `windowsClippy` and the developer tools of [`WINDOWS_LINTED_TOOLS`]. An inactive app's workspace gets it
/// too (the row table's `Inactive::Runs`, decision 218). A heavy row through sccache that runs beside the others (rank 3).
pub(super) fn windows_clippy_row(ws: &str, all_features: bool, facts: &Facts) -> Planned {
    if !(all_features || facts.windows_clippy.contains(ws) || WINDOWS_LINTED_TOOLS.contains(&ws)) {
        return Planned::Skip {
            id: format!("clippy-windows {ws}"),
            reason: SkipReason::NotHere(NotHere::NoWindowsLint(ws.to_string())),
        };
    }
    let mut args: Vec<&str> = vec![
        "xwin",
        "clippy",
        "--target",
        "x86_64-pc-windows-msvc",
        "--workspace",
        "--all-targets",
    ];
    if all_features {
        args.push("--all-features");
    }
    args.extend(["--locked", "--", "-D", "warnings"]);
    let mut g = gate(
        format!("clippy-windows {ws}"),
        ws,
        "cargo",
        &args,
        3,
        "an import or helper used only by a unix-gated test is dead code on Windows (lessons.md, \"Windows-only assumptions in tests\"): gate it with cfg too. If rustup says the target is not installed: `rustup target add x86_64-pc-windows-msvc --toolchain <the channel in rust-toolchain.toml>` (the pinned toolchain has no extra targets until you add one). If ./dev warned that it uses a toolchain of its own, rustup adds no target to that one: first repair rustup's, with no jobs running: `rustup toolchain uninstall <the channel>`, then `rustup toolchain install <the channel>`".into(),
    );
    g.heavy = true;
    g.need = Need::Tool("cargo-xwin".into());
    // Its own folder also beside cargo's default one (`target/xwin`, relative to the row's folder): without it the Windows Clippy built
    // in `<ws>/target` beside the host Clippy while it locked `<ws>/target/xwin`, and waited inside cargo, where the hang detector
    // saw no progress (Debrief's row ended hung after 900 s, user decision 756b).
    let dir = named_build_dir(facts, ws).unwrap_or_else(|| "target".into());
    g.args = cargo_target::with_target_dir(&g.args, &format!("{dir}/{WINDOWS_LINT}"));
    g.progress = super::super::progress::Progress::CargoJson;
    g.build_dir = Some(build_dir(facts, ws, Some(WINDOWS_LINT)));
    Planned::Run(g)
}

/// The Windows Clippy rows of the inactive apps that opt in (`windowsClippy`) and that the push's own rows do not name: one that the
/// plan does not reach is a skip with its reason, and when the plan lists no reach at all the row is NOT MEASURED, never a pass
/// (ER-33; the same stance as the `tests` row). An app reached through dependencies only is in the aggregate `clippy dependents` skip.
pub(super) fn inactive_windows_unreached(plan: &Value, facts: &Facts) -> Vec<Planned> {
    let proof = ReachProof::of(plan);
    let reached = workspaces(plan);
    facts
        .windows_clippy
        .iter()
        .filter(|ws| inactive_app(facts, ws).is_some() && is_gate_workspace(ws))
        .filter_map(|ws| {
            let id = format!("clippy-windows {ws}");
            if proof.is_ok() && reached.contains(ws) {
                None
            } else {
                Some(skip::not_reached(&proof, id, &NotReachedWhat::InactiveWindowsClippy(ws.clone())))
            }
        })
        .collect()
}

/// The workspaces without a contract key for it whose Clippy also runs for Windows here, through xwin on the Mac like `crates` (user, 2026-11-26): four Windows-only
/// CI failures in `tools/paddock-dev` in one day, the latest an import used only by `cfg(unix)` tests (dead code on Windows), found
/// only by CI's Windows leg. Selected by the plan like every other row: a tool the change reaches.
pub const WINDOWS_LINTED_TOOLS: &[&str] = &["kit", "tools/paddock-dev"];

/// Why a workspace gets no Windows lint here. An app opts in with `windowsClippy` in its `paddock.ci.json`; a workspace with no
/// such contract (a tool other than [`WINDOWS_LINTED_TOOLS`]) is linted by CI's own job on every OS leg, so on Windows natively.
pub(in crate::pre_push) fn windows_skip_reason(ws: &str) -> String {
    if ws.starts_with("apps/") {
        "CI lints this workspace on the host OSes only (no windowsClippy in its paddock.ci.json)".into()
    } else {
        format!("{ws} has no paddock.ci.json contract: CI's own job runs cargo clippy on its Windows leg natively, so no xwin lint here")
    }
}
