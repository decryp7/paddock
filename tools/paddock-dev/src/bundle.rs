//! `./dev bundle`: the packages of an app. The program `paddock-bundle` of `crates/paddock-bundle` makes them. This tool builds and starts it,
//! so nothing of the bundler, and of what it needs, is compiled into `./dev`; and it fetches the tools that no system brings.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::ci_host::host_tools::unzip_call;
use crate::ci_run::JOB_ENV_DROPPED;
use crate::ci_setup_rust::sha256_file;
use crate::ci_tool::{NETWORK_ENV, Output, ToolCall};
use crate::download::{Failed, fetch};
use crate::log_text::{error_line, or_warn, write_line};
use crate::wait::{Clock, SystemClock};
use crate::worktree::{build_dir, git::Repo};
use paddock_ci_config::settings::{PADDOCK_BUILD_FOLDER, PADDOCK_DEV_TOKEN};
use paddock_cli::Exit;
use serde::Deserialize;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Our package store, on our server.
const STORE: &str = "api/packages/paddock-build-inputs/generic";
/// Which files are fetched, and what they are.
const LIST: &str = "crates/paddock-bundle/packing-tools.toml";

fn say(out: &mut dyn Write, line: &str) {
    or_warn(write_line(out, line), "a line for the screen is lost");
}

fn root() -> Result<PathBuf, String> {
    crate::ci_runs::root_here().ok_or_else(|| "this folder belongs to no checkout of the repository".to_string())
}

/// Builds the bundler and starts it for the app in the folder `app`. Its exit code is the answer.
pub fn make(app: &Path, out: &Path, log: &mut dyn Write) -> i32 {
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let made = root().and_then(|root| {
        let app = std::path::absolute(app).map_err(|e| format!("where {} is, is not known: {e}", app.display()))?;
        let out = std::path::absolute(out).map_err(|e| format!("where {} is, is not known: {e}", out.display()))?;
        let build = build_folder(&env)?;
        make_with(&Folders { root, app, out, build }, &env, log)
    });
    made.unwrap_or_else(|why| {
        say(log, &error_line(&why, "repair that and start it again."));
        Exit::Failure.code()
    })
}

/// The job's build folder, else the recorded one of this worktree.
fn build_folder(env: &HashMap<String, String>) -> Result<PathBuf, String> {
    let var = |name: &str| env.get(name).filter(|v| !v.is_empty()).cloned();
    if let Some(folder) = var(PADDOCK_BUILD_FOLDER.name) {
        return Ok(Path::new(&folder).join("bundle"));
    }
    let here = std::env::current_dir().map_err(|e| format!("the current folder is not known: {e}"))?;
    let repo = Repo::discover(&here).map_err(|e| e.to_string())?;
    let (_, folder) = build_dir::folder(&repo, "bundle", &var).map_err(|e| e.message)?;
    Ok(folder)
}

struct Folders {
    root: PathBuf,
    app: PathBuf,
    out: PathBuf,
    build: PathBuf,
}

fn make_with(at: &Folders, env: &HashMap<String, String>, log: &mut dyn Write) -> Result<i32, String> {
    let crates = at.root.join("crates");
    let bundler = at.build.join("bundler");
    let build = ToolCall::new("cargo")
        .args([
            "build",
            "--locked",
            "-p",
            "paddock-bundle",
            "--bin",
            "paddock-bundle",
            "--target-dir",
        ])
        .args([shown(&bundler)])
        .cwd(&crates);
    let ran = given(build).run(env, log)?;
    if !ran.success {
        return Err(format!("the bundler could not be built ({}). Cargo's own words are above", ran.how));
    }
    let program = bundler
        .join("debug")
        .join(format!("paddock-bundle{}", std::env::consts::EXE_SUFFIX));
    let folders = [&at.app, &crates.join("paddock-setup"), &at.build, &at.out].map(|folder| shown(folder));
    let ran = given(ToolCall::new(shown(&program)).args(folders)).run(env, log)?;
    ran.code.ok_or_else(|| format!("the bundler has not come to its end ({})", ran.how))
}

fn shown(path: &Path) -> String {
    path.display().to_string()
}

/// It builds what the app's branch brings, so it gets no key of the job.
fn given(call: ToolCall) -> ToolCall {
    let call = call.pass(crate::child_env::PASS.iter().copied()).builds().output(Output::Stream);
    JOB_ENV_DROPPED.into_iter().fold(call, ToolCall::without)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    tool: Vec<Tool>,
}

/// A tool that makes packages.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tool {
    name: String,
    system: String,
    variable: String,
    names: String,
    /// Of the file that `names` says, which may come out of an archive. A folder has none.
    names_sha256: Option<String>,
    files: Vec<File>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    store: String,
    sha256: String,
}

/// Fetches the tools of this system into `folder`, a new one.
pub fn tools(folder: &Path, out: &mut dyn Write) -> i32 {
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let done = root().and_then(|root| {
        let text = std::fs::read_to_string(root.join(LIST)).map_err(|e| format!("{LIST} can't be read: {e}"))?;
        let list: List = toml::from_str(&text).map_err(|e| format!("{LIST} is wrong: {e}"))?;
        let folder = std::path::absolute(folder).map_err(|e| format!("where {} is, is not known: {e}", folder.display()))?;
        let mut from = Store {
            address: &format!("{}/{STORE}", crate::ci_server::REAL),
            curl: ToolCall::new("curl"),
            env: &env,
            clock: &mut SystemClock::new(),
        };
        from.fetch_all(&list.tool, std::env::consts::OS, &folder, out)
    });
    let exit = done.unwrap_or_else(|why| {
        say(out, &error_line(&why, "repair that and start it again."));
        Exit::Failure
    });
    exit.code()
}

