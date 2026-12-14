//! A test whose verdict depends on how a loaded machine schedules a thread or process against a real-time window (ER-12, user decisions
//! 358, 363 and 392): the scan that finds them, report-only.
//!
//! The class (ER-21): `paddock-ipc` `endings::log` ran a real writer thread against a real 50 ms quiet window and failed once at machine load
//! about 40; `debrief` `config_store`'s debounce test let a real 50 ms timer race five `schedule` calls; a read limit of 500 ms stood beside a
//! 40 ms drip. The sweep of 2026-12-13 (docs/testing/real-time-windows.md) read the sites by hand; this scan makes it re-runnable.
//!
//! What it flags: a `#[test]` (or `#[tokio::test]`) function that has **all** of
//! - a thread or a process: `thread::spawn`, `thread::scope`, `.spawn(`, `Command::new`, `spawn_blocking`, `tokio::spawn`, a listener;
//! - a short real-time literal: `Duration::from_millis(n)` with n under 1000, or `from_secs(0)` / `from_secs(1)`;
//! - a real wait: `thread::sleep`, `recv_timeout`, `wait_timeout`, a socket timeout, `wait_settled`, `wait_for_*`, `.elapsed()`, `timeout(`, `park_timeout`,
//!
//! and **none** of
//! - a clock the test moves (`ManualClock`, `FakeClock`, `MockClock`, `clock.advance`, `tokio::time::pause`);
//! - the waiver `// clock: <why>` anywhere in the function (a true hang guard, a poll interval, a negative window with no event to show it).
//!
//! What it does not see (the heuristic is lexical): a window that sits in a helper the test calls, a literal built from a constant, a test in
//! a macro. It finds candidates to read, not verdicts. The live test is blocking for a site that is not in the register
//! (`real_time_windows_allow.txt`, user decision 395; it was report-only until the 2026-12-13 sweep had read every site it lists). It also fails
//! when it read too few files, so a scan that sees nothing cannot pass (ER-33).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use regex::Regex;
use std::path::{Path, PathBuf};

/// The waiver, with the reason after it.
const WAIVER: &str = "// clock:";

/// The folders of the repository the scan reads.
const ROOTS: [&str; 3] = ["crates", "tools", "apps"];

/// Folders that are not source: build output and installed packages.
const SKIP: [&str; 4] = ["target", "node_modules", ".git", "dist"];

/// One flagged test function.
#[derive(Debug, PartialEq, Eq)]
struct Site {
    /// 1-based line of the `#[test]` attribute.
    line: usize,
    name: String,
}

