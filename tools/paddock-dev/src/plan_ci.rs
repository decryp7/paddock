//! The CI half of the planner: the matrix legs of the affected apps, the base of a run, the `--ci` outputs and summary and
//! the command line. The port of the rest of the retired `scripts/affected.mjs` (`matrix`, `onlyApp`, `wantsWebkit`,
//! `chooseBase`, `ciOutputs`, `summary`, `commitLintRange`, `parseArgs` and `ci`); the rules that decide which projects a change
//! reaches are in [`crate::plan`].

use crate::host_tests::{HostTests, and_filters};
use crate::plan::RepoGraph;
use paddock_repo_graph::join_normalized;
use serde_json::{Map, Value, json};

/// The runner that carries an app's UI half, prepare steps and checks (the others run only the Rust gates).
pub const LINUX: &str = "ubuntu-latest";

/// What `matrix` was asked.
#[derive(Default, Clone, Copy)]
pub struct MatrixOpts {
    /// A member run (a pull request, or a dispatch with a `base`, see [`member_run`]): narrow nextest to the reached crates of
    /// the app's workspace.
    pub narrow: bool,
    /// The run wants the WebKit tests.
    pub webkit: bool,
    /// The run tests every package on every OS, whatever `hostTests` says (the nightly, a tag's or an app's release gates: see
    /// [`full_os`]).
    pub full_os: bool,
}

fn strings(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

/// The Cargo workspace folder of an app's CI contract (`dir` joined with `cargo`), empty for an app without Rust: the one reading of it,
/// for the app's package filter here and for the grading of a FLAKY test ([`crate::ci_runs::green::Touched`]).
pub fn app_cargo_dir(app: &Value) -> String {
    if truthy(app.get("cargo")) {
        join_normalized(&text(app, "dir"), &text(app, "cargo")).unwrap_or_default()
    } else {
        String::new()
    }
}

fn flag(b: bool) -> Value {
    json!(if b { "true" } else { "false" })
}

fn has_len(v: Option<&Value>) -> bool {
    v.and_then(Value::as_array).is_some_and(|a| !a.is_empty())
}

fn kinds_of(plan: &Value, app: &str) -> Vec<String> {
    plan["kinds"][app]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

/// Whether a run is a member's or a fix round's (not the final head's): a manual dispatch with a `base` (a branch run: the
/// diff from the base is what it tests) and no `since_run`. A push to main, a tag, the nightly, a manual run with no base and an
/// app's own gates (`PLAN_APP`) are full runs and are never narrowed (ER-8: the full run on the final head catches what the
/// narrowed ones missed). `since_run` reruns narrow themselves by failed tests ([`crate::plan_since`]).
pub fn member_run(event: &str, input_base: &str, since_run: &str, plan_app: Option<&str>) -> bool {
    event == "workflow_dispatch" && !input_base.trim().is_empty() && since_run.trim().is_empty() && plan_app.is_none()
}

/// The nextest filterset (`package(=a) | package(=b)`) of the packages of one Cargo workspace (`cargo_dir`, owned by `project`:
/// `crates`, `paddock-dev` or `app:<name>`) that a change reaches, when `narrow`; empty (every test) when not narrowing, when the
/// plan says everything, when it names no package, when it names them all, or when the project has a reason beyond Cargo.
pub fn package_filter(plan: &Value, graph: &RepoGraph, cargo_dir: &str, project: &str, narrow: bool) -> String {
    let members = graph.cargo.iter().filter(|(_, n)| n.workspace == cargo_dir).count();
    let hit: Vec<String> = crate::plan::reached_workspaces(plan)
        .narrowed_names(cargo_dir)
        .map(|n| n.into_iter().collect())
        .unwrap_or_default();
    let all = plan["all"].as_bool().unwrap_or(false);
    // Only when every reason the plan gave for the project is a Cargo reach (`cargoOnly`): a UI file, an installer file, a lockfile
    // or a script reaches tests that no package list names, so the project then runs whole. A plan without the list narrows nothing.
    let cargo_only = plan["cargoOnly"].as_array().is_some_and(|a| a.iter().any(|p| p == project));
    if narrow && !all && cargo_only && !hit.is_empty() && hit.len() < members {
        package_filterset(&hit)
    } else {
        String::new()
    }
}

/// The nextest filterset (`package(=a) | package(=b)`) of the named packages: the one spelling of it ([`package_filter`] and the
/// `overlap-tests` row of `check --pre-push`).
pub fn package_filterset(names: &[String]) -> String {
    names.iter().map(|n| format!("package(={n})")).collect::<Vec<_>>().join(" | ")
}

/// The package filters of the two workspaces that are not apps, as the plan's `filters` object (`crates`, `paddockDev`; empty: every
/// test): [`ci_outputs`] writes them as `crates_filter` and `paddock_dev_filter`, read by the host legs of the `crate` job and the
/// tests of the `paddock-dev` job. The Linux crate tests run whole under coverage in the `crates` job: a coverage figure of a
/// narrowed run would not be the workspace's.
pub fn package_filters(plan: &Value, graph: &RepoGraph, narrow: bool) -> Value {
    json!({
        "crates": package_filter(plan, graph, "crates", "crates", narrow),
        "paddockDev": package_filter(plan, graph, "tools/paddock-dev", "paddock-dev", narrow),
    })
}

/// Whether a run tests every package on every OS (no `hostTests` scope): the nightly (a `schedule` event, or the nightly's own
/// `os_full` input, which also covers its manual dispatch), a tag run, a release workflow's gates (`release`) and an app's own gates
/// (`PLAN_APP`). Every other run (a pull request, a member or fix-round dispatch, a push to main, a manual run) tests the OS-specific
/// code on each OS and the rest on Linux (the ADR 0080 amendment, docs/adr/amendments/0080-os-scoped-placement-2026-11-22.md on docs/adr-audit-2026-11-22: the nightly and the release gates are the full runs).
pub fn full_os(env: &dyn Fn(&str) -> Option<String>) -> bool {
    let set = |k: &str| env(k).is_some_and(|v| v == "true" || v == "1");
    set("PLAN_FULL_OS")
        || set("PLAN_RELEASE")
        || env("PLAN_APP").is_some_and(|a| !a.is_empty())
        || env("GITHUB_EVENT_NAME").as_deref() == Some("schedule")
        || env("GITHUB_REF").is_some_and(|r| r.starts_with("refs/tags/"))
}

/// Whether this run measures coverage: the nightly (`os_full`), a release's gates and a tag. A train, a branch, a pull request and a push
/// to main run plain nextest, so the Linux tests of the `crate` job are cacheable like every other leg (user decision 2026-11-26, ADR 0116
/// D4 amended; ci.yml's `crates` job guards its coverage step with the same three conditions, and a conformance test keeps them equal).
pub fn coverage_run(env: &dyn Fn(&str) -> Option<String>) -> bool {
    let set = |k: &str| env(k).is_some_and(|v| v == "true" || v == "1");
    set("PLAN_FULL_OS") || set("PLAN_RELEASE") || env("GITHUB_REF").is_some_and(|r| r.starts_with("refs/tags/"))
}

/// How many parallel jobs the `crate` job's Linux tests are split into when coverage does not run (user decision 2026-11-26).
pub const LINUX_PARTITIONS: usize = 3;

/// The partition (0-based) of a package: a stable hash of its name, so a package stays in its job from one commit to the next (its build
/// and its cached pass do not move) and adding a package moves no other.
pub fn partition_of(package: &str, parts: usize) -> usize {
    // FNV-1a, 64 bit: a fixed, documented function, never the standard library's randomised hasher.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in package.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    (h % parts.max(1) as u64) as usize
}

/// Splits each Linux leg that tests the whole workspace into `parts` legs of whole packages, and labels every leg for the job name and
/// the steps that must run once per job (`part_extra`: Clippy and the feature-off runs stay on the first partition, `"false"` elsewhere).
/// A leg that is not split carries none of the three fields (the workflow reads a missing one as empty and `part_extra` as not false).
/// A package is in exactly one partition, so a partition's run proves whole packages and its record never stores half of one (nextest's
/// own `--partition` would split a package's tests across jobs). A leg that already has packages or a filter (hostTests, a member run) and
/// every non-Linux leg is left whole. `packages` are the workspace's package names.
pub fn partition_linux_legs(legs: Vec<Value>, packages: &[String], parts: usize) -> Vec<Value> {
    let mut out = Vec::new();
    for leg in legs {
        let linux = leg["os"].as_str() == Some(LINUX);
        let whole = leg["test_packages"].as_str().unwrap_or("").is_empty()
            && leg["test_filter"].as_str().unwrap_or("").is_empty()
            && leg["test_skip"].as_str().unwrap_or("").is_empty();
        if !linux || !whole || parts < 2 || packages.len() < parts {
            out.push(leg);
            continue;
        }
        for k in 0..parts {
            let mut p = leg.clone();
            let mine: Vec<&str> = packages
                .iter()
                .filter(|n| partition_of(n, parts) == k)
                .map(String::as_str)
                .collect();
            p["test_packages"] = json!(mine.join(" "));
            label_partition(&mut p, k, parts);
            // A partition with no package has nothing to test (said, never an empty list, which means everything).
            if mine.is_empty() {
                p["test_skip"] = json!("true");
            }
            out.push(p);
        }
    }
    out
}

/// Labels leg `p` as partition `k` (0-based) of `parts`: `part`, `part_label` (the job name suffix) and `part_extra` (the once-only
/// steps run on the first partition alone).
fn label_partition(p: &mut Value, k: usize, parts: usize) {
    p["part"] = json!(format!("{}/{parts}", k + 1));
    p["part_label"] = json!(format!(", {}/{parts}", k + 1));
    p["part_extra"] = json!(if k == 0 { "true" } else { "false" });
}

/// Splits each whole Linux leg of a workspace with one package (`paddock-dev`) into `parts` legs that differ only by label; the test
/// step reads the partition from `part_label` and runs nextest's own `--partition hash:k/n` (a hash of the test, stable when tests are
/// added; ci.yml). `partition_linux_legs` splits by package, which a one-package workspace cannot. A leg with packages, a filter or a skip,
/// and every non-Linux leg, is left whole (Windows and macOS are single runners).
pub fn partition_nextest_legs(legs: Vec<Value>, parts: usize) -> Vec<Value> {
    let mut out = Vec::new();
    for leg in legs {
        let whole = leg["os"].as_str() == Some(LINUX)
            && leg["test_packages"].as_str().unwrap_or("").is_empty()
            && (leg["test_filter"].as_str().unwrap_or("").is_empty() || leg["whole_tree_class"].as_bool() == Some(true))
            && leg["test_skip"].as_str().unwrap_or("").is_empty();
        if !whole || parts < 2 {
            out.push(leg);
            continue;
        }
        for k in 0..parts {
            let mut p = leg.clone();
            label_partition(&mut p, k, parts);
            out.push(p);
        }
    }
    out
}

/// The runners the `crate` and `paddock-dev` jobs run on: the one place the OS leg set is written (ADR 0123 §4).
pub const OS_LEGS: [&str; 3] = ["ubuntu-latest", "windows-latest", "macos-latest"];

/// [`OS_LEGS`] as the runner names the planner passes around.
pub fn os_legs() -> Vec<String> {
    OS_LEGS.iter().map(|s| s.to_string()).collect()
}

/// The legs of one of the two jobs that are not apps (`crate`, `paddock-dev`): one object per runner of `os_legs` with the packages
/// (`test_packages`, space-separated, for `-p`; empty: the workspace's) and the nextest filterset (`test_filter`) its tests run. A
/// Windows or macOS leg tests only what the workspace's `hostTests` names (OS-scoped tests); every leg also keeps the member run's
/// package filter, so a member run on a host leg tests the reached packages that a host tests. A workspace with no `hostTests` has
/// empty packages and the member filter alone on every leg: every test everywhere, as before.
pub fn workspace_legs(os_legs: &[String], host: Option<&HostTests>, member_filter: &str, reached: Option<&[String]>) -> Vec<Value> {
    os_legs
        .iter()
        .map(|os| {
            let scope = host.map(|h| h.scope(os)).unwrap_or_default();
            // A member run builds only the host packages it reaches (`reached`: the packages the plan names, given when the run is
            // narrowed); a run that reaches none of them has nothing to test on this host, said by `test_skip` (the step ends with a
            // notice), never by an empty list (which would mean the whole workspace).
            let (packages, skip) = match (reached, scope.packages.is_empty()) {
                (Some(r), false) => {
                    let hit: Vec<String> = scope.packages.iter().filter(|p| r.contains(p)).cloned().collect();
                    let none = hit.is_empty();
                    (hit, none)
                }
                _ => (scope.packages.clone(), false),
            };
            json!({
                "os": os,
                "test_packages": packages.join(" "),
                "test_filter": and_filters(member_filter, &scope.filter),
                "test_skip": if skip { "true" } else { "" },
            })
        })
        .collect()
}

/// The matrix legs of the affected apps: one object per app and operating system (paddock.ci.json `os`, default Linux only)
/// with the app's contract, the halves to run and the nextest filter (only when `narrow`: a pull request whose change reaches
/// part of the app's Cargo workspace; '' runs it all). The Linux leg runs everything the change reaches; a Windows or macOS leg
/// runs only the Rust gates, and only when the change reaches the Rust half.
pub fn matrix(plan: &Value, graph: &RepoGraph, opts: MatrixOpts) -> Result<Vec<Value>, String> {
    let mut legs_out: Vec<Value> = Vec::new();
    let apps: Vec<&str> = plan["apps"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    for name in apps {
        let app = graph.config(name);
        // An app with a workflow of its own is not a leg; an app with nothing to run (docs only) is no leg either.
        let runs = !truthy(app.get("workflow"))
            && (truthy(app.get("cargo")) || has_len(app.get("prepare")) || has_len(app.get("checks")) || has_len(app.get("ui")));
        if !runs {
            continue;
        }
        let mut oses = strings(app, "os");
        if oses.is_empty() {
            oses = vec![LINUX.to_string()];
        }
        if !oses.iter().any(|o| o == LINUX) {
            return Err(format!(
                "apps/{name}/paddock.ci.json: \"os\" must include {LINUX} (it carries the UI half and the checks)"
            ));
        }
        let dir = text(app, "dir");
        let cargo_dir = app_cargo_dir(app);
        let filter = if cargo_dir.is_empty() {
            String::new()
        } else {
            package_filter(plan, graph, &cargo_dir, &format!("app:{name}"), opts.narrow)
        };
        // hostTests (OS-scoped tests): what each Windows and macOS leg of this app tests; none declared, every test on every OS.
        let host = crate::host_tests::read(
            app,
            &format!("apps/{name}/paddock.ci.json"),
            &graph.derived(&format!("apps/{name}")).map_err(|e| e.to_string())?,
        )?;
        let kinds = kinds_of(plan, name);
        let rust = kinds.iter().any(|k| k == "rust");
        let ui = kinds.iter().any(|k| k == "ui");
        let join = |key: &str, sep: &str| strings(app, key).join(sep);
        let mut legs: Vec<Value> = Vec::new();
        for os in oses.iter().filter(|os| *os == LINUX || (rust && truthy(app.get("cargo")))) {
            let linux = os == LINUX;
            let tb = app.get("testBrowser").cloned().unwrap_or(Value::Null);
            let mut leg = Map::new();
            leg.insert("app".into(), json!(name));
            leg.insert("os".into(), json!(os));
            leg.insert("dir".into(), json!(dir));
            leg.insert("cargo".into(), json!(cargo_dir));
            leg.insert("nextest_config".into(), json!(text(app, "nextestConfig")));
            leg.insert("prepare".into(), json!(if linux { join("prepare", "\n") } else { String::new() }));
            leg.insert("checks".into(), json!(if linux { join("checks", "\n") } else { String::new() }));
            leg.insert(
                "rust_checks".into(),
                json!(if linux { join("rustChecks", "\n") } else { String::new() }),
            );
            leg.insert(
                "host_rust_checks".into(),
                json!(if linux { String::new() } else { join("hostRustChecks", "\n") }),
            );
            leg.insert("ui_checks".into(), json!(if linux { join("ui", "\n") } else { String::new() }));
            leg.insert(
                "angular_dir".into(),
                json!(if linux && truthy(app.get("angularDir")) {
                    join_normalized(&dir, &text(app, "angularDir")).unwrap_or_default()
                } else {
                    String::new()
                }),
            );
            leg.insert("last_packages".into(), json!(join("lastPackages", " ")));
            leg.insert("windows_clippy".into(), flag(truthy(app.get("windowsClippy"))));
            leg.insert("notices".into(), flag(linux && truthy(app.get("notices")) && (rust || ui)));
            leg.insert("process_patterns".into(), json!(join("processPatterns", "\n")));
            leg.insert("test_browser_prefix".into(), json!(text(&tb, "envPrefix")));
            leg.insert("test_browser_catalogue".into(), json!(text(&tb, "catalogue")));
            leg.insert("test_browser_no_sandbox".into(), flag(linux && truthy(tb.get("noSandboxOnLinux"))));
            leg.insert("display".into(), flag(linux && truthy(app.get("display"))));
            leg.insert("rust".into(), json!(rust));
            leg.insert("ui".into(), json!(linux && ui));
            leg.insert("filter".into(), json!(filter));
            // The packages (`-p`) and the nextest filterset this host leg tests, empty on Linux and for an app with no `hostTests`.
            let scope = host.as_ref().filter(|_| !opts.full_os).map(|h| h.scope(os)).unwrap_or_default();
            leg.insert("host_packages".into(), json!(scope.packages.join(" ")));
            leg.insert("host_filter".into(), json!(scope.filter));
            leg.insert("e2e_checks".into(), json!(""));
            leg.insert("e2e_shard".into(), json!(""));
            leg.insert("e2e_leg".into(), json!(""));
            leg.insert(
                "e2e_artifacts".into(),
                json!(if linux && ui { text(app, "e2eArtifacts") } else { String::new() }),
            );
            legs.push(Value::Object(leg));
        }
        // `e2e` (commands) with `e2eShards` (default 1): the end-to-end tests are legs of their own on Linux, one per shard `i/N`
        // (the command reads $E2E_SHARD and $E2E_INDEX), running at the same time; the main leg keeps the other UI lines.
        let shards = if ui && has_len(app.get("e2e")) {
            app.get("e2eShards").and_then(Value::as_u64).unwrap_or(1).max(1)
        } else {
            0
        };
        let base = legs.iter().find(|l| l["os"] == LINUX).cloned().unwrap_or(Value::Null);
        let derived = |checks: String, shard: String, leg: String| -> Value {
            let mut l = base.clone();
            for (k, v) in [
                ("prepare", json!("")),
                ("checks", json!("")),
                ("ui_checks", json!("")),
                ("rust", json!(false)),
                ("ui", json!(false)),
                ("display", json!("false")),
                ("notices", json!("false")), // the main leg checks them once
                ("e2e_checks", json!(checks)),
                ("e2e_shard", json!(shard)),
                ("e2e_leg", json!(leg)),
            ] {
                l[k] = v;
            }
            l
        };
        for i in 1..=shards {
            legs.push(derived(join("e2e", "\n"), format!("{i}/{shards}"), format!("e2e-{i}")));
        }
        // `e2eWebkit` (commands): the WebKit end-to-end tests, a leg of their own when the run asks for WebKit.
        if ui && opts.webkit && has_len(app.get("e2eWebkit")) {
            legs.push(derived(join("e2eWebkit", "\n"), String::new(), "e2e-webkit".to_string()));
        }
        legs_out.extend(legs);
    }
    Ok(legs_out)
}

// ---------------------------------------------------------------------------------------------------------- the installers

/// The apps that declare installers for installers.yml: a `bundle` block in their contract (`apps/<app>/paddock.ci.json`). An app
/// with the block is built by installers.yml's `bundle` job right after the landing (rule 54 (a6), decision 930 of 2026-12-23), never by a release workflow run beside the tests.
/// These apps are the demos (the reference apps of the windows, the browser jobs and the installers): the nightly plans them beside the
/// active apps while `nightly_demos` is on (decisions 892 and 907 of 2026-12-22). [`declares_bundle`] is the one place that says which they are.
pub fn bundle_capable(graph: &RepoGraph) -> std::collections::BTreeSet<String> {
    graph.apps.iter().filter(|a| declares_bundle(graph.config(a))).cloned().collect()
}

/// Whether an app's contract has a `bundle` block ([`bundle_capable`] for one contract).
pub fn declares_bundle(contract: &Value) -> bool {
    contract.get("bundle").is_some()
}

/// An app's `bundle` block, read: its runners with their bundle lists, and the sidecars the Linux and Windows legs start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleDecl {
    /// `(runner, bundle list, image)`, each runner once. The image is a name and tag in the project's own registry (`garage:<tag>`: no host,
    /// which is `ci_server::REAL`'s so no site is written twice (ER-62), and no owner, which is the repository's and which the runner masks
    /// in a job output) or empty for a runner that is not a container.
    pub legs: Vec<(String, String, String)>,
    /// The sidecar names.
    pub sidecars: Vec<String>,
}

fn is_word(s: &str, extra: &[char]) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || extra.contains(&c))
}