/// Where the files come from, and the job that they are for.
struct Store<'a> {
    address: &'a str,
    curl: ToolCall,
    env: &'a HashMap<String, String>,
    clock: &'a mut dyn Clock,
}

/// Why a file isn't here.
enum Lacks {
    /// Nobody has put it into the store.
    InStore(String),
    Other(String),
}

impl Store<'_> {
    /// Every file is asked for, so that one run names all that are missing. A tool that lacks one is not named to the later steps: they say
    /// "not measured" then.
    fn fetch_all(&mut self, tools: &[Tool], system: &str, folder: &Path, out: &mut dyn Write) -> Result<Exit, String> {
        std::fs::create_dir(folder).map_err(|e| format!("{} can't be made: {e}. Name a new folder", folder.display()))?;
        let tools: Vec<&Tool> = tools.iter().filter(|tool| tool.system == system).collect();
        if tools.is_empty() {
            say(out, &format!("bundle tools: {system} brings all that its packages need."));
        }
        let mut exit = Exit::Ok;
        for tool in tools {
            let mut whole = true;
            for file in &tool.files {
                let why = match self.take(file, folder, out) {
                    Ok(()) => continue,
                    Err(Lacks::InStore(url)) => {
                        if exit == Exit::Ok {
                            exit = Exit::NotMeasured;
                        }
                        let next = "a person with the right to write packages puts it there, once.";
                        error_line(
                            &format!("NOT MEASURED: {url} isn't in our store yet (SHA-256 {})", file.sha256),
                            next,
                        )
                    }
                    Err(Lacks::Other(why)) => {
                        exit = Exit::Failure;
                        error_line(&why, "repair that and start it again.")
                    }
                };
                say(out, &why);
                whole = false;
            }
            if whole {
                self.name_it(tool, folder, out)?;
            }
        }
        Ok(exit)
    }

    /// Tells the job's later steps, or a person, where the tool is.
    fn name_it(&self, tool: &Tool, folder: &Path, out: &mut dyn Write) -> Result<(), String> {
        let named = match tool.names.as_str() {
            "." => folder.to_path_buf(),
            name => name.split('/').fold(folder.to_path_buf(), |at, part| at.join(part)),
        };
        // What `packing-tools.toml` says may be wrong, and nobody but this looks.
        std::fs::metadata(&named).map_err(|e| format!("{} came without {}: {e}", tool.name, named.display()))?;
        if let Some(wanted) = &tool.names_sha256 {
            let sum = sha256_file(&named).map_err(|e| format!("{} can't be read: {e}", named.display()))?;
            if sum != *wanted {
                return Err(format!("{} has the SHA-256 {sum}, and {LIST} has {wanted}", named.display()));
            }
        }
        let line = format!("{}={}", tool.variable, named.display());
        say(out, &format!("bundle tools: {} is here. {line}", tool.name));
        match self.env.get("GITHUB_ENV").filter(|path| !path.is_empty()) {
            Some(path) => paddock_env::append_line(Path::new(path), &line).map_err(|e| format!("the later steps can't be told: {e}")),
            None => Ok(()),
        }
    }

    fn take(&mut self, file: &File, folder: &Path, out: &mut dyn Write) -> Result<(), Lacks> {
        let name = file.store.rsplit('/').next().unwrap_or_default();
        let (url, to) = (format!("{}/{}", self.address, file.store), folder.join(name));
        let token = self.env.get(PADDOCK_DEV_TOKEN.name).filter(|token| !token.is_empty());
        let token = token.ok_or_else(|| Lacks::Other(format!("{} isn't set, and the store asks for it", PADDOCK_DEV_TOKEN.name)))?;
        // Through curl's own input: other programs can read a command line. Without `-L`, because the token would go along to the next address.
        let header = crate::curl_config::line("header", &format!("Authorization: token {token}"));
        let call = self
            .curl
            .clone()
            .args(["-q", "-fsS", "-K", "-"])
            .pass(NETWORK_ENV.iter().copied())
            .secret(token)
            .input(header.into_bytes());
        fetch(self.env, &call, &url, &to, self.clock, out).map_err(|failed| match failed {
            Failed::Tries { status: 404, .. } => Lacks::InStore(url.clone()),
            Failed::Tries { status: 401 | 403, .. } => Lacks::Other(format!("the store refuses the token for {url}")),
            Failed::Tries { how, stderr, .. } => Lacks::Other(format!("{url} could not be fetched ({how}): {}", stderr.trim())),
            Failed::Start(why) => Lacks::Other(why),
        })?;
        let other = |why: String| Lacks::Other(why);
        let sum = sha256_file(&to).map_err(|e| other(format!("{} can't be read: {e}", to.display())))?;
        if sum != file.sha256 {
            // Nobody may start it.
            let gone = std::fs::remove_file(&to).map_or_else(|e| format!("it stays, because {e}"), |()| "it was removed".to_string());
            return Err(other(format!(
                "{url} is another file than the one we chose: SHA-256 {sum}, and {LIST} has {}; {gone}",
                file.sha256
            )));
        }
        if !name.ends_with(".zip") {
            return Ok(());
        }
        let ran = unzip_call(self.env, &to, folder).run(self.env, out).map_err(other)?;
        if !ran.success {
            return Err(other(format!("{name} can't be unpacked ({}): {}", ran.how, ran.stderr.trim())));
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests;
