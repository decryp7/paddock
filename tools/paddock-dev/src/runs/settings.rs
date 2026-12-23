//! The settings of the program record and of its views, read by this one reader: what is recorded, when a silent or spinning program
//! counts as hung, what each program is for, and what the views need to know of the CI's jobs and logs. The code names no tool; the file does, so another repository brings a file of its own.
//!
//! Strict: a missing file, section or key, an unknown one, or a value outside its bounds is an error that names it, never a default.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::path::Path;
use std::time::Duration;
use toml::{Table, Value};

/// The file, relative to the repository's root.
pub const RUNS: &str = "docs/runs.toml";

/// What the judge does with a program it finds hung.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JudgeMode {
    /// Says so in the record and lets it go on.
    Report,
    /// Says so and ends it with everything it started.
    End,
}

/// What a program is for: it decides which steps go through the launcher. A view sums time by the step's own kind, not by this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// Builds code.
    Compile,
    /// Fetches or installs what the work needs.
    Setup,
    /// Runs tests.
    Test,
    /// Packs an installer.
    Installer,
    /// Recorded by its name, with no kind of its own: the same program does different work each time.
    Tool,
}

impl Kind {
    /// Every kind.
    pub const ALL: [Kind; 5] = [Kind::Compile, Kind::Setup, Kind::Test, Kind::Installer, Kind::Tool];

    /// Its key in the file.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Compile => "compile",
            Kind::Setup => "setup",
            Kind::Test => "test",
            Kind::Installer => "installer",
            Kind::Tool => "tool",
        }
    }
}

/// The settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Off: the launcher only starts the command, wherever it runs, and judges nothing.
    pub enabled: bool,
    /// How often the machine's state is written.
    pub sample: Duration,
    /// What the judge does.
    pub judge: JudgeMode,
    /// A step or an outside program with no progress for this long is hung.
    pub step_silence: Duration,
    /// The same for a test.
    pub test_silence: Duration,
    /// Processor time, not time, without output, reading or writing after which a program spins.
    pub spin_cpu: Duration,
    /// The variable that holds the id of the session a command on this machine belongs to; `None`: there is none.
    pub session: Option<String>,
    /// The programs whose version is asked once at a job's end.
    pub tools: Vec<String>,
    kinds: BTreeMap<String, Kind>,
    /// The workflow file whose runs decide a landing.
    pub workflow: String,
    /// The step that notes which test results a cache may use later; empty when there is none.
    pub record_step: String,
    /// Words of a warning, in lower case, that say a helper which should be live is not.
    pub helpers: Vec<String>,
    /// The jobs whose work one cache could save: the group's name, then the jobs' ids in the workflow file.
    pub groups: BTreeMap<String, Vec<String>>,
    /// What a job does from the line of its log on that a pattern matches: (kind, pattern).
    pub phases: Vec<(String, String)>,
}

/// A section of the file, its keys taken out one by one.
struct Section<'a> {
    name: &'a str,
    keys: Table,
}

impl Section<'_> {
    fn open<'a>(file: &mut Table, name: &'a str) -> Result<Section<'a>, String> {
        match file.remove(name) {
            Some(Value::Table(keys)) => Ok(Section { name, keys }),
            Some(_) => Err(format!("`{name}` is not a section")),
            None => Err(format!("the section `[{name}]` is missing")),
        }
    }

    fn take(&mut self, key: &str) -> Result<Value, String> {
        self.keys
            .remove(key)
            .ok_or_else(|| format!("`{key}` is missing in `[{}]`", self.name))
    }

    fn number(&mut self, key: &str, range: RangeInclusive<u64>) -> Result<u64, String> {
        self.take(key)?
            .as_integer()
            .and_then(|n| u64::try_from(n).ok())
            .filter(|n| range.contains(n))
            .ok_or_else(|| {
                format!(
                    "`{key}` in `[{}]` must be a whole number from {} to {}",
                    self.name,
                    range.start(),
                    range.end()
                )
            })
    }

    fn close(self) -> Result<(), String> {
        match self.keys.keys().next() {
            Some(k) => Err(format!("unknown key `{k}` in `[{}]`", self.name)),
            None => Ok(()),
        }
    }
}

/// A program's file name as the settings compare it: `Cargo.EXE` is `cargo`.
fn plain(program: &str) -> String {
    let low = program.to_ascii_lowercase();
    low.strip_suffix(".exe").map(str::to_string).unwrap_or(low)
}

impl Settings {
    /// The settings in `text`.
    pub fn parse(text: &str) -> Result<Settings, String> {
        Settings::parts(text).map_err(|e| format!("{RUNS} cannot be read: {e}"))
    }