/// The byte just after the `}` that closes the `{` at `open`: strings, raw strings, characters and comments are skipped.
fn block_end(text: &str, open: usize) -> usize {
    let b = text.as_bytes();
    let (mut depth, mut i) = (0usize, open);
    while i < b.len() {
        match b[i] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            b'"' => {
                // A raw string `r#"..."#` has as many `#` after the closing quote as before the opening one.
                let hashes = b[..i].iter().rev().take_while(|c| **c == b'#').count();
                let raw = b[..i - hashes].last() == Some(&b'r');
                i += 1;
                while i < b.len() {
                    if !raw && b[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if b[i] == b'"' && b[i + 1..].iter().take_while(|c| **c == b'#').count() >= hashes {
                        i += hashes;
                        break;
                    }
                    i += 1;
                }
            }
            b'\'' if i + 2 < b.len() && (b[i + 2] == b'\'' || (b[i + 1] == b'\\' && i + 3 < b.len() && b[i + 3] == b'\'')) => {
                i += if b[i + 1] == b'\\' { 3 } else { 2 };
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    text.len()
}

/// The test functions of `text` that depend on a real-time window and carry no waiver.
fn window_sites(text: &str) -> Vec<Site> {
    let test_fn = Regex::new(r"#\[(?:tokio::)?test[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*(?:async\s+)?fn\s+(\w+)").unwrap();
    let spawn =
        Regex::new(r"thread::spawn|thread::scope|\.spawn\(|Command::new|spawn_blocking|tokio::spawn|TcpListener|UnixListener").unwrap();
    let short = Regex::new(r"from_millis\(\s*\d{1,3}\s*\)|from_secs\(\s*[01]\s*\)").unwrap();
    let wait = Regex::new(
        r"thread::sleep|recv_timeout|wait_timeout|set_read_timeout|set_write_timeout|wait_settled|\.elapsed\(\)|timeout\(|park_timeout|wait_for_",
    )
    .unwrap();
    let fake = Regex::new(r"ManualClock|FakeClock|MockClock|clock\.advance|tokio::time::pause").unwrap();
    let mut out = Vec::new();
    for m in test_fn.captures_iter(text) {
        let whole = m.get(0).unwrap();
        let Some(rel) = text[whole.end()..].find('{') else { continue };
        let open = whole.end() + rel;
        let body = &text[open..block_end(text, open)];
        if spawn.is_match(body) && short.is_match(body) && wait.is_match(body) && !fake.is_match(body) && !body.contains(WAIVER) {
            out.push(Site {
                line: text[..whole.start()].bytes().filter(|c| *c == b'\n').count() + 1,
                name: m[1].to_string(),
            });
        }
    }
    out
}

/// The `.rs` files under `dir`, sorted, without build output.
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = read.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for p in entries {
        let skipped = p.file_name().and_then(|n| n.to_str()).is_some_and(|n| SKIP.contains(&n));
        if skipped {
            continue;
        }
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

/// `(file, site)` of every flagged function under the [`ROOTS`] of `repo`, files relative to it, and how many files were read.
fn scan(repo: &Path) -> (Vec<(String, Site)>, usize) {
    let mut files = Vec::new();
    for r in ROOTS {
        rust_files(&repo.join(r), &mut files);
    }
    let mut out = Vec::new();
    let mut read = 0;
    for f in &files {
        let Ok(text) = std::fs::read_to_string(f) else { continue };
        read += 1;
        // This file's own samples are the text it must flag.
        if f.ends_with("test_time_windows.rs") {
            continue;
        }
        for s in window_sites(&text) {
            out.push((paddock_testkit::path::text(f.strip_prefix(repo).unwrap()), s));
        }
    }
    (out, read)
}

/// The planted cases: the shape that failed (a real writer thread, a short real window, a wait) is found, and each way out of it is not.
#[test]
fn a_planted_real_window_is_found_and_each_way_out_is_not() {
    let window = "
#[test]
fn a_writer_that_never_goes_quiet() {
    let t = std::thread::spawn(move || loop { w.push(1); });
    let r = log.wait_settled(0, 1, Duration::from_millis(300), Duration::from_millis(50));
    assert_eq!(r, Settled::NeverQuiet);
}
";
    assert_eq!(
        window_sites(window),
        [Site {
            line: 2,
            name: "a_writer_that_never_goes_quiet".to_string()
        }]
    );
    // An async test and an attribute between `#[test]` and `fn` are read too.
    let tokio = "#[tokio::test]\n#[ignore]\nasync fn a() { tokio::spawn(f()); tokio::time::sleep(x); let _ = Duration::from_millis(10); let _ = t.elapsed(); }\n";
    assert_eq!(window_sites(tokio).len(), 1, "{:?}", window_sites(tokio));
    // The ways out: a clock the test moves, the waiver with a reason, no spawn, no short literal, no wait.
    let ways_out = [
        "#[test]\nfn a() { let c = ManualClock::new(); std::thread::spawn(f); thread::sleep(Duration::from_millis(5)); }\n",
        "#[test]\nfn a() {\n    // clock: a poll interval, the wait is on an event\n    std::thread::spawn(f); thread::sleep(Duration::from_millis(5));\n}\n",
        "#[test]\nfn a() { thread::sleep(Duration::from_millis(5)); }\n",
        "#[test]\nfn a() { std::thread::spawn(f); thread::sleep(Duration::from_secs(30)); }\n",
        "#[test]\nfn a() { std::thread::spawn(f); let _ = Duration::from_millis(5); }\n",
    ];
    for text in ways_out {
        assert!(window_sites(text).is_empty(), "flagged: {text}");
    }
    // Braces in strings, raw strings, characters and comments do not end the function early.
    let tricky = "#[test]\nfn a() {\n    let s = \"}\"; let r = r#\"}\"#; let c = '}'; // }\n    std::thread::spawn(f); thread::sleep(Duration::from_millis(5));\n}\n";
    assert_eq!(window_sites(tricky).len(), 1, "{:?}", window_sites(tricky));
    // The next function is its own: a flagged one does not make its neighbour flagged.
    let two = "#[test]\nfn a() { std::thread::spawn(f); thread::sleep(Duration::from_millis(5)); }\n#[test]\nfn b() { assert!(true); }\n";
    assert_eq!(window_sites(two).iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["a"]);
}

/// ER-33, the positive control: a planted file in a fixture tree is found by the tree scan, a waived one is not, and a tree with nothing to
/// read reads no files (the live test refuses that), so a scan that is blind cannot pass.
#[test]
fn the_tree_scan_sees_a_planted_window_and_counts_what_it_read() {
    let d = tempfile::tempdir().unwrap();
    let put = |rel: &str, text: &str| {
        let to = d.path().join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    };
    put(
        "crates/a/src/lib.rs",
        "#[test]\nfn flaky() { std::thread::spawn(f); thread::sleep(Duration::from_millis(5)); }\n",
    );
    put(
        "tools/b/src/lib.rs",
        "#[test]\nfn waived() { // clock: only a poll\n std::thread::spawn(f); thread::sleep(Duration::from_millis(5)); }\n",
    );
    put(
        "apps/c/target/debug/build.rs",
        "#[test]\nfn built() { std::thread::spawn(f); thread::sleep(Duration::from_millis(5)); }\n",
    );
    let (found, read) = scan(d.path());
    assert_eq!(read, 2, "the build output is not read");
    assert_eq!(
        found,
        [(
            "crates/a/src/lib.rs".to_string(),
            Site {
                line: 1,
                name: "flaky".to_string()
            }
        )]
    );
    assert_eq!(scan(tempfile::tempdir().unwrap().path()).1, 0);
}

/// The register of the sites that exist today: one `file::test | reason` per line, comments with `#`. ER-46: it only ever shrinks.
const REGISTER: &str = "tools/paddock-dev/tests/it/real_time_windows_allow.txt";

/// `(key, reason)` of each entry: the key is `file::test`, the reason is what keeps the site until it is converted.
fn register(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| match l.split_once(" | ") {
            Some((k, why)) => (k.trim().to_string(), why.trim().to_string()),
            None => (l.to_string(), String::new()),
        })
        .collect()
}

/// The key a site has in the register: its file and its test name, never a line that moves.
fn key(file: &str, s: &Site) -> String {
    format!("{file}::{}", s.name)
}

/// The sort of finding the live tree gives: sites with no entry (new), entries with no site (stale), entries with no reason.
fn judge(found: &[(String, Site)], entries: &[(String, String)]) -> (Vec<String>, Vec<String>, Vec<String>) {
    let now: std::collections::BTreeSet<String> = found.iter().map(|(f, s)| key(f, s)).collect();
    let listed: std::collections::BTreeSet<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
    let new = now.iter().filter(|k| !listed.contains(k.as_str())).cloned().collect();
    let stale = entries.iter().filter(|(k, _)| !now.contains(k)).map(|(k, _)| k.clone()).collect();
    let no_reason = entries.iter().filter(|(_, why)| why.is_empty()).map(|(k, _)| k.clone()).collect();
    (new, stale, no_reason)
}

/// The judging is exact: a new site, a gone site and an entry without a reason are each found, and a listed site is quiet.
#[test]
fn the_register_finds_a_new_site_a_stale_entry_and_a_missing_reason() {
    let site = |name: &str| Site {
        line: 1,
        name: name.to_string(),
    };
    let found = vec![("a.rs".to_string(), site("listed")), ("b.rs".to_string(), site("brand_new"))];
    let entries = register("# comment\n\na.rs::listed | a hang guard\nc.rs::gone | was converted\nd.rs::bare\n");
    // d.rs::bare is stale too: nothing flags it. It is listed to show the missing reason is found on its own.
    let (new, stale, no_reason) = judge(&found, &entries);
    assert_eq!(new, ["b.rs::brand_new"]);
    assert_eq!(stale, ["c.rs::gone", "d.rs::bare"]);
    assert_eq!(no_reason, ["d.rs::bare"]);
    assert_eq!(
        judge(&found, &register("a.rs::listed | x\nb.rs::brand_new | y\n")),
        (vec![], vec![], vec![])
    );
}

/// The real tree, **blocking for a new site** (user decision 395; ER-41: it was report-only until the 2026-12-13 sweep read every
/// site, and no site is new now). A site not in [`REGISTER`] fails, naming the way out: a gate, an event, a clock the test moves, or a
/// `// clock: <why>` in the function. An entry whose site is gone fails too, so the register only shrinks; and it may not grow against
/// the merge base (ER-46), checked below. It also fails when the scan read too few files to mean anything (ER-33).
#[test]
fn live_real_time_windows_in_tests_are_only_the_registered_ones() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let (found, read) = scan(&repo);
    assert!(read > 1000, "the scan read only {read} files under {}", repo.display());
    let entries = register(&std::fs::read_to_string(repo.join(REGISTER)).unwrap());
    let (new, stale, no_reason) = judge(&found, &entries);
    for (file, s) in &found {
        if new.contains(&key(file, s)) {
            println!(
                "::error file={file},line={}::real-time window in test `{}`: a thread or process, a window under 1 s and a real wait; make it deterministic (`paddock_testkit::Gate`, an event, a clock the test moves) or mark it `{WAIVER} <why>` (docs/testing/real-time-windows.md)",
                s.line, s.name
            );
        }
    }
    println!(
        "real-time windows in tests: {} site(s) in {read} files, {} registered",
        found.len(),
        entries.len()
    );
    assert!(new.is_empty(), "new real-time windows in tests, not in {REGISTER}: {new:?}");
    assert!(stale.is_empty(), "these sites are gone; remove them from {REGISTER}: {stale:?}");
    assert!(no_reason.is_empty(), "every entry of {REGISTER} names why it stays: {no_reason:?}");
}

/// The key of the register's growth record in docs/gates.toml (`[[register_growth]] check = ...`; the reader takes any name).
const GROWTH_KEY: &str = "real_time_windows_allow";

/// ER-46: the register is compared with the merge base by the shared comparison; growth needs the user's record in docs/gates.toml
/// (`[[register_growth]]`, read by `paddock_approvals` as every growth check reads it; an agent never writes it, ER-39). A register the
/// base does not have yet has every entry as growth, so the change that creates it carries the user's record of its count and digest.
#[test]
fn the_register_does_not_grow_against_the_merge_base() {
    use paddock_dev::check::baseline::{Growth, growth};
    use paddock_dev::check::growth_approval;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let git = paddock_dev::git::Git::new(&root);
    let base_ref = std::env::var("PADDOCK_BASE_REF").ok().filter(|r| !r.is_empty()).unwrap_or_else(|| {
        git.text(&["merge-base", "HEAD", "origin/main"])
            .map(|t| t.trim().to_string())
            .ok()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "HEAD".into())
    });
    let current: Vec<String> = register(&std::fs::read_to_string(root.join(REGISTER)).unwrap())
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    let entries_of = |text: &str| Some(register(text).into_iter().map(|(k, _)| k).collect::<Vec<String>>());
    match growth(&root, &base_ref, REGISTER, &current, &entries_of, &|k: &String| k.clone(), None) {
        Growth::Unmeasured(why) => paddock_testkit::not_measured::record(
            env!("CARGO_PKG_NAME"),
            &format!(
                "the register's shrink-only rule ({REGISTER}) was not checked against {base_ref}: {}",
                why.reason()
            ),
            "fetch the target branch (`git fetch origin main`, full history) or set PADDOCK_BASE_REF",
        ),
        Growth::Added { added: 0, .. } => {}
        Growth::Added { base, added, fresh, .. } => {
            let gates = std::fs::read_to_string(root.join(growth_approval::REGISTER)).ok();
            let records = gates
                .as_deref()
                .and_then(|t| paddock_approvals::parse_gates(t).ok())
                .map(|g| g.growth)
                .unwrap_or_default();
            let verdict = paddock_approvals::judge_growth(&records, GROWTH_KEY, &fresh);
            // The stage policy every growth check shares: a missing record is a warning at a developer's push and an error at the member
            // gate and at landing; a record that does not match is an error at every stage.
            let stage = paddock_dev::check::growth_approval::stage_from_env(&|k| std::env::var(k).ok()).unwrap();
            let message = format!(
                "{REGISTER} grew against {base_ref} (merge base {base}): {added} entr{} not there; it may only shrink. Convert the test instead (`paddock_testkit::Gate`, an event, a clock), or the user records the growth in {}: {}",
                if added == 1 { "y is" } else { "ies are" },
                growth_approval::REGISTER,
                paddock_approvals::growth_line(GROWTH_KEY, &fresh)
            );
            match paddock_approvals::severity(stage, &verdict, true) {
                None => {}
                Some(paddock_approvals::Severity::Warning) => println!("::warning::{message}"),
                Some(paddock_approvals::Severity::Error) => panic!("{message}"),
            }
        }
    }
}

/// The approval path, by the reader the growth checks use: a user record with the count and digest of exactly the added entries approves
/// them; no record, a record for other entries and a record not by the user do not (so a new register with no approval fails).
#[test]
fn a_matching_user_record_approves_the_growth_and_nothing_else_does() {
    use paddock_approvals::{Verdict, growth_line, judge_growth, parse_gates};
    let added: Vec<String> = ["a.rs::one", "b.rs::two"].map(String::from).to_vec();
    let digest = growth_line(GROWTH_KEY, &added)
        .rsplit("digest = \"")
        .next()
        .unwrap()
        .trim_end_matches('"')
        .to_string();
    let record = |by: &str, count: usize, digest: &str| {
        format!(
            "[[register_growth]]\ncheck = \"{GROWTH_KEY}\"\nby = \"{by}\"\ndate = \"2026-12-13\"\ncount = {count}\ndigest = \"{digest}\"\n"
        )
    };
    let judge = |text: &str, added: &[String]| judge_growth(&parse_gates(text).unwrap().growth, GROWTH_KEY, added);
    assert_eq!(judge(&record("user", 2, &digest), &added), Verdict::Approved);
    assert!(
        matches!(judge("", &added), Verdict::Missing { .. }),
        "no record: the new register is refused"
    );
    let more: Vec<String> = ["a.rs::one", "b.rs::two", "c.rs::three"].map(String::from).to_vec();
    assert!(
        matches!(judge(&record("user", 2, &digest), &more), Verdict::Mismatch { .. }),
        "a record for other entries"
    );
    assert!(
        matches!(judge(&record("claude", 2, &digest), &added), Verdict::Mismatch { .. }),
        "an agent's record is not the user's"
    );
}
