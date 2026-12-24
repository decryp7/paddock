//! No recorded answer of the host steps or setup-rust holds a value of the machine that recorded it (ER-62, ER-21: the second time one
//! did, review of 921ee20ce7 P1-8; the first was the size of a compiled stand-in, P1-2). A golden is read on every OS: a size, an absolute
//! path of this machine, a key git writes only on some disks, a version of this toolchain or a time of the recording would be red on the
//! others. `host_steps.rs::tree` records only what the step under test wrote; this test is the net under it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

/// What each class of machine value looks like. A fixture's own value (a pin the test wrote, a name it chose) is none of these shapes.
const CLASSES: [(&str, &str); 7] = [
    ("a size of a file or a download", r"\b\d{3,} bytes\b|\bsize[= ]\d{4,}\b"),
    (
        "an absolute path of the machine",
        r#"(?:^|[\s"'=(:]|\\[nrt])(?:/Users/|/home/|/private/|/var/folders/|/tmp/|/Volumes/|/opt/homebrew|[A-Za-z]:[\\/])"#,
    ),
    ("a config key git writes only on some disks", r"ignorecase|precomposeunicode"),
    (
        "a version of the toolchain or the system",
        r"(?i)\brustc \d|\bcargo \d+\.\d|git version \d|\bDarwin \d|\bLinux \d+\.\d|\bmacOS \d|\bWindows \d+\.\d",
    ),
    ("a time of the recording", r"\b20\d\d-\d\d-\d\dT\d\d:\d\d|\b\d\d:\d\d:\d\d\b"),
    (
        "the cores or the memory of the machine",
        r"(?i)\b\d+ (?:cores|processors|CPUs)\b|\b\d{5,} Mi?B\b|\b\d+ Gi?B (?:of )?(?:memory|RAM)\b",
    ),
    ("a machine name of a local network", r"(?i)\b[a-z0-9-]+\.(?:local|lan|internal)\b"),
];

/// The fixtures' own values, named once: the size of the files named `blob` that the prune tests make, and the volume the boot-volume tests give
/// their stand-in `diskutil`. Only this text is the test's input; the rest of its line is read like any other.
const FIXTURE_TEXT: &str = r#"/blob \\*"\d+ bytes\\*"|/Volumes/Ext Disk"#;

/// The class names that match `text`, without the fixtures' own text.
fn found(text: &str) -> Vec<&'static str> {
    let text = regex::Regex::new(FIXTURE_TEXT).unwrap().replace_all(text, "<FIXTURE>");
    CLASSES
        .iter()
        .filter(|(_, re)| regex::Regex::new(re).unwrap().is_match(&text))
        .map(|(name, _)| *name)
        .collect()
}

fn goldens() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let mut out = Vec::new();
    for folder in ["host-steps", "setup-rust"] {
        for e in std::fs::read_dir(root.join(folder)).unwrap().flatten() {
            let p = e.path();
            out.push((
                format!("{folder}/{}", e.file_name().to_string_lossy()),
                std::fs::read_to_string(&p).unwrap(),
            ));
        }
    }
    out
}

#[test]
fn no_recorded_answer_holds_a_value_of_the_machine_that_recorded_it() {
    let all = goldens();
    assert!(all.len() > 40, "a positive control: the folders are read ({} files)", all.len());
    let bad: Vec<String> = all
        .iter()
        .filter_map(|(name, text)| {
            let hits = found(text);
            (!hits.is_empty()).then(|| format!("{name}: {}", hits.join(", ")))
        })
        .collect();
    assert!(
        bad.is_empty(),
        "recorded answers with machine values (record what the step wrote, not the machine's): {bad:#?}"
    );
}

#[test]
fn the_scan_sees_each_class_it_names() {
    // Positive controls (ER-33): a line of each class goes red; a fixture's own value does not.
    let cases = [
        (
            r#""f origin.git/config \"... ignorecase = true\"""#,
            "a config key git writes only on some disks",
        ),
        ("hash 1197968 bytes", "a size of a file or a download"),
        (r#"  "l link -> /Users/someone/x""#, "an absolute path of the machine"),
        ("rustc 1.100.0 (abc)", "a version of the toolchain or the system"),
        ("at 2026-12-24T10:05:58Z", "a time of the recording"),
        ("host box.local", "a machine name of a local network"),
        ("load 3.1 of 14 cores, 65536 MB", "the cores or the memory of the machine"),
        // Where a path or a value can stand: after a line end written as `\n`, after a colon, and beside a fixture's own text.
        (r#"stdout: "a: done\n/Users/bob/x: denied""#, "an absolute path of the machine"),
        ("PATH=/usr/bin:/opt/homebrew/bin", "an absolute path of the machine"),
        (
            r#""f a/blob \"512000 bytes\"" "l b -> /Users/bob/x""#,
            "an absolute path of the machine",
        ),
        (
            r#""f a/blob \"512000 bytes\"" "f b/tool \"1197968 bytes\"""#,
            "a size of a file or a download",
        ),
        (
            "diskutil info -plist /Volumes/Ext Disk failed: git version 2.50",
            "a version of the toolchain or the system",
        ),
    ];
    for (line, class) in cases {
        assert!(found(line).contains(&class), "{line} is not seen as {class}");
    }
    assert!(
        found(r#"f home/x/incremental/blob "3072000 bytes""#).is_empty(),
        "the prune tests' own blob is a fixture"
    );
    assert!(
        found(r#""d work/abc" "cargo-nextest 0.9.149" "<ROOT>/home" "in 1 s""#).is_empty(),
        "a fixture's own values are fine"
    );
}
