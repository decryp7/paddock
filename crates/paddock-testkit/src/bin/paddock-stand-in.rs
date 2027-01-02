//! The stand-in program of `paddock_testkit::StandIn`: one small binary that a test installs under the name of the program the
//! code under test starts (`cargo`, `git`, `npm`, `smartctl`, ...), on every OS. It replaces a `#!/bin/sh` script a test planted,
//! which Windows cannot run, and it does what the script says in `<name>.stand-in.json` next to it (the name is the installed file
//! name without its `.exe`): print lines (optionally filled from the call: its arguments, folder, environment, stdin), write
//! files (also atomically), wait for a file, read or make a named pipe, ignore SIGTERM, record how it was called, read stdin,
//! sleep (bounded), start a named grandchild, install another stand-in, run another program with the call's arguments, and exit
//! with a code (a fixed one, or one an environment variable names). Std only. The script format is written by `stand_in.rs`; its doc comment is the reference.
//!
//! Install it with a hard link or a copy, never a symlink: some OSes report the link's target as the program's own path, and the
//! script would then be looked for next to the target.

#[path = "../stand_in_json.rs"]
mod json;

use json::Value;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Both sources, for the version check (`PADDOCK_STAND_IN_PRINT_HASH`): the builder hashes the same two files.
const STUB_SOURCE: &str = include_str!("paddock-stand-in.rs");
const JSON_SOURCE: &str = include_str!("../stand_in_json.rs");
/// The longest a `sleep` step waits (a stand-in that sleeps is a program that hangs: a test cuts it with its own bound).
const MAX_SLEEP_MS: i64 = 120_000;
/// The most of stdin that is read and recorded.
const MAX_STDIN: u64 = 1 << 20;
/// What the stand-in exits with when its own script is wrong (sysexits EX_SOFTWARE), distinct from the codes a script asks for.
const BROKEN: i32 = 70;
/// What it exits with for a call that no case names, when the script has no default (`UNNAMED_CALL` in `stand_in.rs`).
const UNNAMED_CALL: i32 = 71;

/// The cap of a `burn` and a `repeat`: two minutes, or less when `PADDOCK_STAND_IN_CAP_MS` says so (the stand-in's own test).
fn cap() -> Duration {
    let ms = std::env::var("PADDOCK_STAND_IN_CAP_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok());
    Duration::from_millis(ms.map_or(MAX_SLEEP_MS.unsigned_abs(), |m| {
        m.min(MAX_SLEEP_MS.unsigned_abs())
    }))
}

fn main() {
    if std::env::var_os("PADDOCK_STAND_IN_PRINT_HASH").is_some() {
        println!("{}", json::source_hash(STUB_SOURCE, JSON_SOURCE));
        std::process::exit(0);
    }
    let code = match run() {
        Ok(code) => code,
        Err(message) => {
            eprintln!("paddock-stand-in: {message}");
            BROKEN
        }
    };
    std::process::exit(code);
}

/// Its own path, and the file to read its own bytes from. Linux names a running program whose file was replaced (a build that
/// published the same tool again by a rename) `<path> (deleted)`: the name is the path without that suffix, and the bytes are read
/// through `/proc/self/exe`, which is the running file whatever the path now names (run 8327: `cannot read its script ...
/// (deleted).stand-in.json`). Elsewhere both are the path.
fn own_exe() -> Result<(PathBuf, PathBuf), String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find its own path: {e}"))?;
    #[cfg(target_os = "linux")]
    {
        let named = match exe.to_str().and_then(|t| t.strip_suffix(" (deleted)")) {
            Some(t) => PathBuf::from(t),
            None => exe,
        };
        Ok((named, PathBuf::from("/proc/self/exe")))
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok((exe.clone(), exe))
    }
}

