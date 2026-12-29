//! Which jobs a job of a run waited for: the server lists a run's jobs without that, so it is read from the workflow files. Pure: the files'
//! texts and the server's list are passed in.
//!
//! A job is found in a file by its name, which there may hold expressions. A workflow can call others (`uses:`): the server then lists the
//! calling job and, beside it, the jobs of the called file, without saying which call they belong to when a file is called more than once. What
//! can't be told apart is not known; it is never guessed.

use super::model::Micros;
use paddock_ci_config::jobs::runner_jobs;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

/// A calling job ends this soon after the last job of the file it calls.
const CALL_ENDS: Micros = 5_000_000;
/// The jobs of the run's own file are listed this soon after the run was made.
const AT_ONCE: Micros = 2_000_000;

/// What a workflow file says of one of its jobs.
#[derive(Debug, Clone)]
pub struct Declaration {
    /// Its id in the file.
    pub id: String,
    /// Its name as the file writes it.
    title: String,
    /// What its name on the server looks like.
    name: Regex,
    /// How much of the name is written out: the more, the surer the match.
    known: usize,
    /// The ids of the jobs it waits for.
    pub needs: Vec<String>,
    /// The run is not red because of it.
    pub optional: bool,
    /// The file of this repository that it calls instead of having steps.
    calls: Option<String>,
    /// What it gives that file.
    with: BTreeMap<String, String>,
    /// It runs only under a condition.
    conditional: bool,
}

static EXPRESSION: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\$\{\{.*?\}\}").ok());
static INPUT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\$\{\{\s*inputs\.([\w-]+)\s*\}\}").ok());

/// What a name with this `title` looks like on the server, and how much of it is written out.
fn pattern(title: &str) -> Result<(Regex, usize), String> {
    let expression = EXPRESSION.as_ref().ok_or("the pattern of an expression")?;
    let words: Vec<String> = expression.split(title).map(regex::escape).collect();
    let name = Regex::new(&format!("^{}$", words.join(".*"))).map_err(|e| e.to_string())?;
    Ok((name, words.iter().map(String::len).sum()))
}

impl Declaration {
    /// Whether the job is called `name` when a call gives its file these values. A value that is itself an expression says nothing.
    fn fits(&self, name: &str, with: &BTreeMap<String, String>) -> bool {
        let Some(input) = INPUT.as_ref().filter(|i| i.is_match(&self.title)) else {
            return self.name.is_match(name);
        };
        let title = input.replace_all(&self.title, |found: &regex::Captures<'_>| {
            let value = with.get(&found[1]).filter(|v| !v.contains("${{"));
            value.cloned().unwrap_or_else(|| found[0].to_string())
        });
        // conformance: dropped-error — a pattern that can't be made rules nobody out
        pattern(&title).map_or(true, |(p, _)| p.is_match(name))
    }
}

/// The jobs of the workflow file with this text.
pub fn declarations(workflow: &str) -> Result<Vec<Declaration>, String> {
    let jobs = runner_jobs(workflow).map_err(|p| p.first().map_or_else(String::new, |p| p.message.clone()))?;
    jobs.into_iter()
        .map(|j| {
            let (name, known) = pattern(&j.name)?;
            Ok(Declaration {
                name,
                known,
                title: j.name,
                with: j.with,
                conditional: j.conditional,
                id: j.id,
                needs: j.needs,
                optional: j.optional,
                calls: j.uses.and_then(|u| u.strip_prefix("./").map(str::to_string)),
            })
        })
        .collect()
}

/// The job of a file that the server calls `name`.
pub fn declared<'d>(of: &'d [Declaration], name: &str) -> Option<&'d Declaration> {
    of.iter().filter(|d| d.name.is_match(name)).max_by_key(|d| d.known)
}