/// The `bundle` block of `app`'s contract, `None` when it has none. A block that does not read is an error naming the file, never
/// "no installers": the values go into a shell command line of a job, so they are limited to the words a bundle list and a sidecar
/// name are made of (parse at the edge).
pub fn bundle_decl(app: &Value, name: &str) -> Result<Option<BundleDecl>, String> {
    let at = format!("apps/{name}/paddock.ci.json: \"bundle\"");
    let Some(b) = app.get("bundle") else { return Ok(None) };
    let Some(obj) = b.as_object() else {
        return Err(format!("{at} must be an object with \"legs\" and \"sidecars\""));
    };
    let legs_in = obj
        .get("legs")
        .and_then(Value::as_array)
        .filter(|l| !l.is_empty())
        .ok_or_else(|| format!("{at} needs a non-empty \"legs\" list"))?;
    let mut legs: Vec<(String, String, String)> = Vec::new();
    for leg in legs_in {
        let os = text(leg, "os");
        let bundles = text(leg, "bundles");
        let image = text(leg, "image");
        if !image.is_empty() && (os != "ubuntu-latest" || !is_word(&image.replace(['.', ':', '-', '_'], "a"), &[])) {
            return Err(format!(
                "{at}: the {os} leg's \"image\" is {image:?}: only the ubuntu-latest leg runs in a container, named by name and tag alone (garage:<tag>): the registry host is the tool's and the owner is the repository's, so neither is written here (the runner drops a job output that holds the owner's name)"
            ));
        }
        if !OS_LEGS.contains(&os.as_str()) {
            return Err(format!("{at}: a leg's \"os\" is {os:?}, not one of {OS_LEGS:?}"));
        }
        if bundles.is_empty() || !bundles.split(',').all(|w| is_word(w, &[])) {
            return Err(format!(
                "{at}: the {os} leg's \"bundles\" is {bundles:?}, not a comma list of bundle names (deb,appimage)"
            ));
        }
        if legs.iter().any(|(o, _, _)| *o == os) {
            return Err(format!("{at}: the {os} leg is listed twice"));
        }
        legs.push((os, bundles, image));
    }
    let sidecars: Vec<String> = match obj.get("sidecars") {
        None => Vec::new(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|s| match s.as_str() {
                Some(s) if is_word(s, &['-', '_']) => Ok(s.to_string()),
                _ => Err(format!("{at}: a sidecar name is {s}, not a file stem (letters, digits, - and _)")),
            })
            .collect::<Result<_, _>>()?,
        Some(other) => return Err(format!("{at}: \"sidecars\" is {other}, not a list of names")),
    };
    // The Linux leg runs in a container; a leg with no image would run in the runner's own environment (run 11149), so it is an error here,
    // never an empty `matrix.image` (ER-54).
    if let Some((os, _, _)) = legs.iter().find(|(os, _, image)| os == "ubuntu-latest" && image.is_empty()) {
        return Err(format!(
            "{at}: the {os} leg needs an \"image\" (a name and tag such as garage:<tag>, without host or owner): without one the job would run in the runner's own environment"
        ));
    }
    Ok(Some(BundleDecl { legs, sidecars }))
}

