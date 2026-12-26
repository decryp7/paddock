//! The crate is for any project: nothing in it names the repository it is developed in, its server, its owner or a person.

use std::path::Path;

/// The names, read from where the workspace says who it belongs to, so that this test holds none itself.
fn names() -> Vec<String> {
    let address = env!("CARGO_PKG_REPOSITORY");
    let parts: Vec<String> = address
        .split("://")
        .last()
        .unwrap()
        .split('/')
        .map(str::to_lowercase)
        .collect();
    assert_eq!(parts.len(), 3, "host, owner and repository: {address}");
    let mut names = parts.clone();
    // The server's own word, without its ending and what stands before it.
    let host: Vec<&str> = parts[0].split('.').collect();
    names.push(host[host.len() - 2].into());
    names
}

/// The lines of `text` that hold a name. A library of the workspace that the crate uses is called what it is called.
fn named(text: &str, names: &[String]) -> Vec<String> {
    let manifest = include_str!("../../Cargo.toml");
    let used: Vec<String> = manifest
        .lines()
        .filter_map(|l| Some(l.split_once(" = ")?.0.trim().to_string()))
        .filter(|k| names.iter().any(|n| k.starts_with(&format!("{n}-"))))
        .flat_map(|k| [k.replace('-', "_"), k])
        .collect();
    text.lines()
        .filter(|l| {
            let mut line = l.to_lowercase();
            for library in &used {
                line = line.replace(library.as_str(), "");
            }
            names.iter().any(|n| line.contains(n.as_str()))
        })
        .map(String::from)
        .collect()
}

fn files(dir: &Path, all: &mut Vec<std::path::PathBuf>) {
    for item in std::fs::read_dir(dir).unwrap() {
        let path = item.unwrap().path();
        if paddock_testkit::path::is_dir(&path) {
            files(&path, all);
        } else {
            all.push(path);
        }
    }
}

#[test]
fn nothing_in_the_crate_names_a_project_a_server_or_a_person() {
    let mut all = Vec::new();
    files(Path::new(env!("CARGO_MANIFEST_DIR")), &mut all);
    assert!(all.len() > 15, "the crate was not read: {all:?}");
    for path in all {
        let text = std::fs::read_to_string(&path).unwrap();
        let found: Vec<String> = named(&text, &names())
            .into_iter()
            // Which registry the workspace publishes to is not the crate's text.
            // Nor is the metadata table the workspace's test cache reads, a key of its tooling (a table header, never a name in the crate's text).
            .filter(|l| !l.starts_with("publish = ") && !l.starts_with("[package.metadata."))
            .collect();
        assert!(found.is_empty(), "{}: {found:#?}", path.display());
    }
}

/// The control: a name put in is seen, a library that is used is not one.
#[test]
fn a_name_that_is_put_in_is_seen() {
    let names = names();
    for name in &names {
        assert_eq!(
            named(
                &format!("the plan of {} says so", name.to_uppercase()),
                &names
            )
            .len(),
            1,
            "{name}"
        );
    }
    let repository = &names[2];
    assert!(named(&format!("use {repository}_env::clock;"), &names).is_empty());
    assert_eq!(
        named(&format!("use {repository}_other::x;"), &names).len(),
        1
    );
}

/// git runs as long as something moves in it. With a clock a machine that is busy with something else ends it (run 11983: a push to a folder
/// on the same disk, 30 s). A test that waited for such a clock would take as long as the clock.
#[test]
fn no_program_that_the_crate_starts_has_a_clock() {
    let mut all = Vec::new();
    files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut all);
    let text: String = all
        .iter()
        .map(|p| std::fs::read_to_string(p).unwrap())
        .collect();
    let runs = text.matches("run_bounded(").count();
    assert!(runs > 0, "no program is started any more");
    assert_eq!(text.matches("Limits::hang_guarded()").count(), runs);
    assert!(!text.contains("Limits::new("));
}
