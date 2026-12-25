//! The settings of the program record and of its views, read by this one reader: what is recorded, when a silent or spinning program
//! counts as hung, what each program is for, and what the views need to know of the CI's jobs and logs. The code names no tool; the file does, so another repository brings a file of its own.
//!
//! Strict: a missing file, section or key, an unknown one, or a value outside its bounds is an error that names it, never a default.

use std::collections::{BTreeMap, BTreeSet};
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
    End(Proven),
}

/// That the judge's proofs stand in the file: made by [`Settings::parse`] alone, so nothing can switch the end on without them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Proven(());

/// What one trial of the judge must show before it may end a program (ADR 0131, docs/plans/run-one-program.md, "Trials").
struct Proof {
    /// The section, `[judge.proof.<name>]`.
    name: &'static str,
    /// The least number of CI runs, of cases that are none of the judge's business, and of faults planted for it.
    runs: usize,
    cases: u64,
    planted: u64,
    /// Whether it also proves that the judge looked.
    looks: bool,
}

const PROOFS: [Proof; 4] = [
    // The full scope three times, the judge reporting.
    Proof {
        name: "T4",
        runs: 3,
        cases: 1,
        planted: 0,
        looks: true,
    },
    // Twenty slow healthy programs beside load on each of three systems, and one that is stuck.
    Proof {
        name: "T5",
        runs: 1,
        cases: 60,
        planted: 1,
        looks: false,
    },
    // Paused and unreadable are left alone; silent and spinning are found.
    Proof {
        name: "T6",
        runs: 1,
        cases: 2,
        planted: 2,
        looks: false,
    },
    // A cancelled run and a launcher killed hard leave nothing; a planted leftover is found.
    Proof {
        name: "T7",
        runs: 1,
        cases: 2,
        planted: 1,
        looks: false,
    },
];

impl Proof {
    /// Whether `section` proves it: every number stands there, and none is too small or too large.
    fn check(&self, mut section: Section<'_>) -> Result<(), String> {
        let any = 0..=u64::from(u32::MAX);
        let runs = section.take("runs")?;
        let runs: BTreeSet<i64> = runs.as_array().into_iter().flatten().filter_map(Value::as_integer).collect();
        let cases = section.number("cases", any.clone())?;
        let wrong = section.number("wrong", any.clone())?;
        let planted = section.number("planted", any.clone())?;
        let found = section.number("found", any.clone())?;
        let mut unmet = Vec::new();
        let mut need = |met: bool, what: String| {
            if !met {
                unmet.push(what);
            }
        };
        need(runs.len() >= self.runs, format!("`runs` names fewer than {} CI runs", self.runs));
        need(cases >= self.cases, format!("`cases` is under {}", self.cases));
        need(wrong == 0, format!("`wrong` is {wrong}, not 0"));
        need(planted >= self.planted, format!("`planted` is under {}", self.planted));
        need(found == planted, format!("`found` is {found} of {planted} planted"));
        if self.looks {
            let due = section.number("looks_due", any.clone())?;
            let taken = section.number("looks_taken", any.clone())?;
            let unread = section.number("looks_unread", any)?;
            need(
                due > 0 && taken * 100 >= due * 90,
                format!("{taken} of {due} looks were taken, under 90 %"),
            );
            need(
                unread * 100 <= taken * 5,
                format!("{unread} of {taken} looks could not read, over 5 %"),
            );
        }
        let name = section.name;
        section.close()?;
        if unmet.is_empty() {
            Ok(())
        } else {
            Err(format!("`[{name}]`: {}", unmet.join("; ")))
        }
    }
}