/// How many apps one runner's installer job builds, one after the other (the two `Installers of <app>` slots of installers.yml's `bundle`
/// job; a test counts them). A runner that would build more is an error with its cause, never a silently skipped app.
pub const SLOTS: usize = 2;

/// One app on a runner: its name, its bundle list and its sidecars.
type AppSlot = (String, String, String);

/// The legs of installers.yml's `bundle` job: one object per runner (and image) that has a due app. A leg holds the runner (`os`), the
/// container (`registry`, the host of its registry, and `image`, its name and tag; both empty off Linux) and its apps in slots, `app1`,
/// `bundles1`, `sidecars1` (one per line), then the same with `2`; an unused slot is empty. No leg holds the repository owner's name: the
/// runner drops a job output that contains a value it masks, and the job joins `registry`, `github.repository_owner` and `image` itself
/// (run 11180). The tool names no app: what is built, and where, is the contract's. An app that is due and declares no block is an error
/// (the caller asked for installers the app cannot make), and so is a runner with more apps than [`SLOTS`].
pub fn bundle_legs(graph: &RepoGraph, due: &std::collections::BTreeSet<String>) -> Result<Vec<Value>, String> {
    // (os, image) -> the apps of that runner: app, its bundles and sidecars
    let mut runners: std::collections::BTreeMap<(String, String), Vec<AppSlot>> = std::collections::BTreeMap::new();
    for app in due {
        let decl = bundle_decl(graph.config(app), app)?
            .ok_or_else(|| format!("apps/{app}/paddock.ci.json has no \"bundle\" block, so it has no installers to plan"))?;
        for (os, bundles, image) in &decl.legs {
            runners
                .entry((os.clone(), image.clone()))
                .or_default()
                .push((app.clone(), bundles.clone(), decl.sidecars.join("\n")));
        }
    }
    // The registry host is the project's one constant, never a literal of a workflow (C186).
    let host = crate::ci_server::REAL.trim_start_matches("https://");
    runners
        .into_iter()
        .map(|((os, image), apps)| {
            if apps.len() > SLOTS {
                return Err(format!(
                    "the {os} runner would build {} apps ({}) but installers.yml's bundle job has {SLOTS} slots: add a slot (a step `Installers of ${{{{ matrix.app<n> }}}}` and the leg's fields) in the same change",
                    apps.len(),
                    apps.iter().map(|a| a.0.as_str()).collect::<Vec<_>>().join(", ")
                ));
            }
            let mut leg = serde_json::Map::new();
            leg.insert("os".into(), json!(os));
            leg.insert("registry".into(), json!(if image.is_empty() { "" } else { host }));
            leg.insert("image".into(), json!(image));
            for n in 0..SLOTS {
                let (app, bundles, sidecars) = apps.get(n).cloned().unwrap_or_default();
                leg.insert(format!("app{}", n + 1), json!(app));
                leg.insert(format!("bundles{}", n + 1), json!(bundles));
                leg.insert(format!("sidecars{}", n + 1), json!(sidecars));
            }
            Ok(Value::Object(leg))
        })
        .collect()
}

/// What the plan needs to decide which installers a run owes.
pub struct BundleAsk<'a> {
    /// The apps the register wants built that declare installers.
    pub wanted: &'a std::collections::BTreeSet<String>,
    /// The plan is everything (no settled base, or a model that could not be read: the planner cannot decide, so it is due).
    pub everything: bool,
    /// The apps whose installers the change reaches: their code, a shared crate or a UI package they build from (reach `code`), or what
    /// the installers are made from (reach `release`); never a check a release job runs (reach `gate`, rule 54 (a0)). The plan's `installers`.
    pub installers: &'a std::collections::BTreeSet<String>,
}

/// What was decided for one app: due, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    /// Whether its installers are built by this run.
    pub due: bool,
    /// Why (what reached them, or that nothing did).
    pub why: &'static str,
}

/// The installers a run owes, one entry per wanted app. Due: the plan is everything, or the change reaches the app's installers; otherwise
/// not due, with the reason.
pub fn due_apps(a: &BundleAsk) -> std::collections::BTreeMap<String, Due> {
    a.wanted
        .iter()
        .map(|app| {
            let d = if a.everything {
                Due {
                    due: true,
                    why: "the plan is everything (no settled base, or the repository graph could not be read)",
                }
            } else if a.installers.contains(app) {
                Due {
                    due: true,
                    why: "the change reaches the app's code or what its installers are made from (the repository graph's code or release reach, never a check a release job runs)",
                }
            } else {
                Due {
                    due: false,
                    why: "the change reaches neither the app nor anything its installers are made from",
                }
            };
            (app.clone(), d)
        })
        .collect()
}

/// Whether this run wants the WebKit tests and the reference apps' end-to-end jobs: a tag, the nightly, or a manual run that asked for
/// them (`PLAN_WEBKIT`, from ci.yml's `webkit` input). Never a branch, a train or a push to main (user, 2026-11-24: the nightly is
/// their net; a complete train run does not need them).
pub fn wants_webkit(env: &dyn Fn(&str) -> Option<String>) -> bool {
    if env("PLAN_WEBKIT").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    let reference = env("GITHUB_REF").unwrap_or_default();
    let event = env("GITHUB_EVENT_NAME").unwrap_or_default();
    event == "schedule" || (event != "pull_request" && reference.starts_with("refs/tags/"))
}

/// The plan of one app only (`--ci` with PLAN_APP, from ci.yml's `app` input): that app's legs with both halves and no other
/// project. A release run gates a tag with exactly the legs the app's own changes would run.
pub fn only_app(plan: &Value, app: &str) -> Value {
    let mut out = plan.clone();
    for k in [
        "all",
        "crates",
        "ui",
        "eslint",
        "conformance",
        "c99",
        "tools",
        "icons",
        "ciImage",
        "paddockDev",
        "docs",
    ] {
        out[k] = json!(false);
    }
    out["apps"] = json!([app]);
    out["kinds"] = json!({ app: ["rust", "ui"] });
    out["packages"] = json!({});
    out["cargoOnly"] = json!([]);
    out
}

// ------------------------------------------------------------------------------------------------------------------ base

/// The inputs of [`choose_base`].
pub struct BaseInput<'a> {
    /// `GITHUB_EVENT_NAME`.
    pub event: &'a str,
    /// `GITHUB_REF`.
    pub reference: &'a str,
    /// The `base` input of a manual run.
    pub input_base: &'a str,
    /// The `landing_base` input of a train's landing run (ADR 0117 WP-8): the base `./dev ci dispatch --landing` chose (a complete green run or a green landing run of its own diff), which
    /// the run's diff starts at. Unlike `input_base` it does not make the run a member run.
    pub landing_base: &'a str,
    /// Whether the run is a landing by its role ([`crate::ci_runs::role::of_env`]: a train ref, or a dispatch of a branch whose token
    /// declares one). Only `./dev ci dispatch --landing` computes a `landing_base`, and only it declares a landing, so a `landing_base`
    /// on any other run was typed by hand and is not a base (decision 884 follow-up).
    pub landing: bool,
    /// `GITHUB_BASE_REF`.
    pub base_ref: &'a str,
    /// The base of a push to main from the one definition of green (`ci_runs::green::find_base`: the last first-parent commit whose
    /// outcome is complete and green, with or without fix items): the commit and the run that decided it, `Ok(None)` when none is
    /// found, `Err` when the runs could not be read. `None`: not asked (every other event).
    pub green: Option<&'a Result<Option<(String, u64)>, String>>,
    /// A pull request's merge base with a branch.
    pub merge_base: &'a dyn Fn(&str) -> Option<String>,
}

/// The base of a CI run (`None`: everything) and why.
pub fn choose_base(i: &BaseInput) -> (Option<String>, String) {
    let main = "refs/heads/main";
    if i.event == "pull_request" || i.event == "pull_request_target" {
        return match (i.merge_base)(i.base_ref) {
            Some(b) => (Some(b), format!("merge base with {}", i.base_ref)),
            None => (None, format!("no merge base with {}: everything", i.base_ref)),
        };
    }
    if i.event == "workflow_dispatch" {
        return if !i.input_base.is_empty() {
            (Some(i.input_base.to_string()), format!("the base input {}", i.input_base))
        } else if !i.landing_base.is_empty() && !i.landing {
            (
                None,
                format!(
                    "the landing_base input {} of a run that is no landing (only `./dev ci dispatch --landing` computes one): not a base, everything",
                    i.landing_base
                ),
            )
        } else if !i.landing_base.is_empty() {
            (
                Some(i.landing_base.to_string()),
                format!(
                    "a landing run: the base the dispatch chose (a complete green run or a green landing run of its own diff) {}",
                    i.landing_base
                ),
            )
        } else {
            (None, "a manual run without a base: everything".to_string())
        };
    }
    if i.event == "push" && i.reference == main {
        return match i.green {
            None => (None, "the CI runs could not be read: everything".to_string()),
            Some(Err(why)) => (None, format!("the CI runs could not be read ({why}): everything")),
            Some(Ok(Some((sha, id)))) => (
                Some(sha.clone()),
                format!(
                    "the newest base on main, a complete green run or a green landing run of its own diff ({}, run {id})",
                    sha.chars().take(10).collect::<String>()
                ),
            ),
            Some(Ok(None)) => (None, "no base among main's newest commits: everything".to_string()),
        };
    }
    (None, format!("{} {}: everything", i.event, i.reference))
}

/// `/^ci\.ya?ml@/`.
pub fn is_ci_yml(path: &str) -> bool {
    path.strip_prefix("ci.y")
        .is_some_and(|r| r.strip_prefix("ml@").or_else(|| r.strip_prefix("aml@")).is_some())
}

// --------------------------------------------------------------------------------------------------------------- outputs

/// The ci.yml job outputs that say whether a project runs: the one table lives in `paddock-ci-config` (ADR 0123), where the
/// job model reads a job's `if:` through it; [`ci_outputs`] writes them.
pub use paddock_ci_config::jobs::PROJECT_OUTPUTS;

/// The ci.yml job outputs of a plan (the plan job declares and wires exactly these names), as `(name, value)` lines.
pub fn ci_outputs(plan: &Value, legs: &[Value]) -> Vec<(String, String)> {
    let b = |k: &str| plan[k].as_bool().unwrap_or(false).to_string();
    let mut out: Vec<(String, String)> = PROJECT_OUTPUTS.iter().map(|(name, _, key)| (name.to_string(), b(key))).collect();
    out.extend(vec![
        // Whether the WebKit tests and the reference apps' end-to-end jobs run (plan_ci::wants_webkit): the `e2e` and `e2e-webkit` jobs
        // and the declared scope read this one value.
        ("webkit".into(), plan["webkit"].as_bool().unwrap_or(false).to_string()),
        ("crates_filter".into(), plan["filters"]["crates"].as_str().unwrap_or("").to_string()),
        (
            "paddock_dev_filter".into(),
            plan["filters"]["paddockDev"].as_str().unwrap_or("").to_string(),
        ),
        ("apps".into(), serde_json::to_string(legs).unwrap_or_default()),
        ("any_app".into(), (!legs.is_empty()).to_string()),
    ]);
    out
}

