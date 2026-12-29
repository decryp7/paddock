//! What a run reused, what it made again and what it waited for outside: the facts its tools told the launcher ([`crate::facts`]) as lines for a
//! person, and the work that was done more than once in one run with the same input. Pure. It judges nothing: that a step was repeated is
//! named with its cost, whether it could be spared is for a person (ER-37).

use super::programs::{JobPrograms, StepView, size, time};
use crate::looked::Looked;
use paddock_cli::outcome::Measured;
use paddock_run::programs::{Answer, Fact, Key, Made, Missing, ReuseAnswer, Unread};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The kind of the launcher's own key: the checked out tree, the step, its command and the system.
const WHOLE_STEP: &str = "tree";
/// How many repeated steps are named.
const MOST: usize = 10;

/// The facts of a step as lines. The launcher's own key says nothing here: only [`again`] compares it.
pub fn lines(facts: &[Fact]) -> Vec<String> {
    let mut out = Vec::new();
    let mut kinds: BTreeMap<&str, (u64, BTreeMap<&str, u64>)> = BTreeMap::new();
    let mut services: BTreeMap<&str, (u64, u64, BTreeMap<String, u64>)> = BTreeMap::new();
    for f in facts {
        match f {
            Fact::Reuse(r) if r.kind.as_str() == WHOLE_STEP => {}
            Fact::Reuse(r) => {
                let (hits, misses) = kinds.entry(r.kind.as_str()).or_default();
                match &r.answer {
                    ReuseAnswer::Hit(_) => *hits += 1,
                    ReuseAnswer::Miss(why) => *misses.entry(why.word()).or_default() += 1,
                }
            }
            Fact::Service(s) => {
                let (tries, ms, answers) = services.entry(s.service.as_str()).or_default();
                *tries += u64::from(s.tries);
                *ms += s.duration_ms;
                let answer = match s.answer {
                    Answer::Status(n) => n.to_string(),
                    Answer::Word(w) => w.word().into(),
                };
                *answers.entry(answer).or_default() += 1;
            }
            Fact::Output(Made::File { file, bytes, sha256 }) => {
                let bytes = bytes.map_or_else(|_| "size not measured".into(), size);
                let sha = sha256.as_ref().map_or("not measured", Key::as_str);
                out.push(format!("made {}, {bytes}, sha256 {sha}", file.as_str()));
            }
            Fact::Output(Made::Missed { asked, why }) => out.push(match why {
                Missing::NotThere => format!("made: asked for {}, not there", asked.as_str()),
                Missing::Unread => format!(
                    "made: whether more of {} is there is not measured: a folder on its way could not be read; the log of the step names it",
                    asked.as_str()
                ),
                Missing::NameRefused => format!(
                    "made: a file of {} is not measured: its name cannot stand in a record",
                    asked.as_str()
                ),
            }),
            Fact::Leftover(Ok(still)) => {
                let others = if still.others_unknown { "; of others it is not known" } else { "" };
                out.push(format!("{} programs ran on when the step had ended{others}", still.programs));
            }
            Fact::Leftover(Err(why)) => out.push(format!("whether every program ended with the step is not known ({})", why.word())),
            Fact::Cut(cut) => out.push(format!("its output: {}", cut.word())),
            Fact::Build(b) => out.push(match (b.built, b.from_cache) {
                // says-none: cargo's own count of the packages it built
                (Ok(0), _) => format!("{} built 0 packages: all was there", b.program.as_str()),
                (Ok(n), Ok(cached)) => format!("{} built {n} packages, {cached} compiler calls from the cache", b.program.as_str()),
                (Ok(n), Err(Unread::NotOffered)) => format!("{} built {n} packages", b.program.as_str()),
                (Ok(n), Err(why)) => format!(
                    "{} built {n} packages, compiler calls from the cache: not measured ({})",
                    b.program.as_str(),
                    why.word()
                ),
                (Err(why), _) => format!("{} built: not measured ({})", b.program.as_str(), why.word()),
            }),
        }
    }
    for (kind, (hits, misses)) in kinds {
        let all: u64 = hits + misses.values().sum::<u64>();
        out.push(format!("{kind}: {hits} of {all} reused{}", listed("; made again: ", &misses)));
    }
    for (name, (tries, ms, answers)) in services {
        out.push(format!(
            "{name} asked, {tries} tries, {} in all{}",
            time(ms),
            listed(": ", &answers)
        ));
    }
    out
}