    fn parts(text: &str) -> Result<Settings, String> {
        let mut file: Table = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
        let mut record = Section::open(&mut file, "record")?;
        let mut judge = Section::open(&mut file, "judge")?;
        let mut kinds = Section::open(&mut file, "kinds")?;
        let mut why = Section::open(&mut file, "why")?;
        let warnings = Section::open(&mut file, "warnings")?;
        let groups = Section::open(&mut file, "groups")?;
        let phases = Section::open(&mut file, "phases")?;
        if let Some(k) = file.keys().next() {
            return Err(format!("unknown section or key `{k}`"));
        }
        let minutes = |n: u64| Duration::from_secs(n * 60);
        let settings = Settings {
            enabled: record
                .take("enabled")?
                .as_bool()
                .ok_or("`enabled` in `[record]` must be true or false")?,
            sample: Duration::from_millis(record.number("sample_ms", 1000..=60_000)?),
            session: match record.take("session")? {
                Value::String(v) => Some(v).filter(|v| !v.is_empty()),
                _ => return Err("`session` in `[record]` must be the name of a variable, or empty".into()),
            },
            tools: match record.take("tools")? {
                Value::Array(all) => {
                    let names: Option<Vec<String>> = all.iter().map(|t| t.as_str().map(str::to_string)).collect();
                    names.ok_or("`tools` in `[record]` must be a list of programs")?
                }
                _ => return Err("`tools` in `[record]` must be a list of programs".into()),
            },
            judge: match judge.take("mode")?.as_str() {
                Some("report") => JudgeMode::Report,
                Some("end") => JudgeMode::End,
                _ => return Err("`mode` in `[judge]` must be \"report\" or \"end\"".into()),
            },
            step_silence: minutes(judge.number("step_silence_min", 1..=240)?),
            test_silence: minutes(judge.number("test_silence_min", 1..=240)?),
            spin_cpu: minutes(judge.number("spin_cpu_min", 1..=240)?),
            kinds: programs(&mut kinds)?,
            workflow: match why.take("workflow")? {
                Value::String(w) if !w.is_empty() => w,
                _ => return Err("`workflow` in `[why]` must be the path of a file".into()),
            },
            record_step: match why.take("record_step")? {
                Value::String(w) => w,
                _ => return Err("`record_step` in `[why]` must be a step's name".into()),
            },
            helpers: match lists(&warnings)?.as_slice() {
                [(k, words)] if k == "helpers" => words.iter().map(|w| w.to_lowercase()).collect(),
                _ => return Err("`[warnings]` holds `helpers` and nothing else".into()),
            },
            groups: lists(&groups)?.into_iter().collect(),
            phases: lists(&phases)?
                .into_iter()
                .flat_map(|(kind, patterns)| patterns.into_iter().map(move |p| (kind.clone(), p)))
                .collect(),
        };
        for (_, p) in &settings.phases {
            regex::Regex::new(p).map_err(|e| format!("a pattern in `[phases]` cannot be read: {e}"))?;
        }
        record.close()?;
        judge.close()?;
        kinds.close()?;
        why.close()?;
        Ok(settings)
    }

    /// The settings of the repository at `root`.
    pub fn read(root: &Path) -> Result<Settings, String> {
        let text = std::fs::read_to_string(root.join(RUNS)).map_err(|e| format!("{RUNS} cannot be read: {e}"))?;
        Settings::parse(&text)
    }

    /// What a program is for, by its file name. `None`: the file does not list it, and its name is not written into a record.
    pub fn kind_of(&self, program: &str) -> Option<Kind> {
        self.kinds.get(&plain(program)).copied()
    }
}

/// A section whose keys are names of its own, each with a list of texts that is not empty.
fn lists(section: &Section<'_>) -> Result<Vec<(String, Vec<String>)>, String> {
    let name = section.name;
    let texts = |v: &Value| -> Option<Vec<String>> {
        let list: Option<Vec<String>> = v.as_array()?.iter().map(|t| t.as_str().map(str::to_string)).collect();
        list.filter(|l| !l.is_empty() && l.iter().all(|t| !t.is_empty()))
    };
    if section.keys.is_empty() {
        return Err(format!("`[{name}]` is empty"));
    }
    section
        .keys
        .iter()
        .map(|(k, v)| match texts(v) {
            Some(l) => Ok((k.clone(), l)),
            None => Err(format!("`{k}` in `[{name}]` must be a list of texts, at least one")),
        })
        .collect()
}