/// The jobs of ci.yml that run a matrix the plan writes: the plan output that switches the job on, the output that holds its legs, and the
/// job. A job that runs and has no legs starts with an empty matrix and fails unstarted under its unexpanded name (run 11185: the
/// rerun-everything plan wrote the `crate` and `paddock-dev` switches and not their lists), so [`matrix_gaps`] ends the plan job itself. A job
/// runs when its switch is on, or when `rerun_jobs` names it whatever its switch says (`any_app` is written as "the list is
/// not empty", so only a rerun that names `app` with no legs can show the gap there). Run 11180's `bundle` is another case: the
/// runner dropped the whole output after the plan, which no plan-side check can see; the owner test of `tests/it/bundle_due.rs` guards the owner's
/// name, and installers.yml's `settled` job fails on an empty output. A test reads every `fromJSON(needs.plan.outputs.<list>)` matrix of ci.yml and fails for one this table lacks; installers.yml's one matrix is the list `./dev ci installers-owed` writes (a test of its own).
pub const MATRIX_OUTPUTS: [(&str, &str, &str); 3] = [
    ("crates", "crate_legs", "crate"),
    ("paddock_dev", "paddock_dev_legs", "paddock-dev"),
    ("any_app", "apps", "app"),
];

/// Whether the job's matrix list is empty: no text, or an empty JSON list.
fn no_legs(list: &str) -> bool {
    let t = list.trim();
    t.is_empty() || serde_json::from_str::<Value>(t).is_ok_and(|v| v.as_array().is_some_and(Vec::is_empty))
}

/// The one sentence the plan job fails with when a job that runs has no legs; `Ok` when every job that runs has some. A job runs when its
/// switch is on and `rerun_jobs` is empty or names it, or when `rerun_jobs` names it; a job a rerun leaves out is not asked.
pub fn matrix_gaps(outputs: &[(String, String)]) -> Result<(), String> {
    let get = |k: &str| outputs.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.as_str()).unwrap_or("");
    let rerun: Vec<String> = serde_json::from_str(get("rerun_jobs")).unwrap_or_default();
    let gaps: Vec<String> = MATRIX_OUTPUTS
        .iter()
        .filter(|(switch, list, job)| {
            let named = rerun.iter().any(|j| j == job);
            (named || (get(switch) == "true" && rerun.is_empty())) && no_legs(get(list))
        })
        .map(|(switch, list, job)| format!("job {job} runs ({switch}={}) but its matrix output {list} is empty", get(switch)))
        .collect();
    if gaps.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the plan cannot start a job without legs: {}. Such a job starts with an empty matrix and fails unstarted (or, for a failed-only round, runs nothing and can end green); write its legs in this plan path (the same function the normal plan uses)",
            gaps.join("; ")
        ))
    }
}

/// A short Markdown summary of a plan for the job summary. `contracts` are the graph's, for who tests each inactive app.
pub fn summary(plan: &Value, reason: &str, legs: &[Value], contracts: &std::collections::BTreeMap<String, Value>) -> String {
    let yes = |b: bool| if b { "yes" } else { "no" };
    let mut lines: Vec<String> = vec![
        "### Affected".into(),
        String::new(),
        format!("Base: {reason}"),
        String::new(),
        "| Project | Runs |".into(),
        "|---|---|".into(),
    ];
    for p in ["crates", "ui", "eslint", "conformance", "c99", "tools", "paddockDev"] {
        lines.push(format!("| {p} | {} |", yes(plan[p].as_bool().unwrap_or(false))));
    }
    for l in legs {
        let os = l["os"].as_str().unwrap_or("");
        let leg = l["e2e_leg"].as_str().unwrap_or("");
        let shard = l["e2e_shard"].as_str().unwrap_or("");
        let runs = if !leg.is_empty() {
            format!(
                "{}{}",
                leg.replacen('-', " ", 1),
                if shard.is_empty() { String::new() } else { format!(" {shard}") }
            )
        } else {
            let halves: Vec<&str> = [
                ("rust", l["rust"].as_bool().unwrap_or(false)),
                ("ui", l["ui"].as_bool().unwrap_or(false)),
            ]
            .into_iter()
            .filter(|(_, on)| *on)
            .map(|(n, _)| n)
            .collect();
            if halves.is_empty() {
                "checks only".to_string()
            } else {
                halves.join(" + ")
            }
        };
        let filter = l["filter"].as_str().unwrap_or("");
        lines.push(format!(
            "| app {}{} | {runs}{} |",
            l["app"].as_str().unwrap_or(""),
            if os == LINUX { String::new() } else { format!(" ({os})") },
            if filter.is_empty() {
                String::new()
            } else {
                format!(" (`{filter}`)")
            }
        ));
    }
    // The active apps (crate::active_apps): every inactive app is named, never shown as unaffected or green.
    if let Some(off) = plan["inactive"].as_array().filter(|a| !a.is_empty()) {
        let names = off.iter().filter_map(Value::as_str).map(str::to_string).collect();
        lines.push(String::new());
        lines.push(format!(
            "Inactive (not in {}; no job runs, not green), tested: {}",
            crate::active_apps::FILE,
            crate::active_apps::tested_by_each(&names, contracts)
        ));
    }
    if plan["docs"].as_bool().unwrap_or(false)
        && legs.is_empty()
        && !plan["crates"].as_bool().unwrap_or(false)
        && !plan["ui"].as_bool().unwrap_or(false)
    {
        lines.push(String::new());
        lines.push("Docs only: nothing to build.".into());
    }
    format!("{}\n", lines.join("\n"))
}

// ------------------------------------------------------------------------------------------------------ command line

/// The usage line printed under an argument error.
pub const USAGE: &str = "usage: dev plan <base> [<head>] | --files a,b | --all | --ci [--app <app>]  [--explain] | --since-run <run>";

/// A parsed command line of `dev plan`.
#[derive(Debug, PartialEq)]
pub struct PlanArgs {
    /// `--files a,b`.
    pub files: Option<Vec<String>>,
    /// The base revision.
    pub base: Option<String>,
    /// The head revision (default `HEAD`).
    pub head: String,
    /// `--all`.
    pub all: bool,
    /// `--ci`.
    pub ci: bool,
    /// `--app <app>` (with `--ci`).
    pub app: Option<String>,
    /// `--explain`.
    pub explain: bool,
    /// `--since-run <run>`: rerun only what failed in that CI run ([`crate::plan_since`]).
    pub since_run: Option<u64>,
}

