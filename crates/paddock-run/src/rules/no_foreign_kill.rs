//! no-foreign-kill (rule 53): an agent ends only what it holds.
//!
//! A name, a listing and a number read earlier say nothing about whose process it is: every agent runs the same programs, and a number is used
//! again. Refused: `pkill`, `killall`, `fuser -k`, `taskkill /IM`, `Stop-Process -Name` and their like; a `kill` of what another command
//! prints, of a group, of a variable the line does not show; a program that is named only at run time and gets the arguments of a kill.
//! Allowed: `kill %1`, `kill $!`, the shell's own children (`pkill -P $$`) and group (`kill -- -$$`), and `kill <pid>` of a process that the
//! machine shows to be the caller's: started from this session, and at work in the checkout the command runs in. A subagent's checkout is
//! never the main one, which all share.
//!
//! A gap that is known: which checkout is whose cannot be told, and all agents of a session have the same parent. So `cd <another's checkout>
//! && kill <pid>` ends the process of another agent of this session. It takes the `cd`, so it does not happen by mistake.
//!
//! Not looked at: `taskkill /PID` and `Stop-Process -Id`. No agent works on Windows today.

use crate::rules::lex::{Fill, Sep, Word, basename};
use crate::rules::walk::{Step, comes_from};
use crate::rules::{Ask, Rule};
use regex::Regex;
use std::sync::OnceLock;

/// Refuses to end a process that is not shown to be the caller's.
pub struct NoForeignKill;

impl Rule for NoForeignKill {
    fn check(&self, ask: &Ask) -> Option<String> {
        ask.steps
            .iter()
            .enumerate()
            .find_map(|(k, step)| harm(ask, k, step))
    }
}

/// What step `k` ends that it does not hold.
fn harm(ask: &Ask, k: usize, step: &Step) -> Option<String> {
    let first = step.words.first()?;
    let rest = step.args();
    let name = step.program().to_ascii_lowercase();
    let by_name = || {
        Some(format!(
            "`{name}` ends processes by their name, and other agents run the same programs."
        ))
    };
    if first.open() && like_a_kill(ask, step) {
        return Some(format!(
            "`{}` is known only when the line runs, and it gets the arguments of a `kill`.",
            first.text
        ));
    }
    match name.as_str() {
        "pkill" if !only_own_children(rest) => by_name(),
        "killall" | "killall5" | "pgrep-kill" => by_name(),
        "fuser" if rest.iter().any(ends_the_users_of_a_file) => {
            Some("`fuser -k` ends every process that uses a file, whoever owns it.".into())
        }
        // conformance: pid-kill — a program name the rule matches; nothing here ends a process
        "taskkill" if taskkill_by_name(rest) => by_name(),
        "powershell" | "pwsh" if rest.iter().any(|w| ps_stop_by_name(&w.text)) => by_name(),
        "stop-process" | "spps"
            if rest.iter().any(|w| ps_name_param(&w.text))
                || piped_into(ask.steps, k).is_some_and(get_process_by_name) =>
        {
            by_name()
        }
        "kill" => kill(ask, step),
        _ => None,
    }
}

/// The step whose output step `k` reads.
fn piped_into(steps: &[Step], k: usize) -> Option<&Step> {
    let before = steps.get(k.checked_sub(1)?)?;
    (before.ends == Some(Sep::Pipe)).then_some(before)
}

/// The targets of a `kill`; `None` when it ends nothing (`-l`, signal 0).
fn targets(args: &[Word]) -> Option<&[Word]> {
    let mut signal = None;
    let mut at = 0;
    while let Some(word) = args.get(at) {
        match word.text.as_str() {
            "--" => {
                at += 1;
                break;
            }
            "-l" | "-L" | "--list" => return None,
            "-s" | "-n" | "--signal" => {
                signal = args.get(at + 1).map(|w| w.text.as_str());
                at += 2;
            }
            t if signal.is_none() && t.len() > 1 && t.starts_with('-') && t != "-$$" => {
                signal = Some(&t[1..]);
                at += 1;
            }
            _ => break,
        }
    }
    (signal != Some("0")).then(|| args.get(at..).unwrap_or_default())
}

/// What a `kill` ends that it does not hold.
fn kill(ask: &Ask, step: &Step) -> Option<String> {
    let targets = targets(step.args())?;
    if step.fed.is_some() {
        return Some(
            "This `kill` gets its numbers from what it reads, not from what you started.".into(),
        );
    }
    targets.iter().find_map(|target| {
        let text = target.text.as_str();
        // A job of this shell, its newest one, and its own group.
        if text.starts_with('%') || is_last_job(target) || text == "-$$" || is_own_pid(text) {
            return None;
        }
        if target.open() {
            return Some(format!(
                "Which process `kill {text}` ends is not known before it runs."
            ));
        }
        if text.starts_with('-') || text == "0" {
            return Some(format!(
                "`kill {text}` ends a whole group, or every process."
            ));
        }
        let Some(pid) = text.parse().ok().filter(|pid: &u32| *pid > 1) else {
            return Some(format!("`kill {text}` names no process of yours."));
        };
        let why = not_mine(ask, step, pid).err()?;
        Some(format!("`kill {text}`: {why}."))
    })
}

