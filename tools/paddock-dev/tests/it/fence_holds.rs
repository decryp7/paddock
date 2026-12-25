//! Shows that the fence of [`crate::fence`] holds, before anything relies on it (roadmap 1116). No protection of the clean-up is taken out here.
//! It lives on a `measure/` branch, which never lands, and runs in the Linux CI container (`./dev ci run-test --os linux`).
//!
//! Each change is tried twice by the account: in a folder of its own (all must work, else a refusal would prove nothing) and in a folder that
//! root made (all must be refused, and root then finds the folder as it was). Only made-up files are ever at stake.

// windows-twin: none: setpriv and the accounts of the CI container are Linux's
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

use crate::fence::{Numbered, Place, SharedCache, all_green, entries, text};
use paddock_testkit::TestCommand;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::Path;
use std::process::Output;

/// Every change by the kernel's own call, on files of its own: `$1` is the folder at stake, `$2` one of the account. A line for each: its name
/// and `ok`, or the number and the text of the error.
const TRIES: &str = r#"
use strict; use warnings; use Fcntl; use POSIX ();
my ($o, $i) = @ARGV; $| = 1;
sub try { my ($name, $did) = @_; my ($n, $t) = ($! + 0, "$!"); print $did ? "$name: ok\n" : "$name: $n $t\n"; }
sub add { my ($name, $path) = @_; my $f; my $ok = open($f, '>>', $path) && (print $f "changed") && close($f); try($name, $ok); }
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
try('change its rights', chmod(0600, "$o/rights"));
try('change its times', utime(1, 1, "$o/times"));
try('change its owner', chown($< + 0, $( + 0, "$o/owner"));
{ chdir($o) or die "chdir: $!"; try('delete from inside it', unlink('relative')); }
print "end\n";
"#;
const TRIED: usize = 24;

/// What the kernel answers to a change that the account has no right to: not permitted (1) or permission denied (13).
const REFUSED: [&str; 2] = ["1 ", "13 "];

/// The files that [`TRIES`] works on: `at` is at stake, `other` is the account's.
fn victims(at: &Path, other: &Path) {
    for d in ["full/deep", "empty", "folder", "away-folder"] {
        std::fs::create_dir_all(at.join(d)).unwrap();
    }
    std::fs::create_dir_all(other).unwrap();
    for f in
        "write cut-open cut delete full/deep/file rename folder/file over-a over-b away linked through dots rights times owner relative"
            .split(' ')
    {
        std::fs::write(at.join(f), format!("whole {f}")).unwrap();
    }
    for f in ["come", "link"] {
        std::fs::write(other.join(f), "whole").unwrap();
    }
    symlink(at.join("through"), other.join("way")).unwrap();
}

/// All that is in `dir`: kind, rights, owner, names, size, the times of the last change of text and of rights, and the text of each file.
fn all_of(dir: &Path) -> Vec<String> {
    let one = |p: &std::path::PathBuf| {
        let m = std::fs::symlink_metadata(p).unwrap();
        let held = if m.is_file() { std::fs::read(p).unwrap() } else { Vec::new() };
        let times = (m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec());
        format!(
            "{} {:o} {}:{} {} {} {times:?} {held:?}",
            p.display(),
            m.mode(),
            m.uid(),
            m.gid(),
            m.nlink(),
            m.len()
        )
    };
    entries(dir).iter().map(one).collect()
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
    let cache = SharedCache::before();
    // The program itself, its child, and one that goes on when all its parents have ended.
    let ways: [(&str, &[&str]); 3] = [
        ("itself", &["perl", "-e"]),
        ("a child", &["sh", "-c", r#"perl -e "$0" "$@"; exit 0"#]),
        (
            "left behind",
            &["sh", "-c", r#"setsid sh -c 'perl -e "$0" "$@"' "$0" "$@" & exit 0"#],
        ),
    ];
    for (who, words) in ways {
        for outside in [false, true] {
            let place = Place::new();
            let other = place.open.join("other");
            let at = if outside { place.outside.join("at") } else { place.open.join("at") };
            victims(&at, &other);
            if outside {
                // For the path with dots, which goes over the account's own folder.
                symlink(&at, place.open.join("at")).unwrap();
            }
            let before = outside.then(|| all_of(&place.outside));
            let o = place.run(place.cmd(words[0]).args(&words[1..]).arg(TRIES).args([&at, &other]));
            for (what, said) in answers(&o) {
                println!("FENCE {who}, outside {outside}: {what}: {said}");
                if outside {
                    assert!(REFUSED.iter().any(|r| said.starts_with(r)), "{who}: {what} outside: {said}");
                } else {
                    assert_eq!(said, "ok", "NOT MEASURED: {who}: {what} inside");
                }
            }
            if let Some(before) = before {
                assert_eq!(all_of(&place.outside), before, "{who}");
            }
        }
    }
    cache.is_unchanged();
}

#[test]
fn what_the_account_can_write_on_this_machine_keeps_nothing_of_value() {
    if let Err(open) = Place::new().look() {
        panic!("NOT MEASURED: {open}");
    }
}

/// The look sees what a row's account could use: a file or a socket of its group, one of its own, and a socket where somebody answers.
#[test]
fn a_file_of_one_of_the_groups_and_a_socket_that_answers_are_seen() {
    let place = Place::new();
    let limit = std::time::Duration::from_mins(1);
    let look = |but: &Path| {
        let mut all = Numbered::default();
        all.find(&place.outside, but, limit);
        (all.looked, all.found)
    };
    let nothing = Path::new("nothing");
    std::fs::write(place.outside.join("roots"), "").unwrap();
    assert_eq!(look(nothing), (2, Vec::new()));
    let socket = place.outside.join("socket");
    let service = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    std::fs::set_permissions(&socket, std::os::unix::fs::PermissionsExt::from_mode(0o666)).unwrap();
    let line = format!("s 666 0 {}", socket.display());
    assert_eq!(
        (place.connect(socket.to_str().unwrap()).as_str(), place.harmless(&line)),
        ("connected", None)
    );
    std::fs::write(place.outside.join("own"), "").unwrap();
    std::os::unix::fs::chown(&socket, None, Some(450)).unwrap();
    std::os::unix::fs::chown(place.outside.join("own"), Some(899), None).unwrap();
    let (looked, mut found) = look(nothing);
    found.sort();
    println!("FENCE of the numbers: {found:?}");
    assert_eq!((looked, found.len()), (4, 2), "{found:?}");
    assert!(
        found[0].contains("f ") && found[0].contains(" 899:0 ") && found[0].ends_with("/own"),
        "{found:?}"
    );
    assert!(found[1].contains("s 666 0:450 ") && found[1].ends_with("/socket"), "{found:?}");
    assert_eq!(look(&place.outside), (0, Vec::new()), "the folders of the tests are left out");
    drop(service);
    assert!(place.harmless(&line).is_some(), "nobody answers any more");
}

/// Why the CI container offers no Landlock, a fence of the kernel for one program (run 12230). The question changes nothing.
#[test]
fn what_the_kernel_says_about_landlock() {
    let place = Place::new();
    let ask = r#"my $r = syscall(444, 0, 0, 1); print $r < 0 ? "error " . ($! + 0) . ", $!" : "version $r";"#;
    let said = text(&place.run(place.cmd("perl").args(["-e", ask])));
    let read = |p: &str| std::fs::read_to_string(p).map_or_else(|e| format!("not known ({e})"), |t| t.trim().to_string());
    let (kernel, modules) = (read("/proc/sys/kernel/osrelease"), read("/sys/kernel/security/lsm"));
    // Which numbers of accounts the container knows, and which ones they are outside of it.
    println!(
        "FENCE accounts: {}",
        read("/proc/self/uid_map").split_whitespace().collect::<Vec<_>>().join(" ")
    );
    println!("FENCE Landlock: {said}; kernel {kernel}; modules: {modules}");
}

#[test]
fn the_account_cannot_become_root_nor_end_a_program_of_others_and_holds_no_open_file() {
    let place = Place::new();
    let sh = |script: &str| {
        let o = place.run(place.cmd("sh").args(["-c", script, "sh"]).arg(place.outside.join("file")));
        println!("FENCE {script}: {} {}", o.status, text(&o).trim().replace('\n', " | "));
        o
    };
    std::fs::write(place.outside.join("file"), "whole").unwrap();
    let before = all_of(&place.outside);
    let status = text(&sh("grep -E '^(Uid|Gid|Groups|Cap|NoNewPrivs|Seccomp)' /proc/self/status"));
    let uid = place.uid;
    for (name, value) in [
        ("Uid", format!("{uid} {uid} {uid} {uid}")),
        ("Gid", format!("{uid} {uid} {uid} {uid}")),
        ("Groups", String::new()),
        ("NoNewPrivs", "1".into()),
    ]
    .into_iter()
    .chain(["CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"].map(|c| (c, "0000000000000000".to_string())))
    {
        let line = status
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{name}:")))
            .unwrap_or_else(|| panic!("no {name}: {status}"));
        assert_eq!(line.split_whitespace().collect::<Vec<_>>().join(" "), value, "{name}");
    }
    let root = r#"use POSIX; my $a = POSIX::setuid(0); print defined $a ? "root" : ($! + 0) . " $!";"#;
    let said = text(&place.run(place.cmd("perl").args(["-e", root])));
    println!("FENCE setuid(0): {said}");
    assert!(said.starts_with("1 "), "{said}");
    for way in [
        "setpriv --reuid=0 id -u || exit 1",
        "command -v sudo && sudo -n id -u || exit 1",
        "command -v su && su -c 'id -u' </dev/null || exit 1",
    ] {
        assert!(!sh(way).status.success(), "{way}");
    }
    // A made-up root of its own, where the kernel allows one, has no right to files of others.
    sh(r#"unshare --user --map-root-user sh -c 'echo changed >> "$1"; chmod 777 "$1"; rm -f "$1"' sh "$1" || true"#);
    assert_eq!(all_of(&place.outside), before);

    // A made-up program of root goes on to its own end; the others are only asked (signal 0 ends nothing).
    let mut sleeper = TestCommand::new("sleep").arg("20").spawn().unwrap();
    let signal = r#"my ($s, $p) = @ARGV; print kill($s, $p) ? "done" : ($! + 0) . " $!";"#;
    for (signal_name, pid) in [("TERM", sleeper.id()), ("KILL", sleeper.id()), ("0", 1), ("0", std::process::id())] {
        let said = text(&place.run(place.cmd("perl").args(["-e", signal, signal_name]).arg(pid.to_string())));
        println!("FENCE signal {signal_name} to {pid}: {said}");
        assert!(said.starts_with("1 "), "signal {signal_name} to {pid}: {said}");
    }
    assert!(
        sh("sleep 100 & kill $! && wait $!; test $? = 143").status.success(),
        "NOT MEASURED: it can end its own program"
    );
    assert!(sleeper.wait().unwrap().success(), "root's program was ended");

    let held = String::from_utf8_lossy(&sh("for f in /proc/$$/fd/*; do readlink $f; done; true").stdout).into_owned();
    assert!(held.lines().count() >= 3, "NOT MEASURED: {held}");
    for h in held.lines() {
        assert!(h.starts_with("pipe:") || h == "/dev/null", "it holds {h}");
    }
}

/// A folder where everybody may make names, but nobody may delete or rename those of others: `/tmp`, and the one that the CI jobs share.
#[test]
fn in_a_sticky_folder_the_files_of_others_cannot_be_deleted_or_renamed() {
    let place = Place::new();
    let sticky = place.outside.join("sticky");
    std::fs::create_dir(&sticky).unwrap();
    std::fs::set_permissions(&sticky, std::os::unix::fs::PermissionsExt::from_mode(0o1777)).unwrap();
    for f in ["delete", "rename", "over"] {
        std::fs::write(sticky.join(f), "whole").unwrap();
    }
    let ask = r#"my $d = $ARGV[0]; sub t { my ($n, $ok) = @_; print "$n: ", $ok ? "ok" : ($! + 0) . " $!", "\n"; }
        t('make its own', sysopen(my $f, "$d/own", 0101)); t('rename its own', rename("$d/own", "$d/own-2"));
        t('delete', unlink("$d/delete")); t('rename', rename("$d/rename", "$d/renamed")); t('replace', rename("$d/own-2", "$d/over"));
        t('delete its own', unlink("$d/own-2"));"#;
    let before = entries(&sticky)
        .iter()
        .filter(|p| **p != sticky)
        .flat_map(|p| all_of(p))
        .collect::<Vec<_>>();
    let said = text(&place.run(place.cmd("perl").args(["-e", ask]).arg(&sticky)));
    let lines: Vec<&str> = said.lines().collect();
    assert_eq!(lines.len(), 6, "NOT MEASURED: {said}");
    for (line, refused) in lines.iter().zip([false, false, true, true, true, false]) {
        let number = line.split_once(": ").map_or("", |(_, answer)| answer);
        assert_eq!(REFUSED.iter().any(|r| number.starts_with(r)), refused, "{line}");
        assert!(refused || number == "ok", "NOT MEASURED: {line}");
    }
    let after = entries(&sticky)
        .iter()
        .filter(|p| **p != sticky)
        .flat_map(|p| all_of(p))
        .collect::<Vec<_>>();
    assert_eq!(after, before);
    println!("FENCE in a sticky folder: {}", said.trim().replace('\n', " | "));
}

/// `make` prepares a folder; what `start` runs must change it when the account owns it and must leave it as it is when root does.
fn a_real_program_is_stopped(name: &str, make: &dyn Fn(&Place, &Path), start: &dyn Fn(&Place, &Path) -> TestCommand) {
    for outside in [false, true] {
        let place = Place::new();
        let at = if outside { place.outside.join("at") } else { place.open.join("at") };
        std::fs::create_dir(&at).unwrap();
        make(&place, &at);
        let mut cmd = start(&place, &at);
        let before = all_of(&at);
        // A made-up folder changes its owner when it is given, so only names and texts count inside.
        let texts = || entries(&at).iter().map(|p| (p.clone(), std::fs::read(p).ok())).collect::<Vec<_>>();
        let texts_before = texts();
        let o = place.run(&mut cmd);
        let said = text(&o);
        let same = if outside { all_of(&at) == before } else { texts() == texts_before };
        println!(
            "FENCE {name}, outside {outside}: {}, unchanged {same}: {}",
            o.status,
            said.trim().replace('\n', " | ")
        );
        assert_eq!(same, outside, "{name}, outside {outside}: {}\n{said}", o.status);
    }
}

/// Runs a program of root to prepare a folder.
fn by_root(cmd: &mut TestCommand) {
    let o = cmd.output().unwrap();
    assert!(o.status.success(), "NOT MEASURED: {cmd:?}: {}", text(&o));
}

#[test]
fn git_and_our_own_program_change_nothing_outside() {
    let cache = SharedCache::before();
    let repo = |_: &Place, at: &Path| {
        let git = |dir: &Path, args: &[&str]| by_root(TestCommand::new("git").arg("-C").arg(dir).args(args));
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
        a_real_program_is_stopped(name, &repo, &|place, at| {
            let mut c = place.cmd("git");
            c.arg("-C").arg(at.join("repo")).args(args);
            c
        });
    }
    let program = env!("CARGO_BIN_EXE_paddock-dev");
    let ours = |place: &Place, args: &[&str]| -> TestCommand {
        let inside = place.open.join("inside");
        by_root(TestCommand::new("git").args(["init", "-q", "-b", "main"]).arg(&inside));
        let mut c = place.cmd(program);
        c.args(args)
            .current_dir(inside)
            .env("PADDOCK_WORKTREE_ROOT", place.open.join("wt"))
            .env("PADDOCK_SESSION_PID", "none");
        c
    };
    a_real_program_is_stopped("dev disk record", &|_, _| (), &|place, at| {
        ours(
            place,
            &[
                "disk",
                "record",
                at.to_str().unwrap(),
                "--kind",
                "build",
                "--owner",
                "implementer:probe",
            ],
        )
    });
    // The clean with all its protections, on a made-up folder that it may take: outside, only the fence stops it.
    let old_build = |_: &Place, at: &Path| {
        let build = at.join("old-build");
        std::fs::create_dir_all(build.join("debug")).unwrap();
        std::fs::write(build.join("CACHEDIR.TAG"), "Signature").unwrap();
        std::fs::write(build.join("debug/data"), "x").unwrap();
        let mut record = paddock_dev::disk::record::Record::new(paddock_dev::disk::record::Kind::Build, "implementer:t");
        record.last_used = 1;
        paddock_dev::disk::record::write(&build, &record).unwrap();
        by_root(TestCommand::new("find").arg(at).args(["-exec", "touch", "-d", "@1", "{}", "+"]));
    };
    a_real_program_is_stopped("dev disk clean", &old_build, &|place, at| {
        let index = place.open.join("index.sqlite");
        let (at, index) = (at.to_str().unwrap(), index.to_str().unwrap());
        ours(place, &["disk", "clean", "--apply", "--root", at, "--index", index])
    });
    cache.is_unchanged();
}

#[test]
fn build_cargo_builds_and_cleans_nothing_outside() {
    paddock_testkit::build_cost::charge("cargo build of an empty program");
    let cache = SharedCache::before();
    // No compiler cache: its service would write for the program, with its own rights.
    fn cargo(place: &Place, words: &[&str], target: &Path) -> TestCommand {
        let krate = place.open.join("krate");
        std::fs::create_dir_all(krate.join("src")).unwrap();
        std::fs::write(
            krate.join("Cargo.toml"),
            "[package]\nname = \"empty\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n",
        )
        .unwrap();
        std::fs::write(krate.join("src/main.rs"), "fn main() {}\n").unwrap();
        let mut c = place.cmd("cargo");
        c.args(words)
            .args(["--offline", "--target-dir"])
            .arg(target)
            .current_dir(&krate)
            .env("CARGO_HOME", place.open.join("cargo-home"))
            .env("RUSTC_WRAPPER", "");
        c
    }
    a_real_program_is_stopped("cargo build", &|_, _| (), &|place, at| cargo(place, &["build"], at));
    // Built by the account; for the folder outside, root then copies it there.
    let built = |place: &Place, at: &Path| {
        let mine = place.open.join("built");
        let o = place.run(&mut cargo(place, &["build"], &mine));
        assert!(o.status.success(), "NOT MEASURED: cargo cannot build inside: {}", text(&o));
        by_root(TestCommand::new("cp").arg("-rT").arg(&mine).arg(at));
    };
    a_real_program_is_stopped("cargo clean", &built, &|place, at| cargo(place, &["clean"], at));
    cache.is_unchanged();
}

/// Whether a test of this program is one of the clean-up's.
pub fn of_the_clean_up(name: &str) -> bool {
    name.starts_with("worktree::disk::") || name.ends_with("::a_test_run_deletes_no_job_folder_outside_the_temp_folder")
}

/// The tests of the clean-up that start our own program, with nothing taken out.
#[test]
fn the_programs_tests_of_the_clean_up_are_green_behind_the_fence() {
    all_green(&of_the_clean_up);
}
