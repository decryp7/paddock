//! `dev ci isolation remove-named <name>... [--apply] [--minutes <n>]`: deletes named kept build folders of a CI home (roadmap 1862, 1970,
//! 2015). A dry run without `--apply`.
//!
//! - Only a name of [`LIST`] is taken; another one stops the run before anything is looked at. The slot is read from the name.
//! - The slot's lock is held for the whole removal ([`held::Held`]), by this process itself. A busy slot is skipped.
//! - A folder made after the yes ([`YES`]), or at a time that can't be read, stays.
//! - The folder is renamed to `target-removing-…` first and deleted there, so no job meets half a folder. What a stop leaves is named, and the
//!   same command finishes it.
//!
//! `--minutes` stops the start of a further folder; one that is being deleted is not cut short.
//!
//! Exit: 0 every named folder is gone (dry run: would go), 5 one was skipped or left, 6 one could not be looked at or
//! this is not the jobs' CI home, 2 usage. A rest of an earlier run counts too.

use super::{Ctx, R, Sinks, Stop};
use crate::safe_remove::{RemoveError, home_dir, leftover::looked_through, only_a_tests_own, remove_moved};
use held::Held;
use paddock_env::{There, there, winpath};
use paddock_slots::SlotId;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// The folders that the user's yes of 1 January 2027 covers, as roadmap 2015 names them, and no other. The yeses of 28 and 31 December 2026
/// are used up, and no name stands here for their sake.
const LIST: [&str; 6] = [
    "target-run-test-s1",
    "target-run-test-s2",
    "target-run-test-s3",
    "target-dyno-app-s1",
    "target-dyno-app-s2",
    "target-paddock-paddock-dev-s2",
];

/// 1 January 2027 01:05 UTC, in seconds since 1970: a few minutes before that yes (about 01:11 UTC), so nothing made after it can count as
/// covered.
const YES: u64 = 1_798_765_500;

const USAGE: &str = "usage: dev ci isolation remove-named <name>... [--apply] [--minutes <1 to 60>]";

const APPLY: &str = "--apply";
const MINUTES: &str = "--minutes";

/// Whether this command has `option`, for the test of the commands that our texts name.
#[cfg(test)]
pub fn knows_option(option: &str) -> bool {
    [APPLY, MINUTES].contains(&option)
}

mod held {
    use paddock_slots::{FsLocks, SlotError, SlotId, with_idle};
    use std::path::Path;

    /// The proof that a slot's lock is held: only [`Held::under`] makes one, and it lives no longer than the lock.
    pub struct Held(SlotId);

    impl Held {
        /// Runs `work` with the slot's lock held; `None`: somebody else holds it.
        pub fn under<T>(home: &Path, slot: SlotId, work: impl FnOnce(&Held) -> T) -> Result<Option<T>, SlotError> {
            with_idle(&FsLocks::new(home), slot, || work(&Held(slot)))
        }

        pub fn slot(&self) -> SlotId {
            self.0
        }
    }
}

/// A folder of [`LIST`] with the slot in its name.
#[derive(Debug, Clone, Copy)]
struct Listed {
    name: &'static str,
    slot: SlotId,
}

impl Listed {
    fn of(name: &str) -> Result<Listed, String> {
        let Some(name) = LIST.iter().find(|l| **l == name) else {
            return Err(format!(
                "'{name}' is not on the list, so nothing was done. The list: {}",
                LIST.join(", ")
            ));
        };
        let end = name.rsplit_once('-').map_or("", |(_, end)| end);
        let slot = end
            .parse()
            .map_err(|e| format!("'{name}' of the list ends in no slot, so nothing was done: {e}"))?;
        Ok(Listed { name, slot })
    }

    /// The name it has while it is deleted.
    fn away(self) -> String {
        self.name.replacen("target-", "target-removing-", 1)
    }
}

/// What became of one folder.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Gone,
    NotThere,
    /// The folder and when it was made.
    WouldGo(PathBuf, SystemTime),
    Busy,
    Left(String),
    NotKnown(String),
}

/// Deletes the second path, which lies below the first.
type Delete<'a> = dyn Fn(&Path, &Path) -> Result<bool, RemoveError> + 'a;

/// The real one. [`remove`] has given the folder its name for the delete: another rename would leave a rest under a name that the next run
/// doesn't look for.
fn delete_here(below: &Path, target: &Path) -> Result<bool, RemoveError> {
    remove_moved(below, target, home_dir().as_deref())
}

