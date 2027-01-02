use crate::{FileSource, Graph, GraphError, Node, dirname, relative};
use serde_json::Value;

/// The port to `cargo metadata --no-deps` of the workspaces. The adapter runs cargo; Pacenotes never does (cargo reads
/// the repository's `.cargo/config.toml`, which can name programs to run).
pub trait CargoMetadata {
    /// For each of `manifests` (repository-relative) the JSON text of its workspace or its own error, in the order asked. One question for all, so
    /// that an adapter which starts a program can ask them at the same time.
    fn metadata(&self, manifests: &[String]) -> Vec<Result<String, GraphError>>;
}

/// Adds the crates of one `cargo metadata --no-deps` JSON text. `root` is the absolute repository root and `workspace` the
/// workspace folder (repository-relative). Path dependencies (normal, build and dev) become edges.
pub fn parse_metadata(
    graph: &mut Graph,
    json: &str,
    root: &str,
    workspace: &str,
) -> Result<(), GraphError> {
    let manifest = if workspace.is_empty() {
        "Cargo.toml".to_string()
    } else {
        format!("{workspace}/Cargo.toml")
    };
    let bad = |reason: String| GraphError::Metadata {
        manifest: manifest.clone(),
        reason,
    };
    let v: Value = serde_json::from_str(json).map_err(|e| bad(e.to_string()))?;
    let packages = v
        .get("packages")
        .and_then(Value::as_array)
        .ok_or_else(|| bad("no \"packages\" list".to_string()))?;
    for p in packages {
        let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let (Some(name), Some(manifest)) = (text(p, "name"), text(p, "manifest_path")) else {
            return Err(bad("a package without name or manifest_path".to_string()));
        };
        let dir = relative(root, &dirname(&manifest.replace('\\', "/")));
        let deps = p
            .get("dependencies")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|d| text(d, "path"))
            .map(|d| relative(root, &d))
            .collect();
        graph.insert(
            &dir,
            Node {
                name,
                workspace: workspace.to_string(),
                deps,
            },
        );
    }
    Ok(())
}

/// The files each package declares its tests read (`[package.metadata.paddock] test-reads`, ADR 0116 §2): package folder to the globs,
/// relative to the repository root, from one `cargo metadata --no-deps` JSON text. A package without the key is left out; a value that
/// is not a list of strings is an error (a declaration that cannot be read never counts as one).
pub fn parse_test_reads(
    json: &str,
    root: &str,
) -> Result<std::collections::BTreeMap<String, Vec<String>>, GraphError> {
    let bad = |reason: String| GraphError::Metadata {
        manifest: "cargo metadata".to_string(),
        reason,
    };
    let v: Value = serde_json::from_str(json).map_err(|e| bad(e.to_string()))?;
    let mut out = std::collections::BTreeMap::new();
    for p in v
        .get("packages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(declared) = p.pointer("/metadata/paddock/test-reads") else {
            continue;
        };
        let name = p.get("name").and_then(Value::as_str).unwrap_or("?");
        let globs: Option<Vec<String>> = declared
            .as_array()
            .and_then(|a| a.iter().map(|g| g.as_str().map(str::to_string)).collect());
        let Some(globs) = globs else {
            return Err(bad(format!(
                "package {name}: `[package.metadata.paddock] test-reads` is not a list of strings (globs relative to the repository root)"
            )));
        };
        let manifest = p
            .get("manifest_path")
            .and_then(Value::as_str)
            .unwrap_or_default();
        out.insert(
            relative(root, &dirname(&manifest.replace('\\', "/"))),
            globs,
        );
    }
    Ok(out)
}

/// One Cargo target of `cargo metadata` (ADR 0117 §4 `tests`, review P2-5: test targets from `targets[].src_path` and `kind`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CargoTarget {
    /// The package name.
    pub package: String,
    /// The package folder (repository-relative).
    pub dir: String,
    /// The target name.
    pub name: String,
    /// Its kinds (`lib`, `bin`, `test`, `bench`, `example`, `proc-macro`, `custom-build`).
    pub kinds: Vec<String>,
    /// Its root source file (repository-relative).
    pub src_path: String,
    /// Whether `cargo test` runs its documentation examples (`doctest`, true by default for a library; the family sets it false,
    /// crates/README.md "Doctests").
    pub doctest: bool,
}