/// Every proof, from the table `proof` of `[judge]`.
fn proven(proof: Option<Value>) -> Result<Proven, String> {
    let mut all = match proof {
        Some(Value::Table(all)) => all,
        _ => Table::new(),
    };
    let checked = PROOFS.iter().map(|p| {
        let name = format!("judge.proof.{}", p.name);
        match all.remove(p.name) {
            Some(Value::Table(keys)) => p.check(Section { name: &name, keys }),
            _ => Err(format!("`[{name}]` is missing")),
        }
    });
    let mut missing: Vec<String> = checked.filter_map(Result::err).collect();
    missing.extend(all.keys().map(|k| format!("unknown proof `{k}`")));
    if missing.is_empty() {
        return Ok(Proven(()));
    }
    Err(format!(
        "`mode = \"end\"` in `[judge]` needs its proofs: {}. Measure them first, or set \"report\"",
        missing.join(", ")
    ))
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
                Some("report") => {
                    // What is measured so far may stand there already.
                    judge.keys.remove("proof");
                    JudgeMode::Report
                }
                Some("end") => JudgeMode::End(proven(judge.keys.remove("proof"))?),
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
    }

    /// Made up: numbers that would be enough.
    const PROVEN: &str = "[judge.proof.T4]\nruns = [1, 2, 3]\ncases = 900\nwrong = 0\nplanted = 0\nfound = 0\nlooks_due = 1000\nlooks_taken = 900\nlooks_unread = 45\n[judge.proof.T5]\nruns = [4]\ncases = 60\nwrong = 0\nplanted = 1\nfound = 1\n[judge.proof.T6]\nruns = [5]\ncases = 2\nwrong = 0\nplanted = 2\nfound = 2\n[judge.proof.T7]\nruns = [6]\ncases = 2\nwrong = 0\nplanted = 1\nfound = 1\n";

    /// The judge may end a program only with its proofs beside the setting, so the setting has no effect without them, also in a worktree.
    #[test]
    fn the_judge_ends_nothing_without_each_of_its_proofs() {
        let end = |proofs: &str| Settings::parse(&format!("{}{proofs}", GOOD.replace("\"report\"", "\"end\"")));
        assert!(matches!(end(PROVEN).unwrap().judge, JudgeMode::End(_)));
        for (from, to, says) in [
            ("T4]", "T3]", "`[judge.proof.T4]` is missing, unknown proof `T3`"),
            ("T7]", "T8]", "`[judge.proof.T7]` is missing"),
            ("runs = [1, 2, 3]", "runs = [1, 2, 2]", "T4]`: `runs` names fewer than 3"),
            (
                "runs = [4]",
                "runs = [\"planned for 2026-12-27\"]",
                "T5]`: `runs` names fewer than 1",
            ),
            ("runs = [4]\n", "", "`runs` is missing in `[judge.proof.T5]`"),
            ("cases = 60", "cases = 59", "`cases` is under 60"),
            ("wrong = 0\nplanted = 1\n", "wrong = 2\nplanted = 1\n", "`wrong` is 2, not 0"),
            ("wrong = 0", "wrong = \"none\"", "`wrong` in `[judge.proof.T4]` must be"),
            ("planted = 2", "planted = 1", "`planted` is under 2; `found` is 2 of 1 planted"),
            ("found = 2", "found = 1", "`found` is 1 of 2 planted"),
            ("looks_taken = 900", "looks_taken = 899", "899 of 1000 looks were taken, under 90 %"),
            ("looks_unread = 45", "looks_unread = 46", "46 of 900 looks could not read, over 5 %"),
            (
                "looks_due = 1000\nlooks_taken = 900\nlooks_unread = 45",
                "looks_due = 0\nlooks_taken = 0\nlooks_unread = 0",
                "0 of 0 looks",
            ),
            (
                "[judge.proof.T6]",
                "[judge.proof.T6]\nnote = \"red\"",
                "unknown key `note` in `[judge.proof.T6]`",
            ),
        ] {
            assert!(PROVEN.contains(from), "{from}");
            let changed = PROVEN.replacen(from, to, 1);
            let e = end(&changed).expect_err(to);
            assert!(e.contains(says) && e.contains("set \"report\""), "{to}: {e}");
            assert_eq!(Settings::parse(&format!("{GOOD}{changed}")).unwrap().judge, JudgeMode::Report);
        }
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
        let judge = Settings::read(&root).expect("the shipped file").judge;
        // The check sees this file: with the mode alone changed, it is refused for every proof that isn't there.
        let text = std::fs::read_to_string(root.join(RUNS)).unwrap();
        if judge == JudgeMode::Report {
            let e = Settings::parse(&text.replacen("mode = \"report\"", "mode = \"end\"", 1)).unwrap_err();
            assert!(e.contains("needs its proofs") && e.contains("[judge.proof.T"), "{e}");
        }
        let nowhere = Settings::read(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap_err();
        assert!(nowhere.contains(RUNS), "{nowhere}");
    }
}