/// What a removal does to the machine and asks of it; a test gives its own.
struct Way<'a> {
    /// `None`: a dry run.
    delete: Option<&'a Delete<'a>>,
    /// When a folder was made.
    made: &'a dyn Fn(&Path) -> std::io::Result<SystemTime>,
    /// No folder is started after this.
    until: Instant,
}

/// The folder `name` directly below the CI home; `None`: nothing has this name. A link, and what can't be read, is an `Err`.
fn place(home: &Path, name: &str) -> Result<Option<PathBuf>, Outcome> {
    let at = home.join(name);
    let not_known = |e: &dyn std::fmt::Display| Outcome::NotKnown(format!("{name} cannot be looked at: {e}"));
    let meta = match there(at.symlink_metadata()) {
        There::Yes(meta) => meta,
        There::No => return Ok(None),
        There::NotKnown(e) => return Err(not_known(&e)),
    };
    if !meta.is_dir() || winpath::real(&at).map_err(|e| not_known(&e))? != at {
        return Err(Outcome::Left(format!(
            "{name} is a link or no folder of this place; it was not touched"
        )));
    }
    std::fs::read_dir(&at).map_err(|e| not_known(&e))?;
    Ok(Some(at))
}

/// When `at` was made, if that was before the yes. A rename keeps this time.
fn older_than_the_yes(at: &Path, way: &Way<'_>) -> Result<SystemTime, Outcome> {
    let made = (way.made)(at).map_err(|e| Outcome::NotKnown(format!("when it was made cannot be read, so it stays: {e}")))?;
    if made >= SystemTime::UNIX_EPOCH + Duration::from_secs(YES) {
        return Err(Outcome::Left(format!("built since the yes ({}), so it stays", utc(made))));
    }
    Ok(made)
}

fn utc(t: SystemTime) -> String {
    jiff::Timestamp::try_from(t).map_or_else(|e| format!("a time that cannot be shown: {e}"), |t| format!("{t:.0}"))
}

/// Removes `f`, or says what would go in a dry run.
fn remove(held: &Held, home: &Path, f: Listed, way: &Way<'_>) -> Result<Outcome, Outcome> {
    if held.slot() != f.slot {
        return Err(Outcome::Left(format!(
            "the lock of {} is held, not that of {}",
            held.slot(),
            f.slot
        )));
    }
    let old = place(home, &f.away())?;
    let rest_of_a_stop = old.is_some();
    let Some(from) = old.map_or_else(|| place(home, f.name), |old| Ok(Some(old)))? else {
        return Ok(Outcome::NotThere);
    };
    let made = older_than_the_yes(&from, way)?;
    let Some(delete) = way.delete else {
        return Ok(Outcome::WouldGo(from, made));
    };
    only_a_tests_own(&from).map_err(Outcome::Left)?;
    let to = home.join(f.away());
    if !rest_of_a_stop {
        // Nothing has the new name: `place` has just looked, and only the holder of this lock makes it.
        std::fs::rename(&from, &to).map_err(|e| Outcome::Left(format!("it could not be renamed, so it is as it was: {e}")))?;
    }
    let left = |why: String| Outcome::Left(format!("{why}. The rest is in {}; the same command finishes it", to.display()));
    delete(home, &to).map_err(|e| left(format!("the delete stopped: {e}")))?;
    match there(to.symlink_metadata()) {
        There::No => {}
        There::Yes(_) => return Err(left("it is still there after the delete".into())),
        There::NotKnown(e) => return Err(Outcome::NotKnown(format!("whether {} is gone is not known: {e}", to.display()))),
    }
    if rest_of_a_stop && place(home, f.name)?.is_some() {
        return Err(Outcome::Left(
            "the rest of an earlier removal is gone; the folder built since then stays".into(),
        ));
    }
    Ok(Outcome::Gone)
}

/// One folder under its slot's lock.
fn one(home: &Path, f: Listed, way: &Way<'_>) -> Outcome {
    if Instant::now() >= way.until {
        return Outcome::Left("not tried, the time was up".into());
    }
    match Held::under(home, f.slot, |held| remove(held, home, f, way)) {
        Ok(Some(Ok(outcome) | Err(outcome))) => outcome,
        Ok(None) => Outcome::Busy,
        Err(e) => Outcome::NotKnown(format!("the lock of {} cannot be asked: {e}", f.slot)),
    }
}

