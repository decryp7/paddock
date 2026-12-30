//! Whether every test of this program stands where the graph says. A filter by module (`hostTests`) picks a test by the name that the graph makes
//! from its file, so a file that is named wrongly drops its tests without a word (roadmap 1917: 39 of them).
//! Each test program asks this for itself.

use super::RustcLex;
use paddock_repo_graph::model::mounts::CrateModules;
use std::collections::BTreeMap;
use std::path::Path;

/// The tests of this program whose name is in no file that the graph names by their module, and how many tests there are. `folder`: where the
/// program's sources lie, `src` or `tests`.
pub fn out_of_place(folder: &str) -> (Vec<String>, usize) {
    let exe = std::env::current_exe().unwrap();
    let out = paddock_testkit::TestCommand::new(exe).args(["--list"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let listed = String::from_utf8(out.stdout).unwrap();
    let tests: Vec<&str> = listed.lines().filter_map(|l| l.strip_suffix(": test")).collect();
    let by_module = texts_by_module(folder);
    let gone = tests.iter().filter(|t| !stands(t, &by_module)).map(|t| t.to_string()).collect();
    (gone, tests.len())
}

/// The text of the files of each module; a root has the module ``.
fn texts_by_module(folder: &str) -> BTreeMap<String, String> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let files = paddock_testkit::path::files_below(dir.join(folder)).unwrap();
    let rust = files.into_iter().filter(|f| f.extension().is_some_and(|e| e == "rs"));
    let texts: Vec<(String, String)> = rust
        .map(|f| {
            let rel = f.strip_prefix(dir).unwrap().to_str().unwrap().replace('\\', "/");
            (format!("t/{rel}"), std::fs::read_to_string(&f).unwrap())
        })
        .collect();
    let modules = CrateModules::read("t", texts.iter().map(|(f, t)| (f.as_str(), t.as_str())), &RustcLex).unwrap();
    let mut all: BTreeMap<String, String> = BTreeMap::new();
    for (file, text) in &texts {
        let module = modules.of(file).unwrap().unwrap_or_default();
        all.entry(module).or_default().push_str(text);
    }
    all
}

/// Whether the file of the nearest module above `test` holds its name, as a function or as the argument of a macro that makes one.
fn stands(test: &str, by_module: &BTreeMap<String, String>) -> bool {
    let (mut module, name) = test.rsplit_once("::").unwrap_or(("", test));
    loop {
        if let Some(text) = by_module.get(module) {
            return text.split(|c: char| !c.is_alphanumeric() && c != '_').any(|word| word == name);
        }
        if module.is_empty() {
            return false;
        }
        module = module.rsplit_once("::").map_or("", |(above, _)| above);
    }
}
