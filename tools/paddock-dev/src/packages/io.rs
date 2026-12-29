//! The file and process half of `./dev packages publish`: the npm packages and entry points on disk, the builds, the listings and the
//! uploads. Every program starts through [`Procs`], so a test can see the arguments and the environment of each without running cargo
//! or npm, and every output that could carry a credential passes through [`mask`].

use super::rules::{self, CrateInfo, NPM_REGISTRY, NpmPackage, REGISTRY_NAME, mask};
use paddock_env::Vars;
use paddock_secrets::Secret;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// What a started program leaves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    /// Its exit code (`-1` when a signal ended it).
    pub code: i32,
    /// Standard output and standard error, in that order.
    pub text: String,
}

/// How the publisher starts programs.
pub trait Procs {
    /// Runs and waits; the output goes to ours (a build the log should show).
    fn run(&mut self, program: &str, args: &[&str], cwd: &Path) -> Result<(), String>;
    /// Runs and captures the output; a non-zero exit is an `Err` carrying the program's text.
    fn capture(&mut self, program: &str, args: &[&str], cwd: &Path) -> Result<String, String>;
    /// Runs with `env` added, and returns the exit code and the text whatever the code is.
    fn run_env(&mut self, program: &str, args: &[&str], cwd: &Path, env: &[(&str, &str)]) -> Result<Done, String>;
}

/// The real programs, started through `paddock_proc`.
pub struct RealProcs;

