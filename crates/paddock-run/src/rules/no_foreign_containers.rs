//! no-foreign-containers: a cleanup touches only its own containers, images, volumes and networks.
//!
//! Refused: every `prune`; a removal or stop without a name (`--all` too), or of what a listing prints, unless the listing is narrowed to one's
//! own by `--filter name=`, `label=` or `reference=`; and `compose down` of a project that is not that of one's own checkout. A name that the
//! line does not show (`docker rm $NAME`) passes. The same patterns in committed code are conformance check C115 (this folder is outside its
//! scan, since the rule names the patterns to refuse them).

use crate::rules::lex::Word;
use crate::rules::walk::{Step, comes_from, resolve};
use crate::rules::{Ask, Rule};

/// Refuses to end or remove another's containers.
pub struct NoForeignContainers;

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
const LISTINGS: &[&str] = &["ps", "ls", "images", "list"];
/// What narrows a listing to one's own.
const OWN: &[&str] = &["name=", "label=", "reference="];
/// The options that take the next word as their value: of the engine, of a removal, of `compose`.
const VALUED: &[&str] = &[
    "-H",
    "--host",
    "--context",
    "-c",
    "--config",
    "-l",
    "--log-level",
    "--tlscacert",
    "--tlscert",
    "--tlskey",
];
const VALUED_REMOVAL: &[&str] = &["-t", "--time", "--timeout", "-s", "--signal"];
const VALUED_COMPOSE: &[&str] = &[
    "-f",
    "--file",
    "-p",
    "--project-name",
    "--project-directory",
    "--profile",
    "--env-file",
    "-t",
    "--timeout",
];

impl Rule for NoForeignContainers {
    fn check(&self, ask: &Ask) -> Option<String> {
        ask.steps.iter().find_map(|step| harm(ask, step))
    }
}

/// The words behind the options that stand first.
fn behind_options<'a>(mut words: &'a [Word], valued: &[&str]) -> &'a [Word] {
    while let [first, rest @ ..] = words {
        if !first.text.starts_with('-') {
            break;
        }
        let two = valued.contains(&first.text.as_str());
        words = rest.get(usize::from(two)..).unwrap_or_default();
    }
    words
}

/// What a call of a container engine does, without the kind before it (`container`, `volume`), and the words behind that.
fn action(step: &Step) -> Option<(&str, &[Word])> {
    // conformance: no-local-vm — the names of the programs that the rule judges; nothing here starts one
    if !matches!(step.program(), "docker" | "podman") {
        return None;
    }
    let words = behind_options(step.args(), VALUED);
    let (first, rest) = words.split_first()?;
    match rest.split_first() {
        Some((second, rest)) if KINDS.contains(&first.text.as_str()) => Some((&second.text, rest)),
        _ => Some((&first.text, rest)),
    }
}

/// What `step` ends or removes that is not shown to be the caller's.
fn harm(ask: &Ask, step: &Step) -> Option<String> {
    if step.program() == "docker-compose" {
        return down(ask, step, step.args());
    }
    let (action, args) = action(step)?;
    match action {
        "prune" => Some("A `prune` removes all that is not in use, also what others made.".into()),
        "compose" => down(ask, step, args),
        _ if REMOVERS.contains(&action) => removal(ask, step, action, args),
        _ => None,
    }
}