/// The exit code and the words of an outcome.
fn told(outcome: Outcome) -> (i32, String) {
    match outcome {
        Outcome::Gone => (0, "gone".into()),
        Outcome::NotThere => (0, "not there".into()),
        Outcome::WouldGo(at, made) => {
            let size = looked_through(&at).map_or_else(
                |e| format!("size not known: {e}"),
                |b| format!("{:.1} GiB", b as f64 / 1_073_741_824.0),
            );
            let made = utc(made);
            (0, format!("would go: the slot is free, {}, made {made}, {size}", at.display()))
        }
        Outcome::Busy => (5, "skipped: the slot is busy".into()),
        Outcome::Left(why) => (5, format!("left: {why}")),
        Outcome::NotKnown(why) => (6, format!("not known: {why}")),
    }
}

struct Asked {
    folders: Vec<Listed>,
    apply: bool,
    minutes: u64,
}

fn parse(args: &[String]) -> R<Asked> {
    let usage = |why: String| Stop::line(2, format!("::error::remove-named: {why}. {USAGE}"));
    let (mut folders, mut apply, mut minutes) = (Vec::new(), false, 15);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            APPLY => apply = true,
            MINUTES => {
                let given = args.next().and_then(|n| n.parse().ok()).filter(|n| (1..=60).contains(n));
                minutes = given.ok_or_else(|| usage("--minutes wants 1 to 60".into()))?;
            }
            name => folders.push(Listed::of(name).map_err(usage)?),
        }
    }
    if folders.is_empty() {
        return Err(usage("no folder is named".into()));
    }
    Ok(Asked { folders, apply, minutes })
}

/// The command.
pub fn command(ctx: &Ctx, args: &[String], io: &mut Sinks<'_>) -> R<()> {
    let asked = parse(args)?;
    let home = super::home::ci_home(ctx)?;
    let home = winpath::real(Path::new(&home)).map_err(|e| Stop::die(format!("the CI home cannot be resolved: {e}")))?;
    let way = Way {
        delete: if asked.apply { Some(&delete_here) } else { None },
        made: &|at| at.symlink_metadata()?.created(),
        // clock: matter — how long the job goes on starting folders, so that it keeps no place of the runner all day
        until: Instant::now() + Duration::from_secs(asked.minutes * 60),
    };
    run(&home, &asked.folders, &way, io)
}

