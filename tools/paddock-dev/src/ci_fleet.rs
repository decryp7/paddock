//! The CI fleet's layout: the one accessor of `docs/ci-fleet.toml` (ER-42, user decision 175, 2026-11-30).
//!
//! Which runner class runs how many jobs at once, and what it keeps for other work. `dev ci build-jobs`, setup-rust's lane count and
//! (through `dev ci fleet <class>`) `conformance/ci/build-jobs.sh` read it here and nowhere else.
//!
//! ```text
//! dev ci fleet <class>      prints `key=value` lines: jobs_per_host, reserved_cores, reserved_ram_mb, rustc_mb, cores, test_threads
//!                           (`-` for a key the class does not set); a class that is not declared takes [default]
//! ```

use clap::Args;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The file, relative to the repository root.
pub const FILE: &str = "docs/ci-fleet.toml";

/// `dev ci fleet`.
#[derive(Args, Debug)]
pub struct FleetArgs {
    /// The runner class (`RUNNER_OS`: Linux, Windows, macOS); empty or unknown takes the default layout.
    #[arg(default_value = "")]
    pub class: String,
}

/// What one runner class runs and keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// Jobs the host runs at once (the runner's capacity), >= 1.
    pub jobs_per_host: i64,
    /// Cores kept for other work, >= 0.
    pub reserved_cores: i64,
    /// RAM in MB kept for other work, >= 0.
    pub reserved_ram_mb: i64,
    /// The estimate of one debug rustc's memory in MB, >= 1.
    pub rustc_mb: i64,
    /// The core count the layout was written for; a host with another count is warned.
    pub cores: Option<i64>,
    /// A fixed number of test threads; `None`: the job's core share.
    pub test_threads: Option<i64>,
}

/// The whole file, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fleet {
    default: Layout,
    classes: BTreeMap<String, Layout>,
}

const KEYS: [&str; 6] = [
    "jobs_per_host",
    "reserved_cores",
    "reserved_ram_mb",
    "rustc_mb",
    "cores",
    "test_threads",
];

fn number(t: &toml::Table, table: &str, key: &str, min: i64) -> Result<Option<i64>, String> {
    match t.get(key) {
        None => Ok(None),
        Some(v) => match v.as_integer() {
            Some(n) if n >= min => Ok(Some(n)),
            _ => Err(format!("{FILE}: [{table}] `{key}` is {v:?}, not a whole number >= {min}")),
        },
    }
}

fn table<'a>(t: &'a toml::Table, name: &str) -> Result<&'a toml::Table, String> {
    t.get(name)
        .and_then(toml::Value::as_table)
        .ok_or_else(|| format!("{FILE}: `{name}` is missing or not a table"))
}

fn check_keys(t: &toml::Table, table: &str) -> Result<(), String> {
    match t.keys().find(|k| !KEYS.contains(&k.as_str())) {
        Some(k) => Err(format!("{FILE}: [{table}] has an unknown key {k:?} (keys: {})", KEYS.join(", "))),
        None => Ok(()),
    }
}

impl Fleet {
    /// The layout from the file's text; an unknown key, a missing default or a value out of range is an error (ER-33), never a guess.
    pub fn parse(text: &str) -> Result<Fleet, String> {
        let root: toml::Table = text.parse().map_err(|e| format!("{FILE} is not TOML: {e}"))?;
        if let Some(k) = root.keys().find(|k| !["default", "class"].contains(&k.as_str())) {
            return Err(format!("{FILE}: unknown table {k:?} (tables: default, class)"));
        }
        let d = table(&root, "default")?;
        check_keys(d, "default")?;
        let need = |key: &str, min: i64| -> Result<i64, String> {
            number(d, "default", key, min)?.ok_or_else(|| format!("{FILE}: [default] has no `{key}`"))
        };
        if d.contains_key("cores") || d.contains_key("test_threads") {
            return Err(format!(
                "{FILE}: [default] takes no `cores` or `test_threads`: they belong to one class"
            ));
        }
        let default = Layout {
            jobs_per_host: need("jobs_per_host", 1)?,
            reserved_cores: need("reserved_cores", 0)?,
            reserved_ram_mb: need("reserved_ram_mb", 0)?,
            rustc_mb: need("rustc_mb", 1)?,
            cores: None,
            test_threads: None,
        };
        let mut classes = BTreeMap::new();
        for (name, v) in table(&root, "class")? {
            let c = v.as_table().ok_or_else(|| format!("{FILE}: [class.{name}] is not a table"))?;
            let at = format!("class.{name}");
            check_keys(c, &at)?;
            let get = |key: &str, min: i64, base: Option<i64>| -> Result<Option<i64>, String> { Ok(number(c, &at, key, min)?.or(base)) };
            classes.insert(
                name.clone(),
                Layout {
                    jobs_per_host: get("jobs_per_host", 1, Some(default.jobs_per_host))?.unwrap_or(default.jobs_per_host),
                    reserved_cores: get("reserved_cores", 0, Some(default.reserved_cores))?.unwrap_or(default.reserved_cores),
                    reserved_ram_mb: get("reserved_ram_mb", 0, Some(default.reserved_ram_mb))?.unwrap_or(default.reserved_ram_mb),
                    rustc_mb: get("rustc_mb", 1, Some(default.rustc_mb))?.unwrap_or(default.rustc_mb),
                    cores: get("cores", 1, None)?,
                    test_threads: get("test_threads", 1, None)?,
                },
            );
        }
        Ok(Fleet { default, classes })
    }

