//! The ready step: which prerequisites a request reaches, in what order, and whether each is current or must be made. Pure over a
//! [`Host`] (the files, the stamps, the commands), so the tests run the whole flow with invented data and no network (ER-14).

use super::registry::{Check, Prerequisite, Registry, Scope};
use std::time::{Duration, Instant};

/// What the step touches: the worktree's files, the per-worktree stamps and the commands.
pub trait Host {
    /// Whether the repository-relative `path` exists in the worktree.
    fn exists(&self, path: &str) -> Result<bool, String>;
    /// The content key of the `keys` (files: their bytes; folders: their committed tree id), or why it cannot be read.
    fn key_of(&self, keys: &[String]) -> Result<String, String>;
    /// The key the last good setup of `id` saw.
    fn stamp(&self, id: &str) -> Option<String>;
    /// Records the key a good setup of `id` saw.
    fn write_stamp(&self, id: &str, key: &str) -> Result<(), String>;
    /// Forgets that key: a setup is about to replace what it left. Nothing to forget is fine.
    fn forget_stamp(&self, id: &str) -> Result<(), String>;
    /// Runs `command` (a `./dev` command or an `npm run` script) from the worktree root; `Err` is why it failed.
    fn run_setup(&self, command: &str) -> Result<(), String>;
    /// Runs a machine tool's check command; its output, or why it could not run.
    fn probe(&self, argv: &[String]) -> Result<String, String>;
}

/// What happened to one prerequisite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// It was there and its key matched: nothing ran.
    Current,
    /// Its setup ran and left what it provides.
    Prepared,
    /// Its setup ran and failed, or left nothing.
    Failed(String),
    /// It cannot be told or made here (a machine tool that is missing, a key that cannot be read, a requirement that failed): never a pass.
    NotMeasured(String),
}

impl Verdict {
    /// Whether what depends on it may go on.
    pub fn is_ready(&self) -> bool {
        matches!(self, Verdict::Current | Verdict::Prepared)
    }
}

/// One prerequisite's result.
#[derive(Debug, Clone)]
pub struct Line {
    /// The id.
    pub id: String,
    /// What happened.
    pub verdict: Verdict,
    /// How long it took (ER-27).
    pub took: Duration,
}

/// The entries `ids` reach, each once, in register order, with what they `require` (transitively) made first. An unknown id is an error
/// that names the known ones (a typo is never a silent skip, ER-33).
pub fn plan<'a>(reg: &'a Registry, ids: &[String]) -> Result<Vec<&'a Prerequisite>, String> {
    let mut wanted: Vec<&str> = Vec::new();
    let mut stack: Vec<&str> = Vec::new();
    for id in ids {
        let Some(e) = reg.get(id) else {
            return Err(format!(
                "`{id}` is not a prerequisite (known: {})",
                reg.entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>().join(", ")
            ));
        };
        stack.push(&e.id);
    }
    while let Some(id) = stack.pop() {
        if wanted.contains(&id) {
            continue;
        }
        wanted.push(id);
        if let Some(e) = reg.get(id) {
            stack.extend(e.requires.iter().map(String::as_str));
        }
    }
    Ok(reg.entries.iter().filter(|e| wanted.contains(&e.id.as_str())).collect())
}

fn one(e: &Prerequisite, blocked_by: Option<&str>, host: &dyn Host) -> Verdict {
    if let Some(b) = blocked_by {
        return Verdict::NotMeasured(format!("it needs {b}, which is not ready"));
    }
    match (&e.scope, &e.check) {
        // A start check only looks, and `./dev start-check` is the one command that asks it; `worktree ready` never runs it.
        (Scope::Start, _) | (_, Check::Start(_)) => Verdict::NotMeasured("it is a start check: run `./dev start-check`".to_string()),
        (Scope::MachineTool, Check::Command { argv, expect }) => match host.probe(argv) {
            Ok(out) if out.contains(expect.as_str()) => Verdict::Current,
            Ok(out) => Verdict::NotMeasured(format!("`{}` said {:?}, not {expect:?}", argv.join(" "), out.trim())),
            Err(why) => Verdict::NotMeasured(format!("`{}` cannot run: {why}", argv.join(" "))),
        },
        // A machine tool is never made here, and a register that says otherwise is refused at parse time; read as not measured.
        (Scope::MachineTool, _) => Verdict::NotMeasured("a machine tool has no command check".to_string()),
        (Scope::Worktree, Check::Files | Check::Command { .. }) => {
            let key = if e.keys.is_empty() {
                Ok(String::new())
            } else {
                host.key_of(&e.keys)
            };
            let key = match key {
                Ok(k) => k,
                Err(why) => return Verdict::NotMeasured(format!("its key cannot be read: {why}")),
            };
            let mut there = true;
            for p in &e.provides {
                match host.exists(p) {
                    Ok(is_there) => there &= is_there,
                    Err(why) => return Verdict::NotMeasured(format!("whether {p} is there is not known: {why}")),
                }
            }
            let same = e.keys.is_empty() || host.stamp(&e.id).as_deref() == Some(key.as_str());
            if there && same {
                return Verdict::Current;
            }
            // A setup that ends half way leaves files that no key describes, not even the old one.
            if !e.keys.is_empty()
                && let Err(why) = host.forget_stamp(&e.id)
            {
                return Verdict::Failed(format!(
                    "`{}` was not started, because the record of the last good one stays: {why}",
                    e.setup
                ));
            }
            match host.run_setup(&e.setup) {
                Err(why) => Verdict::Failed(why),
                Ok(()) => {
                    for p in &e.provides {
                        match host.exists(p) {
                            Ok(true) => {}
                            Ok(false) => return Verdict::Failed(format!("`{}` ended well but {p} is still missing", e.setup)),
                            Err(why) => return Verdict::Failed(format!("`{}` ended well but {p} cannot be looked at: {why}", e.setup)),
                        }
                    }
                    if !e.keys.is_empty()
                        && let Err(why) = host.write_stamp(&e.id, &key)
                    {
                        // Not fatal: without a stamp the next run makes it again.
                        eprintln!(
                            "::warning::ready {}: cannot record the key ({why}); the next run makes it again",
                            e.id
                        );
                    }
                    Verdict::Prepared
                }
            }
        }
        (Scope::Worktree, Check::Setup) => match host.run_setup(&e.setup) {
            Ok(()) => Verdict::Prepared,
            Err(why) => Verdict::Failed(why),
        },
    }
}

