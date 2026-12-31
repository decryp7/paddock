//! The windows say "now" only through [`Shows::when`](super::Shows::when), read no clock, and go around no state.

use std::path::Path;

/// Words of a text that a person reads as "so it is at this moment". "Just now" is one of them: it is false when the text is kept.
const WORDS: [&str; 3] = ["now", "currently", "at the moment"];
/// On the line before a text that may say so, for example "Scan now" on a button. The reason stands behind it.
const NOW: &str = "// now: ";
const CLOCKS: [&str; 4] = ["Timestamp::now(", "Zoned::now(", "SystemTime::now(", "agent::now("];
/// These look into the state of a value, so whoever does can leave a reason or an age out.
const LOOKS: [&str; 6] = [
    "Shows::Old(",
    "Shows::Then(",
    "Shows::Renews(",
    "Shows::Earlier(",
    ".however_old()",
    ".last_known()",
];
/// So they are used in these files only. The list only gets shorter.
///
/// Of Benchmarks, Counters, Inventory and Lifespan the files whose models keep tables, choices and buttons by the last answer. What is drawn of an
/// answer is drawn inside of `draw`.
const LOOKERS: [&str; 13] = [
    "pages/benchmarks/view.rs",
    "pages/counters/asks.rs",
    "pages/counters/browser.rs",
    "pages/counters/view.rs",
    // It hands the past to its chart, which stands only where the past is drawn, and the kinds of the cores don't get old.
    "pages/cpu/view.rs",
    "pages/dashboard/charts.rs",
    "pages/dashboard/model.rs",
    "pages/dashboard/view.rs",
    "pages/inventory/view.rs",
    "pages/lifespan/view.rs",
    // The rows of a table, which stands only in what `Asked::draw` draws.
    "pages/lines.rs",
    // It chooses the map from the last list, and says above it why that is not up to date.
    "pages/disk_map/model.rs",
    // `last_sent`, whose users say what becomes of the value.
    "pages/told.rs",
];
/// A plain value of the agent, without its time. On the line before stands what becomes of it at once.
const PLAIN: [&str; 2] = [".into_result()", "last_sent(&"];
const AT_ONCE: &str = "// at once: ";

/// The texts between quotes, also over several lines, with the number of the line where each one begins. Comments have none.
fn texts(source: &str) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    let (mut line, mut chars) = (0, source.chars().peekable());
    while let Some(c) = chars.next() {
        match c {
            '\n' => line += 1,
            '/' if chars.peek() == Some(&'/') => {
                while chars.peek().is_some_and(|c| *c != '\n') {
                    chars.next();
                }
            }
            // A quote as one letter: '"'.
            '\'' => {
                let mut ahead = chars.clone();
                let one = ahead.next();
                if one == Some('\\') {
                    ahead.next();
                }
                if one == Some('"') || ahead.next() == Some('\'') && one == Some('\\') {
                    chars = ahead;
                }
            }
            '"' => {
                let (began, mut text) = (line, String::new());
                while let Some(c) = chars.next().filter(|c| *c != '"') {
                    line += usize::from(c == '\n');
                    match c {
                        '\\' => {
                            // A line that goes on in the next one, or a sign.
                            let next = chars.next();
                            line += usize::from(next == Some('\n'));
                            text.push(' ');
                        }
                        c => text.push(c),
                    }
                }
                found.push((began, text.to_lowercase()));
            }
            _ => {}
        }
    }
    found
}

fn says_now(text: &str) -> bool {
    WORDS.iter().any(|word| {
        text.match_indices(word).any(|(at, _)| {
            let is_letter = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '-');
            !is_letter(text[..at].chars().next_back()) && !is_letter(text[at + word.len()..].chars().next())
        })
    })
}

