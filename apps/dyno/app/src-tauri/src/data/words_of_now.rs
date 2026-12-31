//! The pages say "now" only through [`Shows::when`](super::Shows::when), read no clock, and go around no state.

use std::path::Path;

/// Words of a text that a person reads as "so it is at this moment".
const WORDS: [&str; 3] = ["now", "currently", "at the moment"];
/// Beside a text that may say so, for example "Scan now" on a button. The reason stands behind it.
const REASON: &str = "// now: ";
const CLOCKS: [&str; 4] = ["Timestamp::now(", "Zoned::now(", "SystemTime::now(", "agent::now("];
/// These look into the state of a value themselves, so each of them can leave a reason or an age out. The list only gets shorter.
// The cpu page hands the past to its chart, which stands only where the past is drawn, and the kinds of the cores don't get old.
const LOOKS: [&str; 4] = ["cpu/view.rs", "dashboard/charts.rs", "dashboard/model.rs", "dashboard/view.rs"];

/// What stands between the quotes of a line that is no comment.
fn texts(line: &str) -> Vec<String> {
    let line = line.trim_start();
    if line.starts_with("//") {
        return Vec::new();
    }
    let line = line.replace("\\\"", "'");
    line.split('"').skip(1).step_by(2).map(str::to_lowercase).collect()
}

fn says_now(text: &str) -> bool {
    WORDS.iter().any(|word| {
        text.match_indices(word).any(|(at, _)| {
            let is_letter = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '-');
            // "just now" is an age, as "5 minutes ago" is.
            !text[..at].ends_with("just ")
                && !is_letter(text[..at].chars().next_back())
                && !is_letter(text[at + word.len()..].chars().next())
        })
    })
}

/// What is wrong in the source of one page, by line.
fn faults(name: &str, source: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut before = "";
    for (n, line) in source.lines().enumerate() {
        // The tests of a page stand at its end.
        if line.starts_with("#[cfg(test)]") {
            break;
        }
        let mut say = |what: &str| found.push(format!("{name}:{}: {what}: {}", n + 1, line.trim()));
        if texts(line).iter().any(|t| says_now(t)) && !before.trim_start().starts_with(REASON) {
            say("a text says \"now\" by hand; take `when`, or write the reason above it (`// now: ...`)");
        }
        if CLOCKS.iter().any(|clock| line.contains(clock)) {
            say("a page reads the clock; take `Standing::time` while it is drawn");
        }
        let looks = ["Shows::Old(", "Shows::Then(", "Shows::Renews(", ".however_old()"];
        if looks.iter().any(|l| line.contains(l)) && !LOOKS.contains(&name) {
            say("a page looks into the state of a value; draw it with `data::all(...)`");
        }
        before = line;
    }
    found
}

fn sources(folder: &Path, within: &str, found: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = format!("{within}{}", path.file_name().unwrap().to_str().unwrap());
        if path.is_dir() {
            sources(&path, &format!("{name}/"), found);
        } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
            found.push((name, std::fs::read_to_string(&path).unwrap()));
        }
    }
}

#[test]
fn each_fault_is_found_when_it_is_there() {
    let count = |source: &str| faults("made.rs", source).len();
    assert_eq!(count("let a = \"Now: 8 GB\";"), 1);
    assert_eq!(count("let a = \"No process is using the GPU right now\";"), 1);
    assert_eq!(count("let a = format!(\"{x} CURRENTLY\");"), 1);
    assert_eq!(count("let a = \"It is not known, and Nowhere\";"), 0);
    assert_eq!(count("let a = \"Measured just now\";"), 0);
    assert_eq!(count("// \"now\" in a comment\nlet now = 1;"), 0);
    assert_eq!(count("// now: a button.\nlet a = \"Scan now\";"), 0);
    assert_eq!(count("let at = jiff::Timestamp::now();"), 1);
    assert_eq!(count("    Shows::Old(value, ..) => value,"), 1);
    assert_eq!(count("let v = shows.however_old();"), 1);
    assert_eq!(faults(LOOKS[0], "let v = shows.however_old();").len(), 0);
}

#[test]
fn no_page_says_now_by_hand_reads_the_clock_or_goes_around_a_state() {
    let mut all = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src/pages"), "", &mut all);
    assert!(all.len() > 10, "{} files are too few", all.len());
    let found: Vec<_> = all.iter().flat_map(|(name, source)| faults(name, source)).collect();
    assert!(found.is_empty(), "{}", found.join("\n"));
    for name in LOOKS {
        assert!(all.iter().any(|(n, _)| n == name), "{name} is gone, and leaves the list");
    }
}