fn run() -> Result<i32, String> {
    let (exe, own_bytes) = own_exe()?;
    let dir = exe
        .parent()
        .ok_or("its own path has no folder")?
        .to_path_buf();
    // The installed name: the file name, without the `.exe` Windows adds (never the stem: `python3.12` has a dot of its own).
    let file = exe
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("its own file name is not text")?;
    let name = match file.len().checked_sub(4).and_then(|at| file.get(at..)) {
        Some(ext) if cfg!(windows) && ext.eq_ignore_ascii_case(".exe") => &file[..file.len() - 4],
        _ => file,
    };
    let script_path = dir.join(format!("{name}.stand-in.json"));
    let text = match std::fs::read_to_string(&script_path) {
        Ok(text) => text,
        Err(e) => embedded_script(&own_bytes)
            .ok_or_else(|| format!("cannot read its script {}: {e}", script_path.display()))?,
    };
    let script = json::parse(&text).map_err(|e| format!("{}: {e}", script_path.display()))?;

    let argv: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let stdin = if script.get("read_stdin").and_then(Value::as_bool) == Some(true) {
        let mut buf = Vec::new();
        let _ = std::io::stdin().take(MAX_STDIN).read_to_end(&mut buf);
        Some(String::from_utf8_lossy(&buf).into_owned())
    } else {
        None
    };

    if let Some(record) = script.get("record").and_then(Value::as_str) {
        record_call(Path::new(record), &script, &argv, stdin.as_deref())?;
    }

    // The first case that matches this call answers; otherwise the default actions; a script
    // with cases and no default refuses the call. A case matches when its `args` are a prefix of
    // the call's arguments, or (`contains`) when any argument holds its text, or (`all`) when every condition in the list holds.
    let ctx = Ctx {
        argv,
        dir: dir.clone(),
        name: name.to_string(),
        stdin,
        line: std::cell::RefCell::new(None),
    };
    let mut actions = script.get("actions");
    for case in script.get("cases").and_then(Value::as_arr).unwrap_or(&[]) {
        let hit = match (
            case.get("contains").and_then(Value::as_str),
            case.get("all").and_then(Value::as_arr),
        ) {
            (Some(needle), _) => ctx.argv.iter().any(|a| a.contains(needle)),
            (None, Some(conds)) => conds.iter().all(|c| condition(c, &ctx)),
            (None, None) => prefix_hit(case.get("args"), &ctx.argv),
        };
        if hit {
            actions = case.get("actions");
            break;
        }
    }
    let Some(actions) = actions else {
        eprintln!(
            "stand-in {name}: nobody named this call: {}",
            ctx.argv.join(" ")
        );
        return Ok(UNNAMED_CALL);
    };
    act(actions, &ctx)
}

/// The script appended to this program's own file (`StandIn::write_single_file`): the script's text, its length (8 bytes, little
/// endian) and the marker `PDSTNDIN` close the file. A program that was copied alone still finds it.
fn embedded_script(exe: &Path) -> Option<String> {
    use std::io::{Seek, SeekFrom};
    let mut f = std::fs::File::open(exe).ok()?;
    let size = f.seek(SeekFrom::End(0)).ok()?;
    let mut tail = [0u8; 16];
    f.seek(SeekFrom::Start(size.checked_sub(16)?)).ok()?;
    f.read_exact(&mut tail).ok()?;
    if &tail[8..] != b"PDSTNDIN" {
        return None;
    }
    let len = u64::from_le_bytes(tail[..8].try_into().ok()?);
    f.seek(SeekFrom::Start((size - 16).checked_sub(len)?))
        .ok()?;
    let mut text = vec![0u8; usize::try_from(len).ok()?];
    f.read_exact(&mut text).ok()?;
    String::from_utf8(text).ok()
}

fn texts(v: Option<&Value>) -> Vec<&str> {
    v.and_then(Value::as_arr)
        .unwrap_or(&[])
        .iter()
        .filter_map(Value::as_str)
        .collect()
}

fn prefix_hit(prefix: Option<&Value>, argv: &[String]) -> bool {
    let prefix = texts(prefix);
    argv.len() >= prefix.len() && prefix.iter().zip(argv).all(|(p, a)| p == a)
}

/// One condition of an `all` case: `args` (a prefix), `arg` (some argument is this), `no_arg_of` (no argument is any of these),
/// `file` / `no_file` (a path exists / does not), `file_has` / `file_lacks` (a file holds a text / does not, or is missing), `args_text` (the arguments joined by single spaces, with a space on each side, hold a text: `case " $* " in *text*)`), `env_set` (the variable is set and not empty), `file_t` / `no_file_t` (as `file` / `no_file`, the path a template filled from the call), `cwd_ends` (the working folder ends with this text).
fn condition(c: &Value, ctx: &Ctx) -> bool {
    let Some((kind, arg)) = c.as_obj().and_then(|m| m.first()) else {
        return false;
    };
    match kind.as_str() {
        "args" => prefix_hit(Some(arg), &ctx.argv),
        "arg" => arg
            .as_str()
            .is_some_and(|t| ctx.argv.iter().any(|a| a == t)),
        "no_arg_of" => {
            let set = texts(Some(arg));
            !ctx.argv.iter().any(|a| set.contains(&a.as_str()))
        }
        "file" => arg.as_str().is_some_and(is_there),
        "no_file" => arg.as_str().is_some_and(|p| !is_there(p)),
        "args_text" => arg
            .as_str()
            .is_some_and(|t| format!(" {} ", ctx.argv.join(" ")).contains(t)),
        "file_has" | "file_lacks" => {
            let both = texts(Some(arg));
            let has = both.len() == 2
                && std::fs::read_to_string(both[0]).is_ok_and(|body| body.contains(both[1]));
            has == (kind == "file_has")
        }
        "env_set" => arg
            .as_str()
            .is_some_and(|n| std::env::var_os(n).is_some_and(|v| !v.is_empty())),
        "file_t" | "no_file_t" => arg
            .as_str()
            .is_some_and(|p| expand(p, ctx).is_ok_and(|p| is_there(&p) == (kind == "file_t"))),
        "cwd_ends" => arg.as_str().is_some_and(|t| {
            std::env::current_dir()
                .is_ok_and(|d| d.to_string_lossy().replace('\\', "/").ends_with(t))
        }),
        _ => false,
    }
}

