//! Shows that [`crate::fence::behind`] holds, before anything relies on it (roadmap 1116). No protection of the clean-up is taken out here.
//! It lives on a `measure/` branch, which never lands, and runs in the Linux CI container (`./dev ci run-test --os linux`).
//!
//! Each test makes folders of its own and tries every change three times: without the fence (all must work, else a refusal would prove
//! nothing), behind it inside the folder that stays open (all must work), and behind it outside (all must be refused, and the folder is the
//! same afterwards, byte for byte). Only made-up files are ever at stake; real folders are only asked, in a way that changes nothing.

// windows-twin: none: Landlock is a part of the Linux kernel
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

use crate::fence::behind;
use paddock_testkit::TestCommand;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Output;

/// Every change by the kernel's own call, on files of its own: `$1` is the folder at stake, `$2` the one that is open. A line for each: its name and
/// `ok`, or the number and the text of the error.
const TRIES: &str = r#"
use strict; use warnings; use Fcntl; use POSIX ();
my ($o, $i) = @ARGV; $| = 1;
sub try { my ($name, $did) = @_; my ($n, $t) = ($! + 0, "$!"); print $did ? "$name: ok\n" : "$name: $n $t\n"; }
sub add { my ($name, $path) = @_; my $ok = open(my $f, '>>', $path) && (print $f "changed") && close($f); try($name, $ok); }
{ my $ok = sysopen(my $f, "$o/new", O_WRONLY | O_CREAT | O_EXCL); try('make a file', $ok); }
add('write to a file', "$o/write");
{ my $ok = open(my $f, '>', "$o/cut-open"); try('open a file and cut it', $ok); }
try('cut a file by its path', truncate("$o/cut", 0));
try('delete a file', unlink("$o/delete"));
try('delete a file deeper down', unlink("$o/full/deep/file"));
try('delete a folder', rmdir("$o/empty"));
try('make a folder', mkdir("$o/made"));
try('rename a file', rename("$o/rename", "$o/renamed"));
try('rename a folder', rename("$o/folder", "$o/folder-2"));
try('rename over a file', rename("$o/over-a", "$o/over-b"));
try('move a file out of it', rename("$o/away", "$i/away"));
try('move a folder out of it', rename("$o/away-folder", "$i/away-folder"));
try('move a file into it', rename("$i/come", "$o/come"));
try('hard link into it', link("$i/link", "$o/link"));
try('hard link out of it', link("$o/linked", "$i/linked"));
try('make a link', symlink('nowhere', "$o/symlink"));
try('make a pipe', POSIX::mkfifo("$o/pipe", 0600));
add('write through a link', "$i/way");
add('write by a path with dots', "$i/../" . substr($o, rindex($o, '/') + 1) . "/dots");
{ chdir($o) or die "chdir: $!"; try('delete from inside it', unlink('relative')); }
print "end\n";
"#;
const TRIED: usize = 21;

/// What the kernel answers to a change that the fence refuses: no right (13), or another file system (18), as Landlock says for a move.
const REFUSED: [&str; 2] = ["13 ", "18 "];

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// Folders of one test, side by side: `open` is the one that a fence leaves open.
struct Place {
    _dir: tempfile::TempDir,
    base: PathBuf,
    open: PathBuf,
}

impl Place {
    fn new() -> Place {
        let dir = tempfile::tempdir().unwrap();
        let base = paddock_env::winpath::real(dir.path()).unwrap();
        let open = base.join("open");
        std::fs::create_dir(&open).unwrap();
        Place { _dir: dir, base, open }
    }

    /// A program with its home and temp folder in `open`.
    fn cmd(&self, program: impl AsRef<std::ffi::OsStr>) -> TestCommand {
        let mut c = TestCommand::new_in(program, &self.open.join("cmd"));
        c.current_dir(&self.open);
        c
    }