impl CargoTarget {
    /// The nextest binary id (`pkg` for a library's unit tests, `pkg::name` for an integration test, `pkg::bin/name` for a
    /// binary), or `None` for a target nextest does not run (a build script).
    pub fn binary_id(&self) -> Option<String> {
        let k = |x: &str| self.kinds.iter().any(|y| y == x);
        if k("custom-build") {
            None
        } else if k("lib")
            || k("rlib")
            || k("proc-macro")
            || k("cdylib")
            || k("staticlib")
            || k("dylib")
        {
            Some(self.package.clone())
        } else if k("test") {
            Some(format!("{}::{}", self.package, self.name))
        } else {
            let kind = self.kinds.first()?;
            Some(format!("{}::{kind}/{}", self.package, self.name))
        }
    }
}

/// The targets of one `cargo metadata --no-deps` JSON text, paths relative to `root`.
pub fn parse_targets(json: &str, root: &str) -> Result<Vec<CargoTarget>, GraphError> {
    let bad = |reason: String| GraphError::Metadata {
        manifest: "cargo metadata".to_string(),
        reason,
    };
    let v: Value = serde_json::from_str(json).map_err(|e| bad(e.to_string()))?;
    let mut out = Vec::new();
    for p in v
        .get("packages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let (Some(package), Some(manifest)) = (text(p, "name"), text(p, "manifest_path")) else {
            return Err(bad("a package without name or manifest_path".to_string()));
        };
        let dir = relative(root, &dirname(&manifest.replace('\\', "/")));
        for t in p
            .get("targets")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let (Some(name), Some(src)) = (text(t, "name"), text(t, "src_path")) else {
                continue;
            };
            let kinds = t
                .get("kind")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
            out.push(CargoTarget {
                package: package.clone(),
                dir: dir.clone(),
                name,
                kinds,
                src_path: relative(root, &src.replace('\\', "/")),
                doctest: t.get("doctest").and_then(Value::as_bool).unwrap_or(false),
            });
        }
    }
    Ok(out)
}

/// A [`CargoMetadata`] that answers from texts recorded earlier (the planner reads every workspace once and the model reuses the
/// answers: one `cargo metadata` per workspace per run, ADR 0117 §9).
#[derive(Debug, Default, Clone)]
pub struct RecordedMetadata(pub std::collections::BTreeMap<String, String>);

impl CargoMetadata for RecordedMetadata {
    fn metadata(&self, manifests: &[String]) -> Vec<Result<String, GraphError>> {
        let recorded = |manifest: &String| {
            self.0
                .get(manifest)
                .cloned()
                .ok_or_else(|| GraphError::Metadata {
                    manifest: manifest.clone(),
                    reason: "not recorded in this run".to_string(),
                })
        };
        manifests.iter().map(recorded).collect()
    }
}

/// A [`CargoMetadata`] that records every answer of another (to replay it with [`RecordedMetadata`]).
pub struct Recording<'a> {
    inner: &'a dyn CargoMetadata,
    /// The answers so far, by manifest.
    pub texts: std::cell::RefCell<std::collections::BTreeMap<String, String>>,
}

impl<'a> Recording<'a> {
    /// Wraps a port.
    pub fn new(inner: &'a dyn CargoMetadata) -> Recording<'a> {
        Recording {
            inner,
            texts: std::cell::RefCell::new(std::collections::BTreeMap::new()),
        }
    }
}

impl CargoMetadata for Recording<'_> {
    fn metadata(&self, manifests: &[String]) -> Vec<Result<String, GraphError>> {
        let answers = self.inner.metadata(manifests);
        let mut texts = self.texts.borrow_mut();
        for (manifest, answer) in manifests.iter().zip(&answers) {
            // conformance: dropped-error — the caller gets the error itself, only an answer can be recorded
            if let Ok(text) = answer {
                texts.insert(manifest.clone(), text.clone());
            }
        }
        answers
    }
}

