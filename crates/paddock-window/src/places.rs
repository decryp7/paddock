//! Where the windows were, remembered from one run to the next: one file for the app ([`Places`]), what a window's place is
//! ([`bounds_now`]) and where a window goes ([`place_for`]). The rules of the numbers are in [`crate::bounds`].

use crate::bounds::{self, Remembered, Restored, SavedBounds};
use paddock_commands::labels::MAIN_LABEL;
use paddock_dialogs::placement::{Monitor, Rect};
use paddock_env::VersionedFile;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The remembered places of the app's windows, and the file that keeps them.
pub struct Places {
    places: Mutex<BTreeMap<String, SavedBounds>>,
    file: Option<VersionedFile<Remembered>>,
}

impl Places {
    /// Reads `file`. A damaged one is kept aside and the last good copy is used, if there is one. Missing, newer, unreadable or damaged
    /// without a copy: no memory. What went wrong is logged.
    /// Without a file the places are remembered for this run only.
    pub fn open(file: Option<PathBuf>) -> Places {
        let file = file.map(|path| VersionedFile::new(path, bounds::BOUNDS_VERSION));
        Places {
            places: Mutex::new(file.as_ref().map(load_bounds).unwrap_or_default()),
            file,
        }
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, SavedBounds>> {
        self.places.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What `key` remembers.
    pub fn saved(&self, key: &str) -> Option<SavedBounds> {
        self.lock().get(key).copied()
    }

    /// Remembers `bounds` under `key` (in memory; [`save`](Self::save) writes the file).
    pub fn remember(&self, key: &str, bounds: SavedBounds) {
        if bounds::valid_key(key)
            && let Some(b) = bounds.sanitized()
        {
            self.lock().insert(key.to_string(), b);
        }
    }

    /// Writes the remembered bounds to the bounds file. A file that a newer version wrote or that could not be read stays as it is,
    /// and the error says so.
    pub fn save(&self) -> Result<(), String> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let places = Remembered::of(&self.lock());
        file.save(&places)
            .map_err(|e| format!("could not save the window bounds: {e}"))
    }
}

fn load_bounds(file: &VersionedFile<Remembered>) -> BTreeMap<String, SavedBounds> {
    let loaded = file.load();
    if let Some(problem) = &loaded.problem {
        log::warn!(Problem = problem.to_string().as_str(); "The places of the windows are not restored as they were saved");
    }
    loaded.value.windows()
}

/// The inner sizes of a new window, logical px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sizes {
    /// Of a window without a remembered one.
    pub default: (f64, f64),
    /// The least, where the screen has room.
    pub min: (f64, f64),
}

/// Where a window for `label` goes among `monitors`: a new `w-<n>` cascades from `parent` (its outer rectangle) with
/// its remembered size; `main` (and a window without a parent) opens at its remembered place. `None`: the builder's
/// default place.
pub fn place_for(
    label: &str,
    saved: Option<SavedBounds>,
    parent: Option<Rect>,
    monitors: &[Monitor],
    sizes: Sizes,
) -> Option<Restored> {
    let size = saved.map_or(sizes.default, |s| (s.width, s.height));
    let cascaded = parent
        .filter(|_| label != MAIN_LABEL)
        .and_then(|p| bounds::cascade(Some(p), size, monitors));
    cascaded.or_else(|| saved.map(|s| bounds::restore(&s, monitors, sizes.min)))
}

