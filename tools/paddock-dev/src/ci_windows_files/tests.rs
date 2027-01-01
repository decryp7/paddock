use super::*;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicUsize, Ordering};

const OLD: &str = "0.22.0-10.0.1-14.1-x86_64";

/// What `cargo xwin cache xwin` leaves in a folder.
fn lay(dir: &Path, arches: &str) {
    for part in ["crt", "sdk"] {
        fs::create_dir_all(dir.join("xwin").join(part)).unwrap();
    }
    fs::write(dir.join("xwin/DONE"), format!("{arches}\nx.msi\n")).unwrap();
}

/// Whether something is at `path`; what can't be read fails the test.
fn stands(path: &Path) -> bool {
    match there(path.symlink_metadata()) {
        There::Yes(_) => true,
        There::No => false,
        There::NotKnown(e) => panic!("{}: {e}", path.display()),
    }
}

fn good(dir: &Path) -> Result<(), String> {
    lay(dir, ARCH);
    Ok(())
}

fn aged(path: &Path, days: u64) {
    paddock_env::file_time::set_modified(path, SystemTime::now() - Duration::from_secs(days * 24 * 3600)).unwrap();
}

struct Machine {
    dir: tempfile::TempDir,
    said: RefCell<Vec<String>>,
}

impl Machine {
    fn new() -> Machine {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("sccache")).unwrap();
        Machine {
            dir,
            said: RefCell::default(),
        }
    }
    fn mount(&self) -> PathBuf {
        paddock_env::winpath::real(self.dir.path()).unwrap().join("sccache")
    }
    fn version(&self) -> PathBuf {
        self.mount().join(SHARED).join(version())
    }
    fn own(&self) -> PathBuf {
        self.dir.path().join("job/xwin-files")
    }
    fn files(&self, fetch: Fetch<'_>) -> Result<PathBuf, String> {
        files(&self.mount(), &self.own(), "a test", fetch, &|line| {
            self.said.borrow_mut().push(line)
        })
    }
    fn said(&self, what: &str) -> bool {
        self.said.borrow().iter().any(|l| l.contains(what))
    }
}

#[test]
fn the_first_job_fetches_and_the_next_one_takes_it_and_renews_its_time() {
    let m = Machine::new();
    assert_eq!(m.files(&good).unwrap(), m.version());
    let done = done_of(&m.version());
    aged(&done, 6);
    let old = done.metadata().unwrap().modified().unwrap();
    let taken = m.files(&|_: &Path| panic!("it is there already")).unwrap();
    assert_eq!(taken, m.version());
    assert!(
        done.metadata().unwrap().modified().unwrap() > old,
        "the time of its last use is renewed"
    );
    assert!(!stands(&m.own()) && m.said.borrow().is_empty(), "{:?}", m.said);
}

#[test]
fn of_many_jobs_at_once_one_fetches_and_all_get_whole_files() {
    let m = Machine::new();
    let (mount, own) = (m.mount(), m.own());
    let (fetches, waiting) = (AtomicUsize::new(0), AtomicUsize::new(0));
    // The first one is not done before the three others stand at the maker's lock. Without that lock a second one comes in here.
    let fetch = |dir: &Path| {
        if fetches.fetch_add(1, Ordering::SeqCst) == 0 {
            while waiting.load(Ordering::SeqCst) < 3 && fetches.load(Ordering::SeqCst) == 1 {
                std::thread::yield_now();
            }
        }
        good(dir)
    };
    let job = || {
        let first = std::cell::Cell::new(true);
        let got = files(&mount, &own, "a test", &fetch, &|line| {
            if line.contains(".lock-") && first.replace(false) {
                waiting.fetch_add(1, Ordering::SeqCst);
            }
        })
        .unwrap();
        assert!(whole(&got).unwrap());
        got
    };
    std::thread::scope(|s| {
        let jobs: Vec<_> = (0..4).map(|_| s.spawn(job)).collect();
        for j in jobs {
            assert_eq!(j.join().unwrap(), m.version());
        }
    });
    assert_eq!(fetches.load(Ordering::SeqCst), 1);
}

