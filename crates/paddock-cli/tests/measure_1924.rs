//! Measurement for roadmap 1924, never to land: does one Clippy pass with both ban lists give what the two passes give?
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::disallowed_methods,
    missing_docs
)]
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

const FOUR: [&str; 4] = ["unwrap_or", "unwrap_or_default", "is_ok_and", "map_or"];
const FORCE: &[&str] = &["--force-warn", "clippy::disallowed_methods"];

/// code, message, place.
type Find = (String, String, String);

struct Out {
    secs: f64,
    ok: bool,
    finds: BTreeSet<Find>,
    levels: BTreeMap<String, usize>,
    roots: usize,
    fresh: usize,
    tail: String,
}

fn is_four((code, text, _): &Find) -> bool {
    code == "clippy::disallowed_methods"
        && FOUR
            .iter()
            .any(|m| text.contains(&format!("result::Result::{m}`")))
}

struct Run<'a> {
    cwd: &'a Path,
    manifest: PathBuf,
    target: PathBuf,
    conf: Option<&'a Path>,
    scope: &'a [&'a str],
    lints: Vec<&'a str>,
}

fn go(name: &str, r: &Run) -> Out {
    let mut c = Command::new("cargo");
    c.arg("clippy")
        .arg("--manifest-path")
        .arg(&r.manifest)
        .arg("--target-dir")
        .arg(&r.target);
    c.args(r.scope)
        .arg("--message-format=json")
        .arg("--")
        .args(&r.lints)
        .current_dir(r.cwd);
    for (key, _) in std::env::vars_os() {
        let k = key.to_string_lossy().into_owned();
        if k.starts_with("NEXTEST")
            || k.starts_with("CARGO_PKG_")
            || k.starts_with("CARGO_BIN_EXE")
            || k.starts_with("CARGO_MANIFEST")
        {
            c.env_remove(&key);
        }
    }
    c.env_remove("CARGO_TARGET_TMPDIR")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR");
    match r.conf {
        Some(dir) => c.env("CLIPPY_CONF_DIR", dir),
        None => c.env_remove("CLIPPY_CONF_DIR"),
    };
    let begin = Instant::now();
    let out = c.output().unwrap();
    let secs = begin.elapsed().as_secs_f64();
    let (mut finds, mut levels, mut roots, mut fresh) = (BTreeSet::new(), BTreeMap::new(), 0, 0);
    for line in String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.starts_with('{'))
    {
        let m: Value = serde_json::from_str(line).unwrap();
        match m["reason"].as_str() {
            Some("compiler-artifact") => {
                roots += 1;
                fresh += usize::from(m["fresh"] == true);
            }
            Some("compiler-message") => {
                let m = &m["message"];
                if m["code"]["code"] == "clippy::disallowed_methods"
                    && r.manifest.to_string_lossy().contains("planted")
                {
                    println!(
                        "NOTE {} {} {:?}",
                        m["level"],
                        m["spans"][0]["line_start"],
                        m["children"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|c| c["message"].to_string())
                            .collect::<Vec<_>>()
                    );
                }
                let place = m["spans"]
                    .as_array()
                    .and_then(|s| s.iter().find(|s| s["is_primary"] == true))
                    .map(|s| {
                        format!(
                            "{}:{}:{}",
                            s["file_name"].as_str().unwrap().replace('\\', "/"),
                            s["line_start"],
                            s["column_start"]
                        )
                    });
                let Some(place) = place else { continue };
                *levels
                    .entry(m["level"].as_str().unwrap().to_owned())
                    .or_insert(0) += 1;
                let code = m["code"]["code"].as_str().unwrap_or("none").to_owned();
                finds.insert((code, m["message"].as_str().unwrap().to_owned(), place));
            }
            _ => {}
        }
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let mut tail: Vec<&str> = err
        .lines()
        .filter(|l| l.contains("error") || l.contains("Finished"))
        .rev()
        .take(4)
        .collect();
    tail.reverse();
    let out = Out {
        secs,
        ok: out.status.success(),
        finds,
        levels,
        roots,
        fresh,
        tail: tail.join(" | "),
    };
    println!(
        "RUN {name}: {:.1} s, ok {}, finds {} (four {}), levels {:?}, units {} fresh {}; {}",
        out.secs,
        out.ok,
        out.finds.len(),
        out.finds.iter().filter(|f| is_four(f)).count(),
        out.levels,
        out.roots,
        out.fresh,
        out.tail
    );
    out
}