/// The command line: `--ci [--app x]`, `--files a,b`, `--all`, `--explain` and up to two positional commits, base then head.
/// Errors (the caller prints the usage and the reason) for anything incomplete, unknown or contradictory, so a typo never plans
/// nothing.
pub fn parse_args(args: &[String]) -> Result<PlanArgs, String> {
    let known = ["--files", "--all", "--ci", "--app", "--explain", "--since-run"];
    let value_of = |name: &str| -> Result<(Option<usize>, Option<String>), String> {
        let Some(i) = args.iter().position(|a| a == name) else {
            return Ok((None, None));
        };
        match args.get(i + 1) {
            Some(v) if !v.is_empty() && !v.starts_with("--") => Ok((Some(i), Some(v.clone()))),
            _ => Err(format!("{name} needs a value")),
        }
    };
    for a in args {
        if a.starts_with("--") && !known.contains(&a.as_str()) {
            return Err(format!("unknown option {a}"));
        }
    }
    for k in known {
        if args.iter().filter(|a| *a == k).count() > 1 {
            return Err(format!("{k} given more than once"));
        }
    }
    let (fi, files_arg) = value_of("--files")?;
    let (ai, app) = value_of("--app")?;
    let (si, since) = value_of("--since-run")?;
    let ci = args.iter().any(|a| a == "--ci");
    let all = args.iter().any(|a| a == "--all");
    if app.is_some() && !ci {
        return Err("--app is only valid with --ci".into());
    }
    let value_idx: Vec<usize> = [fi, ai, si].into_iter().flatten().map(|i| i + 1).collect();
    let positional: Vec<&String> = args
        .iter()
        .enumerate()
        .filter(|(i, a)| !a.starts_with("--") && !value_idx.contains(i))
        .map(|(_, a)| a)
        .collect();
    let base = positional.first().map(|s| s.to_string());
    let head = positional.get(1).map(|s| s.to_string()).unwrap_or_else(|| "HEAD".into());
    let since_run = match since {
        Some(v) => Some(
            v.parse::<u64>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(|| format!("--since-run needs a run number, not {v:?}"))?,
        ),
        None => None,
    };
    if since_run.is_some() && (ci || files_arg.is_some() || all || !positional.is_empty()) {
        return Err("--since-run takes no commits, --files, --all or --ci (in CI, PLAN_SINCE_RUN with --ci)".into());
    }
    if ci && (files_arg.is_some() || all || !positional.is_empty()) {
        return Err("--ci takes no commits, --files or --all".into());
    }
    if positional.len() > 2 {
        return Err(format!(
            "too many commits: {}",
            positional.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" ")
        ));
    }
    if files_arg.is_some() && (base.is_some() || all) {
        return Err("--files cannot be combined with a base or --all".into());
    }
    if all && base.is_some() {
        return Err("--all cannot be combined with a base".into());
    }
    let files = files_arg.map(|f| f.split(',').filter(|x| !x.is_empty()).map(str::to_string).collect::<Vec<_>>());
    if files.as_ref().is_some_and(|f| f.is_empty()) {
        return Err("--files needs at least one file".into());
    }
    Ok(PlanArgs {
        files,
        base,
        head,
        all,
        ci,
        app,
        explain: args.iter().any(|a| a == "--explain"),
        since_run,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_repo_graph::{Graph, Node};
    use std::collections::BTreeMap;

    fn graph_with(apps: Vec<(&str, Value)>, cargo: Graph) -> RepoGraph {
        RepoGraph {
            cargo,
            npm: Graph::new(),
            apps: apps.iter().map(|(n, _)| n.to_string()).collect(),
            configs: apps
                .into_iter()
                .map(|(n, mut v)| {
                    v["dir"] = json!(format!("apps/{n}"));
                    (n.to_string(), v)
                })
                .collect::<BTreeMap<_, _>>(),
            ..Default::default()
        }
    }

    fn plan(apps: &[&str], kinds: Value, packages: Value) -> Value {
        // Every project reached only through Cargo, as a plan of source changes in crates is.
        let cargo_only: Vec<String> = ["crates".to_string(), "paddock-dev".to_string()]
            .into_iter()
            .chain(apps.iter().map(|a| format!("app:{a}")))
            .collect();
        json!({"all": false, "apps": apps, "kinds": kinds, "packages": packages, "cargoOnly": cargo_only})
    }

    fn row(l: &Value, keys: &[&str]) -> Vec<Value> {
        keys.iter().map(|k| l[*k].clone()).collect()
    }

    #[test]
    fn only_a_dispatch_with_a_base_and_no_rerun_is_a_member_run() {
        // The member run (and a fix round that is not a failed-test rerun) narrows; every full run does not.
        assert!(member_run("workflow_dispatch", "origin/main", "", None));
        // The final head's runs and the gates of a tag stay whole: a push to main, a tag, the nightly, a manual run with no base,
        // an app's own gates, and a since_run rerun (which narrows by failed tests itself).
        for (event, base, since, app) in [
            ("push", "origin/main", "", None),
            ("schedule", "", "", None),
            ("workflow_dispatch", "", "", None),
            ("workflow_dispatch", "  ", "", None),
            ("workflow_dispatch", "origin/main", "8001", None),
            ("workflow_dispatch", "origin/main", "", Some("dyno")),
        ] {
            assert!(!member_run(event, base, since, app), "{event} {base:?} {since:?} {app:?}");
        }
    }

    #[test]
    fn the_package_filter_names_the_reached_packages_of_one_workspace_and_never_all_or_none() {
        let mut cargo = Graph::new();
        for n in ["a", "b", "c"] {
            cargo.insert(
                &format!("crates/{n}"),
                Node {
                    name: format!("p-{n}"),
                    workspace: "crates".into(),
                    deps: vec![],
                },
            );
        }
        let g = graph_with(vec![], cargo);
        let some = plan(&[], json!({}), json!({"crates": ["p-a", "p-c"]}));
        assert_eq!(package_filter(&some, &g, "crates", "crates", true), "package(=p-a) | package(=p-c)");
        // Positive control: the same plan not narrowing, a plan that says everything, none reached, all reached, another workspace.
        assert_eq!(package_filter(&some, &g, "crates", "crates", false), "");
        // A reason beyond Cargo for the project (an installer file, a UI file, a lockfile): it runs whole. The positive control is the
        // same plan with the project in `cargoOnly`, which narrows.
        let mut mixed = some.clone();
        mixed["cargoOnly"] = json!(["paddock-dev"]);
        assert_eq!(package_filter(&mixed, &g, "crates", "crates", true), "");
        let mut bare = some.clone();
        bare.as_object_mut().unwrap().remove("cargoOnly");
        assert_eq!(package_filter(&bare, &g, "crates", "crates", true), "");
        let mut everything = some.clone();
        everything["all"] = json!(true);
        assert_eq!(package_filter(&everything, &g, "crates", "crates", true), "");
        assert_eq!(package_filter(&plan(&[], json!({}), json!({})), &g, "crates", "crates", true), "");
        assert_eq!(
            package_filter(
                &plan(&[], json!({}), json!({"crates": ["p-a", "p-b", "p-c"]})),
                &g,
                "crates",
                "crates",
                true
            ),
            ""
        );
        assert_eq!(package_filter(&some, &g, "tools/paddock-dev", "paddock-dev", true), "");
        let mut with = some.clone();
        with["filters"] = package_filters(&some, &g, true);
        let out: std::collections::BTreeMap<String, String> = ci_outputs(&with, &[]).into_iter().collect();
        assert_eq!(out["crates_filter"], "package(=p-a) | package(=p-c)");
        assert_eq!(out["paddock_dev_filter"], "");
        // Without a `filters` object (a rerun, an app's gates) both outputs are still written, empty.
        let bare: std::collections::BTreeMap<String, String> = ci_outputs(&some, &[]).into_iter().collect();
        assert_eq!((bare["crates_filter"].as_str(), bare["paddock_dev_filter"].as_str()), ("", ""));
    }

    #[test]
    fn one_leg_per_affected_app_with_its_contract_and_a_pull_request_narrows_nextest() {
        let mut cargo = Graph::new();
        for n in ["a", "b", "c"] {
            cargo.insert(
                &format!("apps/x/src-tauri/{n}"),
                Node {
                    name: format!("x-{n}"),
                    workspace: "apps/x/src-tauri".into(),
                    deps: vec![],
                },
            );
        }
        let g = graph_with(
            vec![(
                "x",
                json!({"cargo": "src-tauri", "nextestConfig": "n.toml", "prepare": ["p1", "p2"], "checks": ["c1"], "lastPackages": ["l1", "l2"], "windowsClippy": true, "notices": {}}),
            )],
            cargo,
        );
        let p = plan(&["x"], json!({"x": ["rust"]}), json!({"apps/x/src-tauri": ["x-a"]}));
        let legs = matrix(&p, &g, MatrixOpts::default()).unwrap();
        assert_eq!(legs.len(), 1);
        assert_eq!(
            row(
                &legs[0],
                &[
                    "app",
                    "cargo",
                    "nextest_config",
                    "prepare",
                    "checks",
                    "last_packages",
                    "windows_clippy",
                    "notices",
                    "rust",
                    "ui",
                    "filter"
                ]
            ),
            vec![
                json!("x"),
                json!("apps/x/src-tauri"),
                json!("n.toml"),
                json!("p1\np2"),
                json!("c1"),
                json!("l1 l2"),
                json!("true"),
                json!("true"),
                json!(true),
                json!(false),
                json!("")
            ]
        );
        let narrowed = matrix(
            &p,
            &g,
            MatrixOpts {
                narrow: true,
                webkit: false,
                ..MatrixOpts::default()
            },
        )
        .unwrap();
        assert_eq!(narrowed[0]["filter"], "package(=x-a)");
        let all = json!({"all": true, "apps": ["x"], "kinds": {"x": ["rust", "ui"]}, "packages": {"apps/x/src-tauri": ["x-a"]}});
        assert_eq!(
            matrix(
                &all,
                &g,
                MatrixOpts {
                    narrow: true,
                    webkit: false,
                    ..MatrixOpts::default()
                }
            )
            .unwrap()[0]["filter"],
            ""
        );
        let whole = plan(&["x"], json!({"x": ["rust"]}), json!({"apps/x/src-tauri": ["x-a", "x-b", "x-c"]}));
        assert_eq!(
            matrix(
                &whole,
                &g,
                MatrixOpts {
                    narrow: true,
                    webkit: false,
                    ..MatrixOpts::default()
                }
            )
            .unwrap()[0]["filter"],
            ""
        );
    }

    #[test]
    fn an_os_list_adds_host_legs_with_the_rust_gates_only_and_must_include_linux() {
        let g = graph_with(
            vec![(
                "x",
                json!({"cargo": ".", "os": [LINUX, "windows-latest", "macos-latest"], "prepare": ["p"], "ui": ["ng build"], "angularDir": "app", "display": true, "testBrowser": {"envPrefix": "DEMO", "catalogue": "c.toml", "noSandboxOnLinux": true}}),
            )],
            Graph::new(),
        );
        let rust = matrix(&plan(&["x"], json!({"x": ["rust"]}), json!({})), &g, MatrixOpts::default()).unwrap();
        assert_eq!(
            rust.iter()
                .map(|l| row(
                    l,
                    &[
                        "os",
                        "rust",
                        "ui",
                        "test_browser_prefix",
                        "test_browser_no_sandbox",
                        "display",
                        "prepare",
                        "ui_checks",
                        "angular_dir"
                    ]
                ))
                .collect::<Vec<_>>(),
            vec![
                vec![
                    json!(LINUX),
                    json!(true),
                    json!(false),
                    json!("DEMO"),
                    json!("true"),
                    json!("true"),
                    json!("p"),
                    json!("ng build"),
                    json!("apps/x/app")
                ],
                vec![
                    json!("windows-latest"),
                    json!(true),
                    json!(false),
                    json!("DEMO"),
                    json!("false"),
                    json!("false"),
                    json!(""),
                    json!(""),
                    json!("")
                ],
                vec![
                    json!("macos-latest"),
                    json!(true),
                    json!(false),
                    json!("DEMO"),
                    json!("false"),
                    json!("false"),
                    json!(""),
                    json!(""),
                    json!("")
                ],
            ]
        );
        let ui = matrix(&plan(&["x"], json!({"x": ["ui"]}), json!({})), &g, MatrixOpts::default()).unwrap();
        assert_eq!(ui.len(), 1, "a UI-only change adds no host leg");
        let bad = graph_with(vec![("x", json!({"cargo": ".", "os": ["macos-latest"]}))], Graph::new());
        let err = matrix(&plan(&["x"], json!({"x": ["rust"]}), json!({})), &bad, MatrixOpts::default()).unwrap_err();
        assert!(err.contains("must include ubuntu-latest"), "{err}");
    }

    #[test]
    fn host_legs_of_an_app_with_host_tests_name_its_packages_and_linux_and_an_app_without_them_name_none() {
        let os = json!([LINUX, "windows-latest", "macos-latest"]);
        let mut with = graph_with(
            vec![(
                "x",
                json!({"cargo": ".", "os": os, "hostTests": {
                    "skip": [{"name": "x-a", "modules": ["pure::"], "reason": "pure logic only"}],
                    "only": [{"os": "macos-latest", "name": "x-m", "reason": "a tool of the dev Mac"}]
                }}),
            )],
            Graph::new(),
        );
        // The placement the code gives (two packages with OS marks); the contract holds only the exceptions.
        with.host.insert(
            "apps/x".into(),
            crate::host_tests::Derived {
                packages: ["x-b".to_string(), "x-a".to_string()].into(),
                known_packages: ["x-a".to_string(), "x-b".to_string(), "x-m".to_string(), "x-l".to_string()].into(),
                ..Default::default()
            },
        );
        let legs = matrix(&plan(&["x"], json!({"x": ["rust"]}), json!({})), &with, MatrixOpts::default()).unwrap();
        let rows: Vec<Vec<Value>> = legs.iter().map(|l| row(l, &["os", "host_packages", "host_filter"])).collect();
        assert_eq!(
            rows,
            vec![
                vec![json!(LINUX), json!(""), json!("")],
                vec![
                    json!("windows-latest"),
                    json!("x-a x-b"),
                    json!("not ((package(=x-a) & test(/^(?:pure::)/)))")
                ],
                vec![
                    json!("macos-latest"),
                    json!("x-a x-b x-m"),
                    json!("not ((package(=x-a) & test(/^(?:pure::)/)))")
                ],
            ],
            "Linux tests everything; a host leg tests the derived packages with the exceptions applied (and its own additions)"
        );
        // Positive control: with nothing derived the same exceptions name no host package, and nothing but the macOS-only one is left.
        let mut none = graph_with(
            vec![(
                "x",
                json!({"cargo": ".", "os": os, "hostTests": {"only": [{"os": "macos-latest", "name": "x-m", "reason": "a tool of the dev Mac"}]}}),
            )],
            Graph::new(),
        );
        none.host.insert("apps/x".into(), crate::host_tests::Derived::default());
        let legs = matrix(&plan(&["x"], json!({"x": ["rust"]}), json!({})), &none, MatrixOpts::default()).unwrap();
        let rows: Vec<Vec<Value>> = legs.iter().map(|l| row(l, &["os", "host_packages"])).collect();
        assert_eq!(
            rows[1],
            vec![json!("windows-latest"), json!("")],
            "no derived package: nothing is scoped on Windows"
        );
        assert_eq!(rows[2], vec![json!("macos-latest"), json!("x-m")]);
        // Positive control: the same app without the field has no scope on any leg.
        let without = graph_with(vec![("x", json!({"cargo": ".", "os": os}))], Graph::new());
        let legs = matrix(&plan(&["x"], json!({"x": ["rust"]}), json!({})), &without, MatrixOpts::default()).unwrap();
        assert!(legs.iter().all(|l| l["host_packages"] == "" && l["host_filter"] == ""));
        // A malformed field fails the plan, never turns the scope off.
        let bad = graph_with(
            vec![("x", json!({"cargo": ".", "os": os, "hostTests": {"ad": ["a"]}}))],
            Graph::new(),
        );
        let err = matrix(&plan(&["x"], json!({"x": ["rust"]}), json!({})), &bad, MatrixOpts::default()).unwrap_err();
        assert!(
            err.contains("apps/x/paddock.ci.json") && err.contains("unknown `hostTests.ad`"),
            "{err}"
        );
    }

    #[test]
    fn a_member_run_builds_only_the_host_packages_it_reaches_and_says_so_when_it_reaches_none() {
        let os: Vec<String> = [LINUX, "windows-latest"].map(String::from).to_vec();
        let host = HostTests::parse(&json!({"hostTests": {"packages": ["h-a", "h-b"]}}), "t.json")
            .unwrap()
            .unwrap();
        let reached = |r: &[&str]| -> Vec<String> { r.iter().map(|s| s.to_string()).collect() };
        let rows = |r: &[&str]| -> Vec<(String, String)> {
            workspace_legs(&os, Some(&host), "package(=h-a) | package(=l-x)", Some(&reached(r)))
                .iter()
                .map(|l| {
                    (
                        l["test_packages"].as_str().unwrap().to_string(),
                        l["test_skip"].as_str().unwrap().to_string(),
                    )
                })
                .collect()
        };
        // Linux is never scoped: it keeps no package list and never skips.
        assert_eq!(rows(&["h-a", "l-x"]), vec![("".into(), "".into()), ("h-a".into(), "".into())]);
        // The run reaches only a Linux-only package: the Windows leg has nothing to test (a skip, not an empty list that means everything).
        assert_eq!(rows(&["l-x"]), vec![("".into(), "".into()), ("".into(), "true".into())]);
        // Positive control: not narrowed (None) keeps every host package and never skips.
        let whole = workspace_legs(&os, Some(&host), "", None);
        assert_eq!(
            (whole[1]["test_packages"].as_str(), whole[1]["test_skip"].as_str()),
            (Some("h-a h-b"), Some(""))
        );
    }

    #[test]
    fn the_crate_and_paddock_dev_legs_carry_the_host_scope_and_a_member_runs_package_filter_together() {
        let os: Vec<String> = [LINUX, "windows-latest", "macos-latest"].map(String::from).to_vec();
        let host = HostTests::parse(
            &json!({"hostTests": {"modules": ["a::"], "only": {"macos-latest": ["b::"]}}}),
            "t.json",
        )
        .unwrap()
        .unwrap();
        let legs = workspace_legs(&os, Some(&host), "package(=paddock-dev)", None);
        let rows: Vec<(String, String, String)> = legs
            .iter()
            .map(|l| (l["os"].to_string(), l["test_packages"].to_string(), l["test_filter"].to_string()))
            .collect();
        assert_eq!(
            rows,
            vec![
                (r#""ubuntu-latest""#.into(), r#""""#.into(), r#""package(=paddock-dev)""#.into()),
                (
                    r#""windows-latest""#.into(),
                    r#""""#.into(),
                    r#""(package(=paddock-dev)) & (test(/^(?:a::)/))""#.into()
                ),
                (
                    r#""macos-latest""#.into(),
                    r#""""#.into(),
                    r#""(package(=paddock-dev)) & (test(/^(?:a::|b::)/))""#.into()
                ),
            ]
        );
        // Positive control: no `hostTests` and no member filter is the old behaviour, every test on every OS.
        let plain = workspace_legs(&os, None, "", None);
        assert!(plain.iter().all(|l| l["test_packages"] == "" && l["test_filter"] == ""));
        assert_eq!(plain.len(), 3);
    }

    #[test]
    fn the_notices_check_runs_on_exactly_one_linux_leg_of_an_app_that_has_the_block() {
        // Cases of the retired affected.test.mjs: the block, the leg that runs Rust or UI on Linux, never a host leg, an e2e shard or the WebKit leg.
        let with = json!({"cargo": ".", "os": [LINUX, "windows-latest"], "ui": ["npm test"], "e2e": ["pw"], "e2eShards": 2,
            "e2eWebkit": ["pw --project=webkit"], "notices": {"name": "X", "manifests": []}});
        let mut without = with.clone();
        without.as_object_mut().unwrap().remove("notices");
        let p = plan(&["x"], json!({"x": ["rust", "ui"]}), json!({}));
        let opts = MatrixOpts {
            narrow: false,
            webkit: true,
            ..MatrixOpts::default()
        };
        let legs = matrix(&p, &graph_with(vec![("x", with)], Graph::new()), opts).unwrap();
        assert!(legs.len() > 3, "the main leg, a host leg, the shards and WebKit: {}", legs.len());
        let checked: Vec<&Value> = legs.iter().filter(|l| l["notices"] == "true").collect();
        assert_eq!(checked.len(), 1, "exactly one leg checks the notices");
        assert!(checked[0]["os"] == LINUX && checked[0]["e2e_leg"] == "", "the Linux main leg");
        let none = matrix(&p, &graph_with(vec![("x", without)], Graph::new()), opts).unwrap();
        assert!(none.iter().all(|l| l["notices"] == "false"), "no block, no check");
    }

    #[test]
    fn e2e_shards_and_the_webkit_leg_are_legs_of_their_own() {
        let g = graph_with(
            vec![(
                "x",
                json!({"cargo": ".", "ui": ["npm test"], "e2e": ["pw"], "e2eShards": 2, "e2eWebkit": ["pw --project=webkit"], "e2eArtifacts": "res"}),
            )],
            Graph::new(),
        );
        let p = plan(&["x"], json!({"x": ["ui"]}), json!({}));
        let legs = matrix(
            &p,
            &g,
            MatrixOpts {
                narrow: false,
                webkit: true,
                ..MatrixOpts::default()
            },
        )
        .unwrap();
        assert_eq!(
            legs.iter()
                .map(|l| row(l, &["e2e_leg", "e2e_shard", "e2e_checks", "ui_checks", "e2e_artifacts"]))
                .collect::<Vec<_>>(),
            vec![
                vec![json!(""), json!(""), json!(""), json!("npm test"), json!("res")],
                vec![json!("e2e-1"), json!("1/2"), json!("pw"), json!(""), json!("res")],
                vec![json!("e2e-2"), json!("2/2"), json!("pw"), json!(""), json!("res")],
                vec![
                    json!("e2e-webkit"),
                    json!(""),
                    json!("pw --project=webkit"),
                    json!(""),
                    json!("res")
                ],
            ]
        );
        assert_eq!(
            matrix(&p, &g, MatrixOpts::default()).unwrap().len(),
            3,
            "no WebKit leg unless asked"
        );
        let rust_only = plan(&["x"], json!({"x": ["rust"]}), json!({}));
        assert_eq!(
            matrix(
                &rust_only,
                &g,
                MatrixOpts {
                    narrow: false,
                    webkit: true,
                    ..MatrixOpts::default()
                }
            )
            .unwrap()
            .len(),
            1
        );
        let one = graph_with(vec![("x", json!({"cargo": ".", "e2e": ["pw"]}))], Graph::new());
        let shards: Vec<Value> = matrix(&p, &one, MatrixOpts::default())
            .unwrap()
            .iter()
            .map(|l| l["e2e_shard"].clone())
            .collect();
        assert_eq!(shards, vec![json!(""), json!("1/1")]);
    }

    #[test]
    fn apps_with_a_workflow_or_nothing_to_run_are_no_legs() {
        let g = graph_with(
            vec![
                ("w", json!({"cargo": ".", "workflow": "w.yml"})),
                ("docs", json!({})),
                ("c", json!({"checks": ["x"]})),
            ],
            Graph::new(),
        );
        let legs = matrix(&plan(&["c", "docs", "w"], json!({}), json!({})), &g, MatrixOpts::default()).unwrap();
        assert_eq!(legs.iter().map(|l| l["app"].clone()).collect::<Vec<_>>(), vec![json!("c")]);
    }

    #[test]
    fn webkit_is_wanted_on_tags_the_nightly_and_a_manual_ask_never_on_main_or_a_plain_pull_request() {
        let env =
            |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        assert!(!wants_webkit(&env(&[
            ("GITHUB_EVENT_NAME", "pull_request"),
            ("GITHUB_REF", "refs/pull/1/merge")
        ])));
        assert!(!wants_webkit(&env(&[
            ("GITHUB_EVENT_NAME", "workflow_dispatch"),
            ("GITHUB_REF", "refs/heads/topic")
        ])));
        assert!(wants_webkit(&env(&[
            ("GITHUB_EVENT_NAME", "workflow_dispatch"),
            ("GITHUB_REF", "refs/heads/topic"),
            ("PLAN_WEBKIT", "1")
        ])));
        assert!(!wants_webkit(&env(&[
            ("GITHUB_EVENT_NAME", "push"),
            ("GITHUB_REF", "refs/heads/main")
        ])));
        assert!(wants_webkit(&env(&[
            ("GITHUB_EVENT_NAME", "push"),
            ("GITHUB_REF", "refs/tags/spotter-v1.0.0")
        ])));
        assert!(wants_webkit(&env(&[
            ("GITHUB_EVENT_NAME", "schedule"),
            ("GITHUB_REF", "refs/heads/main")
        ])));
        assert!(!wants_webkit(&env(&[
            ("GITHUB_EVENT_NAME", "push"),
            ("GITHUB_REF", "refs/heads/topic")
        ])));
    }

    #[test]
    fn only_app_keeps_one_app_both_halves_and_no_other_project() {
        let full = json!({"all": true, "crates": true, "ui": true, "eslint": true, "conformance": true, "c99": true, "tools": true, "icons": true, "ciImage": true, "paddockDev": true, "docs": true, "apps": ["a", "b"], "kinds": {"a": ["rust"]}, "packages": {"p": ["x"]}});
        let only = only_app(&full, "b");
        assert_eq!(only["apps"], json!(["b"]));
        assert_eq!(only["kinds"], json!({"b": ["rust", "ui"]}));
        for k in [
            "all",
            "crates",
            "ui",
            "eslint",
            "conformance",
            "c99",
            "tools",
            "icons",
            "ciImage",
            "paddockDev",
            "docs",
        ] {
            assert_eq!(only[k], false, "{k}");
        }
        assert_eq!(only["packages"], json!({}));
    }

    fn base_of(
        event: &str,
        reference: &str,
        input_base: &str,
        base_ref: &str,
        green: Option<&Result<Option<(String, u64)>, String>>,
    ) -> (Option<String>, String) {
        choose_base(&BaseInput {
            event,
            reference,
            input_base,
            landing_base: "",
            landing: false,
            base_ref,
            green,
            merge_base: &|b| (b == "main").then(|| "mb123".to_string()),
        })
    }

    #[test]
    fn a_landing_base_makes_a_dispatch_a_diff_run_and_only_when_no_member_base_is_given() {
        let with = |input_base: &str, landing_base: &str, event: &str| {
            choose_base(&BaseInput {
                event,
                reference: "refs/heads/train/x",
                input_base,
                landing_base,
                landing: true,
                base_ref: "",
                green: None,
                merge_base: &|_| None,
            })
        };
        let (b, why) = with("", "land1", "workflow_dispatch");
        assert_eq!(b.as_deref(), Some("land1"));
        assert!(why.contains("landing"), "{why}");
        // The member base wins (a member run is not a landing run), and with neither the run is everything (fail closed).
        assert_eq!(with("mem1", "land1", "workflow_dispatch").0.as_deref(), Some("mem1"));
        assert_eq!(with("", "", "workflow_dispatch").0, None);
        // Positive control: another event never reads it (a push to a branch, a schedule).
        assert_eq!(with("", "land1", "schedule").0, None);
        // A landing_base typed on a dispatch that is no landing (a manual full run on main) is no base: everything, and it says why.
        let typed = choose_base(&BaseInput {
            event: "workflow_dispatch",
            reference: "refs/heads/main",
            input_base: "",
            landing_base: "land1",
            landing: false,
            base_ref: "",
            green: None,
            merge_base: &|_| None,
        });
        assert!(typed.0.is_none() && typed.1.contains("no landing"), "{typed:?}");
    }

    #[test]
    fn the_base_of_a_run_follows_its_event() {
        assert_eq!(base_of("pull_request", "", "", "main", None).0.as_deref(), Some("mb123"));
        assert_eq!(base_of("pull_request", "", "", "gone", None).0, None);
        // A push to main takes the base the one definition of green found (ci_runs::green::find_base, tested there).
        let found = Ok(Some(("green1".to_string(), 7)));
        let (b, why) = base_of("push", "refs/heads/main", "", "", Some(&found));
        assert_eq!(b.as_deref(), Some("green1"));
        assert!(why.contains("run 7"), "{why}");
        assert_eq!(base_of("push", "refs/heads/main", "", "", Some(&Ok(None))).0, None);
        let unread = Err("HTTP 500".to_string());
        let (b, why) = base_of("push", "refs/heads/main", "", "", Some(&unread));
        assert!(b.is_none() && why.contains("HTTP 500"), "{why}");
        assert_eq!(base_of("push", "refs/heads/main", "", "", None).0, None);
        assert_eq!(base_of("workflow_dispatch", "", "abc", "", None).0.as_deref(), Some("abc"));
        assert_eq!(base_of("workflow_dispatch", "", "", "", None).0, None);
        assert_eq!(base_of("push", "refs/tags/v0.4.0", "", "", None).0, None);
        assert_eq!(base_of("schedule", "refs/heads/main", "", "", None).0, None);
        assert!(is_ci_yml("ci.yml@refs/heads/main") && is_ci_yml("ci.yaml@x") && !is_ci_yml("canary.yml@x"));
    }

    #[test]
    fn the_job_outputs_and_summary_name_every_leg() {
        let plan = json!({"crates": true, "ui": false, "eslint": false, "conformance": true, "tools": false, "icons": false, "paddockDev": true, "docs": false});
        let legs = vec![
            json!({"app": "x", "os": LINUX, "rust": true, "ui": true, "filter": "package(=a)", "e2e_leg": "", "e2e_shard": ""}),
            json!({"app": "x", "os": "macos-latest", "rust": true, "ui": false, "filter": "", "e2e_leg": "", "e2e_shard": ""}),
            json!({"app": "y", "os": LINUX, "rust": false, "ui": false, "filter": "", "e2e_leg": "e2e-webkit", "e2e_shard": ""}),
            json!({"app": "y", "os": LINUX, "rust": false, "ui": false, "filter": "", "e2e_leg": "e2e-1", "e2e_shard": "1/2"}),
            json!({"app": "z", "os": LINUX, "rust": false, "ui": false, "filter": "", "e2e_leg": "", "e2e_shard": ""}),
        ];
        let out = ci_outputs(&plan, &legs);
        let get = |k: &str| out.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(
            (
                get("crates").as_str(),
                get("ui").as_str(),
                get("paddock_dev").as_str(),
                get("any_app").as_str(),
            ),
            ("true", "false", "true", "true")
        );
        assert!(get("apps").starts_with(r#"[{"app":"x","os":"ubuntu-latest""#));
        assert_eq!(ci_outputs(&json!({}), &[]).iter().find(|(n, _)| n == "any_app").unwrap().1, "false");
        let md = summary(&plan, "the reason", &legs, &Default::default());
        assert!(
            md.starts_with("### Affected\n\nBase: the reason\n\n| Project | Runs |\n|---|---|\n| crates | yes |\n| ui | no |"),
            "{md}"
        );
        for needle in [
            "| app x | rust + ui (`package(=a)`) |",
            "| app x (macos-latest) | rust |",
            "| app y | e2e webkit |",
            "| app y | e2e 1 1/2 |",
            "| app z | checks only |",
        ] {
            assert!(md.contains(needle), "{needle}\n{md}");
        }
        let docs = summary(&json!({"docs": true}), "r", &[], &Default::default());
        assert!(docs.ends_with("\nDocs only: nothing to build.\n"), "{docs}");
    }

    fn args(a: &[&str]) -> Result<PlanArgs, String> {
        parse_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn every_documented_command_line_parses_and_the_flag_values_are_not_positional() {
        let a = args(&["origin/main"]).unwrap();
        assert_eq!((a.base.as_deref(), a.head.as_str()), (Some("origin/main"), "HEAD"));
        let a = args(&["a", "b", "--explain"]).unwrap();
        assert_eq!((a.base.as_deref(), a.head.as_str(), a.explain), (Some("a"), "b", true));
        let a = args(&["--files", "x,y", "--explain"]).unwrap();
        assert_eq!((a.files, a.base), (Some(vec!["x".into(), "y".into()]), None));
        assert!(args(&["--all"]).unwrap().all);
        let a = args(&["--ci", "--app", "debrief"]).unwrap();
        assert_eq!((a.ci, a.app.as_deref(), a.base), (true, Some("debrief"), None));
        assert!(args(&["--ci"]).unwrap().ci);
        let a = args(&["--since-run", "7821"]).unwrap();
        assert_eq!((a.since_run, a.base, a.ci), (Some(7821), None, false));
        assert_eq!(args(&["a"]).unwrap().since_run, None);
    }

    #[test]
    fn incomplete_unknown_or_contradictory_arguments_are_refused_never_planned_as_nothing() {
        for (a, why) in [
            (vec!["--files"], "--files needs a value"),
            (vec!["--files", ""], "--files needs a value"),
            (vec!["--files", "--all"], "--files needs a value"),
            (vec!["--files", ","], "--files needs at least one file"),
            (vec!["--app", "x"], "--app is only valid with --ci"),
            (vec!["--ci", "--app"], "--app needs a value"),
            (vec!["--nope"], "unknown option --nope"),
            (vec!["--all", "--all"], "--all given more than once"),
            (vec!["--ci", "a"], "--ci takes no commits, --files or --all"),
            (vec!["--ci", "--all"], "--ci takes no commits, --files or --all"),
            (vec!["a", "b", "c"], "too many commits: a b c"),
            (vec!["--files", "x", "a"], "--files cannot be combined with a base or --all"),
            (vec!["--files", "x", "--all"], "--files cannot be combined with a base or --all"),
            (vec!["--all", "a"], "--all cannot be combined with a base"),
            (vec!["--since-run"], "--since-run needs a value"),
            (vec!["--since-run", "x"], "--since-run needs a run number, not \"x\""),
            (vec!["--since-run", "0"], "--since-run needs a run number, not \"0\""),
            (
                vec!["--since-run", "7", "a"],
                "--since-run takes no commits, --files, --all or --ci (in CI, PLAN_SINCE_RUN with --ci)",
            ),
            (
                vec!["--since-run", "7", "--ci"],
                "--since-run takes no commits, --files, --all or --ci (in CI, PLAN_SINCE_RUN with --ci)",
            ),
        ] {
            assert_eq!(args(&a).unwrap_err(), why, "{a:?}");
        }
    }

    // ---- the installers (rule 54, user decision 784 (e)) ----

    fn bundle_block() -> Value {
        json!({"bundle": {"legs": [{"os": "ubuntu-latest", "bundles": "deb,appimage", "image": "garage:t-1"}, {"os": "windows-latest", "bundles": "nsis"}],
                          "sidecars": ["the-agent"]}})
    }

    fn apps_of(names: &[&str]) -> std::collections::BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn an_apps_bundle_block_is_its_legs_one_per_runner_and_the_tool_names_no_app() {
        let graph = graph_with(
            vec![
                ("alpha", bundle_block()),
                ("beta", json!({"cargo": "."})),
                ("gamma", bundle_block()),
            ],
            Graph::default(),
        );
        assert_eq!(
            bundle_capable(&graph),
            apps_of(&["alpha", "gamma"]),
            "only the apps that declare the block"
        );
        let legs = bundle_legs(&graph, &apps_of(&["gamma", "alpha"])).unwrap();
        let named: Vec<(&str, &str, &str, &str)> = legs
            .iter()
            .map(|l| {
                (
                    l["os"].as_str().unwrap(),
                    l["app1"].as_str().unwrap(),
                    l["app2"].as_str().unwrap(),
                    l["bundles2"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            named,
            [
                ("ubuntu-latest", "alpha", "gamma", "deb,appimage"),
                ("windows-latest", "alpha", "gamma", "nsis")
            ],
            "one leg per runner, its apps one after the other in app order"
        );
        assert!(legs.iter().all(|l| l["sidecars1"] == "the-agent" && l["sidecars2"] == "the-agent"));
        // One due app leaves the second slot empty, never missing (the workflow reads `matrix.app2`).
        let one = bundle_legs(&graph, &apps_of(&["alpha"])).unwrap();
        assert!(
            one.iter().all(|l| l["app2"] == "" && l["bundles2"] == "" && l["sidecars2"] == ""),
            "{one:?}"
        );
        // A Linux leg never has an empty image and a leg of another system never has one (the job takes `container:` from it).
        assert!(
            legs.iter()
                .all(|l| (l["os"] == "ubuntu-latest") == !l["image"].as_str().unwrap().is_empty()),
            "{legs:?}"
        );
        // The registry host comes from the project's one constant and the image is a name and tag alone; a runner without a container gets
        // neither. No leg holds an owner: the job joins the repository owner itself (the runner drops an output that holds it, run 11180).
        let images: Vec<(&str, &str, &str)> = legs
            .iter()
            .map(|l| {
                (
                    l["os"].as_str().unwrap(),
                    l["registry"].as_str().unwrap(),
                    l["image"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            images,
            [
                ("ubuntu-latest", crate::ci_server::REAL.trim_start_matches("https://"), "garage:t-1"),
                ("windows-latest", "", "")
            ],
            "{images:?}"
        );
        assert!(
            legs.iter().all(|l| !l["image"].as_str().unwrap().contains('/')),
            "an image names no owner or path: {legs:?}"
        );
        // An app that is due without the block is an error, never a silent "no installers".
        let err = bundle_legs(&graph, &apps_of(&["beta"])).unwrap_err();
        assert!(err.contains("apps/beta/paddock.ci.json") && err.contains("bundle"), "{err}");
        assert!(bundle_legs(&graph, &apps_of(&[])).unwrap().is_empty());
    }

    /// Positive control of the slots: a third app on one runner is refused with the cause, never built without a slot or dropped.
    #[test]
    fn a_runner_with_more_apps_than_slots_is_refused_with_the_cause() {
        let names = ["a1", "a2", "a3"];
        let graph = graph_with(names.iter().map(|n| (*n, bundle_block())).collect(), Graph::default());
        let err = bundle_legs(&graph, &apps_of(&names)).unwrap_err();
        assert!(
            err.contains("3 apps") && err.contains("2 slots") && err.contains("installers.yml"),
            "{err}"
        );
        assert_eq!(SLOTS, 2);
        assert!(bundle_legs(&graph, &apps_of(&names[..2])).is_ok());
    }

    #[test]
    fn a_bundle_block_that_does_not_read_is_refused_with_its_file_and_what_to_write() {
        let bad = |b: Value| bundle_decl(&json!({ "bundle": b }), "alpha").unwrap_err();
        assert!(bad(json!("deb")).contains("must be an object"));
        assert!(bad(json!({"legs": []})).contains("non-empty"));
        assert!(bad(json!({})).contains("non-empty"));
        assert!(bad(json!({"legs": [{"os": "freebsd", "bundles": "deb"}]})).contains("not one of"));
        // The values go into a shell command line: anything but a bundle name is refused.
        assert!(bad(json!({"legs": [{"os": "ubuntu-latest", "bundles": "deb; rm -rf /"}]})).contains("bundles"));
        assert!(bad(json!({"legs": [{"os": "ubuntu-latest", "bundles": ""}]})).contains("bundles"));
        let twice = json!({"legs": [{"os": "ubuntu-latest", "bundles": "deb"}, {"os": "ubuntu-latest", "bundles": "appimage"}]});
        assert!(bad(twice).contains("listed twice"));
        let no_image = json!({"legs": [{"os": "ubuntu-latest", "bundles": "deb"}]});
        assert!(bad(no_image).contains("needs an \"image\""));
        // An image names a registry path, never a host or a command, and only the Linux leg runs in a container.
        assert!(bad(json!({"legs": [{"os": "windows-latest", "bundles": "nsis", "image": "decryp7/x:1"}]})).contains("image"));
        // A path with an owner is refused: the owner is the repository's, and a job output that holds it is dropped by the runner.
        assert!(bad(json!({"legs": [{"os": "ubuntu-latest", "bundles": "deb", "image": "decryp7/garage:1"}]})).contains("image"));
        assert!(bad(json!({"legs": [{"os": "ubuntu-latest", "bundles": "deb", "image": "x; rm -rf /"}]})).contains("image"));
        let leg = json!([{"os": "ubuntu-latest", "bundles": "deb"}]);
        assert!(bad(json!({"legs": leg, "sidecars": ["a b"]})).contains("sidecar"));
        assert!(bad(json!({"legs": leg, "sidecars": "x"})).contains("sidecars"));
        assert_eq!(bundle_decl(&json!({}), "alpha").unwrap(), None, "no block, no installers");
        let ok = bundle_decl(&bundle_block(), "alpha").unwrap().unwrap();
        assert_eq!(ok.sidecars, ["the-agent"]);
    }

    /// `installers` are the apps whose code or installer inputs the change reaches.
    fn ask<'a>(
        wanted: &'a std::collections::BTreeSet<String>,
        installers: &'a std::collections::BTreeSet<String>,
        everything: bool,
    ) -> BundleAsk<'a> {
        BundleAsk {
            wanted,
            everything,
            installers,
        }
    }

    #[test]
    fn an_app_is_due_when_the_change_reaches_its_code_or_installers_or_the_plan_is_everything_and_never_otherwise() {
        let wanted = apps_of(&["alpha", "beta", "gamma"]);
        let none = apps_of(&[]);
        let due_of = |d: &std::collections::BTreeMap<String, Due>| -> std::collections::BTreeSet<String> {
            d.iter().filter(|(_, d)| d.due).map(|(a, _)| a.clone()).collect()
        };
        // Its installers' inputs changed.
        let d = due_apps(&ask(&wanted, &apps_of(&["alpha"]), false));
        assert_eq!(due_of(&d), apps_of(&["alpha"]));
        assert!(d["alpha"].due && !d["beta"].due);
        // A change that reaches neither (tools/paddock-dev, docs): not due, and it says what it did not reach.
        let d = due_apps(&ask(&wanted, &none, false));
        assert!(due_of(&d).is_empty());
        assert!(d.values().all(|e| e.why.contains("neither the app")), "{d:?}");
        // The planner cannot decide (everything, an unreadable model, no settled base): every wanted app is due.
        let d = due_apps(&ask(&wanted, &none, true));
        assert_eq!(due_of(&d), wanted);
        // An app that is reached but not wanted is not recorded (the register's wish decides what is judged).
        let d = due_apps(&ask(&apps_of(&["beta"]), &apps_of(&["alpha"]), false));
        assert!(due_of(&d).is_empty() && d.len() == 1 && d.contains_key("beta"));
    }
}

#[cfg(test)]
mod coverage_run_tests {
    use super::coverage_run;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
    }

    #[test]
    fn coverage_runs_in_the_nightly_a_release_and_a_tag_and_never_on_a_train_or_a_push() {
        assert!(coverage_run(&env(&[("PLAN_FULL_OS", "true")])), "the nightly");
        assert!(coverage_run(&env(&[("PLAN_RELEASE", "true")])), "a release's gates");
        assert!(coverage_run(&env(&[("GITHUB_REF", "refs/tags/v1.0.0")])), "a tag");
        assert!(!coverage_run(&env(&[
            ("GITHUB_REF", "refs/heads/train/2026-11-26-p"),
            ("GITHUB_EVENT_NAME", "workflow_dispatch")
        ])));
        assert!(!coverage_run(&env(&[
            ("GITHUB_REF", "refs/heads/main"),
            ("GITHUB_EVENT_NAME", "push")
        ])));
        assert!(!coverage_run(&env(&[("GITHUB_REF", "refs/heads/feat/x")])));
        assert!(
            !coverage_run(&env(&[("PLAN_APP", "dyno")])),
            "an app's own gates run no crates coverage"
        );
    }
}

#[cfg(test)]
mod partition_tests {
    use super::*;

    fn pkgs() -> Vec<String> {
        (0..40).map(|i| format!("paddock-p{i}")).collect()
    }

    fn leg(os: &str) -> Value {
        json!({"os": os, "test_packages": "", "test_filter": "", "test_skip": ""})
    }

    #[test]
    fn every_package_is_in_exactly_one_linux_partition_so_no_pass_is_ever_split() {
        let legs = partition_linux_legs(vec![leg("ubuntu-latest"), leg("windows-latest")], &pkgs(), 3);
        let linux: Vec<&Value> = legs.iter().filter(|l| l["os"] == "ubuntu-latest").collect();
        assert_eq!(linux.len(), 3);
        let mut seen: Vec<String> = linux
            .iter()
            .flat_map(|l| l["test_packages"].as_str().unwrap().split_whitespace().map(str::to_string))
            .collect();
        seen.sort();
        let mut want = pkgs();
        want.sort();
        assert_eq!(seen, want, "the partitions cover the workspace, each package once");
        assert!(
            linux.iter().all(|l| !l["test_packages"].as_str().unwrap().is_empty()),
            "no empty partition with 40 packages"
        );
        assert_eq!(
            linux.iter().map(|l| l["part"].as_str().unwrap()).collect::<Vec<_>>(),
            ["1/3", "2/3", "3/3"]
        );
        // Clippy and the feature-off runs stay on the first partition only; the other OS legs are one whole leg, untouched.
        assert_eq!(
            linux.iter().map(|l| l["part_extra"].as_str().unwrap()).collect::<Vec<_>>(),
            ["true", "false", "false"]
        );
        let win = legs.iter().find(|l| l["os"] == "windows-latest").unwrap();
        assert_eq!(win, &leg("windows-latest"), "an unsplit leg is untouched: no new keys");
    }

    #[test]
    fn a_package_keeps_its_partition_when_another_is_added() {
        let before = partition_of("paddock-proc", 3);
        let mut more = pkgs();
        more.push("paddock-new".into());
        assert_eq!(partition_of("paddock-proc", 3), before);
        let a = partition_linux_legs(vec![leg("ubuntu-latest")], &pkgs(), 3);
        let b = partition_linux_legs(vec![leg("ubuntu-latest")], &more, 3);
        for k in 0..3 {
            let in_a: Vec<&str> = a[k]["test_packages"].as_str().unwrap().split_whitespace().collect();
            let in_b: Vec<&str> = b[k]["test_packages"].as_str().unwrap().split_whitespace().collect();
            assert!(
                in_a.iter().all(|p| in_b.contains(p)),
                "partition {k} lost a package when one was added"
            );
        }
    }

    #[test]
    fn a_narrowed_leg_or_a_small_workspace_is_not_split() {
        let mut host = leg("ubuntu-latest");
        host["test_packages"] = json!("a b");
        assert_eq!(partition_linux_legs(vec![host], &pkgs(), 3).len(), 1);
        let mut member = leg("ubuntu-latest");
        member["test_filter"] = json!("package(=a)");
        assert_eq!(partition_linux_legs(vec![member], &pkgs(), 3).len(), 1);
        assert_eq!(partition_linux_legs(vec![leg("ubuntu-latest")], &pkgs()[..2], 3).len(), 1);
    }

    #[test]
    fn a_single_package_workspaces_linux_leg_splits_into_nextest_partitions_that_keep_one_label_scheme() {
        // paddock-dev is one package: its Linux tests are split by nextest's own hash partition, not by package lists.
        let legs = partition_nextest_legs(
            vec![leg("ubuntu-latest"), leg("windows-latest"), leg("macos-latest")],
            LINUX_PARTITIONS,
        );
        let linux: Vec<&Value> = legs.iter().filter(|l| l["os"] == "ubuntu-latest").collect();
        assert_eq!(linux.len(), 3);
        assert_eq!(
            linux.iter().map(|l| l["part_label"].as_str().unwrap()).collect::<Vec<_>>(),
            [", 1/3", ", 2/3", ", 3/3"]
        );
        assert_eq!(
            linux.iter().map(|l| l["part_extra"].as_str().unwrap()).collect::<Vec<_>>(),
            ["true", "false", "false"],
            "the once-only steps (lockfile, format, clippy, deny) stay on partition 1"
        );
        assert!(
            linux.iter().all(|l| l["test_packages"] == ""),
            "no package list: the partition is nextest's"
        );
        assert_eq!(
            legs.iter().filter(|l| l["os"] != "ubuntu-latest").count(),
            2,
            "Windows and macOS stay one leg each"
        );
        assert_eq!(
            legs.iter().find(|l| l["os"] == "windows-latest").unwrap(),
            &leg("windows-latest"),
            "an unsplit leg gets no new keys"
        );
    }

    #[test]
    fn a_narrowed_nextest_leg_is_not_split() {
        let mut member = leg("ubuntu-latest");
        member["test_filter"] = json!("package(=a)");
        assert_eq!(partition_nextest_legs(vec![member], 3).len(), 1);
        let mut skipped = leg("ubuntu-latest");
        skipped["test_skip"] = json!("true");
        assert_eq!(partition_nextest_legs(vec![skipped], 3).len(), 1);
        assert_eq!(partition_nextest_legs(vec![leg("ubuntu-latest")], 1).len(), 1);
    }

    /// The guard (ER-21, seen twice on 2026-12-20): a job switched on with no legs ends the plan, naming the job and the output.
    #[test]
    fn a_job_switched_on_with_an_empty_matrix_ends_the_plan_and_each_cause_is_named() {
        let on = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
        let fine = on(&[
            ("crates", "true"),
            ("crate_legs", r#"[{"os":"x"}]"#),
            ("paddock_dev", "true"),
            ("paddock_dev_legs", r#"[{"os":"x"}]"#),
            ("any_app", "false"),
            ("apps", "[]"),
        ]);
        assert_eq!(matrix_gaps(&fine), Ok(()), "positive control: legs for every switched-on job");
        // The lists removed (run 11185: the rerun-everything plan wrote the switches only): red, naming both jobs.
        let missing = on(&[("crates", "true"), ("paddock_dev", "true")]);
        let e = matrix_gaps(&missing).unwrap_err();
        assert!(
            e.contains("job crate runs") && e.contains("crate_legs") && e.contains("job paddock-dev"),
            "{e}"
        );
        // An empty list is the same as none.
        let empty = on(&[("crates", "true"), ("crate_legs", "[]")]);
        assert!(matrix_gaps(&empty).unwrap_err().contains("job crate"));
        // A rerun that names other jobs does not switch this one on.
        let other = on(&[("crates", "true"), ("rerun_jobs", r#"["ui"]"#)]);
        assert_eq!(matrix_gaps(&other), Ok(()));
        // A rerun that names a job with no legs is red whatever the switch says (a failed-only round after a failed `app` leg that planned none).
        let named = on(&[("any_app", "false"), ("apps", "[]"), ("rerun_jobs", r#"["app"]"#)]);
        assert!(matrix_gaps(&named).unwrap_err().contains("job app runs"));
        // ci.yml has no installer job any more (decision 930 of 2026-12-23): a rerun that names one asks for no legs.
        let bundle = on(&[("any_bundle", "false"), ("bundle_legs", "[]"), ("rerun_jobs", r#"["bundle"]"#)]);
        assert_eq!(matrix_gaps(&bundle), Ok(()));
    }

    /// Every matrix ci.yml reads from the plan has its guard entry: a new `fromJSON(needs.plan.outputs.<list>)` matrix without one fails here.
    #[test]
    fn every_planned_matrix_of_ci_yml_is_guarded() {
        let ci = include_str!("../../../.gitea/workflows/ci.yml");
        let re = regex::Regex::new(r"include: \$\{\{ fromJSON\(needs\.plan\.outputs\.([a-z_]+)\) \}\}").unwrap();
        let used: std::collections::BTreeSet<&str> = re.captures_iter(ci).map(|c| c.get(1).unwrap().as_str()).collect();
        assert!(used.len() >= 3, "positive control: the matrices were found: {used:?}");
        for list in used {
            assert!(
                MATRIX_OUTPUTS.iter().any(|(_, l, _)| *l == list),
                "ci.yml runs a matrix from plan output {list}: add it to MATRIX_OUTPUTS"
            );
        }
        assert!(
            !ci.contains("bundle_legs"),
            "ci.yml plans no installer leg: installers.yml does (decision 930 of 2026-12-23)"
        );
    }

    /// The matrix of installers.yml is the one list `./dev ci installers-owed` writes, and the job runs only when that command says there is
    /// something (`any_bundle`): a second matrix there would be unguarded.
    #[test]
    fn installers_yml_reads_one_planned_matrix_and_the_command_writes_it() {
        let wf = include_str!("../../../.gitea/workflows/installers.yml");
        let re = regex::Regex::new(r"include: \$\{\{ fromJSON\(needs\.plan\.outputs\.([a-z_]+)\) \}\}").unwrap();
        let used: Vec<&str> = re.captures_iter(wf).map(|c| c.get(1).unwrap().as_str()).collect();
        assert_eq!(used, ["bundle_legs"], "positive control: the matrix was found");
        let cmd = include_str!("cmd/ci/installers_owed.rs");
        assert!(
            cmd.contains("any_bundle={any}\\nbundle_legs={legs}"),
            "the command writes both outputs together"
        );
    }
}