    /// The layout of the checkout at `root`.
    pub fn load(root: &Path) -> Result<Fleet, String> {
        let path = root.join(FILE);
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{FILE} cannot be read at {} ({e})", path.display()))?;
        Fleet::parse(&text)
    }

    /// The layout of the checkout the process runs in (the nearest folder with `.git` above the current one).
    pub fn load_here() -> Result<Fleet, String> {
        let cwd = std::env::current_dir().map_err(|e| format!("the current folder cannot be read ({e})"))?;
        let root: PathBuf = cwd
            .ancestors()
            .find(|d| d.join(".git").exists())
            .map(PathBuf::from)
            .ok_or_else(|| format!("{FILE} cannot be found: {} is not in a checkout", cwd.display()))?;
        Fleet::load(&root)
    }

    /// The layout of a runner class; a class that is not declared (or empty) takes the default.
    pub fn layout(&self, class: &str) -> Layout {
        self.classes.get(class).copied().unwrap_or(self.default)
    }

    /// The classes the file declares, by name.
    pub fn classes(&self) -> impl Iterator<Item = (&str, &Layout)> {
        self.classes.iter().map(|(k, v)| (k.as_str(), v))
    }
}

/// `dev ci fleet <class>`: the class's layout as `key=value` lines, or one `::error::` line and exit 1.
pub fn run(args: &FleetArgs, out: &mut dyn Write) -> i32 {
    match Fleet::load_here() {
        Ok(f) => {
            let l = f.layout(&args.class);
            let opt = |v: Option<i64>| v.map_or("-".to_string(), |n| n.to_string());
            let _ = writeln!(
                out,
                "jobs_per_host={}\nreserved_cores={}\nreserved_ram_mb={}\nrustc_mb={}\ncores={}\ntest_threads={}",
                l.jobs_per_host,
                l.reserved_cores,
                l.reserved_ram_mb,
                l.rustc_mb,
                opt(l.cores),
                opt(l.test_threads)
            );
            0
        }
        Err(e) => {
            let _ = writeln!(
                out,
                "{}",
                crate::log_text::error_line(
                    &e,
                    "fix docs/ci-fleet.toml (its header says what each key means), then run the job again."
                )
            );
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The layout the code and the script had before the file existed (`class_default`, `layout_cores`, DEFAULT_RUSTC_MB), as literals:
    /// the declared file must give exactly these (user decision 175: same numbers, same fallbacks).
    /// (class, jobs per host, cores kept, RAM kept in MB, documented cores).
    const OLD: [(&str, i64, i64, i64, Option<i64>); 4] = [
        ("Linux", 6, 0, 2048, Some(30)),
        ("Windows", 3, 0, 2048, Some(16)),
        ("macOS", 4, 2, 32768, Some(14)),
        // Any other class, and no class at all.
        ("FreeBSD", 1, 0, 2048, None),
    ];

    fn declared() -> Fleet {
        Fleet::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).expect("docs/ci-fleet.toml parses")
    }

    #[test]
    fn the_declared_file_equals_the_numbers_the_code_and_the_script_had() {
        let fleet = declared();
        for (class, share, cores_kept, ram_kept, cores) in OLD {
            let l = fleet.layout(class);
            assert_eq!(
                (
                    l.jobs_per_host,
                    l.reserved_cores,
                    l.reserved_ram_mb,
                    l.cores,
                    l.test_threads,
                    l.rustc_mb
                ),
                (share, cores_kept, ram_kept, cores, None, 1536),
                "{class}"
            );
        }
        assert_eq!(fleet.layout(""), fleet.layout("FreeBSD"), "no class takes the default");
        assert_eq!(fleet.classes().count(), 3, "the three runner classes and no host name");
    }

    #[test]
    fn a_class_leaves_out_what_the_default_says() {
        let f =
            Fleet::parse("[default]\njobs_per_host = 2\nreserved_cores = 1\nreserved_ram_mb = 10\nrustc_mb = 7\n[class.X]\ncores = 8\n")
                .unwrap();
        let l = f.layout("X");
        assert_eq!(
            (l.jobs_per_host, l.reserved_cores, l.reserved_ram_mb, l.rustc_mb, l.cores),
            (2, 1, 10, 7, Some(8))
        );
    }

    #[test]
    fn a_broken_file_is_an_error_never_a_guess() {
        let ok = "[default]\njobs_per_host = 1\nreserved_cores = 0\nreserved_ram_mb = 0\nrustc_mb = 1\n";
        assert!(Fleet::parse(&format!("{ok}[class]\n")).is_ok(), "positive control");
        for (bad, why) in [
            ("not toml [", "not TOML"),
            ("[class.A]\ncores = 1\n", "`default` is missing"),
            (&format!("{ok}[class.A]\ncorez = 1\n") as &str, "unknown key"),
            (&format!("{ok}[class.A]\njobs_per_host = 0\n"), "not a whole number >= 1"),
            (&format!("{ok}[class.A]\njobs_per_host = \"6\"\n"), "not a whole number >= 1"),
            (&format!("{ok}[class.A]\nreserved_cores = -1\n"), "not a whole number >= 0"),
            (&format!("{ok}[hosts]\n"), "unknown table"),
            ("[default]\njobs_per_host = 1\n", "no `reserved_cores`"),
        ] {
            let e = Fleet::parse(bad).expect_err(bad);
            assert!(e.contains(why), "{bad:?}: {e}");
        }
    }
}