/// Every listed program with its kind; a program stands in one list only.
fn programs(section: &mut Section<'_>) -> Result<BTreeMap<String, Kind>, String> {
    let mut out = BTreeMap::new();
    for kind in Kind::ALL {
        let list = section.take(kind.word())?;
        let names = list
            .as_array()
            .ok_or_else(|| format!("`{}` in `[kinds]` is not a list", kind.word()))?;
        for name in names {
            let name = name
                .as_str()
                .filter(|n| !n.is_empty() && plain(n) == **n && !n.contains(['/', '\\', ' ']))
                .ok_or_else(|| format!("{name:?} in `[kinds]` is not a program's file name (lower case, no path, no `.exe`)"))?;
            if out.insert(name.to_string(), kind).is_some() {
                return Err(format!("`{name}` stands twice in `[kinds]`"));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "[record]\nenabled = true\nsample_ms = 5000\nsession = \"AGENT_SESSION\"\ntools = [\"make\"]\n[judge]\nmode = \"report\"\nstep_silence_min = 30\ntest_silence_min = 15\nspin_cpu_min = 15\n[kinds]\ncompile = [\"make\"]\nsetup = [\"fetch\"]\ntest = []\ninstaller = [\"pack\"]\ntool = [\"sh\"]\n[why]\nworkflow = \"w.yml\"\nrecord_step = \"Record\"\n[warnings]\nhelpers = [\"no cache\"]\n[groups]\nlibs = [\"lib\"]\n[phases]\ntest = [\"^Starting\"]\n";

    #[test]
    fn the_file_gives_the_settings_and_a_programs_kind() {
        let s = Settings::parse(GOOD).unwrap();
        assert_eq!((s.enabled, s.sample, s.judge), (true, Duration::from_secs(5), JudgeMode::Report));
        assert_eq!(
            (s.session.as_deref(), s.tools.as_slice()),
            (Some("AGENT_SESSION"), &["make".to_string()][..])
        );
        assert_eq!(
            (s.step_silence.as_secs(), s.test_silence.as_secs(), s.spin_cpu.as_secs()),
            (1800, 900, 900)
        );
        assert_eq!(s.kind_of("make"), Some(Kind::Compile));
        assert_eq!(s.kind_of("Make.EXE"), Some(Kind::Compile));
        assert_eq!(s.kind_of("cc"), None);
        assert_eq!((s.workflow.as_str(), &s.groups["libs"]), ("w.yml", &vec!["lib".to_string()]));
        assert_eq!(s.phases, [("test".to_string(), "^Starting".to_string())]);
        assert_eq!(
            Settings::parse(&GOOD.replace("\"report\"", "\"end\"")).unwrap().judge,
            JudgeMode::End
        );
    }

    #[test]
    fn a_wrong_file_is_refused_by_name_and_never_filled_with_defaults() {
        let cases = [
            ("sample_ms", "sample_millis", "`sample_ms` is missing"),
            (
                "sample_ms = 5000",
                "sample_ms = 5000\ncolour = 1",
                "unknown key `colour` in `[record]`",
            ),
            ("[kinds]", "[server]\nurl = \"x\"\n[kinds]", "unknown section or key `server`"),
            ("[record]", "v = 2\n[record]", "unknown section or key `v`"),
            ("[judge]", "[judges]", "the section `[judge]` is missing"),
            ("\"report\"", "\"off\"", "`mode` in `[judge]` must be"),
            ("enabled = true", "enabled = 1", "`enabled` in `[record]` must be"),
            ("step_silence_min = 30", "step_silence_min = 0", "from 1 to 240"),
            ("sample_ms = 5000", "sample_ms = 10", "from 1000 to 60000"),
            ("[\"sh\"]", "[\"make\"]", "`make` stands twice"),
            ("[\"sh\"]", "[\"/bin/sh\"]", "not a program's file name"),
            ("test = []\n", "", "`test` is missing in `[kinds]`"),
            ("\"w.yml\"", "3", "`workflow` in `[why]` must be"),
            ("\"Record\"", "3", "`record_step` in `[why]` must be"),
            ("[\"lib\"]", "\"lib\"", "`libs` in `[groups]` must be a list"),
            ("libs = [\"lib\"]\n", "", "`[groups]` is empty"),
            ("^Starting", "(", "a pattern in `[phases]` cannot be read"),
            ("[record]", "[record", "docs/runs.toml cannot be read"),
        ];
        for (from, to, says) in cases {
            assert!(GOOD.contains(from), "{from}");
            let e = Settings::parse(&GOOD.replacen(from, to, 1)).expect_err(to);
            assert!(e.contains(says) && e.contains(RUNS), "{to}: {e}");
        }
    }

    #[test]
    fn this_repositorys_file_is_read_by_the_reader() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        Settings::read(&root).expect("the shipped file");
        let nowhere = Settings::read(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap_err();
        assert!(nowhere.contains(RUNS), "{nowhere}");
    }
}