/// What the call looked like: the values a template may name.
struct Ctx {
    argv: Vec<String>,
    dir: PathBuf,
    name: String,
    stdin: Option<String>,
    /// The line a `read_line` step took from stdin (one line, no more), which `{stdin_line}` then gives.
    line: std::cell::RefCell<Option<String>>,
}

/// Fills a template: `{args}` (the arguments, joined by spaces), `{args_lines}` (one per line, each ended by a newline, as `printf '%s\n' "$@"`), `{arg:N}` (the N-th, from 1; empty when absent), `{cwd}`, `{dir}` (the
/// stand-in's own folder), `{name}`, `{pid}`, `{environ}` (every variable as a `NAME=value` line, as `env` prints them), `{env:NAME}` and `{env:NAME|fallback}` (empty or the fallback when unset),
/// `{flag_unquoted:PREFIX}` (the same without one pair of single quotes around it, as cargo's `--config key='value'` has), `{flag:PREFIX}` or `{flag:PREFIX|SUFFIX}` (what follows PREFIX in the last argument that starts with it, as `${a#PREFIX}` does, without a trailing SUFFIX when it has one), `{lines:PATH}` or `{lines:PATH|MAX}` (how many lines the file has, 0 when it is missing, at most MAX: `wc -l`), `{run:program|arg|arg}` (what that program prints in the working folder, without its last newline; empty when it fails; no `|` or `}` inside an argument), `{nice}` (its own nice value; Unix only, an error of the script on Windows), `{cgroup:FILE|fallback}` (that file of its own cgroup v2), `{stdin}` and `{stdin_line}` (stdin, or its first line); `{{` and `}}` are a brace. An unknown token is an error of the script.
fn expand(text: &str, ctx: &Ctx) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if let Some(t) = tail.strip_prefix("{{") {
            out.push('{');
            rest = t;
        } else if let Some(t) = tail.strip_prefix("}}") {
            out.push('}');
            rest = t;
        } else if let Some(t) = tail.strip_prefix('{') {
            let end = t
                .find('}')
                .ok_or_else(|| format!("template `{text}` has a `{{` with no `}}`"))?;
            out.push_str(&token(&t[..end], ctx)?);
            rest = &t[end + 1..];
        } else {
            return Err(format!("template `{text}` has a lone `}}`"));
        }
    }
    out.push_str(rest);
    Ok(out)
}

fn token(t: &str, ctx: &Ctx) -> Result<String, String> {
    let stdin = ctx.stdin.as_deref().unwrap_or("");
    Ok(match t {
        "args" => ctx.argv.join(" "),
        // As `printf '%s\n' "$@"`: each argument and a newline (a single newline when there are none).
        "args_lines" if ctx.argv.is_empty() => "\n".to_string(),
        "args_lines" => ctx.argv.iter().map(|a| format!("{a}\n")).collect(),
        "cwd" => std::env::current_dir()
            .map(|d| d.display().to_string())
            .unwrap_or_default(),
        "dir" => ctx.dir.display().to_string(),
        "environ" => std::env::vars_os()
            .map(|(k, v)| format!("{}={}", k.to_string_lossy(), v.to_string_lossy()))
            .collect::<Vec<_>>()
            .join("\n"),
        "name" => ctx.name.clone(),
        "pid" => std::process::id().to_string(),
        "stdin" => stdin.to_string(),
        "stdin_line" => match ctx.line.borrow().as_deref() {
            Some(l) => l.to_string(),
            None => stdin.lines().next().unwrap_or("").to_string(),
        },
        "nice" => own_nice()?,
        _ => {
            if let Some(prefix) = t.strip_prefix("flag_unquoted:") {
                let v = ctx
                    .argv
                    .iter()
                    .rev()
                    .find_map(|a| a.strip_prefix(prefix))
                    .unwrap_or_default();
                v.strip_prefix('\'')
                    .and_then(|v| v.strip_suffix('\''))
                    .unwrap_or(v)
                    .to_string()
            } else if let Some(cmd) = t.strip_prefix("run:") {
                let mut parts = cmd.split('|');
                let program = parts.next().unwrap_or_default();
                #[expect(
                    clippy::disallowed_methods,
                    reason = "the stand-in is compiled alone by rustc with no dependencies (stand_in.rs builds it), so it cannot reach paddock_env's constructor"
                )]
                let mut command = std::process::Command::new(program);
                command
                    .args(parts)
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| {
                        String::from_utf8_lossy(&o.stdout)
                            .trim_end_matches(['\r', '\n'])
                            .to_string()
                    })
                    .unwrap_or_default()
            } else if let Some(spec) = t.strip_prefix("flag:") {
                let (prefix, suffix) = spec.split_once('|').unwrap_or((spec, ""));
                ctx.argv
                    .iter()
                    .rev()
                    .find_map(|a| a.strip_prefix(prefix))
                    .map(|v| v.strip_suffix(suffix).unwrap_or(v))
                    .unwrap_or_default()
                    .to_string()
            } else if let Some(spec) = t.strip_prefix("lines:") {
                let (path, cap) = spec.split_once('|').unwrap_or((spec, ""));
                let n =
                    std::fs::read(path).map_or(0, |b| b.iter().filter(|c| **c == b'\n').count());
                cap.parse::<usize>().map_or(n, |cap| n.min(cap)).to_string()
            } else if let Some(n) = t.strip_prefix("arg:") {
                let n: usize = n
                    .parse()
                    .map_err(|_| format!("`{{{t}}}`: the argument number is not a number"))?;
                n.checked_sub(1)
                    .and_then(|i| ctx.argv.get(i))
                    .cloned()
                    .unwrap_or_default()
            } else if let Some(v) = t.strip_prefix("cgroup:") {
                let (file, fallback) = v.split_once('|').unwrap_or((v, ""));
                own_cgroup_file(file).unwrap_or_else(|| fallback.to_string())
            } else if let Some(v) = t.strip_prefix("env:") {
                let (name, fallback) = v.split_once('|').unwrap_or((v, ""));
                std::env::var(name)
                    .ok()
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| fallback.to_string())
            } else {
                return Err(format!("unknown template token `{{{t}}}`"));
            }
        }
    })
}