/// Whether the caller holds the process `pid`, or why that is not shown.
fn not_mine(ask: &Ask, step: &Step, pid: u32) -> Result<(), String> {
    let nowhere = "the folder it runs in is not known, so no process can be shown to be yours";
    let folder = step.folder.as_deref().ok_or(nowhere)?;
    let place = ask
        .see
        .checkout(folder)?
        .ok_or("it runs in no checkout, so no process can be shown to be yours")?;
    if ask.sub && place.main {
        return Err("it runs in the main checkout, which all agents share, so no process can be shown to be yours".into());
    }
    ask.see.process(pid, &place.root)
}

/// `$!`, a variable that holds it, and the group of that job (`-$!`).
fn is_last_job(word: &Word) -> bool {
    let holds = |fill: &Fill| matches!(fill, Fill::Var(name) if name == "!");
    matches!(&word.holes[..], [one] if holds(&one.fill))
        && matches!(word.text.as_str(), "$!" | "${!}" | "-$!" | "-${!}")
}

/// Whether a program that is known only at run time gets the arguments of a `kill`: a number, a job or a listing behind any signal, or all
/// of its arguments from `xargs`; or what makes its name says `kill`.
fn like_a_kill(ask: &Ask, step: &Step) -> bool {
    let made = step.words.first().and_then(comes_from).unwrap_or_default();
    let names_kill = |s: &Step| {
        let mut words = s.words.iter().map(|w| basename(&w.text));
        words.any(|w| matches!(w, "kill" | "pkill" | "killall"))
    };
    if made
        .into_iter()
        .flatten()
        .filter_map(|k| ask.steps.get(k))
        .any(names_kill)
    {
        return true;
    }
    if step.args().is_empty() {
        return step.fed.is_some();
    }
    let number = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    let mut rest = step.args();
    while let [first, behind @ ..] = rest {
        let text = first.text.as_str();
        let signal = text.strip_prefix('-').is_some_and(|t| {
            let t = t.strip_prefix("SIG").unwrap_or(t);
            (number(t) && !behind.is_empty())
                || (t.len() > 2
                    && t.starts_with(|c: char| c.is_ascii_uppercase())
                    && t.bytes().all(|b| !b.is_ascii_lowercase()))
        });
        rest = match text {
            "-s" | "-n" | "--signal" => behind.get(1..).unwrap_or_default(),
            "--" => behind,
            _ if signal => behind,
            _ => {
                return comes_from(first).is_some()
                    || text.starts_with('%')
                    || number(text.trim_start_matches('-'));
            }
        };
    }
    false
}

/// `-k`, alone or among other letters.
fn ends_the_users_of_a_file(word: &Word) -> bool {
    let t = word.text.as_str();
    t == "--kill" || (t.starts_with('-') && !t.starts_with("--") && t.contains('k'))
}

/// The shell's own pid: `pkill -P` of it ends only this shell's children.
fn is_own_pid(v: &str) -> bool {
    matches!(v, "$$" | "$BASHPID")
}

/// `pkill -P <parent>` where every parent is the shell's own pid. `-P$$`, `-P $$`, `--parent $$` and `--parent=$$` all count.
fn only_own_children(rest: &[Word]) -> bool {
    let mut seen = false;
    let mut k = 0;
    while let Some(w) = rest.get(k) {
        let t = w.text.as_str();
        let value = if t == "-P" || t == "--parent" {
            k += 1;
            rest.get(k).map(|v| v.text.as_str())
        } else if let Some(v) = t.strip_prefix("--parent=") {
            Some(v)
        } else {
            t.strip_prefix("-P")
        };
        if let Some(v) = value {
            if !is_own_pid(v) {
                return false;
            }
            seen = true;
        }
        k += 1;
    }
    seen
}

/// `Get-Process` (or `gps`) naming no process id: by name, or all of them. Fed into `Stop-Process` it ends processes by name.
fn get_process_by_name(step: &Step) -> bool {
    let name = step.program().to_ascii_lowercase();
    matches!(name.as_str(), "get-process" | "gps")
        && !step.args().iter().any(|w| {
            let l = w.text.to_ascii_lowercase();
            l.len() > 1 && "-id".starts_with(&l)
        })
}

