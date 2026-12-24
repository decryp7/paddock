//! no-unscoped-cleanup: a cleanup touches only its own containers.
//!
//! Refused: `docker` or `podman` `system|container|volume|image|network|builder|buildx prune`, and a mass removal of every listed container
//! (`docker rm -f $(docker ps -aq)`, `docker ps -q | xargs docker stop`, `docker rmi $(docker images -q)`) unless the listing is narrowed by `-f`
//! or `--filter`. The same patterns in committed code are conformance check C115 (this folder is outside its scan, since the rule names the
//! patterns to refuse them).

use crate::rules::lex::{Item, Sep, Simple, Word, basename};
use crate::rules::{Ask, Rule};
use regex::Regex;
use std::sync::OnceLock;

/// Refuses the container engines' mass removals.
pub struct NoUnscopedCleanup;

const CONTAINERS: &str = "This removes or stops containers, images or volumes by the kind and not by the name, so also those of others.";

const KINDS: &[&str] = &[
    "system",
    "container",
    "volume",
    "image",
    "network",
    "builder",
    "buildx",
];
const REMOVERS: &[&str] = &["rm", "rmi", "stop", "kill", "restart"];
const OBJECTS: &[&str] = &["container", "volume", "image", "network"];
/// Engine options that take the next word as their value.
const ENGINE_VALUE_OPTS: &[&str] = &[
    "-H",
    "--host",
    "--context",
    "-c",
    "--config",
    "-l",
    "--log-level",
];
/// The words after the `at`-th word, minus leading options (those in `value_opts` take a value; `--opt=value` is one word).
fn after_options<'a>(words: &'a [Word], at: usize, value_opts: &[&str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut k = at + 1;
    let mut options = true;
    while let Some(w) = words.get(k) {
        let t = w.text.as_str();
        if options && t.starts_with('-') && t.len() > 1 {
            k += if value_opts.contains(&t) { 2 } else { 1 };
            continue;
        }
        options = false;
        out.push(t);
        k += 1;
    }
    out
}

fn is_engine(word: &Word) -> bool {
    // conformance: no-local-vm — this guard recognises a docker command line to refuse an unscoped prune; it never starts one
    matches!(basename(&word.text), "docker" | "podman")
}

/// `rm`, `rmi`, `stop`, `kill` or `restart`, alone or after an object word (`container`, `volume`, `image`, `network`).
fn removes_objects(rest: &[&str]) -> bool {
    match rest {
        [kind, sub, ..] if OBJECTS.contains(kind) => REMOVERS.contains(sub),
        [sub, ..] => REMOVERS.contains(sub),
        [] => false,
    }
}

/// `ps`, `ls`, `images` or `list`, alone or after an object word.
fn lists_objects(rest: &[&str]) -> bool {
    match rest {
        [kind, sub, ..] if OBJECTS.contains(kind) => matches!(*sub, "ps" | "ls" | "list"),
        [sub, ..] => matches!(*sub, "ps" | "ls" | "images" | "list"),
        [] => false,
    }
}

/// A listing of every container: `docker ps`/`ls` with no `--filter`.
fn lists_all(cmd: &Simple) -> bool {
    let words = cmd.command();
    words.iter().position(is_engine).is_some_and(|at| {
        lists_objects(&after_options(words, at, ENGINE_VALUE_OPTS))
            && !words.iter().any(|w| is_filter(&w.text))
    })
}

/// `-f`, `--filter` and `--filter=...` narrow a listing.
fn is_filter(t: &str) -> bool {
    t == "-f" || t == "--filter" || t.starts_with("--filter=")
}

fn sub_lists_all(src: &str) -> bool {
    static LIST: OnceLock<Option<Regex>> = OnceLock::new();
    LIST.get_or_init(|| Regex::new(r"\b(?:docker|podman)\s+(?:(?:container|volume|image|network)\s+)?(?:ps|ls|images|list)\b").ok())
        .as_ref()
        .is_some_and(|re| re.is_match(src) && !src.split_whitespace().any(is_filter))
}