/// The Cargo graph of every workspace among `files`: a `Cargo.toml` with a `[workspace]` line is a root.
///
/// # Errors
///
/// A manifest that can't be read, or every workspace that cargo gave no answer for ([`GraphError::of_all`]).
pub fn cargo_graph(
    files: &[String],
    source: &dyn FileSource,
    metadata: &dyn CargoMetadata,
    root: &str,
) -> Result<Graph, GraphError> {
    let mut roots = Vec::new();
    for m in files.iter().filter(|f| f.ends_with("Cargo.toml")) {
        let text = source.read_to_string(m)?;
        if text.lines().any(|l| l == "[workspace]") {
            roots.push(m.clone());
        }
    }
    let answers = metadata.metadata(&roots);
    if answers.len() != roots.len() {
        return Err(GraphError::Metadata {
            manifest: "Cargo.toml".to_string(),
            reason: format!("{} answers for {} workspaces", answers.len(), roots.len()),
        });
    }
    let mut g = Graph::new();
    let mut failed = Vec::new();
    for (m, answer) in roots.iter().zip(answers) {
        let dir = dirname(m);
        let read =
            |json: String| parse_metadata(&mut g, &json, root, if dir == "." { "" } else { &dir });
        failed.extend(answer.and_then(read).err());
    }
    GraphError::of_all(failed).map_or(Ok(g), Err)
}

/// `cargo metadata --no-deps --offline` through `paddock-proc`, run inside the workspace folder (cargo reads
/// `.cargo/config.toml` from the current folder upwards).
#[cfg(feature = "cargo-metadata")]
pub struct CargoCli {
    root: std::path::PathBuf,
    limits: paddock_proc::Limits,
    program: std::ffi::OsString,
}

#[cfg(feature = "cargo-metadata")]
impl CargoCli {
    /// For the repository at `root`, each call ended when nothing of it moves.
    pub fn new(root: impl Into<std::path::PathBuf>) -> CargoCli {
        CargoCli {
            root: root.into(),
            // It waits as long for the lock of another cargo as a build may be silent. One that only computes is ended
            // after 60 minutes without output, reads or writes.
            limits: paddock_proc::Limits {
                spin: None,
                ..paddock_proc::Limits::hang_guarded()
                    .stall(std::time::Duration::from_secs(30 * 60))
            },
            program: "cargo".into(),
        }
    }

    /// The same with a call that is ended after `quiet` without a move (tests).
    pub fn stall(mut self, quiet: std::time::Duration) -> CargoCli {
        self.limits = self.limits.stall(quiet);
        self
    }

    /// The same with another `cargo` program (a full path, or a name that is not there, for tests).
    pub fn with_program(mut self, program: impl Into<std::ffi::OsString>) -> CargoCli {
        self.program = program.into();
        self
    }
}

#[cfg(feature = "cargo-metadata")]
impl CargoMetadata for CargoCli {
    fn metadata(&self, manifests: &[String]) -> Vec<Result<String, GraphError>> {
        // Each command is made on this thread, whose counter sees it (`paddock_env::starts`).
        let calls: Vec<_> = manifests.iter().map(|m| (m, self.command(m))).collect();
        // One thread for each (decisions 606 and 652): their number is that of the workspaces, and 8 at a time were no quicker
        // (docs/benchmarks.md, "cargo metadata of all workspaces at once").
        std::thread::scope(|s| {
            let running: Vec<_> = calls
                .into_iter()
                .map(|(manifest, cmd)| s.spawn(move || self.ask(manifest, cmd)))
                .collect();
            let ended = running.into_iter().map(|t| t.join());
            ended
                .map(|t| t.unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
                .collect()
        })
    }
}

#[cfg(feature = "cargo-metadata")]
impl CargoCli {
    /// The question about one workspace.
    fn command(&self, manifest: &str) -> std::process::Command {
        let path = self.root.join(manifest);
        let mut cmd = paddock_proc::command(&self.program);
        cmd.args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
            "--manifest-path",
        ])
        .arg(&path);
        cmd.current_dir(path.parent().unwrap_or(&self.root));
        // Several of them that install a missing toolchain at the same time get in each other's way, and all fail.
        paddock_env::command::no_prompts(&mut cmd);
        cmd
    }

    /// The answer of `cmd`, the question about `manifest`.
    fn ask(&self, manifest: &str, cmd: std::process::Command) -> Result<String, GraphError> {
        let out = paddock_proc::run_bounded(cmd, self.limits.max_output(1 << 28))
            .map_err(|e| failed(manifest, e.to_string()))?;
        answer_in(&out, manifest)
    }
}