/// Appends one line `{"args":[...],"env":{...},"stdin":...}`; one `write` call, so two calls at once do not interleave.
fn record_call(
    path: &Path,
    script: &Value,
    argv: &[String],
    stdin: Option<&str>,
) -> Result<(), String> {
    let env: Vec<(String, Value)> = script
        .get("record_env")
        .and_then(Value::as_arr)
        .unwrap_or(&[])
        .iter()
        .filter_map(Value::as_str)
        .map(|n| {
            (
                n.to_string(),
                std::env::var(n).map_or(Value::Null, Value::Str),
            )
        })
        .collect();
    let line = Value::Obj(vec![
        (
            "args".into(),
            Value::Arr(argv.iter().cloned().map(Value::Str).collect()),
        ),
        ("env".into(), Value::Obj(env)),
        (
            "stdin".into(),
            stdin.map_or(Value::Null, |s| Value::Str(s.to_string())),
        ),
    ]);
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("cannot open its record {}: {e}", path.display()))?;
    f.write_all(format!("{}\n", line.to_json()).as_bytes())
        .map_err(|e| format!("cannot write its record {}: {e}", path.display()))
}

fn act(actions: &Value, ctx: &Ctx) -> Result<i32, String> {
    if let Some(code) = run_steps(actions, ctx)? {
        return Ok(code);
    }
    let code = actions.get("exit").and_then(Value::as_i64).unwrap_or(0);
    let _ = std::io::stdout().flush();
    i32::try_from(code).map_err(|_| format!("exit code {code} does not fit"))
}

/// Runs the steps in order; `Some(code)` when a step ended the program (`exit_env`, `exec`), `None` when they all ran.
fn run_steps(actions: &Value, ctx: &Ctx) -> Result<Option<i32>, String> {
    for step in actions.get("steps").and_then(Value::as_arr).unwrap_or(&[]) {
        let Some((kind, arg)) = step.as_obj().and_then(|m| m.first()) else {
            return Err("a step is not an object with one member".into());
        };
        match kind.as_str() {
            "stdout" => line(&mut std::io::stdout(), arg, ctx, false)?,
            "stderr" => line(&mut std::io::stderr(), arg, ctx, false)?,
            "stdout_t" => line(&mut std::io::stdout(), arg, ctx, true)?,
            "stderr_t" => line(&mut std::io::stderr(), arg, ctx, true)?,
            "echo_stdin" => {
                let mut out = std::io::stdout();
                let _ = write!(out, "{}", ctx.stdin.as_deref().unwrap_or(""));
                let _ = out.flush();
            }
            "write" => write_file(arg, ctx)?,
            "wait_file" => wait_file(arg, ctx)?,
            "read_file" => read_file(arg, ctx)?,
            "mkfifo" => make_fifo(arg, ctx)?,
            "mkdir" => {
                let path = expand(arg.as_str().ok_or("mkdir needs a path")?, ctx)?;
                std::fs::create_dir_all(&path).map_err(|e| format!("cannot make {path}: {e}"))?;
            }
            "copy" => {
                let get = |k: &str| {
                    arg.get(k)
                        .and_then(Value::as_str)
                        .ok_or(format!("copy needs `{k}`"))
                };
                let from = expand(get("from")?, ctx)?;
                let to = expand(get("to")?, ctx)?;
                put_new(Path::new(&to), |new| std::fs::copy(&from, new).map(drop))
                    .map_err(|e| format!("cannot copy {from} to {to}: {e}"))?;
            }
            "ignore_term" => ignore_term()?,
            "stop_self" => stop_self()?,
            "kill_self" => kill_self()?,
            "lose_first_thread" => lose_first_thread(arg, ctx)?,
            "sleep_ms" => {
                let ms = arg
                    .as_i64()
                    .ok_or("sleep_ms needs a number")?
                    .clamp(0, MAX_SLEEP_MS);
                let _ = std::io::stdout().flush();
                std::thread::sleep(Duration::from_millis(ms.unsigned_abs()));
            }
            "spawn" => spawn(arg, &ctx.dir)?,
            "install" => install(arg, ctx)?,
            "exit_env" => {
                let name = arg
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or("exit_env needs a name")?;
                let default = arg.get("default").and_then(Value::as_i64).unwrap_or(0);
                let code = match std::env::var(name).ok().filter(|v| !v.is_empty()) {
                    Some(v) => v
                        .trim()
                        .parse::<i64>()
                        .map_err(|_| format!("{name}={v} is not an exit code"))?,
                    None => default,
                };
                let _ = std::io::stdout().flush();
                return i32::try_from(code)
                    .map(Some)
                    .map_err(|_| format!("exit code {code} does not fit"));
            }
            "exec" => return exec(arg, ctx).map(Some),
            "run" => {
                let (mut cmd, program) = command_of(arg, ctx)?;
                let _ = std::io::stdout().flush();
                cmd.status()
                    .map_err(|e| format!("cannot start {program}: {e}"))?;
            }
            "read_line" => read_stdin_line(ctx)?,
            // Both end at the cap of a sleep (a stand-in that outlives its test is broken, not a leak).
            "burn" => {
                let until = std::time::Instant::now() + cap();
                while std::time::Instant::now() < until {
                    std::hint::black_box(0u64);
                }
                return Err("burn ran to its cap of two minutes".into());
            }
            "repeat" => {
                let until = std::time::Instant::now() + cap();
                while std::time::Instant::now() < until {
                    if let Some(code) = run_steps(arg, ctx)? {
                        return Ok(Some(code));
                    }
                }
                return Err("repeat ran to its cap of two minutes".into());
            }
            other => return Err(format!("unknown step `{other}`")),
        }
    }
    Ok(None)
}