fn show(name: &str, finds: &[&Find]) {
    println!("SET {name}: {}", finds.len());
    let mut whole = String::new();
    for (code, text, place) in finds {
        writeln!(whole, "{code}\t{place}\t{text}").unwrap();
    }
    for line in whole.lines().take(150) {
        println!("  {line}");
    }
    if let Some(dir) = std::env::var_os("PADDOCK_NOT_MEASURED_FILE")
        .map(PathBuf::from)
        .and_then(|f| f.parent().map(Path::to_path_buf))
    {
        std::fs::write(
            dir.join(format!("1924 {name}.txt").replace(['/', ' '], "-")),
            whole,
        )
        .unwrap();
    }
}

fn minus<'a>(
    a: &'a BTreeSet<Find>,
    b: &BTreeSet<Find>,
    keep: impl Fn(&Find) -> bool,
) -> Vec<&'a Find> {
    a.iter().filter(|f| keep(f) && !b.contains(f)).collect()
}

fn scratch(name: &str) -> PathBuf {
    let base = std::env::var_os("RUNNER_TEMP")
        .map_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")), PathBuf::from);
    let dir = base.join(format!("m1924-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn configurations(root: &Path, ws: &Path) -> (PathBuf, PathBuf) {
    let entries: String = FOUR
        .iter()
        .map(|m| format!("    {{ path = \"core::result::Result::{m}\" }},\n"))
        .collect();
    let ordinary = std::fs::read_to_string(ws.join("clippy.toml")).unwrap();
    let (head, rest) = ordinary
        .split_once("disallowed-methods = [\n")
        .expect("the list of bans");
    let (own, merged) = (root.join("own"), root.join("merged"));
    for (dir, text) in [
        (&own, format!("disallowed-methods = [\n{entries}]\n")),
        (
            &merged,
            format!("{head}disallowed-methods = [\n{entries}{rest}"),
        ),
    ] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("clippy.toml"), text).unwrap();
    }
    (own, merged)
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .to_path_buf()
}