#[cfg(feature = "cargo-metadata")]
fn failed(manifest: &str, reason: String) -> GraphError {
    GraphError::Metadata {
        manifest: manifest.to_string(),
        reason,
    }
}

/// What cargo said about `manifest`, when it ended well and nothing of it is missing.
#[cfg(feature = "cargo-metadata")]
fn answer_in(out: &paddock_proc::Output, manifest: &str) -> Result<String, GraphError> {
    if !out.success() {
        let err = out.stderr().shown();
        let tail: Vec<&str> = err.trim().lines().rev().take(3).collect();
        let tail = tail.into_iter().rev().collect::<Vec<_>>().join(" ");
        return Err(failed(manifest, tail));
    }
    let text = out.stdout().text();
    text.map_err(|cut| failed(manifest, cut.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemoryFiles;

    struct Canned(Vec<(&'static str, String)>);

    impl CargoMetadata for Canned {
        fn metadata(&self, manifests: &[String]) -> Vec<Result<String, GraphError>> {
            let canned = |manifest: &String| {
                self.0
                    .iter()
                    .find(|(m, _)| m == manifest)
                    .map(|(_, j)| j.clone())
                    .ok_or_else(|| GraphError::Metadata {
                        manifest: manifest.clone(),
                        reason: "no".into(),
                    })
            };
            manifests.iter().map(canned).collect()
        }
    }

    fn meta(pkgs: &[(&str, &str, &[&str])]) -> String {
        let list: Vec<String> = pkgs
            .iter()
            .map(|(n, dir, deps)| {
                let mut deps: Vec<String> = deps
                    .iter()
                    .map(|d| format!(r#"{{"name":"x","path":"{d}"}}"#))
                    .collect();
                deps.insert(0, r#"{"name":"serde"}"#.to_string());
                format!(
                    r#"{{"name":"{n}","manifest_path":"{dir}/Cargo.toml","dependencies":[{}]}}"#,
                    deps.join(",")
                )
            })
            .collect();
        format!(r#"{{"packages":[{}]}}"#, list.join(","))
    }

    #[test]
    fn test_reads_come_from_the_package_metadata_and_a_bad_value_is_refused() {
        let json = |metadata: &str| {
            format!(
                r#"{{"packages":[{{"name":"a","manifest_path":"/r/crates/a/Cargo.toml","metadata":{metadata}}},{{"name":"b","manifest_path":"/r/crates/b/Cargo.toml","metadata":null}}]}}"#
            )
        };
        let got = parse_test_reads(
            &json(r#"{"paddock":{"test-reads":["docs/x.toml","crates/a/tests/**"]}}"#),
            "/r",
        )
        .unwrap();
        assert_eq!(
            got.len(),
            1,
            "a package without the key is left out: {got:?}"
        );
        assert_eq!(
            got["crates/a"],
            vec!["docs/x.toml".to_string(), "crates/a/tests/**".to_string()]
        );
        // A declaration that cannot be read never counts as one.
        for bad in [
            r#"{"paddock":{"test-reads":"docs/x"}}"#,
            r#"{"paddock":{"test-reads":[1]}}"#,
        ] {
            let e = parse_test_reads(&json(bad), "/r").unwrap_err().to_string();
            assert!(e.contains("test-reads") && e.contains("package a"), "{e}");
        }
        // Control: other metadata (another tool's table) declares nothing.
        assert!(
            parse_test_reads(&json(r#"{"docs":{"rs":{}}}"#), "/r")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn workspaces_become_crates_with_path_edges() {
        let m = MemoryFiles::new()
            .with("crates/Cargo.toml", "[workspace]\nmembers=[]\n")
            .with("crates/a/Cargo.toml", "[package]\nname=\"a\"\n")
            .with("apps/x/app/src-tauri/Cargo.toml", "[workspace]\n")
            .with("Cargo.toml", "[package]\n");
        let canned = Canned(vec![
            (
                "crates/Cargo.toml",
                meta(&[
                    ("a", "/r/crates/a", &[]),
                    ("b", "/r/crates/b", &["/r/crates/a"]),
                ]),
            ),
            (
                "apps/x/app/src-tauri/Cargo.toml",
                meta(&[("x", "/r/apps/x/app/src-tauri", &["/r/crates/b"])]),
            ),
        ]);
        let g = cargo_graph(&m.paths(), &m, &canned, "/r").unwrap();
        assert_eq!(g.get("crates/b").unwrap().deps, ["crates/a"]);
        assert_eq!(g.get("crates/b").unwrap().workspace, "crates");
        assert_eq!(g.get("apps/x/app/src-tauri").unwrap().deps, ["crates/b"]);
        assert_eq!(g.iter().count(), 3);
    }

    #[test]
    fn a_root_workspace_has_an_empty_workspace_folder() {
        let m = MemoryFiles::new().with("Cargo.toml", "[workspace]\n");
        let canned = Canned(vec![("Cargo.toml", meta(&[("r", "/r", &[])]))]);
        assert_eq!(
            cargo_graph(&m.paths(), &m, &canned, "/r")
                .unwrap()
                .get("")
                .unwrap()
                .workspace,
            ""
        );
    }

    /// cargo ended well, and a program that it left behind held its output until the run was over.
    #[cfg(feature = "cargo-metadata")]
    #[test]
    fn metadata_that_came_only_in_part_is_an_error() {
        let out = paddock_proc::Output::fake(paddock_proc::Outcome::fake_exit(0), "{}", "");
        assert_eq!(answer_in(&out, "w/Cargo.toml").unwrap(), "{}");
        let why = answer_in(&out.held(), "w/Cargo.toml").unwrap_err();
        let why = why.to_string();
        assert!(
            why.contains("w/Cargo.toml") && why.contains("left behind"),
            "{why}"
        );
    }

    /// Every call waits until all are in, so it ends well only when they run at the same time.
    #[cfg(all(unix, feature = "cargo-metadata"))]
    #[test]
    fn all_workspaces_are_asked_at_the_same_time_and_answer_in_the_order_asked() {
        let t = tempfile::tempdir().unwrap();
        let cargo = t.path().join("cargo");
        // The last word is the manifest: a mark for it, then a wait for the marks of all three.
        let script = "#!/bin/sh\nfor m; do :; done\n: > \"$m.in\"\nd=$(dirname \"$(dirname \"$m\")\")\ni=0\n\
                      while [ $(ls \"$d\"/*/Cargo.toml.in | wc -l) -lt 3 ]; do\n\
                      i=$((i+1)); [ $i -gt 600 ] && { echo alone >&2; exit 1; }; sleep 0.05\ndone\n\
                      case $m in */b/Cargo.toml) echo broken >&2; exit 1;; esac\nprintf %s \"$m\"\n";
        paddock_testkit::exe::write_program(&cargo, script).unwrap();
        let asked = ["c", "b", "a"].map(|w| format!("{w}/Cargo.toml"));
        for m in &asked {
            std::fs::create_dir_all(t.path().join(m).parent().unwrap()).unwrap();
        }
        let cli = CargoCli::new(t.path()).with_program(&cargo);
        let answers = paddock_proc::starts::assert_starts(3, || cli.metadata(&asked));
        let said: Vec<String> = answers
            .into_iter()
            .map(|a| a.unwrap_or_else(|e| e.to_string()))
            .collect();
        assert!(said[0].ends_with("c/Cargo.toml"), "{said:?}");
        assert!(said[1].contains("b/Cargo.toml: broken"), "{said:?}");
        assert!(said[2].ends_with("a/Cargo.toml"), "{said:?}");
    }

    #[cfg(feature = "cargo-metadata")]
    #[test]
    fn no_question_installs_a_toolchain() {
        let cmd = CargoCli::new("/r").command("w/Cargo.toml");
        let mut set = cmd.get_envs();
        assert!(
            set.any(|(k, v)| k == "RUSTUP_AUTO_INSTALL" && v.is_some_and(|v| v == "0")),
            "{cmd:?}"
        );
    }

    #[cfg(all(unix, feature = "cargo-metadata"))]
    #[test]
    fn a_cargo_that_hangs_is_ended_and_named() {
        let t = tempfile::tempdir().unwrap();
        let cargo = t.path().join("cargo");
        paddock_testkit::exe::write_program(&cargo, "#!/bin/sh\nexec sleep 45\n").unwrap();
        std::fs::create_dir(t.path().join("b")).unwrap();
        // clock: expires — the cargo that hangs says nothing for longer than this. It is asked alone: a healthy one beside it would have to
        // answer in this time too (roadmap 1908). That one without an answer doesn't touch the others is
        // `all_workspaces_are_asked_at_the_same_time_and_answer_in_the_order_asked`.
        let limit = std::time::Duration::from_secs(2);
        let cli = CargoCli::new(t.path()).stall(limit).with_program(&cargo);
        let mut answers = cli.metadata(&["b/Cargo.toml".to_string()]);
        let hung = answers.remove(0).unwrap_err().to_string();
        assert!(
            hung.contains("cargo metadata failed for b/Cargo.toml"),
            "{hung}"
        );
    }

    #[test]
    fn every_workspace_without_an_answer_is_named() {
        let m = MemoryFiles::new()
            .with("a/Cargo.toml", "[workspace]\n")
            .with("b/Cargo.toml", "[workspace]\n")
            .with("c/Cargo.toml", "[workspace]\n");
        let canned = Canned(vec![
            ("b/Cargo.toml", meta(&[])),
            ("c/Cargo.toml", "{".to_string()),
        ]);
        let err = cargo_graph(&m.paths(), &m, &canned, "/r").unwrap_err();
        let said = err.to_string();
        assert!(
            said.contains("a/Cargo.toml") && said.contains("c/Cargo.toml"),
            "{said}"
        );
        assert!(!said.contains("b/Cargo.toml"), "{said}");
    }

    #[test]
    fn an_adapter_that_leaves_an_answer_out_gives_no_graph() {
        struct Short;
        impl CargoMetadata for Short {
            fn metadata(&self, _: &[String]) -> Vec<Result<String, GraphError>> {
                Vec::new()
            }
        }
        let m = MemoryFiles::new().with("w/Cargo.toml", "[workspace]\n");
        let said = cargo_graph(&m.paths(), &m, &Short, "/r").unwrap_err();
        assert!(said.to_string().contains("0 answers for 1 workspaces"));
    }

    #[test]
    fn broken_metadata_is_a_typed_error() {
        let mut g = Graph::new();
        for bad in ["{", r#"{"x":1}"#, r#"{"packages":[{"name":"a"}]}"#] {
            let err = parse_metadata(&mut g, bad, "/r", "crates").unwrap_err();
            assert!(
                matches!(err, GraphError::Metadata { .. })
                    && err.to_string().contains("crates/Cargo.toml")
            );
        }
        let m = MemoryFiles::new().with("w/Cargo.toml", "[workspace]\n");
        assert!(cargo_graph(&m.paths(), &m, &Canned(vec![]), "/r").is_err());
        assert!(cargo_graph(&["gone/Cargo.toml".to_string()], &m, &Canned(vec![]), "/r").is_err());
    }
}