fn engine_refusal(cmd: &Simple, prev_lists_all: bool, piped: bool) -> bool {
    let words = cmd.command();
    // A pipeline into xargs: the command is `xargs [opts] docker rm ...`.
    let base = words.first().map(|w| basename(&w.text));
    let from = if base == Some("xargs") {
        words.iter().skip(1).position(is_engine).map(|p| p + 1)
    } else {
        // conformance: no-local-vm — this guard recognises a docker command line to refuse an unscoped prune; it never starts one
        base.is_some_and(|b| b == "docker" || b == "podman")
            .then_some(0)
    };
    let Some(at) = from else { return false };
    let rest = after_options(words, at, ENGINE_VALUE_OPTS);
    match rest.as_slice() {
        [kind, "prune", ..] if KINDS.contains(kind) => true,
        _ if removes_objects(&rest) => {
            (base == Some("xargs") && piped && prev_lists_all)
                || words
                    .iter()
                    .any(|w| w.subs.iter().any(|s| sub_lists_all(s)))
        }
        _ => false,
    }
}

impl Rule for NoUnscopedCleanup {
    fn check(&self, ask: &Ask) -> Option<String> {
        let script = ask.script?;
        let mut prev: Option<&Simple> = None;
        let mut piped = false;
        for item in &script.items {
            match item {
                Item::Cmd(cmd) => {
                    if engine_refusal(cmd, prev.is_some_and(lists_all), piped) {
                        return Some(CONTAINERS.to_string());
                    }
                    prev = Some(cmd);
                    piped = false;
                }
                Item::Sep(s) => piped = *s == Sep::Pipe,
                _ => {}
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict(cmd: &str) -> Option<String> {
        crate::rules::try_out::verdict(&NoUnscopedCleanup, cmd)
    }

    #[test]
    fn container_prunes_and_mass_removals_are_refused() {
        for line in [
            "docker system prune -af",
            "docker container prune -f",
            "docker volume prune",
            "docker image prune -a",
            "docker builder prune",
            "docker -H ssh://h system prune",
            "podman system prune",
            "docker rm -f $(docker ps -aq)",
            "docker stop `docker ps -q`",
            "docker container rm -f $(docker container ls -aq)",
            "docker kill $(docker ps -q)",
            "docker ps -aq | xargs docker rm -f",
            "docker ps -q | xargs -r docker stop",
            "bash -c 'docker system prune -f'",
        ] {
            assert!(verdict(line).is_some(), "{line}");
        }
    }

    #[test]
    fn scoped_container_commands_are_allowed() {
        for line in [
            "docker rm -f paddock-test-1",
            "docker stop paddock-a paddock-b",
            "docker rm -f $(docker ps -q --filter label=paddock-own)",
            "docker ps -q --filter name=paddock | xargs docker rm -f",
            "docker run --rm --cpus 4 --memory 12g img",
            "docker ps -a",
            "docker image ls",
            "docker system df",
            "echo docker system prune",
            "xargs rm < list",
        ] {
            assert!(verdict(line).is_none(), "refused: {line}");
        }
    }

    #[test]
    fn it_agrees_with_the_shared_corpus_that_conformance_check_c115_reads_too() {
        let corpus = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/cleanup-corpus.tsv"
        ))
        .unwrap();
        let mut rows = 0;
        for row in corpus
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let cols: Vec<&str> = row.splitn(3, '\t').collect();
            let [expect, scope, cmd] = cols[..] else {
                panic!("bad row: {row}")
            };
            if scope != "both" {
                continue;
            }
            rows += 1;
            let worktrees = crate::rules::no_worktree_prune::NoWorktreePrune;
            let said = verdict(cmd).or(crate::rules::try_out::verdict(&worktrees, cmd));
            assert_eq!(said.is_some(), expect == "deny", "{expect}: {cmd}");
        }
        assert!(rows >= 30, "only {rows} rows read");
    }
}