/// A job as the server lists it.
#[derive(Debug, Clone, Copy)]
pub struct Row<'a> {
    /// Its id: the jobs of one call come one after the other.
    pub id: u64,
    /// Its name.
    pub name: &'a str,
    /// When it was listed first.
    pub created: Option<Micros>,
    /// When it ended.
    pub ended: Option<Micros>,
    /// It began and has not ended.
    pub runs: bool,
    /// It only calls another file.
    pub calls: bool,
}

/// The workflow files of a run, by their path in the repository; why one can't be read stands in its place.
#[derive(Debug, Clone)]
pub struct Files {
    /// The run's own file.
    pub own: String,
    /// It and the ones it calls.
    pub read: BTreeMap<String, Result<Vec<Declaration>, String>>,
}

/// What the files say of a job of the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    /// The run is not red because of it.
    pub optional: Result<bool, String>,
    /// The jobs it waited for, by their places in the list; for a calling job the jobs that it called.
    pub needs: Result<Vec<usize>, String>,
    /// The file that declares it, and whether that gives it a condition; `None` when that can't be told.
    pub declared: Option<(String, bool)>,
}

/// What a job may be: a declaration, and the calling job that brought it; `None` for a job of the run's own file.
#[derive(Debug, Clone, Copy)]
struct MayBe<'a> {
    by: Option<usize>,
    is: &'a Declaration,
    file: &'a str,
}

/// The files that declare a job by its name, each with what it says.
type InFiles<'a> = Result<BTreeMap<&'a str, &'a Declaration>, String>;