/// Goes through the folders and tells of each as soon as it is done.
fn run(home: &Path, folders: &[Listed], way: &Way<'_>, io: &mut Sinks<'_>) -> R<()> {
    // The home's path holds the account's name.
    let (shown, mixed) = (home.display().to_string(), super::home::mixed(home));
    let plain = |text: String| text.replace(&shown, "<CI home>").replace(&mixed, "<CI home>");
    // Every job that uses these folders has taken a slot there. Asked before the first lock, which would make the folder.
    let slots = match there(home.join("slots").metadata()) {
        There::Yes(m) if m.is_dir() => Ok(()),
        There::Yes(_) | There::No => Err("it has no folder 'slots'".to_string()),
        There::NotKnown(e) => Err(format!("its folder 'slots' cannot be looked at: {e}")),
    };
    slots.map_err(|why| {
        let why = plain(why);
        Stop::line(
            6,
            format!(
                "::error::remove-named: this is not the CI home that the jobs use, {why}. Nothing was done. Next: check PADDOCK_CI_HOME"
            ),
        )
    })?;
    let mode = if way.delete.is_some() {
        "delete"
    } else {
        "dry run, nothing changes"
    };
    let mut code = 0;
    for f in folders {
        io.say(format!("remove-named: {} (slot {}) starts: {mode}", f.name, f.slot));
        let began = Instant::now();
        let (its_code, said) = told(one(home, *f, way));
        code = code.max(its_code);
        io.value(plain(format!("{} | {said} | {} s", f.name, began.elapsed().as_secs())));
    }
    // What a stopped run left of a folder that this one was not asked for.
    for name in LIST.iter().filter(|name| folders.iter().all(|a| a.name != **name)) {
        let f = Listed::of(name).map_err(Stop::die)?;
        let (its_code, said) = match place(home, &f.away()) {
            Ok(None) => continue,
            Ok(Some(_)) => (5, format!("left by an earlier run; name {} to finish it", f.name)),
            Err(outcome) => told(outcome),
        };
        code = code.max(its_code);
        io.value(plain(format!("{} | {said}", f.away())));
    }
    if code == 0 { Ok(()) } else { Err(Stop::silent(code)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_host::links::{Links, OsLinks};
    use crate::ci_isolation::testkit::{ctx, go};
    use paddock_slots::{FsLocks, SlotLocks};
    use std::cell::RefCell;
    use std::io::Write;
    use std::rc::Rc;

    const S1: &str = "target-run-test-s1";
    const S3: &str = "target-run-test-s3";
    const S3_AWAY: &str = "target-removing-run-test-s3";

    /// A made-up CI home with these folders, each with a file two levels down, and `outside` beside it.
    struct Made {
        d: tempfile::TempDir,
        home: PathBuf,
    }

    impl Made {
        fn with(names: &[&str]) -> Made {
            let d = tempfile::tempdir().unwrap();
            let home = winpath::real(d.path()).unwrap().join("ci");
            std::fs::create_dir_all(home.join("slots")).unwrap();
            for at in names.iter().map(|n| home.join(n)).chain([d.path().join("outside")]) {
                std::fs::create_dir_all(at.join("debug/some")).unwrap();
                std::fs::write(at.join("debug/some/x.pdb"), b"x").unwrap();
            }
            Made { d, home }
        }

        /// The real command, for which every folder here is newer than the yes.
        fn command(&self, args: &[&str]) -> (i32, String, String) {
            let c = ctx(&[("PADDOCK_CI_HOME", &self.home.display().to_string())]);
            go(&c, &[&["remove-named"], args].concat())
        }

        /// The same with folders that count as made on 1 January 1970, and this delete.
        fn with_delete(&self, names: &[&str], delete: &Delete<'_>) -> (i32, String) {
            let way = Way {
                delete: Some(delete),
                made: &|_| Ok(SystemTime::UNIX_EPOCH),
                until: Instant::now() + Duration::from_secs(600),
            };
            self.run(names, &way)
        }

        fn delete(&self, names: &[&str]) -> (i32, String) {
            self.with_delete(names, &delete_here)
        }

        fn run(&self, names: &[&str], way: &Way<'_>) -> (i32, String) {
            let folders: Vec<Listed> = names.iter().map(|n| Listed::of(n).unwrap()).collect();
            let mut out = Vec::new();
            let mut io = Sinks {
                out: &mut out,
                err: &mut std::io::sink(),
            };
            let code = run(&self.home, &folders, way, &mut io).map_or_else(|stop| stop.code, |()| 0);
            (code, String::from_utf8(out).unwrap())
        }

        /// The folder is there with its file.
        fn whole(&self, name: &str) -> bool {
            self.home.join(name).join("debug/some/x.pdb").try_exists().unwrap()
        }

        fn there(&self, name: &str) -> bool {
            matches!(there(self.home.join(name).symlink_metadata()), There::Yes(_))
        }

        /// A symlink on Unix, a junction on Windows, from this place in the home to `outside`.
        fn link(&self, at: &str) {
            let env = crate::process_env::vars().collect();
            let links = OsLinks {
                env: &env,
                windows: cfg!(windows),
            };
            links.link_dir(&self.home.join("../outside"), &self.home.join(at)).unwrap();
            assert!(self.whole(at), "the link works");
        }

        fn outside_is_whole(&self) -> bool {
            self.d.path().join("outside/debug/some/x.pdb").try_exists().unwrap()
        }
    }

    #[test]
    fn the_named_folder_goes_and_every_other_one_stays() {
        // The last one is the name that a removal with a rename of its own would take: ours deletes the folder where it is.
        let others = [
            S1,
            "target-run-test-s4",
            "target-dyno-app-s3",
            "sccache-s3",
            "target-removing-run-test-s3.going",
        ];
        let made = Made::with(&[&[S3], &others[..]].concat());
        let (code, out) = made.delete(&[S3]);
        assert_eq!(code, 0, "{out}");
        assert!(out.starts_with("target-run-test-s3 | gone |"), "{out}");
        assert!(!made.there(S3) && !made.there(S3_AWAY));
        assert!(others.iter().all(|o| made.whole(o)));
        assert!(made.delete(&[S3]).1.contains("| not there |"), "a second run has nothing to do");
    }

    #[test]
    fn a_dry_run_says_what_would_go_and_changes_nothing() {
        let made = Made::with(&[S3]);
        let way = Way {
            delete: None,
            made: &|_| Ok(SystemTime::UNIX_EPOCH),
            until: Instant::now() + Duration::from_secs(600),
        };
        let (code, out) = made.run(&[S3], &way);
        assert_eq!(code, 0);
        assert!(
            out.contains("would go: the slot is free, <CI home>") && out.contains("made 1970-01-01T00:00:00Z"),
            "{out}"
        );
        assert!(!out.contains(&made.home.display().to_string()), "{out}");
        assert!(made.whole(S3) && !made.there(S3_AWAY));
    }

    /// The real command with the real creation time.
    #[test]
    fn a_folder_built_since_the_yes_stays_and_one_of_unknown_age_too() {
        let made = Made::with(&[S3]);
        for args in [&[S3][..], &[S3, "--apply"]] {
            let (code, out, _) = made.command(args);
            let no_time = made.home.join(S3).metadata().unwrap().created().is_err();
            let (want, words) = if no_time {
                (6, "cannot be read, so it stays")
            } else {
                (5, "built since the yes (20")
            };
            assert!(code == want && out.contains(words), "{code} {out}");
            assert!(made.whole(S3) && !made.there(S3_AWAY));
        }
        let yes = SystemTime::UNIX_EPOCH + Duration::from_secs(YES);
        let until = Instant::now() + Duration::from_secs(600);
        let not_known = |_: &Path| Err(std::io::Error::other("no such time here"));
        assert_eq!(
            made.run(
                &[S3],
                &Way {
                    delete: Some(&delete_here),
                    made: &not_known,
                    until
                }
            )
            .0,
            6
        );
        assert_eq!(
            made.run(
                &[S3],
                &Way {
                    delete: Some(&delete_here),
                    made: &|_| Ok(yes),
                    until
                }
            )
            .0,
            5
        );
        assert!(made.whole(S3) && !made.there(S3_AWAY));
        let before = yes - Duration::from_secs(1);
        assert_eq!(
            made.run(
                &[S3],
                &Way {
                    delete: Some(&delete_here),
                    made: &|_| Ok(before),
                    until
                }
            )
            .0,
            0
        );
        assert!(!made.there(S3));
        assert_eq!(utc(yes), "2027-01-01T01:05:00Z");
    }

    #[test]
    fn a_name_that_is_not_on_the_list_stops_the_run_before_anything_goes() {
        let names = [S3, "target-run-test-s4", "target-dyno-app-s3"];
        let made = Made::with(&names);
        for bad in [
            names[1],
            names[2],
            "target-paddock-crate-s3",
            "../ci/target-run-test-s3",
            "target-run-test-s*",
            "",
            ".",
        ] {
            let (code, out, err) = made.command(&[S3, bad, "--apply"]);
            assert_eq!((code, out.as_str()), (2, ""), "{bad}");
            assert!(err.contains("is not on the list"), "{err}");
        }
        assert!(names.iter().all(|n| made.whole(n)));
        assert_eq!(made.command(&["--apply"]).0, 2, "no name");
        assert_eq!(made.command(&[S3, "--minutes", "0"]).0, 2);
    }

    #[test]
    fn every_name_of_the_list_ends_in_its_slot() {
        for name in LIST {
            let f = Listed::of(name).unwrap();
            assert!(
                name.ends_with(&format!("-{}", f.slot)) && f.away().starts_with("target-removing-"),
                "{name}"
            );
        }
    }

    #[test]
    fn a_home_without_slots_is_not_the_jobs_home() {
        let made = Made::with(&[S3]);
        std::fs::rename(made.home.join("slots"), made.home.join("other")).unwrap();
        let (code, out, err) = made.command(&[S3, "--apply"]);
        assert_eq!((code, out.as_str()), (6, ""));
        assert!(err.contains("not the CI home that the jobs use"), "{err}");
        assert_eq!(made.delete(&[S3]).0, 6);
        assert!(made.whole(S3) && !made.there("slots"), "nothing was made");
    }

    #[test]
    fn a_busy_slot_is_skipped_and_the_free_one_goes() {
        let made = Made::with(&[S3, S1]);
        let job = FsLocks::new(&made.home)
            .try_lock(SlotId::new(3).unwrap())
            .unwrap()
            .expect("the slot is free");
        let (code, out) = made.delete(&[S3, S1]);
        assert_eq!(code, 5);
        assert!(out.contains("target-run-test-s3 | skipped: the slot is busy"), "{out}");
        assert!(made.whole(S3) && !made.there(S1));
        drop(job);
        assert_eq!(made.delete(&[S3]).0, 0);
    }

    #[test]
    fn the_lock_is_held_while_the_delete_runs() {
        let made = Made::with(&[S3]);
        let asked = std::cell::Cell::new(false);
        let (code, _) = made.with_delete(&[S3], &|below, target| {
            let job = FsLocks::new(&made.home).try_lock(SlotId::new(3).unwrap()).unwrap();
            assert!(job.is_none(), "a job could take the slot");
            asked.set(true);
            delete_here(below, target)
        });
        assert!(code == 0 && asked.get());
    }

    #[test]
    fn the_lock_of_another_slot_removes_nothing() {
        let made = Made::with(&[S3]);
        let f = Listed::of(S3).unwrap();
        let way = Way {
            delete: Some(&delete_here),
            made: &|_| Ok(SystemTime::UNIX_EPOCH),
            until: Instant::now() + Duration::from_secs(600),
        };
        let said = Held::under(&made.home, SlotId::new(1).unwrap(), |held| remove(held, &made.home, f, &way)).unwrap();
        assert!(matches!(said, Some(Err(Outcome::Left(_)))), "{said:?}");
        assert!(made.whole(S3));
    }

    /// At the folder's own name, and at the name that it is renamed to.
    #[test]
    fn a_link_is_refused_and_it_and_its_target_stay() {
        for name in [S3, S3_AWAY] {
            let made = Made::with(&[]);
            made.link(name);
            let (code, out) = made.delete(&[S3]);
            assert_eq!(code, 5, "{out}");
            assert!(out.contains("is a link or no folder"), "{out}");
            assert!(made.whole(name) && made.outside_is_whole(), "{name}");
        }
    }

    #[test]
    fn a_link_inside_the_folder_goes_and_what_it_points_to_stays() {
        let made = Made::with(&[S3]);
        made.link(&format!("{S3}/debug/link"));
        made.link(&format!("{S3}/link"));
        let (code, out) = made.delete(&[S3]);
        assert_eq!(code, 0, "{out}");
        assert!(!made.there(S3) && !made.there(S3_AWAY));
        assert!(made.outside_is_whole());
    }

    /// On a system that finds a file whatever its case, the folder is found and left; on another one nothing has the name.
    #[test]
    fn a_folder_of_the_name_in_another_case_stays() {
        let other = "target-Run-test-s3";
        let made = Made::with(&[other]);
        let found = made.there(S3);
        let (code, out) = made.delete(&[S3]);
        assert_eq!(code, if found { 5 } else { 0 }, "{out}");
        assert!(made.whole(other));
    }

    #[test]
    fn a_rerun_finishes_a_stopped_removal_and_leaves_what_was_built_since() {
        let made = Made::with(&[S3_AWAY]);
        assert_eq!(made.delete(&[S3]).0, 0);
        assert!(!made.there(S3_AWAY));

        let made = Made::with(&[S3_AWAY, S3]);
        let (code, out) = made.delete(&[S3]);
        assert_eq!(code, 5);
        assert!(out.contains("the folder built since then stays"), "{out}");
        assert!(!made.there(S3_AWAY) && made.whole(S3));
    }

    #[test]
    fn a_rest_of_a_folder_that_was_not_named_is_no_success() {
        let made = Made::with(&[S3_AWAY, S1]);
        let (code, out) = made.delete(&[S1]);
        assert_eq!(code, 5);
        assert!(out.contains("target-removing-run-test-s3 | left by an earlier run"), "{out}");
        assert!(!made.there(S1) && made.whole(S3_AWAY));
    }

    #[test]
    fn a_delete_that_stops_or_does_nothing_names_the_rest() {
        let made = Made::with(&[S3]);
        let stops = |_: &Path, _: &Path| Err(RemoveError::Failed("in use".into()));
        let nothing = |_: &Path, _: &Path| Ok(true);
        for (said, why) in [
            (
                made.with_delete(&[S3], &stops),
                "left: the delete stopped: in use. The rest is in <CI home>",
            ),
            (
                made.with_delete(&[S3], &nothing),
                "left: it is still there after the delete. The rest is in <CI home>",
            ),
        ] {
            assert!(said.0 == 5 && said.1.contains(why) && said.1.contains(S3_AWAY), "{said:?}");
        }
        assert!(!made.there(S3) && made.whole(S3_AWAY));
        assert_eq!(made.delete(&[S3]).0, 0, "the same command finishes it");
    }

    #[test]
    fn no_folder_starts_after_the_time_is_up() {
        let made = Made::with(&[S3]);
        let way = Way {
            delete: Some(&delete_here),
            made: &|_| Ok(SystemTime::UNIX_EPOCH),
            until: Instant::now(),
        };
        let (code, out) = made.run(&[S3], &way);
        assert!(code == 5 && out.contains("left: not tried, the time was up"), "{out}");
        assert!(made.whole(S3));
    }

    /// Output that the delete of a later folder can read.
    #[derive(Clone, Default)]
    struct Shared(Rc<RefCell<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_folder_is_told_of_before_the_next_one_starts() {
        let made = Made::with(&[S3, S1]);
        let mut out = Shared::default();
        let (seen, told) = (out.clone(), RefCell::new(Vec::new()));
        let delete = |below: &Path, target: &Path| {
            told.borrow_mut().push(String::from_utf8(seen.0.borrow().clone()).unwrap());
            delete_here(below, target)
        };
        let way = Way {
            delete: Some(&delete),
            made: &|_| Ok(SystemTime::UNIX_EPOCH),
            until: Instant::now() + Duration::from_secs(600),
        };
        let folders = [S3, S1].map(|n| Listed::of(n).unwrap());
        run(
            &made.home,
            &folders,
            &way,
            &mut Sinks {
                out: &mut out,
                err: &mut std::io::sink(),
            },
        )
        .unwrap();
        let told = told.borrow();
        assert_eq!((told.len(), told[0].as_str()), (2, ""));
        assert!(told[1].starts_with("target-run-test-s3 | gone |"), "{told:?}");
    }

    /// A program has a file of the folder open: for itself alone, and as most programs do.
    #[cfg(windows)]
    #[test]
    fn a_folder_with_an_open_file_stays_as_it_was() {
        use std::os::windows::fs::OpenOptionsExt;
        const SHARED: u32 = 7;
        for share in [0, SHARED] {
            let made = Made::with(&[S3]);
            let file = made.home.join(S3).join("debug/some/x.pdb");
            let open = std::fs::OpenOptions::new().read(true).share_mode(share).open(file).unwrap();
            let (code, out) = made.delete(&[S3]);
            assert_eq!(code, 5, "{share}: {out}");
            assert!(out.contains("it could not be renamed, so it is as it was"), "{share}: {out}");
            drop(open);
            assert!(made.whole(S3) && !made.there(S3_AWAY));
            assert_eq!(made.delete(&[S3]).0, 0);
        }
    }

    /// The folder itself, the rest of one that was not named, and the CI home above both.
    #[cfg(unix)]
    #[test]
    fn what_cannot_be_read_is_not_known_and_stays() {
        use std::os::unix::fs::PermissionsExt;
        for (closed, named) in [(S3, S3), (S3_AWAY, S1), (".", S3)] {
            let made = Made::with(&[S3, S3_AWAY]);
            if closed == S3 {
                delete_here(&made.home, &made.home.join(S3_AWAY)).unwrap();
            }
            // Without the `.`: a closed folder can't be opened again through a path that leads into it.
            let at: PathBuf = made.home.join(closed).components().collect();
            let mode = |m| std::fs::set_permissions(&at, std::fs::Permissions::from_mode(m)).unwrap();
            mode(0o000);
            let refused = std::fs::read_dir(&at).is_err();
            let (code, out) = if refused { made.delete(&[named]) } else { (0, String::new()) };
            mode(0o755);
            if !refused {
                paddock_testkit::not_measured!("this user reads a folder without rights", "run it as a user without that right");
            }
            assert_eq!(code, 6, "{closed}: {out}");
            assert!(made.whole(S3), "{closed}");
        }
    }
}