fn real(ws: &str, all: &'static [&'static str], edit: &str) {
    let root = scratch(&ws.replace('/', "-"));
    let cwd = repo().join(ws);
    let (own, merged) = configurations(&root, &cwd);
    let dropped: &[&str] = &[
        "--workspace",
        "--lib",
        "--bins",
        "--all-features",
        "--locked",
    ];
    let forced = || [&["--cap-lints", "warn"][..], FORCE].concat();
    let target = |n: &str| root.join(n);
    let run = |name: &str, folder: &str, conf: Option<&Path>, scope: &[&str], lints: Vec<&str>| {
        go(
            &format!("{ws} {name}"),
            &Run {
                cwd: &cwd,
                manifest: cwd.join("Cargo.toml"),
                target: target(folder),
                conf,
                scope,
                lints,
            },
        )
    };
    let one = |name: &str| run(&format!("{name} ONE"), "t3", Some(&merged), all, forced());
    let ord = |name: &str| {
        run(
            &format!("{name} ORDINARY"),
            "t1",
            None,
            all,
            vec!["-D", "warnings"],
        )
    };
    let own_lints = || [&["--cap-lints", "warn", "-A", "clippy::all"][..], FORCE].concat();
    let two = |name: &str, folder: &str| {
        run(
            &format!("{name} DROPPED in {folder}"),
            folder,
            Some(&own),
            dropped,
            own_lints(),
        )
    };

    one("cold 1");
    ord("cold 1");
    two("cold 1", "t2");
    for t in ["t1", "t2", "t3"] {
        std::fs::remove_dir_all(target(t)).unwrap();
    }
    let a = one("cold 2");
    let o = ord("cold 2");
    two("cold 2, dependencies shared with ORDINARY", "t1");
    let d = two("cold 2", "t2");
    ord("again after sharing");
    one("unchanged");
    ord("unchanged");
    two("unchanged", "t2");
    let file = repo().join(edit);
    let before = std::fs::read(&file).unwrap();
    std::fs::write(&file, [&before[..], b"\n// measured\n"].concat()).unwrap();
    one("changed");
    ord("changed");
    two("changed", "t2");
    std::fs::write(&file, [&before[..], b"\n// measured again\n"].concat()).unwrap();
    let begin = Instant::now();
    std::thread::scope(|s| {
        s.spawn(|| ord("changed, both at once"));
        s.spawn(|| two("changed, both at once", "t2"));
    });
    println!(
        "RUN {ws} changed, both at once, together: {:.1} s",
        begin.elapsed().as_secs_f64()
    );
    std::fs::write(&file, before).unwrap();

    let b = run(
        "sets PLAIN",
        "t3",
        Some(&merged),
        all,
        vec!["--cap-lints", "warn"],
    );
    let strong = || {
        vec![
            "--cap-lints",
            "warn",
            "--force-warn",
            "clippy::all",
            "--force-warn",
            "clippy::pedantic",
        ]
    };
    let os = run("sets STRONG ordinary list", "t1", None, all, strong());
    let ms = run(
        "sets STRONG merged list",
        "t3",
        Some(&merged),
        all,
        strong(),
    );

    let any = |_: &Find| true;
    let not_four = |f: &Find| !is_four(f);
    println!("SET {ws} the find by type: {}", d.finds.len());
    show(
        &format!("{ws} LOST by type in ONE forced"),
        &minus(&d.finds, &a.finds, any),
    );
    show(
        &format!("{ws} HIDDEN by type in ONE plain"),
        &minus(&d.finds, &b.finds, any),
    );
    println!(
        "SET {ws} more of the four in ONE forced (tests): {}",
        minus(&a.finds, &d.finds, is_four).len()
    );
    println!(
        "SET {ws} the four in ONE forced but not plain, tests too: {}",
        minus(&a.finds, &b.finds, is_four).len()
    );
    show(
        &format!("{ws} LOST ordinary in ONE forced"),
        &minus(&o.finds, &a.finds, any),
    );
    show(
        &format!("{ws} NEW other in ONE forced"),
        &minus(&a.finds, &o.finds, not_four),
    );
    show(
        &format!("{ws} LOST ordinary in ONE plain"),
        &minus(&o.finds, &b.finds, any),
    );
    show(
        &format!("{ws} NEW other in ONE plain"),
        &minus(&b.finds, &o.finds, not_four),
    );
    println!(
        "SET {ws} STRONG: ordinary {}, merged {}",
        os.finds.len(),
        ms.finds.len()
    );
    show(
        &format!("{ws} STRONG lost by the merged list"),
        &minus(&os.finds, &ms.finds, any),
    );
    show(
        &format!("{ws} STRONG new by the merged list"),
        &minus(&ms.finds, &os.finds, not_four),
    );
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        !d.finds.is_empty() && !os.finds.is_empty(),
        "nothing was looked at"
    );
}

#[test]
fn one_clippy_crates() {
    real(
        "crates",
        &["--workspace", "--all-targets", "--all-features"],
        "crates/paddock-env/src/lib.rs",
    );
}

#[test]
fn one_clippy_tool() {
    real(
        "tools/paddock-dev",
        &["--all-targets", "--locked"],
        "tools/paddock-dev/src/lib.rs",
    );
}