/// What a stopped maker leaves, and a version that isn't whole, are never taken: the next job makes it anew.
#[test]
fn files_that_are_not_whole_are_made_anew() {
    type Before = fn(&Path);
    let rows: [(&str, Before); 4] = [
        ("no DONE", |v| {
            lay(v, ARCH);
            fs::remove_file(done_of(v)).unwrap();
        }),
        ("another architecture", |v| lay(v, "aarch64")),
        ("no sdk", |v| {
            lay(v, ARCH);
            fs::rename(v.join("xwin/sdk"), v.join("xwin/other")).unwrap();
        }),
        ("a stopped maker", |v| {
            let new = v.with_file_name(format!("{MAKING}{}", version()));
            lay(&new, ARCH);
            fs::write(new.join("half"), "x").unwrap();
        }),
    ];
    for (what, before) in rows {
        let m = Machine::new();
        before(&m.version());
        let fetched = Cell::new(0);
        let got = m
            .files(&|dir: &Path| {
                fetched.set(fetched.get() + 1);
                good(dir)
            })
            .unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(fetched.get() == 1 && whole(&got).unwrap(), "{what}");
        assert!(!stands(&got.join("half")), "{what}: the rest went along");
    }
}

/// Without files the command is red, and nothing half stands in the version's place.
#[test]
fn a_server_that_gives_nothing_leaves_no_version_and_is_an_error() {
    for (what, fetch) in [
        (
            "no answer",
            (|_| Err("the server didn't answer".to_string())) as fn(&Path) -> Result<(), String>,
        ),
        ("stopped half way", |dir| {
            fs::create_dir_all(dir.join("xwin/crt")).unwrap();
            Err("stopped".into())
        }),
        ("ended well with nothing", |_| Ok(())),
        ("only for ARM", |dir| {
            lay(dir, "aarch64");
            Ok(())
        }),
    ] {
        let m = Machine::new();
        let why = m.files(&fetch).expect_err(what);
        assert!(!why.is_empty() && !stands(&m.version()) && !stands(&m.own()), "{what}: {why}");
        assert_eq!(m.files(&good).unwrap(), m.version(), "{what}: the next job repairs it");
    }
}

/// Without the shared folder the job fetches its own files and says so; when that fails too, it is an error.
#[test]
fn a_job_without_the_shared_folder_fetches_its_own_and_says_so() {
    for what in ["missing", "a file", "can't be written"] {
        let m = Machine::new();
        let away = |folder: PathBuf| fs::rename(&folder, folder.with_extension("away")).unwrap();
        match what {
            "missing" => away(m.mount()),
            "a file" => {
                away(m.mount());
                fs::write(m.mount(), "x").unwrap();
            }
            _ => fs::write(m.mount().join(SHARED), "a file where the folder should be").unwrap(),
        }
        assert!(m.files(&|_: &Path| Err("no answer".into())).is_err(), "{what}");
        assert_eq!(m.files(&good).unwrap(), m.own(), "{what}");
        assert!(
            m.said("::notice::windows-files: the shared folder can't be used"),
            "{what}: {:?}",
            m.said
        );
    }
}

#[test]
fn a_new_version_deletes_only_what_nobody_took_for_seven_days() {
    for (what, days, stays) in [("taken yesterday", 1, true), ("taken 8 days ago", 8, false)] {
        let m = Machine::new();
        let old = m.mount().join(SHARED).join(OLD);
        lay(&old, ARCH);
        // The folder's own time doesn't count, only when it was last taken.
        aged(&old, 9 - days);
        aged(&done_of(&old), days);
        let rest = m.mount().join(SHARED).join(format!("{MAKING}{OLD}"));
        fs::create_dir_all(&rest).unwrap();
        aged(&rest, days);
        let other = m.mount().join(SHARED).join("somebody-elses");
        fs::create_dir(&other).unwrap();
        aged(&other, 100);
        m.files(&good).unwrap();
        assert_eq!((stands(&old), stands(&rest)), (stays, stays), "{what}: {:?}", m.said);
        assert!(stands(&other) && stands(&m.version()), "{what}");
    }
}