/// Reads one line of stdin, byte by byte so nothing after it is taken, and keeps it for `{stdin_line}`.
fn read_stdin_line(ctx: &Ctx) -> Result<(), String> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    let mut stdin = std::io::stdin().lock();
    while stdin
        .read(&mut byte)
        .map_err(|e| format!("cannot read stdin: {e}"))?
        == 1
    {
        if byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
    }
    let text = String::from_utf8_lossy(&line)
        .trim_end_matches('\r')
        .to_string();
    *ctx.line.borrow_mut() = Some(text);
    Ok(())
}

/// The stand-in's own nice value (Linux: field 19 of `/proc/self/stat`; elsewhere `ps -o ni=`).
fn own_nice() -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        let stat = std::fs::read_to_string("/proc/self/stat")
            .map_err(|e| format!("cannot read /proc/self/stat: {e}"))?;
        // The name in field 2 may hold spaces and parentheses: fields count from the last `)`.
        let after = stat
            .rsplit_once(')')
            .map(|(_, r)| r)
            .ok_or("/proc/self/stat has no `)`")?;
        after
            .split_whitespace()
            .nth(16)
            .map(str::to_string)
            .ok_or_else(|| "/proc/self/stat is too short".to_string())
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        #[expect(
            clippy::disallowed_methods,
            reason = "the stand-in is compiled alone by rustc with no dependencies (stand_in.rs builds it), so it cannot reach paddock_env's constructor"
        )]
        let out = Command::new("ps")
            .args(["-o", "ni=", "-p", &std::process::id().to_string()])
            .output()
            .map_err(|e| format!("cannot run ps: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "ps failed ({}): {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }
    #[cfg(not(unix))]
    {
        Err("{nice} exists only on Unix".into())
    }
}

/// `file` of the stand-in's own cgroup (v2), trimmed; `None` when it cannot be read (not Linux, no cgroup v2).
fn own_cgroup_file(file: &str) -> Option<String> {
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    let path = cgroup.lines().next()?.splitn(3, ':').nth(2)?.to_string();
    let text = std::fs::read_to_string(format!("/sys/fs/cgroup{path}/{file}")).ok()?;
    Some(text.trim().to_string())
}

fn line(to: &mut impl Write, text: &Value, ctx: &Ctx, template: bool) -> Result<(), String> {
    let t = text.as_str().ok_or("stdout and stderr need text")?;
    let t = if template {
        expand(t, ctx)?
    } else {
        t.to_string()
    };
    // A closed pipe is the reader's choice (it may have what it needs): not an error of the script.
    let _ = writeln!(to, "{t}");
    let _ = to.flush();
    Ok(())
}

fn write_file(arg: &Value, ctx: &Ctx) -> Result<(), String> {
    let template = arg.get("template").and_then(Value::as_bool) == Some(true);
    let raw_path = arg
        .get("path")
        .and_then(Value::as_str)
        .ok_or("write needs a path")?;
    let raw = arg.get("content").and_then(Value::as_str).unwrap_or("");
    let (path, content) = if template {
        (expand(raw_path, ctx)?, expand(raw, ctx)?)
    } else {
        (raw_path.to_string(), raw.to_string())
    };
    let append = arg.get("append").and_then(Value::as_bool) == Some(true);
    if arg.get("atomic").and_then(Value::as_bool) == Some(true) {
        // A reader that polls for the file never sees half of it: written beside it, then renamed onto it.
        let part = format!("{path}.part");
        std::fs::write(&part, content.as_bytes())
            .map_err(|e| format!("cannot write {part}: {e}"))?;
        return std::fs::rename(&part, &path)
            .map_err(|e| format!("cannot move {part} to {path}: {e}"));
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(append)
        .truncate(!append)
        .open(&path)
        .map_err(|e| format!("cannot write {path}: {e}"))?;
    f.write_all(content.as_bytes())
        .map_err(|e| format!("cannot write {path}: {e}"))
}

/// Whether something is at `path`. When nobody can tell, no branch of the script is right: the stand-in ends with the reason.
fn is_there(path: &str) -> bool {
    Path::new(path)
        .try_exists()
        .unwrap_or_else(|why| panic!("the stand-in cannot look at {path}: {why}"))
}

/// Waits until the file exists, for at most `MAX_SLEEP_MS`: a test that never lets it appear gets a broken stand-in, not a hang.
fn wait_file(arg: &Value, ctx: &Ctx) -> Result<(), String> {
    wait_for_path(&expand(arg.as_str().ok_or("wait_file needs a path")?, ctx)?)
}

fn wait_for_path(path: &str) -> Result<(), String> {
    let until = std::time::Instant::now() + Duration::from_millis(MAX_SLEEP_MS.unsigned_abs());
    loop {
        // A look that fails says nothing yet: a file that is just made can be shut for a moment.
        let look = Path::new(path).try_exists();
        if matches!(look, Ok(true)) {
            break;
        }
        if std::time::Instant::now() >= until {
            return Err(match look {
                Ok(_) => format!("{path} never appeared"),
                Err(why) => format!("{path} cannot be looked at: {why}"),
            });
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

/// Reads a file to its end, which for a named pipe is the moment a writer opens and closes it (blocks until then).
fn read_file(arg: &Value, ctx: &Ctx) -> Result<(), String> {
    let path = expand(arg.as_str().ok_or("read_file needs a path")?, ctx)?;
    let mut sink = Vec::new();
    std::fs::File::open(&path)
        .and_then(|mut f| f.read_to_end(&mut sink))
        .map(|_| ())
        .map_err(|e| format!("cannot read {path}: {e}"))
}

#[cfg(unix)]
fn make_fifo(arg: &Value, ctx: &Ctx) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    unsafe extern "C" {
        fn mkfifo(path: *const std::ffi::c_char, mode: u32) -> i32;
    }
    let path = expand(arg.as_str().ok_or("mkfifo needs a path")?, ctx)?;
    let c = std::ffi::CString::new(std::ffi::OsStr::new(&path).as_bytes())
        .map_err(|_| "a path with a NUL".to_string())?;
    // SAFETY: `c` is a valid NUL-terminated path for the call.
    if unsafe { mkfifo(c.as_ptr(), 0o600) } == 0 {
        Ok(())
    } else {
        Err(format!(
            "cannot make the named pipe {path}: {}",
            std::io::Error::last_os_error()
        ))
    }
}

#[cfg(not(unix))]
fn make_fifo(_: &Value, _: &Ctx) -> Result<(), String> {
    Err("mkfifo exists only on Unix".into())
}

#[cfg(unix)]
fn ignore_term() -> Result<(), String> {
    unsafe extern "C" {
        fn signal(signum: i32, handler: usize) -> usize;
    }
    // SAFETY: SIGTERM is 15 and SIG_IGN is 1 on every Unix this runs on; no handler code runs.
    unsafe { signal(15, 1) };
    Ok(())
}

#[cfg(not(unix))]
fn ignore_term() -> Result<(), String> {
    Err("ignore_term exists only on Unix".into())
}

/// Stops this process as `kill -STOP $$` does (Unix); it goes on only when something sends SIGCONT (or kills it).
#[cfg(unix)]
fn stop_self() -> Result<(), String> {
    unsafe extern "C" {
        fn raise(signum: i32) -> i32;
    }
    // SIGSTOP is 17 on macOS and 19 on Linux.
    let sigstop = if cfg!(target_os = "macos") { 17 } else { 19 };
    let _ = std::io::stdout().flush();
    // SAFETY: `raise` only sends the signal to this process.
    unsafe { raise(sigstop) };
    Ok(())
}

#[cfg(not(unix))]
fn stop_self() -> Result<(), String> {
    Err("stop_self exists only on Unix".into())
}

/// Ends the first thread, which runs this program, and goes on in a second one: that one writes the file `gone` once the system shows the
/// program as ended (`Z`), waits for the file `release` and exits with 3.
#[cfg(target_os = "linux")]
fn lose_first_thread(arg: &Value, ctx: &Ctx) -> Result<(), String> {
    unsafe extern "C" {
        fn syscall(number: std::ffi::c_long, ...) -> std::ffi::c_long;
    }
    // `exit`, which ends one thread; the other one is `exit_group`.
    let exit = if cfg!(target_arch = "aarch64") {
        93
    } else {
        60
    };
    let get = |k: &str| {
        let path = arg.get(k).and_then(Value::as_str);
        expand(path.ok_or(format!("lose_first_thread needs `{k}`"))?, ctx)
    };
    let (gone, release) = (get("gone")?, get("release")?);
    let until = std::time::Instant::now() + Duration::from_millis(MAX_SLEEP_MS.unsigned_abs());
    let ended = || {
        let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
        stat.rsplit(") ").next().is_some_and(|s| s.starts_with('Z'))
    };
    std::thread::scope(|threads| {
        threads.spawn(|| {
            while !ended() && std::time::Instant::now() < until {
                std::thread::sleep(Duration::from_millis(1));
            }
            let told = std::fs::write(&gone, if ended() { "" } else { "it never looked gone" });
            let went = told.map_err(|e| format!("cannot write {gone}: {e}"));
            let code = match went.and_then(|()| wait_for_path(&release)) {
                Ok(()) => 3,
                Err(why) => {
                    eprintln!("stand-in: {why}");
                    70
                }
            };
            std::process::exit(code)
        });
        let _ = std::io::stdout().flush();
        // SAFETY: ends only this thread, which holds no lock; the other one ends the program.
        unsafe { syscall(exit, 0) };
    });
    Err("the first thread did not end".into())
}

#[cfg(not(target_os = "linux"))]
fn lose_first_thread(_: &Value, _: &Ctx) -> Result<(), String> {
    Err("only Linux shows a program as ended while a thread of it runs".into())
}

/// Ends this process by SIGKILL (9 on every Unix), as a program the OS killed: no exit code, no clean-up.
#[cfg(unix)]
fn kill_self() -> Result<(), String> {
    unsafe extern "C" {
        fn raise(signum: i32) -> i32;
    }
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    // SAFETY: `raise` only sends the signal to this process.
    unsafe { raise(9) };
    Err("SIGKILL did not end the process".into())
}

#[cfg(not(unix))]
fn kill_self() -> Result<(), String> {
    Err("kill_self exists only on Unix".into())
}

/// Installs another stand-in: a copy of this program under `path` (a template) and the nested script beside it, whose own strings are
/// filled now with the same tokens (a token the nested one should fill when it runs is written `{{...}}` here).
fn install(arg: &Value, ctx: &Ctx) -> Result<(), String> {
    let path = expand(
        arg.get("path")
            .and_then(Value::as_str)
            .ok_or("install needs a path")?,
        ctx,
    )?;
    let script = arg.get("script").ok_or("install needs a script")?;
    let target = PathBuf::from(&path);
    let (_, me) = own_exe()?;
    // One self-contained file (the program, its script, the marker): the code under test may copy or move it alone.
    let mut bytes = std::fs::read(&me).map_err(|e| format!("cannot read {}: {e}", me.display()))?;
    if let Some(len) = embedded_len(&bytes) {
        bytes.truncate(bytes.len() - 16 - len);
    }
    let script = fill(script, ctx)?.to_json().into_bytes();
    bytes.extend_from_slice(&script);
    bytes.extend_from_slice(&(script.len() as u64).to_le_bytes());
    bytes.extend_from_slice(b"PDSTNDIN");
    put_new(&target, |new| {
        std::fs::write(new, bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(new, std::fs::Permissions::from_mode(0o755))?;
        }
        Ok(())
    })
    .map_err(|e| format!("cannot install {path}: {e}"))
}

/// Puts a new file at `target`, as a linker's output appears there: `make` writes it whole under a name of its own beside it, then it is
/// renamed over the target. Never written into the file that is there: when a program is written over while an earlier start of it still runs,
/// macOS ends the next start (SIGKILL, Code Signature Invalid; run 14475). And two fake builds of one path at once (real
/// cargo has a folder lock) each leave a whole program: removing the target and writing it in place let one of them remove the file between
/// the other's write and its chmod (run 8327).
fn put_new(target: &Path, make: impl FnOnce(&Path) -> std::io::Result<()>) -> std::io::Result<()> {
    let file = target
        .file_name()
        .ok_or_else(|| std::io::Error::other("the path has no file name"))?;
    let new = target.with_file_name(format!(
        ".{}.{}.new",
        file.to_string_lossy(),
        std::process::id()
    ));
    // conformance: write-atomic — the stand-in is one file compiled with plain rustc and no dependencies, so it cannot link paddock-env; the name is per process, and a process does one step at a time
    let done = make(&new).and_then(|()| std::fs::rename(&new, target));
    if done.is_err() {
        // conformance: dropped-error — the first error is told; what is left is one file in the test's own folder, and it may never have been made
        let _ = std::fs::remove_file(&new);
    }
    done
}

/// The length of the script appended to `bytes` (a program file), when it has one.
fn embedded_len(bytes: &[u8]) -> Option<usize> {
    let tail = bytes.get(bytes.len().checked_sub(16)?..)?;
    if &tail[8..] != b"PDSTNDIN" {
        return None;
    }
    let len = usize::try_from(u64::from_le_bytes(tail[..8].try_into().ok()?)).ok()?;
    (len <= bytes.len() - 16).then_some(len)
}

fn fill(v: &Value, ctx: &Ctx) -> Result<Value, String> {
    Ok(match v {
        Value::Str(s) => Value::Str(expand(s, ctx)?),
        Value::Arr(a) => Value::Arr(a.iter().map(|x| fill(x, ctx)).collect::<Result<_, _>>()?),
        Value::Obj(m) => Value::Obj(
            m.iter()
                .map(|(k, x)| Ok((k.clone(), fill(x, ctx)?)))
                .collect::<Result<_, String>>()?,
        ),
        other => other.clone(),
    })
}

/// The program an `exec` or `run` step starts, ready to start, and its name for messages.
fn command_of(arg: &Value, ctx: &Ctx) -> Result<(Command, String), String> {
    let from: &[String] = match arg.get("from").and_then(Value::as_str) {
        Some("none") => &[],
        Some("after") => {
            let sep = arg.get("separator").and_then(Value::as_str).unwrap_or("--");
            let at = ctx
                .argv
                .iter()
                .position(|a| a == sep)
                .ok_or_else(|| format!("no `{sep}` in the arguments"))?;
            &ctx.argv[at + 1..]
        }
        _ => &ctx.argv,
    };
    let mut parts: Vec<String> = Vec::new();
    for a in texts(arg.get("args")) {
        parts.push(expand(a, ctx)?);
    }
    parts.extend(from.iter().cloned());
    let program = match arg.get("program").and_then(Value::as_str) {
        Some(p) => expand(p, ctx)?,
        None if parts.is_empty() => return Err("exec has no program to run".into()),
        None => parts.remove(0),
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "the stand-in is compiled alone by rustc with no dependencies (stand_in.rs builds it), so it cannot reach paddock_env's constructor"
    )]
    let mut cmd = Command::new(&program);
    cmd.args(&parts);
    let vars: HashMap<String, String> = arg
        .get("env")
        .and_then(Value::as_obj)
        .unwrap_or(&[])
        .iter()
        .filter_map(|(k, v)| v.as_str().map(|t| (k.clone(), t.to_string())))
        .collect();
    for (k, t) in &vars {
        cmd.env(k, expand(t, ctx)?);
    }
    Ok((cmd, program))
}

/// Runs another program with this call's arguments (all of them, or those after the first `--`), in this process's place on Unix, and
/// ends with its status. `program` is that program; without it the first of those arguments is. `args` come before them, `env` (name,
/// template pairs) are set for it.
fn exec(arg: &Value, ctx: &Ctx) -> Result<i32, String> {
    let (mut cmd, program) = command_of(arg, ctx)?;
    let _ = std::io::stdout().flush();
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(format!("cannot start {program}: {}", cmd.exec()))
    }
    #[cfg(not(unix))]
    {
        let status = cmd
            .status()
            .map_err(|e| format!("cannot start {program}: {e}"))?;
        Ok(status.code().unwrap_or(1))
    }
}

/// Starts `program` with `args` and does not wait. A bare name that is also a file next to the stand-in is that file (a second
/// stand-in installed beside it). `pid_file`, when given, gets the child's pid and a newline (a complete record). Its output goes nowhere unless `inherit_output`.
fn spawn(arg: &Value, dir: &Path) -> Result<(), String> {
    let program = arg
        .get("program")
        .and_then(Value::as_str)
        .ok_or("spawn needs a program")?;
    let beside: PathBuf = dir.join(format!("{program}{}", std::env::consts::EXE_SUFFIX));
    let start = match std::fs::metadata(&beside) {
        Ok(found) if found.is_file() => beside,
        Ok(_) => PathBuf::from(program),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => PathBuf::from(program),
        Err(e) => return Err(format!("cannot look at {}: {e}", beside.display())),
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "the stand-in is compiled alone by rustc with no dependencies (stand_in.rs builds it), so it cannot reach paddock_env's constructor"
    )]
    let mut cmd = Command::new(start);
    cmd.args(
        arg.get("args")
            .and_then(Value::as_arr)
            .unwrap_or(&[])
            .iter()
            .filter_map(Value::as_str),
    );
    cmd.stdin(Stdio::null());
    if arg.get("inherit_output").and_then(Value::as_bool) != Some(true) {
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
    }
    let child = cmd
        .spawn()
        .map_err(|e| format!("cannot start {program}: {e}"))?;
    if let Some(pid_file) = arg.get("pid_file").and_then(Value::as_str) {
        std::fs::write(pid_file, format!("{}\n", child.id()))
            .map_err(|e| format!("cannot write {pid_file}: {e}"))?;
    }
    // Not waited for: a grandchild outliving its parent is the point of the step.
    drop(child);
    Ok(())
}