/// `taskkill /IM name` or `/FI "IMAGENAME eq name"`.
fn taskkill_by_name(args: &[Word]) -> bool {
    args.iter()
        .any(|w| matches!(w.text.to_ascii_lowercase().as_str(), "/im" | "-im"))
        || args.windows(2).any(|p| {
            matches!(p[0].text.to_ascii_lowercase().as_str(), "/fi" | "-fi")
                && p[1].text.to_ascii_lowercase().contains("imagename")
        })
}

/// `-Name` and its unambiguous prefixes (`-N`, `-Na`...), any case, also `-Name:x`.
fn ps_name_param(t: &str) -> bool {
    let l = t.to_ascii_lowercase();
    let param = l.split(':').next().unwrap_or("");
    param.len() >= 2 && param.starts_with('-') && "-name".starts_with(param)
}

/// A PowerShell `-Command` string that stops by name.
fn ps_stop_by_name(t: &str) -> bool {
    static RE: OnceLock<Option<(Regex, Regex)>> = OnceLock::new();
    let Some((named, fed)) = RE
        .get_or_init(|| {
            // Both patterns are fixed text; the test of this function sees both work.
            Some((
                Regex::new(r"(?i)\b(?:stop-process|spps|kill)\b[^;|\n]*\s-n(?:a(?:me?)?)?\b")
                    .ok()?,
                Regex::new(
                    r"(?i)\b(?:get-process|gps)\b([^;|\n]*)\|\s*(?:stop-process|spps|kill)\b",
                )
                .ok()?,
            ))
        })
        .as_ref()
    else {
        return false;
    };
    // `Get-Process -Id 12 | Stop-Process` names a pid; with no `-Id` it is by name (or every process).
    let by_id = |args: &str| {
        args.split_whitespace()
            .any(|w| w.len() > 1 && "-id".starts_with(&w.to_ascii_lowercase()))
    };
    named.is_match(t)
        || fed
            .captures_iter(t)
            .any(|c| !by_id(c.get(1).map_or("", |m| m.as_str())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict(cmd: &str) -> Option<String> {
        crate::rules::try_out::verdict(&NoForeignKill, cmd)
    }

    #[test]
    fn name_based_kills_are_refused_in_every_shape() {
        for line in [
            "pkill stress-test",
            "pkill -f 'cargo test'",
            "pkill -P 1234",
            "pkill -P $PPID",
            "pkill -P ${X}",
            "pkill -P $$ -P 1",
            "pkill --parent $PPID",
            "pkill -f x -P $(cat p)",
            "killall node",
            "/usr/bin/pkill -9 foo",
            "sudo pkill foo",
            "sudo -u me killall foo",
            "bash -c 'pkill foo'",
            "sh -c \"echo x; killall foo\"",
            "cd /x && pkill foo",
            "echo a; pkill foo; echo b",
            "FOO=1 pkill foo",
            "timeout 5 pkill foo",
            "echo foo | xargs pkill",
            "echo foo | xargs -n1 sudo killall",
            "killall5",
            "killall5 -9",
            "sudo killall5",
            "kill -9 -1",
            "kill -- -1",
            "kill -TERM -- -4242",
            "kill -s KILL -1",
            "kill -9 1234 -1",
            "kill -9 -$pgid",
            "kill -- -$$ -1",
            "kill -TERM -$$ -$other",
            "sudo kill -9 -1",
            "bash -c 'kill -- -1'",
            "taskkill /F /FI \"IMAGENAME eq node.exe\"",
            "taskkill /fi 'imagename eq node*' /f",
            "Get-Process node | Stop-Process", // conformance: pid-kill — a command text the rule must refuse or allow; nothing here ends a process
            "Get-Process -Name node | Stop-Process -Force", // conformance: pid-kill — a command text the rule must refuse or allow; nothing here ends a process
            "gps node | spps",
            "Get-Process | Stop-Process", // conformance: pid-kill — a command text the rule must refuse or allow; nothing here ends a process
            "pwsh -c 'Get-Process node | Stop-Process'", // conformance: pid-kill — a command text the rule must refuse or allow; nothing here ends a process
            "powershell -Command \"gps node | kill\"",
            "powershell -c \"kill -Name node\"",
            "pwsh -c 'kill -na node'",
            "taskkill /F /IM node.exe",
            "taskkill /im node.exe /f",
            "taskkill.exe -IM node.exe",
            "Stop-Process -Name node", // conformance: pid-kill — a command text the rule must refuse or allow; nothing here ends a process
            "Stop-Process -Name node -Force", // conformance: pid-kill — a command text the rule must refuse or allow; nothing here ends a process
            "powershell -Command \"Stop-Process -Name node\"",
            "pwsh -c 'Get-Process x | Stop-Process; Stop-Process -Name y'", // conformance: pid-kill — a command text the rule must refuse or allow; nothing here ends a process
            "kill $(pgrep stress)",
            "kill -9 `pidof stress`",
            "pgrep stress | xargs kill",
            "pidof stress | xargs -r kill -9",
            "xargs kill < pids.txt",
            "kill $(cat my.pid)",
            "p=$(cat my.pid); kill $p",
            "kill -TERM $child",
            "kill 0",
            "kill 1",
            "kill build",
            // The machine that these tests ask knows no process.
            "kill 1234",
            "kill -s TERM 12",
            "kill -- 1234",
            "sudo kill 42",
            "fuser -k 80/tcp",
            "fuser -mk /x",
            "$K 1234",
            "\"$K\" -KILL %1",
            "\"$K\" -- -1234",
            "ps | xargs $K",
            "$(which kill) x",
        ] {
            assert!(verdict(line).is_some(), "{line}");
        }
    }

    #[test]
    fn scoped_kills_and_mentions_are_allowed() {
        for line in [
            "kill $!",
            "sleep 9 & p=$!; kill -9 $p",
            "kill -9 %1 %2",
            "kill -0 1234",
            "kill -s 0 1234",
            "fuser /x",
            "$TOOL build 12",
            "$TOOL -v",
            "\"$SCRIPT\" file.txt",
            "pkill -P $$",
            "kill -- -$$",
            "kill -TERM -$$",
            "kill -9 -- -$$",
            "pkill -P$$",
            "pkill -P $BASHPID",
            "pkill -9 -P $BASHPID",
            "pkill --parent $$",
            "pkill -P $$ sleep",
            "kill -l",
            "taskkill /F /FI \"PID eq 12\"",
            "Get-Process -Id 12 | Stop-Process", // conformance: pid-kill — a command text the rule must refuse or allow; nothing here ends a process
            "gps -Id 12 | spps",
            "pwsh -c 'Get-Process -Id 12 | Stop-Process'", // conformance: pid-kill — a command text the rule must refuse or allow; nothing here ends a process
            "taskkill /PID 1234 /F",
            "taskkill /F /PID 12",
            "Stop-Process -Id 12", // conformance: pid-kill — a command text the rule must refuse or allow; nothing here ends a process
            "powershell -Command \"Stop-Process -Id 12\"",
            "pgrep -l stress",
            "pgrep stress | wc -l",
            "echo pkill foo",
            "grep -n pkill notes.md",
            "git log --grep killall",
            "./dev wait --pid 12 --max 5m",
        ] {
            assert!(verdict(line).is_none(), "refused: {line}");
        }
    }

    /// A machine with the process 42 of the agent, in `/w`, and one main checkout, `/m`.
    struct Mine;

    impl crate::rules::See for Mine {
        fn var(&self, _: &str) -> Option<String> {
            None
        }

        fn checkout(&self, folder: &str) -> Result<Option<crate::rules::Place>, String> {
            let main = folder == "/m";
            let root = folder.to_string();
            Ok((folder != "/none").then_some(crate::rules::Place {
                root,
                main,
                ours: true,
            }))
        }

        fn is_folder(&self, _: &str) -> bool {
            false
        }

        fn process(&self, pid: u32, _: &str) -> Result<(), String> {
            (pid == 42).then_some(()).ok_or("no process".into())
        }
    }

    #[test]
    fn a_number_is_ended_when_the_machine_shows_whose_it_is() {
        let judge = |line: &str, folder: Option<&str>, sub: bool| {
            let (script, steps) = crate::rules::read(line, folder, &[], &Mine).unwrap();
            NoForeignKill.check(&Ask {
                beside: false,
                script: Some(&script),
                steps: &steps,
                edits: None,
                sub,
                see: &Mine,
            })
        };
        assert_eq!(judge("kill 42", Some("/w"), true), None);
        assert_eq!(judge("kill -9 42 42", Some("/w"), true), None);
        assert!(
            judge("kill 42 43", Some("/w"), true)
                .unwrap()
                .contains("no process")
        );
        assert_eq!(judge("cd /w && kill 42", Some("/none"), true), None);
        assert!(
            judge("kill 42", Some("/none"), true)
                .unwrap()
                .contains("no checkout")
        );
        assert!(judge("kill 42", None, true).unwrap().contains("not known"));
        // The main checkout is the main session's own, and shared by all others.
        assert!(
            judge("kill 42", Some("/m"), true)
                .unwrap()
                .contains("main checkout")
        );
        assert_eq!(judge("kill 42", Some("/m"), false), None);
    }
}