/// What is wrong in one file, by line.
fn faults(name: &str, source: &str) -> Vec<String> {
    // Its tests stand at the end. A part that only tests use may stand anywhere, and is read too.
    let end = source.find("\nmod tests {").map_or(source.len(), |at| at + 1);
    let source = &source[..end];
    let lines: Vec<&str> = source.lines().collect();
    let has_reason = |n: usize, reason: &str| n > 0 && lines[n - 1].trim_start().starts_with(reason);
    let mut found = Vec::new();
    let mut say = |n: usize, what: &str| found.push(format!("{name}:{}: {what}: {}", n + 1, lines[n].trim()));
    for (n, text) in texts(source) {
        if says_now(&text) && !has_reason(n, NOW) {
            say(
                n,
                "a text says \"now\" by hand; take `when`, or write the reason above it (`// now: ...`)",
            );
        }
    }
    for (n, line) in lines.iter().enumerate().filter(|(_, line)| !line.trim_start().starts_with("//")) {
        let has = |all: &[&str]| all.iter().any(|one| line.contains(one));
        if has(&CLOCKS) && name.starts_with("pages/") {
            say(n, "a page reads the clock; take `Standing::time` while it is drawn");
        }
        if has(&LOOKS) && !LOOKERS.contains(&name) {
            say(n, "this looks into the state of a value; draw it with `data::all(...)`");
        }
        if has(&PLAIN) && !has_reason(n, AT_ONCE) {
            say(
                n,
                "this takes a value without its time; write above it what becomes of it at once (`// at once: ...`)",
            );
        }
    }
    found
}

/// The files of the program below `folder`, without its tests, each with its name and what stands in it.
pub(crate) fn sources(folder: &Path, within: &str, found: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = format!("{within}{}", path.file_name().unwrap().to_str().unwrap());
        // This folder makes the states.
        if path.is_dir() && name != "data" {
            sources(&path, &format!("{name}/"), found);
        } else if name.ends_with(".rs") && !name.ends_with("tests.rs") && name != "testrig.rs" {
            found.push((name, std::fs::read_to_string(&path).unwrap()));
        }
    }
}

#[test]
fn each_fault_is_found_when_it_is_there() {
    let count = |source: &str| faults("pages/made.rs", source).len();
    assert_eq!(count("let a = \"Now: 8 GB\";"), 1);
    assert_eq!(count("let a = \"No process is using the GPU right now\";"), 1);
    assert_eq!(count("let a = format!(\"{x} CURRENTLY\");"), 1);
    assert_eq!(count("let a = \"Measured just now\";"), 1, "kept, it gets old");
    assert_eq!(count("let a = \"It is not known, and Nowhere\";"), 0);
    assert_eq!(count("// \"now\" in a comment\nlet now = 1; // \"now\""), 0);
    assert_eq!(count("// now: a button.\nlet a = \"Scan now\";"), 0);
    // Over two lines, and after signs that look like the beginning of a text.
    assert_eq!(count("let a = \"Dyno uses \\\n    8 GB now.\";"), 1);
    assert_eq!(count("let a = \"Dyno uses\n8 GB now.\";"), 1);
    assert_eq!(count("let a = ['\"', '\\'', '\\\\']; let now = \"\";"), 0);
    assert_eq!(count("let a = \"\\\"\"; let now = \"x\";"), 0);
    assert_eq!(count("fn a<'a>(b: &'a str) { \"now\" }"), 1);
    // In a dialog, below a part for tests, and below the name of a file with tests.
    let hidden = "#[cfg(test)]\nimpl A {}\n\n#[cfg(test)]\nmod tests;\n\nlet a = \"Now: 8 GB\";\n";
    assert_eq!(faults("dialogs/made.rs", hidden).len(), 1);
    assert_eq!(count("let a = 1;\n#[cfg(test)]\nmod tests {\n    let a = \"now\";\n}"), 0);
    assert_eq!(count("let at = jiff::Timestamp::now();"), 1);
    for looks in LOOKS {
        assert_eq!(count(&format!("    {looks}value")), 1, "{looks}");
        assert_eq!(faults(LOOKERS[0], &format!("    {looks}value")).len(), 0, "{looks}");
    }
    assert_eq!(count("let all = answer.await.into_result();"), 1);
    assert_eq!(
        count("// at once: it goes to the clipboard.\nlet all = answer.await.into_result();"),
        0
    );
}

#[test]
fn no_window_says_now_by_hand_reads_the_clock_or_goes_around_a_state() {
    let mut all = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), "", &mut all);
    assert!(all.len() > 40, "{} files are too few", all.len());
    let found: Vec<_> = all.iter().flat_map(|(name, source)| faults(name, source)).collect();
    assert!(found.is_empty(), "{}", found.join("\n"));
    for name in LOOKERS {
        assert!(all.iter().any(|(n, _)| n == name), "{name} is gone, and leaves the list");
    }
}