const PLANTED: &str = r##"#![allow(missing_docs)]
use std::path::Path;
pub type Alias = Result<u8, String>;
pub fn plain(r: Result<u8, String>) -> u8 { r.unwrap_or(1) } //~ four: unwrap_or
pub fn default(r: Result<u8, String>) -> u8 { r.unwrap_or_default() } //~ four: unwrap_or_default
pub fn is_ok_and(r: Result<u8, String>) -> bool { r.is_ok_and(|n| n > 1) } //~ four: is_ok_and
pub fn map_or(r: Result<u8, String>) -> u8 { r.map_or(1, |n| n) } //~ four: map_or
pub fn alias(r: Alias) -> u8 { r.unwrap_or(1) } //~ four: a type alias
pub fn io(p: &Path) -> u64 { p.metadata().map_or(0, |m| m.len()) } //~ four: io::Result, inferred
pub fn generic<T: Default, E>(r: Result<T, E>) -> T { r.unwrap_or_default() } //~ four: generic
pub fn path(r: Alias) -> u8 { Result::unwrap_or(r, 1) } //~ four: called by its path
pub fn value(all: Vec<Alias>) -> Vec<u8> { all.into_iter().map(Result::unwrap_or_default).collect() } //~ four: passed as a value
pub fn closure(all: &[&str]) -> usize { all.iter().filter(|t| t.parse::<u8>().is_ok_and(|n| n > 1)).count() } //~ four: in a closure
pub trait Look { type Error; fn look(&self) -> Result<u8, Self::Error>; }
pub fn associated<L: Look>(l: &L) -> u8 { l.look().unwrap_or(1) } //~ four: an associated type
macro_rules! or_one { ($r:expr) => { $r.unwrap_or(1) } } //~ four: written by a macro (its text)
pub fn by_macro(r: Alias) -> u8 { or_one!(r) } //~ four: written by a macro (its call)
#[cfg(windows)]
pub fn os(r: Alias) -> u8 { r.unwrap_or(1) } //~ four: Windows only
#[cfg(unix)]
pub fn os(r: Alias) -> u8 { r.unwrap_or(1) } //~ four: Unix only
#[allow(clippy::disallowed_methods)]
pub fn below_allow(r: Alias) -> u8 { r.unwrap_or(1) } //~ four: below an allow
#[expect(clippy::disallowed_methods, reason = "the ban of canonicalize")]
pub fn below_expect(r: Alias) -> u8 { let _p = std::fs::canonicalize("."); r.unwrap_or(1) } //~ both: below an expect that a ban needs
#[expect(clippy::disallowed_methods, reason = "the ban is gone")] //~ ordinary: an expect that nothing needs, over one of the four
pub fn stale_expect(r: Alias) -> u8 { r.unwrap_or(1) } //~ four: below that expect
#[expect(clippy::disallowed_methods, reason = "the ban is gone")] //~ ordinary: an expect that nothing needs
pub fn stale_expect_alone() -> u8 { 1 }
pub fn option(r: Option<u8>) -> u8 { r.unwrap_or(1) + r.unwrap_or_default() + r.map_or(1, |n| n) } //~ nothing: an Option
pub fn ban() { let _p = std::fs::canonicalize("."); } //~ ordinary: a ban
#[allow(clippy::disallowed_methods)]
pub fn ban_allowed() { let _p = std::fs::canonicalize("."); } //~ nothing: a ban below an allow
#[expect(clippy::disallowed_methods, reason = "measured")]
pub fn ban_expected() { let _p = std::fs::canonicalize("."); } //~ nothing: a ban below an expect
pub fn needless() -> u8 { return 1; } //~ ordinary: a lint of Clippy
pub fn unused() { let never = 1; } //~ ordinary: a warning of rustc
pub fn both(p: &Path) -> bool { p.canonicalize().is_ok_and(|p| p.is_absolute()) } //~ both: a ban and one of the four in one line
#[cfg(test)]
mod tests {
    #[test]
    fn t() { assert_eq!("1".parse::<u8>().unwrap_or(2), 1); } //~ test: one of the four
    #[test]
    fn b() { let _p = std::fs::canonicalize("."); } //~ ordinary: a ban in a test
}
"##;