fn removal(ask: &Ask, step: &Step, action: &str, args: &[Word]) -> Option<String> {
    if args.iter().any(|w| w.text == "--help") {
        return None;
    }
    // Before the names, or among them: docker takes options everywhere.
    let all = |w: &&Word| {
        let short = w.text.strip_prefix('-').filter(|t| !t.starts_with('-'));
        w.text == "--all"
            || short.is_some_and(|t| {
                t.chars()
                    .take_while(|c| !"st".contains(*c))
                    .any(|c| c == 'a')
            })
    };
    if args.iter().take_while(|w| w.text != "--").any(|w| all(&w)) {
        return Some(format!(
            "This `{action}` takes all there are, also what others made."
        ));
    }
    let mut targets = Vec::new();
    let mut rest = args;
    loop {
        rest = behind_options(rest, VALUED_REMOVAL);
        let Some((target, behind)) = rest.split_first() else {
            break;
        };
        targets.push(target);
        rest = behind;
    }
    let mut from: Vec<_> = targets
        .iter()
        .filter_map(|w| comes_from(w))
        .flatten()
        .collect();
    from.extend(step.fed.iter().flatten().cloned());
    let listed = step.fed.is_some() || targets.iter().any(|w| comes_from(w).is_some());
    if listed {
        let steps = from.into_iter().flatten().filter_map(|k| ask.steps.get(k));
        let lists: Vec<bool> = steps.filter_map(is_narrow).collect();
        let own = !lists.is_empty() && lists.iter().all(|narrow| *narrow);
        return (!own).then(|| format!("This `{action}` takes its targets from a list that is not narrowed to what you made (`--filter name=<yours>`)."));
    }
    targets
        .is_empty()
        .then(|| format!("This `{action}` names nothing."))
}

/// Whether the listing `step` shows only one's own; `None` when it is no listing.
fn is_narrow(step: &Step) -> Option<bool> {
    let (_, args) = action(step).filter(|(action, _)| LISTINGS.contains(action))?;
    let own = |w: &Word, value: &str| {
        let name = OWN.iter().find_map(|o| value.strip_prefix(o));
        !w.open() && name.is_some_and(|n| !matches!(n, "" | "*" | ".*" | "^"))
    };
    Some(args.iter().enumerate().any(|(k, w)| match w.text.as_str() {
        "-f" | "--filter" => args.get(k + 1).is_some_and(|v| own(v, &v.text)),
        t => t.strip_prefix("--filter=").is_some_and(|v| own(w, v)),
    }))
}

/// `compose down` of a project that is not that of the caller's own checkout.
fn down(ask: &Ask, step: &Step, args: &[Word]) -> Option<String> {
    let command = behind_options(args, VALUED_COMPOSE).first()?;
    if command.text != "down" {
        return None;
    }
    let mut folder = step.folder.clone();
    let mut project = None;
    let var = |name: &str| ask.see.var(name);
    let at = |word: &Word| resolve(step.folder.as_deref(), word, &var);
    for pair in args.windows(2) {
        match pair[0].text.as_str() {
            "-p" | "--project-name" => project = Some(pair[1].text.as_str()),
            "--project-directory" => folder = at(&pair[1]),
            "-f" | "--file" => {
                folder = at(&pair[1]).and_then(|f| Some(f.rsplit_once('/')?.0.to_string()))
            }
            _ => {}
        }
    }
    project = args
        .iter()
        .find_map(|w| w.text.strip_prefix("--project-name="))
        .or(project);
    let place = folder.as_deref().map(|f| ask.see.checkout(f));
    // conformance: dropped-error — a folder nobody could look at counts as not yours, and is refused
    if !matches!(place, Some(Ok(Some(place))) if !(ask.sub && place.main)) {
        return Some("This `compose down` does not run in a checkout of your own, so it may end what others use.".into());
    }
    // Without a name, the project is called like its folder.
    let own = folder
        .as_deref()
        .and_then(|f| f.rsplit('/').next())
        .unwrap_or_default();
    let foreign = project.filter(|p| !p.starts_with(own))?;
    Some(format!(
        "The project `{foreign}` is not named after your folder `{own}`, so it may be another's."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict(cmd: &str) -> Option<String> {
        crate::rules::try_out::verdict(&NoForeignContainers, cmd)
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
            "docker rm -f mine-test-1",
            "docker stop mine-a mine-b",
            "docker rm -f $(docker ps -q --filter label=mine-own)",
            "docker ps -q --filter name=mine | xargs docker rm -f",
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