impl Files {
    /// The files that a job of the run calls and that nobody has read yet.
    pub fn missing(&self, rows: &[Row<'_>], created: Option<Micros>) -> BTreeSet<String> {
        let called = callers(rows, &self.declared(rows, created)).into_values().flatten();
        called.filter(|path| !self.read.contains_key(*path)).map(str::to_string).collect()
    }

    /// What the files say of each job of `rows`, which are all jobs of one run that was made at `created`.
    pub fn say(&self, rows: &[Row<'_>], created: Option<Micros>) -> Vec<Said> {
        let run = InRun {
            may_be: may_be(rows, &self.own, &self.declared(rows, created)),
            rows,
        };
        let said = |i| Said {
            optional: run.optional(i),
            needs: match rows[i].calls {
                true => run.called_by(i),
                false => run.waited_for(i),
            },
            declared: run.declared(i),
        };
        (0..rows.len()).map(said).collect()
    }

    /// The files that declare each job, where the most of its name is written out. The jobs of the run's own file are listed at once: that
    /// tells them from a called file's of the same name.
    fn declared(&self, rows: &[Row<'_>], created: Option<Micros>) -> Vec<InFiles<'_>> {
        let unread = |(path, f): (&String, &Result<_, String>)| Some(format!("{path} can't be read: {}", f.as_ref().err()?));
        let unread: Vec<String> = self.read.iter().filter_map(unread).collect();
        rows.iter()
            .map(|row| {
                let all = self
                    .read
                    .iter()
                    .filter_map(|(path, f)| Some((path.as_str(), declared(f.as_ref().ok()?, row.name)?)));
                let mut all: BTreeMap<&str, &Declaration> = all.collect();
                let most = all.values().map(|d| d.known).max();
                all.retain(|_, d| Some(d.known) == most);
                if all.is_empty() {
                    return Err(match unread.as_slice() {
                        [] => format!("no job in {} is called so", self.own),
                        why => why.join("; "),
                    });
                }
                let at_once = row.created.zip(created).is_some_and(|(r, c)| r - c <= AT_ONCE);
                if all.len() > 1 && all.contains_key(self.own.as_str()) {
                    all.retain(|path, _| (*path == self.own) == at_once);
                }
                Ok(all)
            })
            .collect()
    }
}

/// The jobs that call another file, each with the files that it may call.
fn callers<'a>(rows: &[Row<'_>], declared: &[InFiles<'a>]) -> BTreeMap<usize, BTreeSet<&'a str>> {
    let calls = rows.iter().zip(declared).enumerate().filter(|(_, (r, _))| r.calls);
    let called = calls.filter_map(|(i, (_, d))| Some((i, d.as_ref().ok()?.values().filter_map(|d| d.calls.as_deref()).collect())));
    called.collect()
}

/// Whether a calling job that ended at `caller` ended with a job that ended at `last`.
fn ends_with(caller: Option<Micros>, last: Option<Micros>) -> bool {
    let both = caller.zip(last);
    both.is_some_and(|(c, last)| (0..=CALL_ENDS).contains(&(c - last)))
}

/// What each job may be. The jobs of one call are listed one after the other, and no name comes twice in it; the calling job ends when the
/// last of them has.
fn may_be<'a>(rows: &[Row<'_>], own: &'a str, declared: &[InFiles<'a>]) -> Vec<Result<Vec<MayBe<'a>>, String>> {
    let callers = callers(rows, declared);
    // What a calling job gives the file that it calls.
    let nothing = BTreeMap::new();
    let with = |c: usize| {
        let of = declared[c].as_ref().map_or_else(|_| Vec::new(), |d| d.values().collect());
        match of.as_slice() {
            [one] => &one.with,
            _ => &nothing,
        }
    };
    // Who may have brought a job of these files. A calling job is listed before the ones that it calls.
    let brought = |i: usize, files: &BTreeMap<&str, &Declaration>| -> BTreeSet<usize> {
        let fits = |c: usize, f: &str| files.get(f).is_some_and(|d| d.fits(rows[i].name, with(c)));
        let one_of = |(c, of): &(&usize, &BTreeSet<&str>)| rows[**c].id < rows[i].id && of.iter().any(|f| fits(**c, f));
        callers.iter().filter(one_of).map(|(c, _)| *c).collect()
    };
    let mut by_id: Vec<usize> = (0..rows.len()).collect();
    by_id.sort_by_key(|i| rows[*i].id);
    // The jobs that several may have brought, call by call, with these.
    let mut groups: Vec<(Vec<usize>, BTreeSet<usize>)> = Vec::new();
    for i in by_id {
        let Ok(files) = &declared[i] else { continue };
        let by = brought(i, files);
        if files.contains_key(own) || by.len() < 2 {
            continue;
        }
        let follows = |(jobs, _): &&mut (Vec<usize>, BTreeSet<usize>)| {
            let next = jobs.last().is_some_and(|l| rows[*l].id + 1 == rows[i].id);
            next && jobs.iter().all(|k| rows[*k].name != rows[i].name)
        };
        match groups.last_mut().filter(follows) {
            Some((jobs, all)) if !all.is_disjoint(&by) => {
                jobs.push(i);
                all.retain(|c| by.contains(c));
            }
            _ => groups.push((vec![i], by)),
        }
    }
    let mut told: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for (jobs, mut by) in groups {
        let last = jobs.iter().filter_map(|i| rows[*i].ended).max();
        let ends_with_it = |c: &usize| ends_with(rows[*c].ended, last);
        if by.iter().any(ends_with_it) {
            by.retain(ends_with_it);
        }
        told.extend(jobs.iter().map(|i| (*i, by.clone())));
    }
    // Every calling job ends with a job of its own. Where one is left without such a job, the calls were told apart wrongly, and then nobody
    // whom it may have brought is told apart.
    let all: Vec<(usize, BTreeSet<usize>)> = (0..rows.len())
        .filter_map(|i| Some((i, declared[i].as_ref().ok().filter(|f| !f.contains_key(own))?)))
        .map(|(i, files)| (i, brought(i, files)))
        .collect();
    let has_its_last = |c: &usize| {
        let its = |(i, by): &&(usize, BTreeSet<usize>)| told.get(i).unwrap_or(by).contains(c);
        let ends = |i: usize| rows[i].runs || ends_with(rows[*c].ended, rows[i].ended);
        rows[*c].ended.is_none() || all.iter().filter(its).any(|(i, _)| ends(*i))
    };
    let without: BTreeSet<usize> = callers.keys().copied().filter(|c| !has_its_last(c)).collect();
    for (i, by) in all.into_iter().filter(|(_, by)| !by.is_disjoint(&without)) {
        told.insert(i, by);
    }
    (0..rows.len())
        .map(|i| {
            let files = declared[i].as_ref().map_err(Clone::clone)?;
            if let Some(is) = files.get(own) {
                return Ok(vec![MayBe { by: None, is, file: own }]);
            }
            let by = told.get(&i).cloned().unwrap_or_else(|| brought(i, files));
            let of = |c: &usize| {
                let mine = files.iter().filter(|(path, _)| callers[c].contains(*path));
                mine.map(|(file, is)| MayBe { by: Some(*c), is, file }).collect::<Vec<_>>()
            };
            let all: Vec<MayBe<'_>> = by.iter().flat_map(of).collect();
            match all.is_empty() {
                true => Err("which job called it can't be told".into()),
                false => Ok(all),
            }
        })
        .collect()
}

