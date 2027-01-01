//! Work on another thread brings something to a window only through `data::beside`: there a test counts what is on its way. So each other
//! thread of the program says why it is none of that.

use crate::data::words_of_now::sources;
use std::path::Path;

const STARTS: [&str; 7] = [
    "thread::spawn(",
    "thread::Builder",
    "thread::scope(",
    "background::run(",
    "background::every(",
    "background_spawn(",
    "background_executor().spawn(",
];
/// On the line before, with the reason behind it.
const THREAD: &str = "// thread: ";

/// The lines of one file that start a thread without a reason.
fn faults(name: &str, source: &str) -> Vec<String> {
    let source = &source[..source.find("\nmod tests {").unwrap_or(source.len())];
    let lines: Vec<&str> = source.lines().collect();
    let starts = |line: &str| !line.trim_start().starts_with("//") && STARTS.iter().any(|start| line.contains(start));
    let has_reason = |n: usize| n > 0 && lines[n - 1].trim_start().starts_with(THREAD);
    let found = (0..lines.len()).filter(|n| starts(lines[*n]) && !has_reason(*n));
    found.map(|n| format!("{name}:{}: {}", n + 1, lines[n].trim())).collect()
}

#[test]
fn a_thread_without_a_reason_is_found() {
    for start in STARTS {
        let line = format!("    let it = std::{start}work);");
        assert_eq!(faults("made.rs", &line).len(), 1, "{start}");
        assert_eq!(
            faults("made.rs", &format!("    {THREAD}nobody waits for it.\n{line}")).len(),
            0,
            "{start}"
        );
        assert_eq!(faults("made.rs", &format!("// {line}")).len(), 0, "{start}");
        assert_eq!(
            faults("made.rs", &format!("#[cfg(test)]\nmod tests {{\n{line}\n}}")).len(),
            0,
            "{start}"
        );
    }
}

#[test]
fn work_for_a_window_goes_through_the_one_door() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut all = Vec::new();
    sources(&source, "", &mut all);
    sources(&source.join("data"), "data/", &mut all);
    assert!(all.len() > 50, "{} files are too few", all.len());
    let found: Vec<_> = all.iter().flat_map(|(name, source)| faults(name, source)).collect();
    assert!(
        found.is_empty(),
        "{} of the {} files that were read start a thread without saying why no window waits for it.\n\
         If a window waits for the answer, start the work with `data::beside`. If none does, write why above the line: `{THREAD}...`.\n{}",
        all.iter().filter(|(name, source)| !faults(name, source).is_empty()).count(),
        all.len(),
        found.join("\n")
    );
}