fn listed<K: std::fmt::Display>(before: &str, counts: &BTreeMap<K, u64>) -> String {
    let all: Vec<String> = counts.iter().map(|(what, n)| format!("{what} {n}")).collect();
    if all.is_empty() {
        String::new()
    } else {
        format!("{before}{}", all.join(", "))
    }
}

/// The compile cache of a job, from the numbers its own server had at the end (`ci sccache-stats`); `None` when they were not kept. A build can
/// ask for every file and be let through each time, so without a hit or a miss only the number of requests tells whether it was asked.
pub fn compile_cache(metrics: &Value) -> Option<String> {
    let (hits, misses) = (metrics["cache_hits"].as_u64()?, metrics["cache_misses"].as_u64()?);
    let passed = metrics["cache_not_cacheable"].as_u64().unwrap_or(0);
    let mut why: Vec<(&String, u64)> = metrics["cache_reasons"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, n)| Some((k, n.as_u64()?)))
        .collect();
    why.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let why: Vec<String> = why.iter().map(|(k, n)| format!("{k} {n}")).collect();
    let why = if why.is_empty() {
        String::new()
    } else {
        format!(" ({})", why.join(", "))
    };
    Some(match metrics["cache_requests"].as_u64() {
        _ if hits + misses > 0 => {
            let more = if passed > 0 {
                format!("; {passed} more could not be cached{why}")
            } else {
                String::new()
            };
            format!("compile cache: {hits} of {} compiler calls answered{more}", hits + misses)
        }
        Some(0) => {
            let numbers = Looked::at(metrics.get("cache_requests"), "set of the job's cache numbers", "sets");
            format!("compile cache: {}", numbers.none("request"))
        }
        // says-none: the server's own counters
        Some(n) => format!("compile cache: asked {n} times, 0 answered; {passed} could not be cached{why}"),
        None => "compile cache: 0 hits and 0 misses; how often it was asked is not measured".into(),
    })
}

/// What a job asked its compile cache for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asked {
    /// So many results came from it.
    pub hits: u64,
    /// So many it did not have.
    pub misses: u64,
    /// How often it was asked for something that can't be cached; `None` when nobody counted.
    pub refused: Option<u64>,
}

/// The numbers of [`compile_cache`].
pub fn asked(metrics: &Value) -> Option<Asked> {
    Some(Asked {
        hits: metrics["cache_hits"].as_u64()?,
        misses: metrics["cache_misses"].as_u64()?,
        refused: metrics["cache_not_cacheable"].as_u64(),
    })
}

/// How many programs of the job the system ended because its memory was full: what looks like a crash of a compiler or a test is none then.
pub fn out_of_memory(metrics: &Value) -> Option<String> {
    let n = metrics["oom_kill"].as_u64().filter(|n| *n > 0)?;
    let peak = metrics["memory_peak_mb"].as_u64();
    let peak = peak.map_or_else(String::new, |mb| {
        format!(" (the most it held: {})", super::programs::size(mb << 20))
    });
    Some(format!("OUT OF MEMORY: the system ended {n} programs of this job{peak}"))
}

/// What the job kept in lists of names: the versions of its tools, and what each cache step found.
pub fn named(metrics: &Value, key: &str, what: &str) -> Option<String> {
    let kept = metrics.get(key)?;
    if kept.is_null() {
        return Some(format!("{what}: not measured"));
    }
    let all = kept.as_object().filter(|o| !o.is_empty())?;
    let all: Vec<String> = all
        .iter()
        .map(|(n, v)| format!("{n} {}", v.as_str().unwrap_or("not measured")))
        .collect();
    Some(format!("{what}: {}", all.join(", ")))
}

/// Nothing of the job names a version.
// says-none: the record was read, and it has no such entry
pub const NO_TOOLS: &str = "the job kept no versions of its tools";