/// What a window's place is now, as memory: its current place, or (maximized or full screen) the last normal place
/// with the flag. Read all of it first: when one part is not known, remember nothing. [`Places::remember`] drops nonsense (a zero size).
pub fn bounds_now(
    position: (f64, f64),
    inner_logical: (f64, f64),
    scale: f64,
    maximized: bool,
    fullscreen: bool,
    previous: Option<SavedBounds>,
) -> SavedBounds {
    let current = SavedBounds {
        x: position.0,
        y: position.1,
        width: inner_logical.0,
        height: inner_logical.1,
        scale,
        maximized: false,
        fullscreen: false,
    };
    match previous {
        Some(p) if maximized || fullscreen => SavedBounds {
            maximized,
            fullscreen,
            ..p
        },
        _ => SavedBounds {
            maximized,
            fullscreen,
            ..current
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(x: f64) -> SavedBounds {
        SavedBounds {
            x,
            y: 20.0,
            width: 900.0,
            height: 700.0,
            scale: 1.0,
            maximized: false,
            fullscreen: false,
        }
    }

    #[test]
    fn places_come_back_in_the_next_run_and_nonsense_is_not_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("window-state.json");
        let places = Places::open(Some(file.clone()));
        places.remember("main", place(10.0));
        places.remember("bad key", place(10.0));
        places.remember(
            "window",
            SavedBounds {
                width: -1.0,
                ..place(10.0)
            },
        );
        assert_eq!(
            (places.saved("bad key"), places.saved("window")),
            (None, None)
        );
        places.save().unwrap();
        let next = Places::open(Some(file));
        assert_eq!(next.saved("main"), Some(place(10.0)));
        assert_eq!((next.saved("bad key"), next.saved("window")), (None, None));
        // Without a file nothing is written, and that is no error.
        let here = Places::open(None);
        here.remember("main", place(1.0));
        assert_eq!(
            (here.saved("main"), here.save()),
            (Some(place(1.0)), Ok(()))
        );
    }

    /// Every log line of this crate's `places`, of every test in this process.
    static LOGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

    struct Capture;

    impl log::Log for Capture {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }
        fn log(&self, record: &log::Record<'_>) {
            if record.target() == "paddock_window::places" {
                LOGGED
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(format!("{} {}", record.level(), record.args()));
            }
        }
        fn flush(&self) {}
    }

    #[test]
    fn a_damaged_file_gives_the_places_of_the_last_good_copy_and_the_log_says_so() {
        // Under plain `cargo test` another test of this binary may have set it already; it is the same one.
        if log::set_logger(&Capture).is_ok() {
            log::set_max_level(log::LevelFilter::Warn);
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("window-state.json");
        let places = Places::open(Some(file.clone()));
        for x in [10.0, 20.0] {
            places.remember("main", place(x));
            places.save().unwrap();
        }
        std::fs::write(&file, "{ damaged").unwrap();
        assert_eq!(
            Places::open(Some(file)).saved("main"),
            Some(place(10.0)),
            "the copy that the second save kept"
        );
        let logged = LOGGED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let warning = "WARN The places of the windows are not restored as they were saved";
        assert!(logged.iter().any(|l| l == warning), "{logged:?}");
    }

    #[test]
    fn a_damaged_file_is_kept_and_a_newer_or_unreadable_one_is_never_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("damaged.json");
        std::fs::write(&file, "{ damaged").unwrap();
        let places = Places::open(Some(file.clone()));
        assert_eq!(places.saved("main"), None);
        places.remember("main", place(1.0));
        places.save().unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains("\"main\""));
        assert!(
            std::fs::read_dir(dir.path())
                .unwrap()
                .any(|e| std::fs::read_to_string(e.unwrap().path()).unwrap() == "{ damaged")
        );
        let newer = dir.path().join("newer.json");
        let text = r#"{ "version": 9, "windows": {} }"#;
        std::fs::write(&newer, text).unwrap();
        let folder = dir.path().join("folder.json");
        std::fs::create_dir(&folder).unwrap();
        for (path, why) in [(&newer, "newer version"), (&folder, "could not be read")] {
            let places = Places::open(Some(path.clone()));
            places.remember("main", place(1.0));
            let said = places.save().unwrap_err();
            assert!(said.contains(why), "{said}");
        }
        assert_eq!(std::fs::read_to_string(&newer).unwrap(), text);
    }

    #[test]
    fn a_window_place_cascades_restores_and_tracks_maximized() {
        let sizes = Sizes {
            default: (1280.0, 800.0),
            min: (800.0, 560.0),
        };
        let desk = [Monitor {
            work: Rect {
                x: 0.0,
                y: 0.0,
                width: 2560.0,
                height: 1400.0,
            },
            scale: 1.0,
        }];
        let parent = Rect {
            x: 100.0,
            y: 100.0,
            width: 1300.0,
            height: 900.0,
        };
        let r = place_for("w-2", None, Some(parent), &desk, sizes).unwrap();
        assert_eq!((r.x, r.y, r.width), (132.0, 132.0, 1280.0));
        let saved = SavedBounds {
            x: 9000.0,
            y: 10.0,
            width: 800.0,
            height: 600.0,
            scale: 1.0,
            maximized: false,
            fullscreen: false,
        };
        let r = place_for("main", Some(saved), Some(parent), &desk, sizes).unwrap();
        assert_eq!(
            r.x,
            2560.0 - 800.0,
            "main never cascades; it comes back on screen"
        );
        assert_eq!(place_for("w-2", None, None, &desk, sizes), None);
        // Maximized or full screen: the last normal place is kept with the flag.
        let now = bounds_now((1.0, 2.0), (300.0, 200.0), 2.0, false, false, None);
        assert_eq!(now.sanitized().map(|b| b.scale), Some(2.0));
        let zero = bounds_now((1.0, 2.0), (0.0, 0.0), 1.0, false, false, Some(saved));
        assert_eq!(zero.sanitized(), None, "nonsense is not remembered");
        let max = bounds_now((0.0, 0.0), (2560.0, 1400.0), 1.0, true, false, Some(saved));
        assert_eq!((max.x, max.width, max.maximized), (9000.0, 800.0, true));
        let first = bounds_now((0.0, 0.0), (1.0, 1.0), 1.0, false, true, None);
        assert!(
            first.fullscreen && first.width == 1.0,
            "full screen at once: its size for now"
        );
    }
}