/// The jobs of a run with what each may be.
struct InRun<'a> {
    rows: &'a [Row<'a>],
    may_be: Vec<Result<Vec<MayBe<'a>>, String>>,
}

impl InRun<'_> {
    /// Whether the run is not red because of `i`. A job is as optional as the call that brought it.
    fn optional(&self, i: usize) -> Result<bool, String> {
        let mut all = BTreeSet::new();
        for m in self.may_be[i].clone()? {
            all.insert(match m.by {
                _ if m.is.optional => true,
                Some(by) => self.optional(by)?,
                None => false,
            });
        }
        match all.first() {
            Some(one) if all.len() == 1 => Ok(*one),
            _ => Err(self.one_of_several(i)),
        }
    }

    /// [`Said::declared`]: the calls that may have brought `i` can differ, as long as they name one file.
    fn declared(&self, i: usize) -> Option<(String, bool)> {
        // The other answers about the job give the reason
        let all = self.may_be[i].as_ref().ok()?;
        let one: BTreeSet<(&str, bool)> = all.iter().map(|m| (m.file, m.is.conditional)).collect();
        let (file, conditional) = one.first().filter(|_| one.len() == 1)?;
        Some(((*file).to_string(), *conditional))
    }

    /// The one thing that `i` is.
    fn is(&self, i: usize) -> Result<MayBe<'_>, String> {
        match self.may_be[i].as_ref().map_err(Clone::clone)?.as_slice() {
            [one] => Ok(*one),
            _ => Err(self.one_of_several(i)),
        }
    }

    fn one_of_several(&self, i: usize) -> String {
        format!("which of several calls brought {:?} can't be told", self.rows[i].name)
    }

    /// The jobs that `i` waited for. A calling job among them stands for the jobs that it called.
    fn waited_for(&self, i: usize) -> Result<Vec<usize>, String> {
        let me = self.is(i)?;
        if me.is.needs.is_empty() {
            // The first jobs of a called file wait for what the calling job waits for.
            return me.by.map_or(Ok(Vec::new()), |by| self.waited_for(by));
        }
        let mut out = Vec::new();
        for id in &me.is.needs {
            // The needs of a file name jobs of the same file and, in a called one, of the same call.
            let (mut found, mut unsure) = (Vec::new(), None);
            for (k, all) in self.may_be.iter().enumerate() {
                // conformance: dropped-error — a job that no file declares is not this one; a need that is nowhere is an error below
                let Ok(all) = all else { continue };
                if all.iter().any(|m| m.by == me.by && m.is.id == *id) {
                    match all.as_slice() {
                        [_] => found.push(k),
                        _ => unsure = Some(self.one_of_several(k)),
                    }
                }
            }
            match unsure {
                Some(why) => return Err(why),
                None if found.is_empty() => return Err(format!("it waits for `{id}`, and the server lists no such job")),
                None => {}
            }
            for k in found {
                match self.rows[k].calls {
                    true => out.extend(self.called_by(k)?),
                    false => out.push(k),
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }

    /// The jobs that the calling job `by` stands for.
    fn called_by(&self, by: usize) -> Result<Vec<usize>, String> {
        let mut out = Vec::new();
        for (k, all) in self.may_be.iter().enumerate() {
            // conformance: dropped-error — a job that no file declares was called by nobody that is known; then none is found, see below
            let Ok(all) = all else { continue };
            if all.iter().all(|m| m.by != Some(by)) {
                continue;
            }
            if all.len() > 1 {
                return Err(self.one_of_several(k));
            }
            match self.rows[k].calls {
                true => out.extend(self.called_by(k)?),
                false => out.push(k),
            }
        }
        match out.is_empty() {
            true => Err(format!("which jobs {:?} called can't be told", self.rows[by].name)),
            false => Ok(out),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Micros = 1_000_000;

    /// Instead of the end of a job that still runs. One with the end 0 did not run.
    const RUNS: i64 = -1;

    /// `(name, listed at, ended at, whether it calls)`, in seconds; ids go up by one.
    type Listed = (&'static str, i64, i64, bool);

    fn rows(listed: &[Listed]) -> Vec<Row<'static>> {
        let row = |(i, (name, created, ended, calls)): (usize, &Listed)| Row {
            id: 100 + i as u64,
            name,
            created: Some(created * S),
            ended: (*ended > 0).then_some(ended * S),
            runs: *ended == RUNS,
            calls: *calls,
        };
        listed.iter().enumerate().map(row).collect()
    }

    fn files(texts: &[(&str, &str)]) -> Files {
        Files {
            own: texts[0].0.into(),
            read: texts.iter().map(|(path, text)| (path.to_string(), declarations(text))).collect(),
        }
    }

    /// Each job's needs by name, or the reason.
    fn needs(files: &Files, rows: &[Row<'_>]) -> Vec<Result<Vec<&'static str>, String>> {
        let names = |of: Vec<usize>, rows: &[Row<'_>]| of.iter().map(|i| &*rows[*i].name.to_string().leak()).collect();
        let said = files.say(rows, Some(0)).into_iter();
        said.map(|s| s.needs.map(|of| names(of, rows))).collect()
    }

    const NIGHT: &str = "jobs:
  gate:
    runs-on: linux
    steps: []
  all:
    name: everything
    needs: gate
    uses: ./ci.yml
  mark:
    name: mark
    needs: [all]
    continue-on-error: true
    runs-on: linux
    steps: []
";
    const CI: &str = "jobs:
  plan:
    name: plan (affected projects)
    runs-on: linux
    steps: []
  app:
    name: app ${{ matrix.app }} (${{ matrix.os }})
    needs: plan
    runs-on: linux
    steps: []
";
    const NIGHT_ROWS: [Listed; 6] = [
        ("gate", 0, 10, false),
        ("everything", 0, 91, true),
        ("mark", 0, 99, false),
        ("plan (affected projects)", 11, 20, false),
        ("app dyno (linux)", 21, 90, false),
        ("app dyno (windows)", 21, 60, false),
    ];

    #[test]
    fn the_jobs_of_a_called_file_stand_between_what_the_calling_job_needs_and_what_needs_it() {
        let files = files(&[("night.yml", NIGHT), ("ci.yml", CI)]);
        let rows = rows(&NIGHT_ROWS);
        let apps = ["app dyno (linux)", "app dyno (windows)"];
        let plan = "plan (affected projects)";
        let expected = [
            vec![],
            vec![plan, apps[0], apps[1]],
            vec![plan, apps[0], apps[1]],
            vec!["gate"],
            vec![plan],
            vec![plan],
        ];
        assert_eq!(needs(&files, &rows), expected.map(Ok));
        let optional: Vec<_> = files.say(&rows, Some(0)).into_iter().map(|s| s.optional).collect();
        assert_eq!(optional, [false, false, true, false, false, false].map(Ok));
    }

    #[test]
    fn a_file_that_nobody_read_is_named_and_its_jobs_are_not_known() {
        let mut files = files(&[("night.yml", NIGHT)]);
        let rows = rows(&NIGHT_ROWS);
        assert_eq!(files.missing(&rows, Some(0)), BTreeSet::from(["ci.yml".to_string()]));
        files.read.insert("ci.yml".into(), Err("the server has no such file".into()));
        assert_eq!(files.missing(&rows, Some(0)), BTreeSet::new());
        let said = needs(&files, &rows);
        assert_eq!(said[3], Err("ci.yml can't be read: the server has no such file".into()));
        assert_eq!(
            said[2],
            Err("which jobs \"everything\" called can't be told".into()),
            "never: it waited for nothing"
        );
        assert_eq!(
            files.say(&rows, Some(0))[4].optional,
            Err("ci.yml can't be read: the server has no such file".into())
        );
    }

    /// Two apps whose files have the same names of jobs, as in a real nightly.
    #[test]
    fn calls_of_the_same_names_are_told_apart_by_their_ends_or_not_at_all() {
        let own = "jobs:
  one:
    uses: ./one.yml
  two:
    continue-on-error: true
    uses: ./two.yml
";
        let app = "jobs:
  bundle:
    name: bundle (${{ matrix.os }})
    runs-on: linux
    steps: []
  release:
    needs: bundle
    runs-on: linux
    steps: []
";
        let files = files(&[("own.yml", own), ("one.yml", app), ("two.yml", app)]);
        let listed = |two_ends: i64| {
            rows(&[
                ("one", 0, 41, true),
                ("two", 0, two_ends, true),
                ("bundle (mac)", 1, 20, false),
                ("bundle (linux)", 1, 30, false),
                ("release", 1, 40, false),
                ("bundle (mac)", 1, 39, false),
                ("bundle (linux)", 1, 60, false),
                ("release", 1, 70, false),
            ])
        };
        let both = vec!["bundle (mac)", "bundle (linux)"];
        let apart = listed(71);
        assert_eq!(needs(&files, &apart)[4], Ok(both.clone()));
        assert_eq!(files.say(&apart, Some(0))[7].needs, Ok(vec![5, 6]));
        let optional = |rows: &[Row<'_>], i: usize| files.say(rows, Some(0))[i].optional.clone();
        assert_eq!([4, 7].map(|i| optional(&apart, i)), [Ok(false), Ok(true)]);
        // Nothing tells which call the last three belong to.
        let not = Err("which of several calls brought \"release\" can't be told".into());
        let apart = listed(500);
        assert_eq!(needs(&files, &apart)[7], not);
        assert_eq!(
            optional(&apart, 7),
            Err("which of several calls brought \"release\" can't be told".into())
        );
    }

    /// The calling file gives a value, or an expression whose value nobody knows here.
    #[test]
    fn a_value_that_is_an_expression_rules_no_name_out() {
        let app = declarations("jobs:\n  app:\n    name: app ${{ inputs.app }}\n    runs-on: linux\n    steps: []\n").unwrap();
        let fits = |value: &str| app[0].fits("app dyno", &BTreeMap::from([("app".to_string(), value.to_string())]));
        assert_eq!(["dyno", "pitwall", "${{ matrix.app }}"].map(fits), [true, false, true]);
    }

    #[test]
    fn a_need_that_the_server_does_not_list_is_not_left_out() {
        let files = files(&[("ci.yml", CI)]);
        let said = needs(&files, &rows(&[("app dyno (linux)", 0, 9, false), ("odd", 0, 9, false)]));
        assert_eq!(said[0], Err("it waits for `plan`, and the server lists no such job".into()));
        assert_eq!(said[1], Err("no job in ci.yml is called so".into()));
    }
}