#[test]
fn one_clippy_planted() {
    let root = scratch("planted");
    let ws = repo().join("crates");
    let (own, merged) = configurations(&root, &ws);
    let krate = |name: &str, more: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2024\"\n{more}")
    };
    let files = [
        ("Cargo.toml", "[workspace]\nmembers = [\"p\", \"q\"]\nresolver = \"3\"\n".to_owned()),
        ("clippy.toml", std::fs::read_to_string(ws.join("clippy.toml")).unwrap()),
        ("p/Cargo.toml", krate("p", "")),
        ("p/src/lib.rs", PLANTED.to_owned()),
        ("p/build.rs", "fn main() { let _n = \"1\".parse::<u8>().unwrap_or(2); } //~ script: one of the four\n".to_owned()),
        ("p/tests/it.rs", "#[test]\nfn t() { let _p = std::fs::canonicalize(\".\"); } //~ ordinary: a ban in tests/\n".to_owned()),
        ("q/Cargo.toml", krate("q", "[dependencies]\np = { path = \"../p\" }\n")),
        ("q/src/main.rs", "fn main() { std::process::exit(p::map_or(p::Alias::Ok(1)).into()) }\nfn _f(r: p::Alias) -> u8 { r.unwrap_or(1) } //~ four: in a crate behind one with errors\nfn _b() { let _p = std::fs::canonicalize(\".\"); } //~ ordinary: a ban behind a crate with errors\n".to_owned()),
    ];
    for (file, text) in &files {
        let to = root.join("ws").join(file);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
    let all: &[&str] = &[
        "--workspace",
        "--all-targets",
        "--all-features",
        "--offline",
    ];
    let some: &[&str] = &[
        "--workspace",
        "--lib",
        "--bins",
        "--all-features",
        "--offline",
    ];
    let in_ws = root.join("ws");
    let run = |name: &str, conf: &Path, scope: &[&str], lints: &[&str]| {
        let r = Run {
            cwd: &ws,
            manifest: in_ws.join("Cargo.toml"),
            target: root.join(name),
            conf: Some(conf),
            scope,
            lints: lints.to_vec(),
        };
        go(&format!("planted {name}"), &r)
    };
    let runs = [
        ("ORD -D", run("ord-d", &in_ws, all, &["-D", "warnings"])),
        ("ORD", run("ord", &in_ws, all, &["--cap-lints", "warn"])),
        (
            "DROP",
            run(
                "drop",
                &own,
                some,
                &[
                    "--cap-lints",
                    "warn",
                    "-A",
                    "clippy::all",
                    "--force-warn",
                    "clippy::disallowed_methods",
                ],
            ),
        ),
        (
            "ONE -D",
            run(
                "one-d",
                &merged,
                all,
                &[
                    "-D",
                    "warnings",
                    "--force-warn",
                    "clippy::disallowed_methods",
                ],
            ),
        ),
        (
            "ONE",
            run(
                "one",
                &merged,
                all,
                &[
                    "--cap-lints",
                    "warn",
                    "--force-warn",
                    "clippy::disallowed_methods",
                ],
            ),
        ),
        (
            "PLAIN",
            run("plain", &merged, all, &["--cap-lints", "warn"]),
        ),
    ];
    println!(
        "TABLE (4 one of the four, b another ban, o another find; . nothing) {}",
        runs.each_ref().map(|(n, _)| *n).join(" | ")
    );
    for (file, text) in &files {
        for (n, line) in text.lines().enumerate() {
            let Some((_, case)) = line.split_once("//~ ") else {
                continue;
            };
            let cells = runs.each_ref().map(|(_, out)| {
                let mut cell: BTreeSet<&str> = BTreeSet::new();
                for f in &out.finds {
                    if f.2.ends_with(&format!(
                        "{file}:{}:{}",
                        n + 1,
                        f.2.rsplit(':').next().unwrap()
                    )) {
                        cell.insert(if is_four(f) {
                            "4"
                        } else if f.0 == "clippy::disallowed_methods" {
                            "b"
                        } else {
                            "o"
                        });
                    }
                }
                if cell.is_empty() {
                    ".".to_owned()
                } else {
                    cell.into_iter().collect::<String>()
                }
            });
            println!(
                "CASE {}  {case}",
                cells.map(|c| format!("{c:<3}")).join(" ")
            );
        }
    }
    for (name, out) in &runs {
        show(
            &format!("planted {name}"),
            &out.finds.iter().collect::<Vec<_>>(),
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}