/// Makes what `ids` reach ready, in order, once each. A prerequisite whose requirement is not ready is not tried. `log` gets one line
/// per prerequisite as it starts and ends (ER-27).
pub fn ready(reg: &Registry, ids: &[String], host: &dyn Host, log: &dyn Fn(&str)) -> Result<Vec<Line>, String> {
    let mut lines: Vec<Line> = Vec::new();
    for e in plan(reg, ids)? {
        let blocked = e
            .requires
            .iter()
            .find(|r| lines.iter().any(|l| &l.id == *r && !l.verdict.is_ready()))
            .map(String::as_str);
        log(&format!("ready: {} starting ({})", e.id, e.setup));
        let started = Instant::now();
        let verdict = one(e, blocked, host);
        let took = started.elapsed();
        let word = match &verdict {
            Verdict::Current => "current".to_string(),
            Verdict::Prepared => "made".to_string(),
            Verdict::Failed(why) => format!("FAILED: {why}"),
            Verdict::NotMeasured(why) => format!("NOT MEASURED: {why}"),
        };
        log(&format!("ready: {} {word} ({:.1} s)", e.id, took.as_secs_f64()));
        lines.push(Line {
            id: e.id.clone(),
            verdict,
            took,
        });
    }
    Ok(lines)
}

/// The text of a result: one line per prerequisite and, for each that is not ready, one `::<level>::` line (`error`, or `warning` where a
/// failure must not stop the caller) with the cause and the next step.
pub fn render(reg: &Registry, lines: &[Line], level: &str) -> Vec<String> {
    let mut out = Vec::new();
    for l in lines {
        let setup = reg.get(&l.id).map(|e| e.setup.as_str()).unwrap_or_default();
        let machine = reg.get(&l.id).is_some_and(|e| e.scope == Scope::MachineTool);
        match &l.verdict {
            Verdict::Current => out.push(format!("ready: {} current ({:.1} s)", l.id, l.took.as_secs_f64())),
            Verdict::Prepared => out.push(format!("ready: {} made ({:.1} s)", l.id, l.took.as_secs_f64())),
            Verdict::Failed(why) => out.push(format!(
                "::{level}::ready {}: FAILED: {why}. Next step: run `{setup}` from the worktree root and read its output, then `./dev worktree ready --needs {}`.",
                l.id, l.id
            )),
            Verdict::NotMeasured(why) if machine => out.push(format!(
                "::{level}::ready {}: NOT MEASURED: {why}. Next step: install it yourself with `{setup}` (this tool never installs a machine tool), then `./dev worktree ready --needs {}`.",
                l.id, l.id
            )),
            Verdict::NotMeasured(why) => out.push(format!(
                "::{level}::ready {}: NOT MEASURED: {why}. Next step: fix what it names, then `./dev worktree ready --needs {}`.",
                l.id, l.id
            )),
        }
    }
    out
}

/// The exit status of a result: a failed setup is a failure, anything not measured is NOT MEASURED, otherwise Ok. The two are never a pass.
pub fn exit_of(lines: &[Line]) -> paddock_cli::Exit {
    if lines.iter().any(|l| matches!(l.verdict, Verdict::Failed(_))) {
        paddock_cli::Exit::Failure
    } else if lines.iter().any(|l| matches!(l.verdict, Verdict::NotMeasured(_))) {
        paddock_cli::Exit::NotMeasured
    } else {
        paddock_cli::Exit::Ok
    }
}