impl Procs for RealProcs {
    fn run(&mut self, program: &str, args: &[&str], cwd: &Path) -> Result<(), String> {
        let status = crate::git_env::program(program)
            .args(args)
            .current_dir(cwd)
            .status()
            .map_err(|e| format!("cannot start {program}: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("{program} {} failed ({status})", args.join(" ")))
        }
    }
    fn capture(&mut self, program: &str, args: &[&str], cwd: &Path) -> Result<String, String> {
        crate::test_cost::charge_argv("packages::RealProcs", program, args)?;
        let out = crate::git_env::program(program)
            .args(args)
            .current_dir(cwd)
            .output()
            .map_err(|e| format!("cannot start {program}: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(format!(
                "{program} {} failed ({}): {}",
                args.join(" "),
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }
    fn run_env(&mut self, program: &str, args: &[&str], cwd: &Path, env: &[(&str, &str)]) -> Result<Done, String> {
        let mut cmd = crate::git_env::program(program);
        cmd.args(args).current_dir(cwd);
        for (k, v) in env {
            cmd.env(k, v);
        }
        let out = cmd.output().map_err(|e| format!("cannot start {program}: {e}"))?;
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        Ok(Done {
            code: out.status.code().unwrap_or(-1),
            text,
        })
    }
}

/// Secondary entry points of an ng-packagr library: every folder below `lib_root` with an `ng-package.json`, as `shell/startup`, sorted
/// (`node_modules` and dot folders are not entered).
pub fn entry_points(lib_root: &Path) -> Result<Vec<String>, String> {
    fn walk(dir: &Path, root: &Path, found: &mut Vec<String>) -> Result<(), String> {
        for e in std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))? {
            let e = e.map_err(|e| e.to_string())?;
            let name = e.file_name().to_string_lossy().into_owned();
            if !e.file_type().map_err(|e| e.to_string())?.is_dir() || name == "node_modules" || name.starts_with('.') {
                continue;
            }
            let sub = e.path();
            if is_there(&sub.join("ng-package.json"))? {
                let rel = sub.strip_prefix(root).unwrap_or(&sub);
                found.push(
                    rel.components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/"),
                );
            }
            walk(&sub, root, found)?;
        }
        Ok(())
    }
    let mut found = Vec::new();
    walk(lib_root, lib_root, &mut found)?;
    found.sort();
    Ok(found)
}

/// Whether something is at `path`.
fn is_there(path: &Path) -> Result<bool, String> {
    path.try_exists().map_err(|e| format!("cannot look at {}: {e}", path.display()))
}

/// The npm packages in `projects_dir` (every `@decryp7/*` package.json that is not private), built into `dist_dir/<folder>`.
pub fn npm_packages(projects_dir: &Path, dist_dir: &Path) -> Result<Vec<NpmPackage>, String> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(projects_dir).map_err(|e| format!("cannot read {}: {e}", projects_dir.display()))? {
        let e = e.map_err(|e| e.to_string())?;
        let manifest = e.path().join("package.json");
        if !e.file_type().map_err(|e| e.to_string())?.is_dir() || !is_there(&manifest)? {
            continue;
        }
        let text = std::fs::read_to_string(&manifest).map_err(|e| format!("cannot read {}: {e}", manifest.display()))?;
        let pkg: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", manifest.display()))?;
        let Some(name) = pkg["name"].as_str().filter(|n| n.starts_with("@decryp7/")) else {
            continue;
        };
        if pkg["private"].as_bool().unwrap_or(false) || (!pkg["private"].is_null() && pkg["private"] != false) {
            continue;
        }
        out.push(NpmPackage {
            name: name.to_string(),
            version: pkg["version"].as_str().unwrap_or("").to_string(),
            scaffold: pkg["paddock"]["scaffold"] == true,
            dist: dist_dir.join(e.file_name()).to_string_lossy().into_owned(),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Builds the npm packages (with `build`; else `ui/dist` must be there) and puts the licences and the README into the built `paddock-ui`.
pub fn prepare_npm(procs: &mut dyn Procs, root: &Path, build: bool) -> Result<PathBuf, String> {
    let ui = root.join("ui");
    if build {
        procs.run("npm", &["run", "build"], &ui)?;
        procs.run("npm", &["run", "build:e2e"], &ui)?;
    }
    let dist = ui.join("dist/paddock-ui");
    if !is_there(&dist.join("package.json"))? {
        return Err("ui/dist/paddock-ui is not built (a dry run without --skip-build builds it)".into());
    }
    for f in ["LICENSE-MIT", "LICENSE-APACHE"] {
        std::fs::copy(root.join(f), dist.join(f)).map_err(|e| format!("cannot copy {f}: {e}"))?;
    }
    std::fs::copy(ui.join("README.md"), dist.join("README.md")).map_err(|e| format!("cannot copy README.md: {e}"))?;
    Ok(dist)
}

/// Prints what a crate's package would hold.
pub fn list_crate(procs: &mut dyn Procs, c: &CrateInfo, crates_dir: &Path, out: &mut dyn FnMut(&str)) -> Result<(), String> {
    let text = procs.capture(
        "cargo",
        &["package", "-p", &c.name, "--list", "--allow-dirty", "--registry", REGISTRY_NAME],
        crates_dir,
    )?;
    let files: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    let after = if c.deps.is_empty() {
        String::new()
    } else {
        format!("; after {}", c.deps.join(", "))
    };
    out(&format!("\ncrate {} {} ({} files{after})", c.name, c.version, files.len()));
    for f in files {
        out(&format!("  {f}"));
    }
    Ok(())
}

/// Prints what an npm package would hold.
pub fn list_npm(procs: &mut dyn Procs, root: &Path, p: &NpmPackage, out: &mut dyn FnMut(&str)) -> Result<(), String> {
    if !is_there(&Path::new(&p.dist).join("package.json"))? {
        let rel = Path::new(&p.dist).strip_prefix(root).unwrap_or(Path::new(&p.dist));
        return Err(format!("{} is not built: {} is missing", p.name, rel.display()));
    }
    let text = procs.capture(
        "npm",
        &["pack", &p.dist, "--dry-run", "--json", "--ignore-scripts"],
        &root.join("ui"),
    )?;
    let info: Value = serde_json::from_str(&text).map_err(|e| format!("npm pack gave no JSON: {e}"))?;
    let info = &info[0];
    out(&format!(
        "\nnpm {} {} ({} files, {} bytes packed)",
        p.name, p.version, info["entryCount"], info["size"]
    ));
    for f in info["files"].as_array().into_iter().flatten() {
        out(&format!("  {}", f["path"].as_str().unwrap_or("")));
    }
    Ok(())
}

/// Makes `dir`, which is empty afterwards: what an interrupted run left there is named, not deleted.
fn empty_folder(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    match std::fs::read_dir(dir).map(|mut entries| entries.next().is_none()) {
        Ok(true) => Ok(()),
        Ok(false) => Err(format!(
            "{} holds the files of an interrupted run. Next step: delete it and run again",
            dir.display()
        )),
        Err(e) => Err(format!("cannot read {}: {e}", dir.display())),
    }
}

/// Unpacks the packed file of `p` ([`NpmPackage::packed`]) into its folder `p.dist` for a publishing run, and checks it before npm sees it: only
/// plain files and folders, all below the one top folder, and a package.json that [`rules::packed_problem`] passes.
pub fn unpack_npm(procs: &mut dyn Procs, root: &Path, p: &NpmPackage) -> Result<(), String> {
    let (file, dist) = (p.packed(), Path::new(&p.dist));
    if !std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_file()) {
        return Err(format!(
            "{} is missing: publish.yml's gates job packs it (--pack) and the publish job receives it. Next step: read the log of both",
            file.strip_prefix(root).unwrap_or(&file).display()
        ));
    }
    let shown = file.display();
    let packed = file.to_string_lossy().into_owned();
    // The kind of every entry first: a link would let a later entry write outside the folder.
    let kinds = procs.capture("tar", &["-tvzf", &packed], root)?;
    if kinds.trim().is_empty() || kinds.lines().any(|l| !l.starts_with(['-', 'd'])) {
        return Err(format!(
            "{shown} holds something else than plain files and folders: it is not published"
        ));
    }
    let fresh = file.with_extension("unpacked");
    if is_there(dist)? {
        return Err(format!(
            "{} is there already: a publishing run builds nothing and starts from a fresh checkout",
            dist.display()
        ));
    }
    empty_folder(&fresh)?;
    procs.run("tar", &["-xzf", &packed, "-C", &fresh.to_string_lossy()], root)?;
    let top: Vec<_> = std::fs::read_dir(&fresh)
        .map_err(|e| format!("cannot read {}: {e}", fresh.display()))?
        .filter_map(|e| e.ok().map(|e| e.file_name()))
        .collect();
    if top != ["package"] {
        return Err(format!(
            "{shown} is not laid out as npm packs (one folder `package`): it is not published"
        ));
    }
    let json = |path: PathBuf| -> Result<Value, String> {
        let text = std::fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    };
    let folder = dist.file_name().unwrap_or_default();
    let source = json(root.join("ui/projects").join(folder).join("package.json"))?;
    if let Some(problem) = rules::packed_problem(&json(fresh.join("package/package.json"))?, &source, p) {
        return Err(problem);
    }
    std::fs::rename(fresh.join("package"), dist).map_err(|e| format!("cannot put {shown} into {}: {e}", dist.display()))
}

/// Packs the built npm package into the one file [`NpmPackage::packed`] names.
pub fn pack_npm(procs: &mut dyn Procs, root: &Path, p: &NpmPackage) -> Result<(), String> {
    let file = p.packed();
    let fail = |what: &str, e: std::io::Error| format!("cannot {what} {}: {e}", file.display());
    // npm names the file after package and version, so it packs into an empty folder and the one file there gets our name.
    let fresh = file.with_extension("new");
    empty_folder(&fresh)?;
    let to = fresh.to_string_lossy().into_owned();
    procs.run(
        "npm",
        &["pack", &p.dist, "--ignore-scripts", "--pack-destination", &to],
        &root.join("ui"),
    )?;
    let made: Vec<PathBuf> = std::fs::read_dir(&fresh)
        .map_err(|e| fail("read the folder of", e))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    let [one] = made.as_slice() else {
        return Err(format!("npm pack {} left {} files, not one", p.name, made.len()));
    };
    std::fs::rename(one, &file).map_err(|e| fail("name", e))
}

/// Publishes one crate with `cargo hakari publish` (which drops the dependency on the workspace-hack crate for the upload and puts it
/// back; that edits a manifest, so `--locked` cannot be passed: the run checks the lock file before anything is published). `--no-verify`: cargo's
/// verify build would run the build scripts of every dependency with the credential in their environment; publish.yml's gates job verifies.
pub fn publish_crate(
    procs: &mut dyn Procs,
    c: &CrateInfo,
    token: &Secret,
    crates_dir: &Path,
    out: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let done = procs.run_env(
        "cargo",
        &["hakari", "publish", "-p", &c.name, "--", "--no-verify", "--registry", REGISTRY_NAME],
        crates_dir,
        &[("CARGO_REGISTRIES_DECRYP7_TOKEN", token.expose())],
    )?;
    out(&mask(&done.text, &[token]));
    if done.code != 0 {
        return Err(format!("cargo publish {} failed (exit {})", c.name, done.code));
    }
    out(&format!("published crate {} {}", c.name, c.version));
    Ok(())
}

/// The npm config file of one run, removed when it is dropped (also after a failure).
struct Scratch {
    file: PathBuf,
}

impl Scratch {
    /// A new file name under `base` (an explicit folder of the run: `ui/dist`, git-ignored), one per run; nothing is created yet.
    fn new(base: &Path) -> Result<Scratch, String> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        std::fs::create_dir_all(base).map_err(|e| format!("cannot make {}: {e}", base.display()))?;
        Ok(Scratch {
            file: base.join(format!(".paddock-npmrc-{}-{nanos}", std::process::id())),
        })
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
    }
}

/// Publishes one npm package with a throw-away config file (mode 0600, under `ui_dir/dist`) that carries the credential.
pub fn publish_npm(procs: &mut dyn Procs, p: &NpmPackage, vars: &dyn Vars, ui_dir: &Path, out: &mut dyn FnMut(&str)) -> Result<(), String> {
    let get = |k: &str| vars.get(k).and_then(|v| Secret::new(v.to_string_lossy().into_owned()).ok());
    let (basic, token) = (get("PACKAGE_AUTH"), get("PACKAGE_TOKEN"));
    if basic.is_none() && token.is_none() {
        return Err("PACKAGE_AUTH (basic) or PACKAGE_TOKEN is not set: it needs the write:package scope".into());
    }
    let scratch = Scratch::new(&ui_dir.join("dist"))?;
    let npmrc = scratch.file.clone();
    let host = NPM_REGISTRY.trim_start_matches("https://");
    let auth = match (&basic, &token) {
        (Some(b), _) => format!("_auth={}", b.expose()),
        (None, Some(t)) => format!("_authToken={}", t.expose()),
        (None, None) => String::new(),
    };
    write_private(&npmrc, &format!("@decryp7:registry={NPM_REGISTRY}\n//{host}:{auth}\n"))?;
    let npmrc_s = npmrc.to_string_lossy().into_owned();
    let done = procs.run_env(
        "npm",
        &[
            "publish",
            &p.dist,
            "--ignore-scripts",
            "--userconfig",
            &npmrc_s,
            "--registry",
            NPM_REGISTRY,
        ],
        ui_dir,
        &[],
    )?;
    let secrets: Vec<&Secret> = basic.iter().chain(token.iter()).collect();
    out(&mask(&done.text, &secrets));
    if done.code != 0 {
        return Err(format!("npm publish {} failed (exit {})", p.name, done.code));
    }
    out(&format!("published {}@{}", p.name, p.version));
    Ok(())
}

#[cfg(unix)]
fn write_private(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| e.to_string())?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

#[cfg(not(unix))]
fn write_private(path: &Path, text: &str) -> Result<(), String> {
    std::fs::write(path, text).map_err(|e| e.to_string())
}

/// The crates `rows` skips although their files changed since the tag that published their number ([`rules::unbumped`]); `None` when the
/// checkout has no `v*` tag to compare with.
pub fn unbumped_crates(
    procs: &mut dyn Procs,
    root: &Path,
    rows: &[super::rules::Row],
) -> Result<Option<Vec<(super::rules::Row, String)>>, String> {
    use super::rules::{crate_trees, unbumped};
    let list = procs.capture("git", &["tag", "--list", "v[0-9]*", "--sort=version:refname"], root)?;
    let tags: Vec<&str> = list.lines().collect();
    if tags.is_empty() {
        return Ok(None);
    }
    let mut at = |commit: &str| -> Result<_, String> {
        let trees = procs.capture("git", &["ls-tree", commit, "crates/"], root)?;
        // git grep ends with an error when nothing matches, and v0.1.0 had a workspace without a crate: its own manifest always matches.
        let versions = procs.capture(
            "git",
            &[
                "grep",
                "-e",
                "^version = ",
                "-e",
                "^\\[workspace",
                commit,
                "--",
                "crates/Cargo.toml",
                "crates/*/Cargo.toml",
            ],
            root,
        )?;
        crate_trees(&trees, &versions)
    };
    let head = at("HEAD")?;
    // per-item: two calls for each v* tag, of which there is one a release
    let before = tags
        .iter()
        .map(|t| Ok((t.to_string(), at(t)?)))
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Some(
        unbumped(rows, &head, &before).into_iter().map(|(r, t)| (r.clone(), t)).collect(),
    ))
}