#[test]
fn a_version_whose_last_use_is_not_known_stays_and_is_named() {
    let m = Machine::new();
    let old = m.mount().join(SHARED).join(OLD);
    fs::create_dir_all(&old).unwrap();
    aged(&old, 100);
    m.files(&good).unwrap();
    assert!(
        stands(&old) && m.said(&format!("{OLD} stays: when it was last used is not known")),
        "{:?}",
        m.said
    );
}

/// The whole command, with a script instead of cargo: the script gets the architecture and the versions, and so do the later steps.
#[cfg(unix)]
#[test]
fn the_command_links_every_folder_and_tells_the_later_steps_the_versions() {
    let m = Machine::new();
    let job = m.dir.path().join("job");
    fs::create_dir(&job).unwrap();
    // As the real one: without the architecture it asks for two.
    let cargo = m.dir.path().join("cargo.sh");
    paddock_testkit::exe::write_program(
        &cargo,
        "#!/bin/sh\n[ \"$*\" = 'xwin cache xwin' ] && [ \"$XWIN_HTTP_RETRIES\" = 5 ] || exit 9\n\
         mkdir -p \"$XWIN_CACHE_DIR/xwin/crt\" \"$XWIN_CACHE_DIR/xwin/sdk\"\n\
         echo \"${XWIN_ARCH-x86_64 aarch64}\" > \"$XWIN_CACHE_DIR/xwin/DONE\"\n\
         echo \"$XWIN_SDK_VERSION $XWIN_CRT_VERSION secret=$A_SECRET\" >> \"$XWIN_CACHE_DIR/xwin/DONE\"\n",
    )
    .unwrap();
    let env = HashMap::from(
        [
            ("PATH", std::env::var("PATH").unwrap()),
            (PADDOCK_SCCACHE_MOUNT.name, m.mount().display().to_string()),
            ("GITHUB_ENV", job.join("env").display().to_string()),
            ("A_SECRET", "x".into()),
        ]
        .map(|(k, v)| (k.to_string(), v)),
    );
    let folders = [job.join("clippy"), job.join("look")];
    let start = |env: &HashMap<String, String>| {
        let mut err = Vec::new();
        let done = run_with(&folders, &cargo.to_string_lossy(), env, &mut err);
        (done, String::from_utf8(err).unwrap())
    };
    let (done, err) = start(&env);
    assert_eq!(done, Ok(()), "{err}");
    assert!(err.contains("windows-files: fetched into"), "{err}");
    for folder in &folders {
        assert_eq!(fs::read_link(folder.join("xwin")).unwrap(), m.version().join("xwin"));
        let text = fs::read_to_string(folder.join("xwin/DONE")).unwrap();
        assert_eq!(text, format!("{ARCH}\n{SDK} {CRT} secret=\n"));
    }
    assert_eq!(
        fs::read_to_string(job.join("env")).unwrap(),
        format!("XWIN_ARCH={ARCH}\nXWIN_SDK_VERSION={SDK}\nXWIN_CRT_VERSION={CRT}\n")
    );
    let (again, err) = start(&env);
    assert!(again.is_ok() && err.contains("windows-files: taken from"), "{err}");
    // Nobody to tell: nothing is fetched or linked.
    let mut alone = env.clone();
    alone.remove("GITHUB_ENV");
    assert!(start(&alone).0.unwrap_err().contains("GITHUB_ENV"));
    fs::remove_file(folders[0].join("xwin")).unwrap();
    fs::create_dir(folders[0].join("xwin")).unwrap();
    assert!(start(&env).0.unwrap_err().contains("is something else already"));
}

/// The files' versions are the image's and stand in one place.
#[test]
fn the_image_brings_the_version_that_makes_the_files() {
    let image = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ci-image/Dockerfile")).unwrap();
    let pins: Vec<&str> = image.lines().filter_map(|l| l.strip_prefix("ARG XWIN_VERSION=")).collect();
    assert!(
        !pins.is_empty() && pins.iter().all(|v| *v == CARGO_XWIN),
        "{pins:?}, and the folder is named after {CARGO_XWIN}"
    );
}
