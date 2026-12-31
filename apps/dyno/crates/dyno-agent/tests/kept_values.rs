#![allow(clippy::unwrap_used, clippy::expect_used)]

//! What the agent keeps between two questions stands in `dyno_agent::keeps::Keeps`, which gives every answer its time. A clock of its
//! own beside a value (`since.elapsed() < LIMIT`) gives the old one as the one of now, as fourteen places did (roadmap 937). This looks for
//! that form in the code of the agent and the platform. A value that is kept by another form of words is not found.

use std::path::{Path, PathBuf};

/// Where such a clock stays, how many, and why no answer goes out without its time. The list only shrinks.
const STAYS: [(&str, usize, &str); 8] = [
    ("dyno-agent/src/keeps.rs", 2, "the one place"),
    (
        "dyno-agent/src/baselines.rs",
        1,
        "learned from four weeks, so half an hour changes nothing",
    ),
    (
        "dyno-agent/src/hardware.rs",
        2,
        "a speed limit that is not known when it is old; and a pause",
    ),
    (
        "dyno-agent/src/network.rs",
        1,
        "names of addresses, for as long as the name server lets them count",
    ),
    ("dyno-agent/src/sampler.rs", 1, "a pause, no value"),
    (
        "dyno-agent/src/unusual.rs",
        1,
        "which programs start by themselves; the page shows when each was seen",
    ),
    ("dyno-platform/src/links.rs", 1, "the name of the Wi-Fi, a minute"),
    ("dyno-platform/src/linux/activity.rs", 1, "three seconds of a count of idle minutes"),
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// How often the code of a file, without its tests, asks whether something is still young enough.
fn clocks(text: &str) -> usize {
    // From a module of tests on: `#[cfg(test)]` at the start of a line, other attributes, `mod name {`.
    let begins = |at: usize| {
        let opens = text[at..].lines().skip(1).find(|line| !line.starts_with("#["));
        opens.is_some_and(|line| (line.starts_with("mod ") || line.starts_with("pub(crate) mod ")) && line.ends_with('{'))
    };
    let tests = text.match_indices("#[cfg(test)]\n").map(|(at, _)| at).find(|at| begins(*at));
    text[..tests.unwrap_or(text.len())].matches(".elapsed() <").count()
}

#[test]
fn a_value_is_kept_only_where_it_gets_its_time() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").canonicalize().unwrap();
    let mut files = Vec::new();
    for of in ["dyno-agent/src", "dyno-platform/src"] {
        rust_files(&crates.join(of), &mut files);
    }
    assert!(files.len() > 100, "only {} files were read", files.len());
    let found: Vec<(String, usize)> = files
        .iter()
        .map(|p| {
            (
                paddock_testkit::path::text(p.strip_prefix(&crates).unwrap()),
                clocks(&std::fs::read_to_string(p).unwrap()),
            )
        })
        .filter(|(_, n)| *n > 0)
        .collect();
    for (file, n) in &found {
        let may = STAYS.iter().find(|(name, ..)| name == file).map_or(0, |(_, n, _)| *n);
        assert!(
            *n <= may,
            "{file} keeps a value with a clock of its own: use `Keeps`, which gives every answer its time"
        );
    }
    for (file, n, why) in STAYS {
        let is = found.iter().find(|(name, _)| name == file).map_or(0, |(_, n)| *n);
        assert_eq!(is, n, "{file} ({why}) has fewer now: take it out of the list");
    }
}

#[test]
fn the_check_sees_such_a_clock_in_the_code_and_not_in_a_test() {
    let clock = "if at.elapsed() < TTL { return kept.clone(); }\n";
    assert_eq!(clocks(&clock.repeat(2)), 2);
    assert_eq!(
        clocks(&format!("fn a() {{}}\n#[cfg(test)]\n#[allow(x)]\nmod tests {{\n{clock}}}")),
        0
    );
    assert_eq!(
        clocks(&format!("#[cfg(test)]\nmod rig;\n{clock}")),
        1,
        "code after a line that only names a module"
    );
}