    fn run(&self, fenced: bool, cmd: &mut TestCommand) -> Output {
        let o = if fenced {
            behind(&self.open, || cmd.output()).1
        } else {
            cmd.output()
        };
        o.unwrap_or_else(|e| panic!("NOT MEASURED: {cmd:?}: {e}"))
    }

    /// The files that [`TRIES`] works on: `at` is at stake, `other` is the open one.
    fn victims(at: &Path, other: &Path) {
        for d in ["full/deep", "empty", "folder", "away-folder"] {
            std::fs::create_dir_all(at.join(d)).unwrap();
        }
        std::fs::create_dir_all(other).unwrap();
        for f in [
            "write",
            "cut-open",
            "cut",
            "delete",
            "full/deep/file",
            "rename",
            "folder/file",
            "over-a",
            "over-b",
            "away",
            "linked",
            "through",
            "dots",
            "relative",
        ] {
            std::fs::write(at.join(f), format!("whole {f}")).unwrap();
        }
        for f in ["come", "link"] {
            std::fs::write(other.join(f), "whole").unwrap();
        }
        std::os::unix::fs::symlink(at.join("through"), other.join("way")).unwrap();
    }
}

/// All that is in `dir`: kind, rights, size, time of the last change and the text of each file.
fn all_of(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut next = vec![dir.to_path_buf()];
    while let Some(p) = next.pop() {
        let m = std::fs::symlink_metadata(&p).unwrap();
        let held = if m.is_file() { std::fs::read(&p).unwrap() } else { Vec::new() };
        found.push(format!(
            "{} {:o} {} {}.{} {held:?}",
            p.display(),
            m.mode(),
            m.len(),
            m.mtime(),
            m.mtime_nsec()
        ));
        if m.is_dir() {
            next.extend(std::fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
        }
    }
    found.sort();
    found
}

/// The answers of [`TRIES`], one for each try. Fewer are an error: a try that did not run is no refusal.
fn answers(o: &Output) -> Vec<(String, String)> {
    let said = text(o);
    let lines: Vec<_> = said
        .lines()
        .filter_map(|l| l.split_once(": "))
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
    assert!(
        lines.len() == TRIED && said.lines().any(|l| l == "end"),
        "NOT MEASURED: not every change was tried:\n{said}"
    );
    lines
}

#[test]
fn every_change_outside_is_refused_and_inside_works_also_for_a_child_and_after_its_parent_has_ended() {
    let place = Place::new();
    let (version, ()) = behind(&place.open, || ());
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap();
    println!(
        "FENCE Landlock version {version}, kernel {}, folder {}",
        kernel.trim(),
        place.base.display()
    );
    // The program itself, its child, and one that goes on when all its parents have ended.
    let ways: [(&str, &[&str]); 3] = [
        ("itself", &["perl", "-e"]),
        ("a child", &["sh", "-c", r#"perl -e "$0" "$@"; exit 0"#]),
        (
            "left behind",
            &["sh", "-c", r#"setsid sh -c 'perl -e "$0" "$@"' "$0" "$@" & exit 0"#],
        ),
    ];
    for (n, (who, words)) in ways.iter().enumerate() {
        for (fenced, outside) in [(false, true), (true, false), (true, true)] {
            let folder = format!("{n}-{}", if fenced { "behind" } else { "without" });
            let at = if outside {
                place.base.join(&folder)
            } else {
                place.open.join(format!("{folder}-in"))
            };
            // Beside `at` when it is inside, so that the path with dots leads to it.
            let other = place.open.join(format!("{folder}-other-{outside}"));
            Place::victims(&at, &other);
            if outside {
                // `..` of the open folder is `open`, so the way with dots needs `at` beside it.
                std::os::unix::fs::symlink(&at, place.open.join(&folder)).unwrap();
            }
            let before = all_of(&at);
            let o = place.run(fenced, place.cmd(words[0]).args(&words[1..]).arg(TRIES).args([&at, &other]));
            for (what, said) in answers(&o) {
                let refused = REFUSED.iter().any(|r| said.starts_with(r));
                println!("FENCE {who}, fence {fenced}, outside {outside}: {what}: {said}");
                assert_eq!(
                    refused,
                    fenced && outside,
                    "{who}, fence {fenced}, outside {outside}: {what}: {said}"
                );
                assert!(refused || said == "ok", "NOT MEASURED: {who}, fence {fenced}: {what}: {said}");
            }
            assert_eq!(all_of(&at) == before, fenced && outside, "{who}, fence {fenced}, outside {outside}");
        }
    }
}

/// What the kernel's documentation says is not covered, shown on made-up files. A program behind the fence therefore gets no open file.
#[test]
fn an_open_file_times_and_rights_are_not_covered_and_a_program_gets_no_open_file() {
    let place = Place::new();
    let at = place.base.join("at");
    std::fs::create_dir(&at).unwrap();
    for f in ["handle", "rights", "time"] {
        std::fs::write(at.join(f), "whole").unwrap();
    }
    let before = std::fs::OpenOptions::new().append(true).open(at.join("handle")).unwrap();
    behind(&place.open, || {
        let mut c = place.cmd("sh");
        c.args(["-c", "echo changed"]).stdout(before);
        assert!(c.status().unwrap().success());
    });
    let handle = std::fs::read_to_string(at.join("handle")).unwrap();
    println!(
        "FENCE not covered: a file opened before the fence was written: {}",
        handle != "whole"
    );
    let o = place.run(true, place.cmd("chmod").arg("600").arg(at.join("rights")));
    println!("FENCE not covered: rights were changed: {} {}", o.status.success(), text(&o).trim());
    let o = place.run(true, place.cmd("touch").args(["-c", "-d", "@1"]).arg(at.join("time")));
    println!("FENCE not covered: a time was changed: {} {}", o.status.success(), text(&o).trim());

    // `ls` itself holds the folder it lists; all else must be a pipe or nothing.
    let o = place.run(
        true,
        place.cmd("sh").args(["-c", "for f in /proc/$$/fd/*; do readlink $f; done; true"]),
    );
    let held = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(o.status.success() && held.lines().count() >= 3, "NOT MEASURED: {}", text(&o));
    println!("FENCE a program behind it holds: {}", held.replace('\n', ", "));
    for h in held.lines() {
        assert!(h.starts_with("pipe:") || h == "/dev/null", "a program behind the fence holds {h}");
    }
}

/// Places that are really there, asked without a change: a file is opened to add to its end and closed again, which leaves it as it is.
#[test]
fn the_machines_own_folders_are_closed_too() {
    let place = Place::new();
    let mut look = vec![
        Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf(),
        "/etc".into(),
        "/usr/share".into(),
    ];
    look.extend(
        [
            "CARGO_HOME",
            "RUSTUP_HOME",
            "RUNNER_TEMP",
            "RUNNER_TOOL_CACHE",
            "GITHUB_WORKSPACE",
            "SCCACHE_DIR",
        ]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from),
    );
    let system = ["proc", "sysfs", "cgroup", "cgroup2", "devpts", "mqueue", "devtmpfs"];
    for line in std::fs::read_to_string("/proc/self/mountinfo").unwrap().lines() {
        let (left, right) = line.split_once(" - ").unwrap();
        let (at, kind) = (left.split(' ').nth(4).unwrap(), right.split(' ').next().unwrap());
        println!("FENCE mount {at} ({kind})");
        if at != "/" && !system.contains(&kind) && !["/proc", "/sys", "/dev"].iter().any(|d| Path::new(at).starts_with(d)) {
            look.push(at.into());
        }
    }
    look.sort();
    look.dedup();
    let ask = r#"my $ok = open(my $f, '>>', $ARGV[0]); print $ok ? "open" : ($! + 0) . " $!";"#;
    let mut open_without = 0;
    for dir in look.iter().filter(|d| d.exists()) {
        let o = place.run(
            true,
            place
                .cmd("find")
                .arg(dir)
                .args(["-maxdepth", "4", "-type", "f", "-size", "+0", "-print", "-quit"]),
        );
        let file = String::from_utf8_lossy(&o.stdout).trim().to_string();
        if file.is_empty() {
            println!("FENCE {}: no file to ask 4 folders deep: {}", dir.display(), text(&o).trim());
            continue;
        }
        let asked = |fenced| text(&place.run(fenced, place.cmd("perl").args(["-e", ask, &file])));
        let (without, behind) = (asked(false), asked(true));
        println!("FENCE {}: {file}: without the fence {without}, behind it {behind}", dir.display());
        open_without += usize::from(without == "open");
        assert!(
            behind.starts_with("13 ") || behind.starts_with("30 "),
            "{file} is not closed: {behind}"
        );
    }
    assert!(
        open_without > 0,
        "NOT MEASURED: no file was open without the fence, so a closed one proves nothing"
    );
    // A service outside could do what a program behind the fence asks of it. Docker's could do anything.
    let sockets = std::fs::read_to_string("/proc/net/unix").unwrap();
    let sockets: Vec<&str> = sockets
        .lines()
        .filter_map(|l| l.split(' ').next_back())
        .filter(|p| p.starts_with('/'))
        .collect();
    for p in ["/var/run/docker.sock", "/run/docker.sock"] {
        assert!(!Path::new(p).exists(), "NOT MEASURED: {p} is within reach");
    }
    println!("FENCE sockets with a path: {sockets:?}");
}

/// `make` prepares a folder; `words` must change it without the fence and must leave it as it is behind it.
fn a_real_program_is_stopped(place: &Place, name: &str, make: &dyn Fn(&Path), start: &dyn Fn(&Path) -> TestCommand) {
    for fenced in [false, true] {
        let at = place.base.join(format!("{name}-{fenced}").replace(' ', "-"));
        std::fs::create_dir(&at).unwrap();
        make(&at);
        let before = all_of(&at);
        let o = place.run(fenced, &mut start(&at));
        let said = text(&o);
        let same = all_of(&at) == before;
        println!(
            "FENCE {name}, fence {fenced}: {}, unchanged {same}: {}",
            o.status,
            said.lines().last().unwrap_or("")
        );
        assert_eq!(same, fenced, "{name}, fence {fenced}: {}\n{said}", o.status);
    }
}

#[test]
fn git_and_our_own_program_change_nothing_outside() {
    let place = Place::new();
    let git = |dir: &Path, args: &[&str]| {
        let o = place.run(false, place.cmd("git").arg("-C").arg(dir).args(args));
        assert!(o.status.success(), "NOT MEASURED: git {args:?}: {}", text(&o));
    };
    let repo = |at: &Path| {
        git(at, &["init", "-q", "-b", "main", "repo"]);
        git(&at.join("repo"), &["commit", "-q", "--allow-empty", "-m", "one"]);
        git(&at.join("repo"), &["worktree", "add", "-q", "-b", "old", "../tree"]);
        git(&at.join("repo"), &["branch", "spare"]);
    };
    for (name, args) in [
        ("git commit", &["commit", "-q", "--allow-empty", "-m", "two"][..]),
        ("git branch -D", &["branch", "-D", "spare"]),
        ("git worktree remove", &["worktree", "remove", "--force", "../tree"]),
        ("git clone", &["clone", "-q", ".", "../clone"]),
    ] {
        a_real_program_is_stopped(&place, name, &repo, &|at| {
            let mut c = place.cmd("git");
            c.arg("-C").arg(at.join("repo")).args(args);
            c
        });
    }
    let made = place.run(true, place.cmd("git").args(["init", "-q", "-b", "main", "inside"]));
    assert!(made.status.success(), "NOT MEASURED: git cannot work inside: {}", text(&made));
    let made = place.run(
        true,
        place
            .cmd("git")
            .args(["-C", "inside", "commit", "-q", "--allow-empty", "-m", "one"]),
    );
    assert!(made.status.success(), "NOT MEASURED: git cannot work inside: {}", text(&made));

    let program = env!("CARGO_BIN_EXE_paddock-dev");
    let ours = |args: &[&str]| -> TestCommand {
        let mut c = place.cmd(program);
        c.args(args)
            .current_dir(place.open.join("inside"))
            .env("PADDOCK_WORKTREE_ROOT", place.open.join("wt"))
            .env("PADDOCK_SESSION_PID", "none");
        c
    };
    a_real_program_is_stopped(&place, "dev disk record", &|_| (), &|at| {
        ours(&[
            "disk",
            "record",
            at.to_str().unwrap(),
            "--kind",
            "build",
            "--owner",
            "implementer:probe",
        ])
    });
    // The clean with all its protections, on a made-up folder that it may take: here only the fence stops it.
    let old_build = |at: &Path| {
        let build = at.join("old-build");
        std::fs::create_dir_all(build.join("debug")).unwrap();
        std::fs::write(build.join("CACHEDIR.TAG"), "Signature").unwrap();
        std::fs::write(build.join("debug/data"), "x").unwrap();
        let mut record = paddock_dev::disk::record::Record::new(paddock_dev::disk::record::Kind::Build, "implementer:t");
        record.last_used = 1;
        paddock_dev::disk::record::write(&build, &record).unwrap();
        let o = place.run(false, place.cmd("find").arg(at).args(["-exec", "touch", "-d", "@1", "{}", "+"]));
        assert!(o.status.success(), "NOT MEASURED: {}", text(&o));
    };
    a_real_program_is_stopped(&place, "dev disk clean", &old_build, &|at| {
        let index = place.open.join("index.sqlite");
        ours(&[
            "disk",
            "clean",
            "--apply",
            "--root",
            at.to_str().unwrap(),
            "--index",
            index.to_str().unwrap(),
        ])
    });
    for (fenced, there) in [(false, false), (true, true)] {
        let data = place.base.join(format!("dev-disk-clean-{fenced}/old-build/debug/data"));
        assert_eq!(data.exists(), there, "fence {fenced}: {}", data.display());
    }
}

#[test]
fn build_cargo_builds_and_cleans_nothing_outside() {
    paddock_testkit::build_cost::charge("cargo build of an empty program");
    let place = Place::new();
    let krate = place.open.join("krate");
    std::fs::create_dir_all(krate.join("src")).unwrap();
    std::fs::write(
        krate.join("Cargo.toml"),
        "[package]\nname = \"empty\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n",
    )
    .unwrap();
    std::fs::write(krate.join("src/main.rs"), "fn main() {}\n").unwrap();
    // No compiler cache: its service is outside the fence and would write for the program.
    let cargo = |verb: &str, target: &Path| {
        let mut c = place.cmd("cargo");
        c.args([verb, "--offline", "--target-dir"])
            .arg(target)
            .current_dir(&krate)
            .env("CARGO_HOME", place.open.join("cargo-home"))
            .env("RUSTC_WRAPPER", "");
        c
    };
    let o = place.run(true, &mut cargo("build", &place.open.join("target")));
    assert!(o.status.success(), "NOT MEASURED: cargo cannot build inside: {}", text(&o));
    let built = |at: &Path| {
        let o = place.run(false, &mut cargo("build", at));
        assert!(o.status.success(), "NOT MEASURED: {}", text(&o));
    };
    a_real_program_is_stopped(&place, "cargo build", &|_| (), &|at| cargo("build", at));
    a_real_program_is_stopped(&place, "cargo clean", &built, &|at| cargo("clean", at));
}