/// The job's tools with their versions, for a reader who wants to run the same again.
pub fn tools(metrics: &Value) -> Result<BTreeMap<String, Result<String, String>>, String> {
    let kept = match metrics.get("tools") {
        None => return Err(NO_TOOLS.into()),
        Some(kept) => kept.as_object().ok_or("the versions of the job's tools were not measured")?,
    };
    let of = |(name, version): (&String, &Value)| {
        let version = version.as_str().map(str::to_string);
        (name.clone(), version.ok_or_else(|| "it named no version".to_string()))
    };
    Ok(kept.iter().map(of).collect())
}

/// What the job's build folder held at its end, from the same numbers.
pub fn build_folder(metrics: &Value) -> Option<String> {
    let now = metrics["build_folder_mb"].as_u64()?;
    let size = |mb: u64| size(mb << 20);
    let change = match metrics["build_folder_before_mb"].as_u64() {
        None => String::new(),
        Some(b) if now >= b => format!(", {} more than after the job before", size(now - b)),
        Some(b) => format!(", {} less than after the job before", size(b - now)),
    };
    Some(format!("build folder at its end: {}{change}", size(now)))
}

/// One piece of work that was done more than once with the same input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Again {
    /// What it is: a step's name, or the kind of a result with how it is known.
    pub what: String,
    /// The jobs that did it, one that did it several times with how often.
    pub jobs: Vec<String>,
    /// What all but the longest took; `None` for a result a tool made, whose time it does not tell.
    pub ms: Option<Measured<u64>>,
}

/// The work that was done more than once in one run with the same input, the most expensive first.
pub fn again(jobs: &[(&str, &JobPrograms)]) -> Vec<Again> {
    let mut of: BTreeMap<(&str, &str), Vec<(&str, &StepView)>> = BTreeMap::new();
    for (job, step) in jobs.iter().flat_map(|(job, p)| p.steps.iter().map(move |s| (*job, s))) {
        for f in &step.facts {
            if let Fact::Reuse(r) = f
                && matches!(r.answer, ReuseAnswer::Miss(_))
            {
                of.entry((r.kind.as_str(), r.key.as_str())).or_default().push((job, step));
            }
        }
    }
    let mut steps = Vec::new();
    // Hundreds of results of one kind are one line.
    let mut results: BTreeMap<&str, (u64, Vec<String>)> = BTreeMap::new();
    for ((kind, _), all) in of.into_iter().filter(|(_, all)| all.len() > 1) {
        let names = all.iter().map(|(job, _)| (*job).to_string());
        if kind == WHOLE_STEP {
            let took = Measured::all(all.iter().map(|(_, s)| s.took()));
            steps.push(Again {
                what: all[0].1.title.clone(),
                jobs: counted(names),
                ms: Some(took.map(|t| t.iter().sum::<u64>() - t.iter().max().unwrap_or(&0))),
            });
        } else {
            let (n, jobs) = results.entry(kind).or_default();
            *n += 1;
            jobs.extend(names);
        }
    }
    // The most expensive first; one whose cost is not measured may be that.
    let order = |a: &Again| match &a.ms {
        Some(Measured::Value(ms)) => *ms,
        _ => u64::MAX,
    };
    steps.sort_by(|a, b| order(b).cmp(&order(a)).then_with(|| a.what.cmp(&b.what)));
    steps.extend(results.into_iter().map(|(kind, (n, mut jobs))| {
        jobs.sort();
        jobs.dedup();
        Again {
            what: format!("{n} results of the kind {kind}"),
            jobs,
            ms: None,
        }
    }));
    steps
}

fn counted(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut of: BTreeMap<String, usize> = BTreeMap::new();
    names.for_each(|n| *of.entry(n).or_default() += 1);
    let times = |(name, n)| if n > 1 { format!("{name} {n} times") } else { name };
    of.into_iter().map(times).collect()
}

/// [`again`] as lines. `looked` is the jobs whose records were compared.
pub fn again_lines(all: &[Again], looked: &Looked) -> Vec<String> {
    if all.is_empty() {
        return vec![format!(
            "Work done twice with the same input: {}",
            looked.none("recorded result or step")
        )];
    }
    let mut out = vec![format!("Done more than once with the same input, in {}:", looked.those())];
    for a in all.iter().take(MOST) {
        let cost =
            a.ms.as_ref()
                .map_or_else(String::new, |ms| format!("; again: {}", ms.text(|ms| time(*ms))));
        out.push(format!("  {}, in {}{cost}", a.what, a.jobs.join(", ")));
    }
    if all.len() > MOST {
        out.push(format!("  and {} more", all.len() - MOST));
    }
    out
}

/// The same for a program.
pub fn json(all: &[Again]) -> Value {
    all.iter()
        .map(|a| {
            let (ms, why) = match &a.ms {
                Some(Measured::Value(ms)) => (Some(*ms), None),
                Some(Measured::Not(why)) => (None, Some(why.as_str())),
                None => (None, None),
            };
            json!({"what": a.what, "jobs": a.jobs, "againMs": ms, "notMeasured": why})
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts;
    use paddock_run::programs::{Build, MissReason, Program, StillRuns, Unread};
    use std::time::Duration;

    fn step(title: &str, key: &str) -> StepView {
        StepView::empty(
            title,
            "compile",
            vec![facts::reuse(WHOLE_STEP, key, Err(MissReason::NoRecord)).unwrap()],
        )
    }

    fn job(steps: Vec<StepView>) -> JobPrograms {
        let mut job = JobPrograms::default();
        job.steps = steps;
        job
    }

    fn records(n: usize) -> Looked {
        Looked::at(0..n, "job record", "job records")
    }

    #[test]
    fn a_tool_without_a_version_is_there_and_no_list_is_no_empty_list() {
        let kept = json!({"tools": {"cargo": "1.100.0", "node": null}});
        let want = [("cargo", Ok("1.100.0")), ("node", Err("it named no version"))];
        let want = want.map(|(tool, v)| (tool.to_string(), v.map(str::to_string).map_err(str::to_string)));
        assert_eq!(tools(&kept), Ok(BTreeMap::from(want)));
        for none in [json!({}), json!({"tools": null})] {
            assert!(tools(&none).is_err(), "{none}");
        }
    }

    #[test]
    fn what_the_job_could_not_read_is_said_and_what_it_did_not_have_is_not() {
        let metrics = serde_json::json!({"caches": null});
        assert_eq!(named(&metrics, "caches", "caches").as_deref(), Some("caches: not measured"));
        assert_eq!(named(&metrics, "tools", "tools"), None);
    }

    #[test]
    fn the_same_step_twice_shows_as_repeated_and_one_changed_input_does_not() {
        let (a, b) = (job(vec![step("Build", "aa")]), job(vec![step("Build", "aa"), step("Build", "ab")]));
        let found = again(&[("one", &a), ("two", &b)]);
        assert_eq!(
            again_lines(&found, &records(2)),
            [
                "Done more than once with the same input, in the 2 job records that were read:",
                "  Build, in one, two; again: not measured: the end of Build is not in the record"
            ]
        );
        let other = job(vec![step("Build", "ab")]);
        assert!(again(&[("one", &a), ("two", &other)]).is_empty());
        let both = job(vec![step("Build", "aa"), step("Build", "aa")]);
        assert_eq!(again(&[("one", &both)])[0].jobs, ["one 2 times"]);
        assert_eq!(
            again_lines(&[], &records(2).without(["three".to_string()])),
            ["Work done twice with the same input: no recorded result or step in the 2 job records that were read; not read: 1 (three)"]
        );
        assert!(again_lines(&[], &records(0))[0].contains("not measured"));
    }

    #[test]
    fn a_result_that_was_reused_is_no_repeated_work() {
        let made = |answer| facts::reuse("tests-of-a-package", "aa", answer).unwrap();
        let mut one = step("Tests", "a1");
        one.facts = vec![made(Err(MissReason::TooOld))];
        let mut two = one.clone();
        two.facts = vec![made(Ok(Some("9")))];
        let (a, b) = (job(vec![one]), job(vec![two]));
        assert!(again(&[("one", &a), ("two", &b)]).is_empty());
        let found = again(&[("one", &a), ("two", &a)]);
        assert_eq!(found[0].what, "1 results of the kind tests-of-a-package");
        assert_eq!(found[0].ms, None);
    }

    #[test]
    fn the_facts_of_a_step_are_counted_by_kind_with_their_reasons() {
        let of = [
            facts::reuse("node-modules", "aa", Ok(None)).unwrap(),
            facts::reuse("node-modules", "ab", Err(MissReason::NoRecord)).unwrap(),
            facts::service("store", 2, Duration::from_millis(1500), false).unwrap(),
            Fact::Build(Build {
                program: Program::of("cargo", |_| true),
                built: Ok(3),
                fresh: Ok(9),
                from_cache: Err(Unread::NotOffered),
                stale: Err(Unread::NotOffered),
            }),
            facts::reuse(WHOLE_STEP, "ac", Err(MissReason::NoRecord)).unwrap(),
        ];
        assert_eq!(
            lines(&of),
            [
                "cargo built 3 packages",
                "node-modules: 1 of 2 reused; made again: no record 1",
                "store asked, 2 tries, 1.5s in all: unreachable 1"
            ]
        );
    }

    #[test]
    fn what_was_not_measured_is_said_with_its_reason_and_what_nobody_offers_is_not() {
        let built = |from_cache| {
            lines(&[Fact::Build(Build {
                program: Program::of("cargo", |_| true),
                built: Ok(3),
                fresh: Ok(9),
                from_cache,
                stale: Err(Unread::NotOffered),
            })])
        };
        assert_eq!(built(Err(Unread::NotOffered)), ["cargo built 3 packages"]);
        assert_eq!(
            built(Err(Unread::Gone)),
            [format!(
                "cargo built 3 packages, compiler calls from the cache: not measured ({})",
                Unread::Gone.word()
            )]
        );
        assert_eq!(
            lines(&[Fact::Leftover(Err(Unread::Gone))]),
            [format!(
                "whether every program ended with the step is not known ({})",
                Unread::Gone.word()
            )]
        );
    }

    #[test]
    fn who_ran_on_after_a_step_is_said_with_what_is_not_known() {
        let line = |others_unknown| {
            lines(&[Fact::Leftover(Ok(StillRuns {
                programs: 2,
                others_unknown,
            }))])
        };
        assert_eq!(line(false), ["2 programs ran on when the step had ended"]);
        assert_eq!(line(true), ["2 programs ran on when the step had ended; of others it is not known"]);
    }

    #[test]
    fn a_compile_cache_nobody_measured_is_not_shown_as_one_without_hits() {
        assert_eq!(compile_cache(&json!({"memory_peak_mb": 5})), None);
        assert_eq!(build_folder(&json!({"memory_peak_mb": 5})), None);
        assert_eq!(out_of_memory(&json!({"oom_kill": 0, "memory_peak_mb": 5})), None);
        assert_eq!(
            out_of_memory(&json!({"oom_kill": 2, "memory_peak_mb": 512})).unwrap(),
            "OUT OF MEMORY: the system ended 2 programs of this job (the most it held: 512 MiB)"
        );
        assert_eq!(
            build_folder(&json!({"build_folder_mb": 2048, "build_folder_before_mb": 1948})).unwrap(),
            "build folder at its end: 2.0 GiB, 100 MiB more than after the job before"
        );
        assert_eq!(
            compile_cache(&json!({"cache_hits": 3, "cache_misses": 1})).unwrap(),
            "compile cache: 3 of 4 compiler calls answered"
        );
        assert!(
            compile_cache(&json!({"cache_hits": 0, "cache_misses": 0}))
                .unwrap()
                .ends_with("how often it was asked is not measured")
        );
        let numbers = |requests: u64, passed: u64| {
            let reasons = json!({"incremental": 126, "multiple input files": 123, "crate-type (bin)": 34});
            json!({"cache_hits": 0, "cache_misses": 0, "cache_requests": requests, "cache_not_cacheable": passed, "cache_reasons": reasons})
        };
        assert_eq!(
            compile_cache(&numbers(283, 283)).unwrap(),
            "compile cache: asked 283 times, 0 answered; 283 could not be cached (incremental 126, multiple input files 123, crate-type (bin) 34)"
        );
        assert_eq!(
            compile_cache(&numbers(0, 0)).unwrap(),
            "compile cache: no request in the 1 set of the job's cache numbers that was read"
        );
    }
}
