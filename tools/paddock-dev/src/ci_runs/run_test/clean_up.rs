//! Which tests never run on the user's own Mac: those of code that deletes files or ends programs and services. One that goes wrong deletes or
//! ends something real there.
//!
//! The code decides, read at the commit that the run tests: a test counts when the module it tests (its file; for a test module in a file of its
//! own also the file above it) itself deletes files or ends a program or a service. A rename doesn't count, nor a delete inside the body of a test:
//! that is the test's own temporary folder. A file that can't be read counts. Beside that count the names in [`WORDS`], [`NAMES`] and [`GROUPS`],
//! and for an integration test the commands of `./dev` that delete.
//!
//! Calls aren't followed. A test whose module only calls another one that deletes can run on the Mac, in its own folders, as in the landing's
//! macOS job, unless a name in [`WORDS`], [`NAMES`] or [`GROUPS`] stops it. (Were they followed, or whole crates counted, hardly an integration
//! test would run there.) So this list isn't what protects the Mac. That is, first: no red proof runs there under its `measure/` name, a run stops
//! when it isn't at the commit that the list was read at, and `--mac` starts only on a head whose review is done.
//!
//! What stays open: a branch whose `run-test.yml` is older than this, started from the web page or with an older tool.
//!
//! Linux and Windows run them all. On macOS some of them run in the landing's and the nightly's own jobs, in folders apart, as before.
use super::mounts::Mounts;
use super::new::rust_tests;
use super::{Os, ReadAtRef};
use crate::git::Git;
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::collections::{BTreeMap, BTreeSet};

/// What the functions that delete begin with.
const DELETES: [&str; 3] = ["remove_dir", "remove_file", "safe_remove"];
/// The functions that end a program. `end` counts only as `paddock_proc::end`.
const ENDS: [&str; 9] = [
    "TerminateProcess",
    "end_all",
    "end_unreaped_group",
    "kill",
    "kill_tree",
    "kill_with",
    "killpg",
    "terminate",
    "terminate_by",
];
/// The words with which launchctl and sccache end a service, inside a text that is passed to them.
const ENDS_IN_TEXT: [&str; 2] = ["bootout", "--stop-server"];
/// The commands of `./dev` that delete, as an integration test passes them.
const COMMANDS: [&str; 6] = ["clean", "drop", "land", "prune", "ready-check", "sync-member"];

/// The same in the product's code, where one of those words alone may mean something else: a pair of texts beside each other.
const PAIRS: ([&str; 2], [&str; 4]) = (["worktree", "disk"], ["clean", "drop", "prune", "remove"]);

/// The words that mark such code by the name of a folder, a file or a module, so that `tests/it/worktree/ops.rs` counts like
/// `src/worktree/ops.rs`. Calls aren't followed, so these names are the only thing that catches a test which deletes through another module.
const WORDS: [&str; 12] = [
    "clean",
    "disk",
    "env_health",
    "isolation",
    "prune",
    "remove",
    "retire",
    "slot",
    "stop_signal",
    "supervised",
    "sweep",
    "worktree",
];
/// The same, for words that count only as a whole name: inside a longer one they mean something else (`full_tree`).
const NAMES: [&str; 5] = ["ci_host", "paddock-proc", "process", "scope", "tree"];
/// Groups of tests that are about a delete which another module makes. No word fits them alone, so each is named by its file.
const GROUPS: [&str; 4] = [
    "crates/paddock-archive/tests/it/extract.rs",
    "crates/paddock-run/src/runner.rs",
    "crates/paddock-run/tests/program/install.rs",
    "crates/paddock-storage/src/storage.rs",
];

/// The files that a `#[path]` brings in and whose tests may run on the Mac: each was read (30 December 2026), and it deletes, ends and replaces
/// nothing outside a folder of its own. Any other such file stays off until somebody has read it. Until that day a wrong name kept most of them
/// off, so nobody had asked. Two that lie where their name says had been on the Mac's list and are off since: privileged/trust/tests.rs of
/// crates/paddock-service, and versionres.rs.
const READ: [&str; 9] = [
    "tools/paddock-dev/src/overview/open_tests.rs",
    "tools/paddock-dev/src/overview/page_tests.rs",
    "tools/paddock-dev/src/overview/read_tests.rs",
    "tools/paddock-dev/src/runs/here_tests.rs",
    "tools/paddock-dev/src/runs/page/failure_tests.rs",
    "tools/paddock-dev/src/runs/page/not_measured_tests.rs",
    "tools/paddock-dev/src/runs/page/page_tests.rs",
    "tools/paddock-dev/src/runs/page/timeline_tests.rs",
    "tools/paddock-dev/src/runs/report_file_tests.rs",
];

/// Why the tests of `file` in `modules` never run on the user's Mac; `None`: they may. `acts`: what [`by_code`] says of the file.
pub fn why(mounts: &Mounts, file: &str, modules: &str, acts: impl FnOnce() -> bool) -> Option<&'static str> {
    if by_name(file, modules) || acts() {
        Some("tests of code that deletes or ends things")
    } else if !mounts.holders(file).is_empty() && !READ.contains(&file) {
        Some("a `#[path]` line brings in their file, and nobody has read yet whether they only compute (READ in run_test/clean_up.rs)")
    } else {
        None
    }
}

/// Whether the names of `file` or of `modules` (`a::b`) mark such code.
pub fn by_name(file: &str, modules: &str) -> bool {
    if GROUPS.contains(&file) {
        return true;
    }
    let names = file.trim_end_matches(".rs").split('/').chain(modules.split("::"));
    names
        .filter(|n| !n.is_empty())
        .any(|n| NAMES.contains(&n) || WORDS.iter().any(|word| n.contains(word)))
}

/// Whether the code that the tests of `file` test deletes or ends something. A file that can't be read counts, and a line says so.
pub fn by_code(mounts: &Mounts, read: ReadAtRef<'_>, file: &str) -> bool {
    let what = format!("whether {file} tests code that deletes or ends things is not known, so its tests stay off the Mac");
    crate::log_text::or_warn(acts(mounts, read, file), &what).unwrap_or(true)
}

fn acts(mounts: &Mounts, read: ReadAtRef<'_>, file: &str) -> Result<bool, String> {
    let (mut open, mut seen) = (vec![file.to_string()], BTreeSet::new());
    while let Some(at) = open.pop() {
        if !seen.insert(at.clone()) {
            continue;
        }
        let text = read(&at)?.ok_or_else(|| format!("{at} is not in the commit"))?;
        let code = Code::of(&text).map_err(|e| format!("{at}: {e}"))?;
        // Every crate keeps its code below `src`; its integration tests stand beside that.
        let integration = !format!("/{at}").contains("/src/");
        if code.acts || (integration && code.commands) {
            return Ok(true);
        }
        let (dir, name) = at.rsplit_once('/').unwrap_or(("", &at));
        let stem = name.trim_end_matches(".rs");
        let is_test_module = code.tests_at_root || stem == "tests" || stem.ends_with("_tests");
        if integration || !is_test_module || matches!(stem, "lib" | "main") {
            continue;
        }
        // The file with the `mod` line. Only for a plain line the name says which one that is.
        let holders = mounts.holders(&at);
        if holders.is_empty() {
            open.push(above(read, dir, stem)?.ok_or_else(|| format!("the file that declares the module of {at} was not found"))?);
        } else {
            open.extend(holders.into_iter().map(str::to_string));
        }
    }
    Ok(false)
}

/// The file that the test module `dir/stem.rs` belongs to.
fn above(read: ReadAtRef<'_>, dir: &str, stem: &str) -> Result<Option<String>, String> {
    let dir = if stem == "mod" {
        dir.rsplit_once('/').map_or("", |(d, _)| d)
    } else {
        dir
    };
    let beside = stem.strip_suffix("_tests").map(|s| format!("{dir}/{s}.rs"));
    let all = [
        format!("{dir}.rs"),
        format!("{dir}/mod.rs"),
        format!("{dir}/lib.rs"),
        format!("{dir}/main.rs"),
    ];
    for file in beside.into_iter().chain(all) {
        if read(&file)?.is_some() {
            return Ok(Some(file));
        }
    }
    Ok(None)
}

/// What the text of one file says.
#[derive(Default)]
struct Code {
    /// It deletes or ends something, not counting a delete in the body of a test.
    acts: bool,
    /// A text in it is a command of `./dev` that deletes.
    commands: bool,
    /// A test stands outside every `mod { .. }`: the file itself is a test module.
    tests_at_root: bool,
}

impl Code {
    fn of(text: &str) -> Result<Code, String> {
        // `#!/..` and `#![..]` are the only lines that a token stream doesn't take, and only the first is no Rust.
        let tokens: TokenStream = text.parse().map_err(|e| format!("is no Rust: {e}"))?;
        let mut code = Code::default();
        code.look(tokens, true, false);
        Ok(code)
    }

    /// Reads the words of the code; an attribute's text (a comment is one) is no code.
    fn look(&mut self, tokens: TokenStream, at_root: bool, in_test: bool) {
        let (mut test_next, mut before) = (false, [String::new(), String::new(), String::new()]);
        let mut tokens = tokens.into_iter().peekable();
        while let Some(token) = tokens.next() {
            let word = match token {
                TokenTree::Punct(p) if p.as_char() == '#' => {
                    tokens.next_if(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == '!'));
                    if let Some(TokenTree::Group(g)) = tokens.next_if(|t| matches!(t, TokenTree::Group(_))) {
                        test_next |= is_test(g.stream());
                        self.tests_at_root |= test_next && at_root;
                    }
                    continue;
                }
                TokenTree::Group(g) => {
                    let body = g.delimiter() == Delimiter::Brace;
                    self.look(g.stream(), false, in_test || (test_next && body));
                    test_next &= !body;
                    String::new()
                }
                TokenTree::Ident(i) => {
                    let word = i.to_string();
                    self.acts |= ENDS.contains(&word.as_str()) || (!in_test && DELETES.iter().any(|d| word.starts_with(d)));
                    self.acts |= word == "end" && before == ["paddock_proc", ":", ":"];
                    word
                }
                TokenTree::Literal(l) => {
                    let text = l.to_string();
                    self.acts |= ENDS_IN_TEXT.iter().any(|w| text.contains(w));
                    let plain = |t: &str| t.trim_matches('"').to_string();
                    self.commands |= COMMANDS.contains(&plain(&text).as_str());
                    self.acts |=
                        before[2] == "," && PAIRS.0.contains(&plain(&before[1]).as_str()) && PAIRS.1.contains(&plain(&text).as_str());
                    text
                }
                TokenTree::Punct(p) => p.to_string(),
            };
            before.rotate_left(1);
            before[2] = word;
        }
    }
}

/// Whether the attribute makes the function a test: the last name of its path, before any argument.
fn is_test(attribute: TokenStream) -> bool {
    let path = attribute.into_iter().take_while(|t| !matches!(t, TokenTree::Group(_)));
    let last = path.filter_map(|t| matches!(t, TokenTree::Ident(_)).then(|| t.to_string())).last();
    last.is_some_and(|w| ["test", "rstest", "test_case"].contains(&w.as_str()))
}

/// The filterset of the tests that a run on macOS may start: every run passes one with its filter, and the job runs only what both take. Empty
/// for another system. It goes with the commit that it was read at, and the job stops on the Mac when it is at another one.
pub struct MayRun {
    filter: String,
    at: String,
    /// What `filter` names.
    fine: Modules,
    /// Every test that the code names, as (binary id, path).
    tests: BTreeSet<(String, String)>,
}

impl MayRun {
    /// What the Mac may run of the workspace `ws` at `rev`. It names the modules that are known to be fine, so a test whose place isn't known is
    /// left out.
    ///
    /// # Errors
    /// There is no commit `rev`, or its files can't be listed.
    pub fn of(os: Os, git: &Git<'_>, rev: &str, ws: &str) -> Result<MayRun, String> {
        if os != Os::Macos {
            return Ok(MayRun {
                filter: String::new(),
                at: String::new(),
                fine: Modules::new(),
                tests: BTreeSet::new(),
            });
        }
        // By its id from here on: `rev` may be the name of a branch, which can move.
        let at = git.commit_id(rev)?.ok_or_else(|| format!("{rev} is not in this checkout"))?;
        let rev = at.as_str();
        let files = git.paths(&["ls-tree", "-r", "-z", "--name-only", rev, "--", ws])?;
        let read = |p: &str| git.text_at(rev, p);
        let mounts = Mounts::read(git, rev)?;
        // Which files can have tests in a module, by all the places a file may have, and which modules may run.
        let mut claims: BTreeMap<(String, String), BTreeSet<&str>> = BTreeMap::new();
        let mut fine = Modules::new();
        let mut all = BTreeSet::new();
        // What stands at and below these places isn't known: the names of the modules there come from file names, and those can mislead.
        let mut closed: Vec<((String, String), &str)> = Vec::new();
        for file in mounts.files().chain(mounts.unknown()) {
            let names = mounts.names(git, rev, file)?.into_iter().filter(|(of, ..)| of == ws);
            closed.extend(names.map(|(_, binary, module)| ((binary, module), file)));
        }
        for file in files.iter().filter(|f| f.ends_with(".rs")) {
            // A workspace of its own below this one is not part of the run.
            let mut names = mounts.names(git, rev, file)?;
            names.retain(|(of, ..)| of == ws);
            let (false, Some(text)) = (names.is_empty(), read(file)?) else {
                continue;
            };
            // One that doesn't parse may hold any test at or below its place.
            let left_out = format!("run-test: no test of {file} runs on the Mac, which of them delete or end something is not known");
            let Some((tests, _)) = crate::log_text::or_warn(rust_tests(&text, "", true), &left_out) else {
                closed.extend(names.into_iter().map(|(_, binary, module)| ((binary, module), file.as_str())));
                continue;
            };
            let inside: BTreeSet<&str> = tests.iter().map(|t| t.0.rsplit_once("::").map_or("", |(m, _)| m)).collect();
            if inside.is_empty() {
                continue;
            }
            let acts = by_code(&mounts, &read, file);
            let own = mounts.locate(git, rev, file)?;
            let named = names.iter().flat_map(|(_, binary, module)| {
                let path = move |t: &str| {
                    if module.is_empty() {
                        t.to_string()
                    } else {
                        format!("{module}::{t}")
                    }
                };
                tests.iter().map(move |t| (binary.clone(), path(&t.0)))
            });
            all.extend(named);
            for (at, inside) in names.iter().flat_map(|at| inside.iter().map(move |i| (at, i))) {
                let module = [at.2.as_str(), inside]
                    .into_iter()
                    .filter(|m| !m.is_empty())
                    .collect::<Vec<_>>()
                    .join("::");
                claims.entry((at.1.clone(), module.clone())).or_default().insert(file);
                if own.as_ref() == Some(at) && why(&mounts, file, &module, || acts).is_none() {
                    fine.entry(at.1.clone()).or_default().insert(module);
                }
            }
        }
        // Last, so that a no always wins: a name that two files can have is never allowed, whatever they hold.
        for (binary, modules) in &mut fine {
            modules.retain(|module| {
                let of = &claims[&(binary.clone(), module.clone())];
                let below = |place: &str| place.is_empty() || module == place || module.starts_with(&format!("{place}::"));
                let shut = |((b, place), by): &((String, String), &str)| b == binary && below(place) && !of.contains(by);
                of.len() == 1 && !closed.iter().any(shut)
            });
        }
        Ok(MayRun {
            filter: filter_of(&fine),
            at,
            fine,
            tests: all,
        })
    }

    /// The tests that `filter` takes, when the Mac may start none of them: then a run would only end red with nothing started. `None` where it
    /// may start one, where the code names no test that the filter takes (a wrong name, or a test that a macro makes), and for a filter that
    /// [`Taken`] doesn't read: such a run starts, and its report says what was left out.
    pub fn all_left_out(&self, filter: &str) -> Option<Vec<String>> {
        let taken = Taken::all(filter)?;
        let may_start =
            |(binary, modules): (&String, &BTreeSet<String>)| modules.iter().any(|m| taken.iter().any(|t| t.reaches(binary, m)));
        if self.fine.iter().any(may_start) {
            return None;
        }
        let names = self.tests.iter().filter(|(b, path)| taken.iter().any(|t| t.takes(b, path)));
        let names: Vec<String> = names.map(|(b, path)| format!("{b} {path}")).collect();
        (!names.is_empty()).then_some(names)
    }

    /// The value of the workflow's input.
    pub fn input(&self) -> &str {
        &self.filter
    }

    /// The commit whose tests [`MayRun::input`] names; empty for another system than macOS.
    pub fn at(&self) -> &str {
        &self.at
    }
}

/// One part of a filter that says how the paths of its tests begin: `test(=a::b)`, `test(/^a::/)`, either with `binary_id(=x) &` before it.
struct Taken {
    binary: Option<String>,
    /// Every path that it takes begins so.
    begins: String,
    /// The paths, whole.
    path: regex::Regex,
}

impl Taken {
    /// The parts of `filter`, or `None` when one of them has another form.
    fn all(filter: &str) -> Option<Vec<Taken>> {
        // A bracket behind a backslash counts for no pair.
        if filter.contains('\\') {
            return None;
        }
        let split = |s: &str, sep| crate::plan_since::split_top(s, sep);
        let parts = split(filter, "|").into_iter().flat_map(|p| split(&p, "+"));
        parts.map(|p| Taken::one(p.trim())).collect()
    }

    fn one(part: &str) -> Option<Taken> {
        let part = part.strip_prefix('(').and_then(|p| p.strip_suffix(')')).unwrap_or(part);
        let (binary, test) = match crate::plan_since::split_top(part, "&").as_slice() {
            [test] => (None, test.trim().to_string()),
            [binary, test] => {
                let id = binary.trim().strip_prefix("binary_id(=")?.strip_suffix(')')?;
                (Some(id.to_string()), test.trim().to_string())
            }
            _ => return None,
        };
        let test = test.strip_prefix("test(")?.strip_suffix(')')?;
        let plain = |c: &char| c.is_ascii_alphanumeric() || "_:".contains(*c);
        let (begins, path) = if let Some(name) = test.strip_prefix('=') {
            if !name.chars().all(|c| plain(&c)) {
                return None;
            }
            (name.to_string(), format!("^{name}$"))
        } else {
            let pattern = test.strip_prefix('/')?.strip_suffix('/')?;
            let mut begins: String = pattern.strip_prefix('^')?.chars().take_while(plain).collect();
            let rest = &pattern[1 + begins.len()..];
            // A second alternative may begin otherwise, and the last character may be left out.
            if rest.contains('|') {
                return None;
            }
            if rest.starts_with(['?', '*', '{']) {
                begins.pop();
            }
            (begins, pattern.to_string())
        };
        // A pattern that doesn't compile is one that this doesn't read; nextest says what is wrong with it
        let path = regex::Regex::new(&path).ok()?;
        Some(Taken { binary, begins, path })
    }

    fn of(&self, binary: &str) -> bool {
        self.binary.as_deref().is_none_or(|b| b == binary)
    }

    fn takes(&self, binary: &str, path: &str) -> bool {
        self.of(binary) && self.path.is_match(path)
    }

    /// Whether it could take a test that stands directly in `module`, whatever its name.
    fn reaches(&self, binary: &str, module: &str) -> bool {
        let module = if module.is_empty() { String::new() } else { format!("{module}::") };
        let below = self.begins.strip_prefix(&module);
        self.of(binary) && (module.starts_with(&self.begins) || below.is_some_and(|name| !name.contains(':')))
    }
}

/// The modules of each program (binary id).
type Modules = BTreeMap<String, BTreeSet<String>>;

/// The filterset of the tests that stand directly in these modules; one that takes none when there are none.
fn filter_of(modules: &Modules) -> String {
    let clause = |(binary, modules): (&String, &BTreeSet<String>)| {
        let paths: Vec<Vec<&str>> = modules.iter().map(|m| m.split("::").filter(|p| !p.is_empty()).collect()).collect();
        format!("(binary_id(={binary}) & test(/^{}[^:]+$/))", pattern(&paths))
    };
    let all: Vec<String> = modules.iter().filter(|(_, m)| !m.is_empty()).map(clause).collect();
    if all.is_empty() { "none()".to_string() } else { all.join(" | ") }
}

/// The regular expression of `paths`, each with its `::`: what they begin with stands once, because a whole workspace has to fit into one input
/// (the largest, `crates`, took under 20 KB on 29 December 2026).
fn pattern(paths: &[Vec<&str>]) -> String {
    let mut below: BTreeMap<&str, Vec<Vec<&str>>> = BTreeMap::new();
    for p in paths {
        if let Some((first, rest)) = p.split_first() {
            below.entry(first).or_default().push(rest.to_vec());
        }
    }
    let parts: Vec<String> = below.iter().map(|(name, rest)| format!("{name}::{}", pattern(rest))).collect();
    match (parts.as_slice(), paths.iter().any(Vec::is_empty)) {
        ([], _) => String::new(),
        ([one], false) => one.clone(),
        (all, false) => format!("({})", all.join("|")),
        (all, true) => format!("({})?", all.join("|")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_runs::rule54::{Checkout, Source as _};

    fn read_of<'a>(files: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Result<Option<String>, String> + 'a {
        move |p| match files.iter().find(|(f, _)| *f == p) {
            Some((_, "unreadable")) => Err("disk error".into()),
            found => Ok(found.map(|(_, text)| text.to_string())),
        }
    }

    /// The modules whose tests never run on the user's Mac, each in the shapes that its tests have, and ordinary ones beside them.
    #[test]
    fn a_place_named_after_deleting_or_ending_counts() {
        for file in [
            "tools/paddock-dev/src/safe_remove.rs",
            "tools/paddock-dev/src/safe_remove/leftover/tests.rs",
            "tools/paddock-dev/tests/it/safe_remove_lint.rs",
            "tools/paddock-dev/src/disk/clean.rs",
            "tools/paddock-dev/src/worktree/ops.rs",
            "tools/paddock-dev/tests/it/worktree/landed.rs",
            "tools/paddock-dev/src/env_health/tests.rs",
            "tools/paddock-dev/src/ci_isolation/tmpdir.rs",
            "tools/paddock-dev/tests/it/ci_isolation.rs",
            "tools/paddock-dev/src/release_isolation/setup.rs",
            "tools/paddock-dev/src/ci_host/cleanup.rs",
            "tools/paddock-dev/src/ci_host/phase.rs",
            "tools/paddock-dev/src/land/slot/tests.rs",
            "crates/paddock-proc/src/supervised.rs",
            "crates/paddock-proc/src/tree.rs",
            "crates/paddock-proc/tests/it/scope.rs",
            "crates/paddock-proc/src/identity.rs",
            "crates/other/src/supervised.rs",
            "crates/other/src/tree.rs",
            "crates/other/src/scope.rs",
            "crates/devkit-build-sweep/src/unused.rs",
            "crates/paddock-testkit/tests/it/process.rs",
        ] {
            assert!(by_name(file, "tests"), "{file}");
        }
        assert!(by_name("a/src/lib.rs", "worktree::tests"), "a module inside a file");
        for (file, path) in [
            ("tools/paddock-dev/src/ci_runs/run_test/new.rs", "ci_runs::run_test::new::tests"),
            ("tools/paddock-dev/src/plan_whole_tree.rs", "plan_whole_tree::tests"),
            ("tools/paddock-dev/src/process_env.rs", "process_env::tests"),
            (
                "tools/paddock-dev/src/merge_check/undone_work.rs",
                "merge_check::undone_work::tests",
            ),
            ("tools/paddock-dev/src/trailers.rs", ""),
        ] {
            assert!(!by_name(file, path), "{file}");
        }
    }

    /// The code itself decides: a new module that nobody named falls under it.
    #[test]
    fn code_that_deletes_or_ends_something_keeps_its_tests_off_the_mac() {
        let test = |body: &str| format!("fn plain() {{}}\n#[cfg(test)]\nmod tests {{ #[test] fn t() {{ {body} }} }}\n");
        // Put together, because the lint of the deletes (tests/it/safe_remove_lint.rs) counts the name in this file as a call.
        let whole = format!("remove_dir{}", "_all");
        let after = |code: &str| format!("{code}\n{}", test(""));
        for (text, want) in [
            (after(&format!("fn f() {{ std::fs::{whole}(\"x\"); }}")), true),
            (after("use std::fs::remove_file; fn f() {}"), true),
            (after("fn f() { safe_remove::now(p) }"), true),
            (after("fn f(c: &mut Child) { c.kill(); }"), true),
            (after("fn f() { paddock_proc::end(id) }"), true),
            (after("fn f() { ask(&[\"bootout\", \"x\"]) }"), true),
            (after("fn f() { ask(&[\"--stop-server\"]) }"), true),
            (after("fn f() { ask(&[\"--start-server\"]) }"), false),
            (after("fn f() { assert!(terminate(id)) }"), true),
            (after("fn f() { dev(&[\"worktree\", \"drop\", p]) }"), true),
            // A rename, a comment and another `end` are none.
            (
                after("/// remove_file\nfn f() { fs::rename(a, b); /* kill() */ clock.end(\"x\") }"),
                false,
            ),
            (after("fn f() { ask(\"land it\", &[\"drop\"]) }"), false),
            // The test's own folder, and a helper of the tests, whose folder nobody knows.
            (test(&format!("std::fs::{whole}(d.path())")), false),
            (test("paddock_proc::kill_tree(id)"), true),
            (
                "#[cfg(test)]\nmod tests { fn helper() { fs::remove_file(p) } #[test] fn t() {} }".into(),
                true,
            ),
            // A second function behind a test is code again.
            (
                "mod m { #[tokio::test] async fn t() { remove_file(p) } fn f() { remove_file(p) } }".into(),
                true,
            ),
            ("fn f( {".into(), true),
        ] {
            assert_eq!(
                by_code(&Mounts::default(), &read_of(&[("a/src/new.rs", &text)]), "a/src/new.rs"),
                want,
                "{text}"
            );
        }
    }

    #[test]
    fn a_test_module_in_a_file_of_its_own_counts_by_the_file_above_it() {
        let deletes = "mod tests;\nfn f() { fs::remove_file(p) }";
        let plain = "mod tests;\nfn f() {}";
        let tests = "#[test]\nfn t() {}";
        for (file, over) in [
            ("a/src/m/tests.rs", "a/src/m.rs"),
            ("a/src/m/tests.rs", "a/src/m/mod.rs"),
            ("a/src/m_tests.rs", "a/src/m.rs"),
            ("a/src/m/cases.rs", "a/src/m.rs"),
            ("a/src/tests.rs", "a/src/lib.rs"),
            ("a/src/tests/mod.rs", "a/src/main.rs"),
        ] {
            assert!(
                by_code(&Mounts::default(), &read_of(&[(file, tests), (over, deletes)]), file),
                "{file}"
            );
            assert!(
                !by_code(&Mounts::default(), &read_of(&[(file, tests), (over, plain)]), file),
                "{file}"
            );
        }
        let two = [
            ("a/src/m/tests/one.rs", tests),
            ("a/src/m/tests.rs", "mod one;"),
            ("a/src/m.rs", deletes),
        ];
        assert!(by_code(&Mounts::default(), &read_of(&two), "a/src/m/tests/one.rs"));
        // What can't be read or found counts.
        assert!(by_code(
            &Mounts::default(),
            &read_of(&[("a/src/m/tests.rs", tests)]),
            "a/src/m/tests.rs"
        ));
        assert!(by_code(&Mounts::default(), &read_of(&[("a/src/m.rs", "unreadable")]), "a/src/m.rs"));
        // A file with its tests in a `mod` stands for itself.
        let own = "#[cfg(test)] mod tests { #[test] fn t() {} }";
        assert!(!by_code(
            &Mounts::default(),
            &read_of(&[("a/src/m/n.rs", own), ("a/src/m.rs", deletes)]),
            "a/src/m/n.rs"
        ));
    }

    #[test]
    fn an_integration_test_counts_by_the_commands_that_it_calls() {
        let calls = |c: &str| format!("#[test]\nfn t() {{ dev(&[\"x\", \"{c}\"]) }}");
        let is = |text: String| by_code(&Mounts::default(), &read_of(&[("a/tests/it/x.rs", &text)]), "a/tests/it/x.rs");
        assert!(COMMANDS.iter().all(|c| is(calls(c))));
        assert!(!is(calls("plan")));
        assert!(is("fn over() { fs::remove_file(p) } #[test] fn t() {}".into()));
    }

    /// A group that moved would run on the Mac without a word.
    #[test]
    fn each_named_group_is_a_file_with_tests() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for file in GROUPS {
            assert!(by_name(file, "tests") && by_name(file, ""), "{file}");
            let text = std::fs::read_to_string(root.join(file)).unwrap();
            let (tests, _) = rust_tests(&text, "", true).unwrap();
            assert!(!tests.is_empty(), "{file} has no test any more: name the file that they went to");
            assert!(!by_name(&file.replace(".rs", "_more.rs"), ""), "{file}: only this one");
        }
    }

    /// The modules that the review of 29 December 2026 named, as they are in this tree, and three that only compute.
    #[test]
    fn the_modules_of_this_tree_that_delete_or_end_things_are_known() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let read = |p: &str| Checkout(root.clone()).read(p);
        for file in [
            "tools/paddock-dev/src/ci_s3_guard.rs",
            "tools/paddock-dev/src/kept_folders/register_tests.rs",
            "tools/paddock-dev/src/deps_cache.rs",
            "tools/paddock-dev/src/local_sccache.rs",
            "tools/paddock-dev/src/mutants_gate.rs",
            "tools/paddock-dev/src/pre_push/exec.rs",
            "tools/paddock-dev/src/land/real.rs",
            "tools/paddock-dev/src/ci_dev_tool_store.rs",
            "tools/paddock-dev/src/ci_cargo_downloads.rs",
            "crates/paddock-run/src/front/install.rs",
            "crates/paddock-run/src/launch.rs",
            "crates/paddock-ipc/src/launch.rs",
            "crates/paddock-chromium/src/launch.rs",
            "crates/paddock-service/src/stop.rs",
            "crates/paddock-setup/src/native/apply.rs",
            "crates/paddock-runtime/src/store.rs",
        ] {
            assert!(by_code(&Mounts::default(), &read, file), "{file}");
        }
        for file in [
            "tools/paddock-dev/src/ci_runs/run_test/work.rs",
            "tools/paddock-dev/src/nextest_list.rs",
            "tools/paddock-dev/src/trailers.rs",
        ] {
            assert!(!by_code(&Mounts::default(), &read, file), "{file}");
        }
    }

    #[test]
    fn the_filter_names_what_may_run_and_nothing_else() {
        let set = |all: &[&str]| all.iter().map(|m| m.to_string()).collect::<BTreeSet<_>>();
        let of = |all: &[(&str, &[&str])]| filter_of(&all.iter().map(|(b, m)| (b.to_string(), set(m))).collect());
        assert_eq!(of(&[]), "none()");
        assert_eq!(of(&[("a", &[])]), "none()");
        assert_eq!(
            of(&[("a", &["b::tests", "b::c::tests", "b"]), ("a::it", &[""])]),
            "(binary_id(=a) & test(/^b::(c::tests::|tests::)?[^:]+$/)) | (binary_id(=a::it) & test(/^[^:]+$/))"
        );
    }

    /// What may run of this tree: of the files that a `#[path]` brings in, only those that were read.
    #[test]
    fn of_the_files_that_a_path_line_brings_in_only_those_that_were_read_may_run() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let git = Git::new(&root);
        let mounts = Mounts::read(&git, "HEAD").unwrap();
        for file in READ {
            assert_eq!(mounts.holders(file).len(), 1, "{file} is no such file any more");
            assert_eq!(why(&mounts, file, "a::tests", || false), None, "{file}");
            assert!(
                why(&mounts, file, "a::tests", || true).is_some(),
                "{file}: that it was read is no pass for a delete"
            );
        }
        for (file, reason) in [
            ("tools/paddock-dev/src/next/claude_tests.rs", "nobody has read"),
            ("crates/paddock-service/src/privileged/stand_tests.rs", "nobody has read"),
            ("tools/paddock-dev/src/worktree/ops.rs", "deletes or ends"),
        ] {
            assert!(why(&mounts, file, "a::tests", || false).unwrap().contains(reason), "{file}");
        }
        let of = |ws: &str| regex_of(MayRun::of(Os::Macos, &git, "HEAD", ws).unwrap().input());
        let (tool, crates) = (of("tools/paddock-dev"), of("crates"));
        let takes = |clauses: &[regex::Regex], module: &str| clauses.iter().any(|c| c.is_match(&format!("{module}::tests::t")));
        for module in ["claude", "folder", "look", "status", "switch", "watch"] {
            assert!(!takes(&tool, &format!("next::{module}")), "next::{module}");
        }
        for module in ["stand", "trust", "install"] {
            assert!(!takes(&crates, &format!("privileged::{module}")), "privileged::{module}");
        }
        for module in ["runs::here", "runs::page", "runs::page::failure", "overview::read"] {
            assert!(takes(&tool, module), "{module}");
        }
    }

    /// The expressions of a filter's clauses, whichever program they are for.
    fn regex_of(filter: &str) -> Vec<regex::Regex> {
        let parts = filter.split("test(/").skip(1).map(|c| c.split("/)").next().unwrap());
        parts.map(|p| regex::Regex::new(p).unwrap()).collect()
    }

    /// Two files of one module name, each on another system, and a test file whose name doesn't say which file holds its line.
    #[test]
    fn a_no_wins_over_a_file_of_the_same_name_and_the_line_says_which_file_is_tested() {
        let d = super::super::new::tests::repo();
        let git = Git::new(d.path());
        let plain = "#[test] fn t() {}";
        let deletes = "fn f() { fs::remove_file(p) }\n";
        for (file, text) in [
            (
                "x.rs",
                "#[cfg(unix)]\n#[path = \"x/os_unix.rs\"]\nmod os;\n#[cfg(windows)]\nmod os;\nmod fine;\n\
                 #[cfg(unix)]\n#[path = \"x/os_unix.rs\"]\nmod again;\n#[cfg(windows)]\nmod again;\n",
            ),
            ("x/os.rs", plain),
            ("x/again.rs", plain),
            ("x/fine.rs", plain),
            ("x/os_unix.rs", &format!("{deletes}{plain}")),
            ("y.rs", &format!("{deletes}#[path = \"cases.rs\"]\nmod tests;")),
            ("cases.rs", plain),
            (
                "z.rs",
                "#[cfg(unix)]\n#[path = \"z/broken.rs\"]\nmod os;\n#[cfg(windows)]\nmod os;\n",
            ),
            ("z/os.rs", "mod deep;"),
            ("z/os/deep.rs", plain),
            ("z/broken.rs", "#[test] fn t( {"),
            // Which file holds `q::deep` stands in a line that can't be read.
            ("q.rs", "#[path = \"q/other.rs\"]\nmod deep;\n#[test] fn t( {"),
            ("q/other.rs", &format!("{deletes}{plain}")),
            ("q/deep.rs", "#[cfg(test)]\nmod tests { #[test] fn t() {} }"),
            // Below a file that a line brings in, rustc takes the modules from beside that file: `v::os::deep` is v/deep.rs on Unix.
            (
                "v.rs",
                "#[cfg(unix)]\n#[path = \"v/unix.rs\"]\nmod os;\n#[cfg(windows)]\nmod os;\nmod alone;\n",
            ),
            ("v/unix.rs", "mod deep;"),
            ("v/deep.rs", &format!("{deletes}{plain}")),
            ("v/os.rs", "mod deep;"),
            ("v/os/deep.rs", plain),
            ("v/alone.rs", plain),
            // A folder that two lines bring in, and one inside that.
            (
                "w.rs",
                "#[cfg(unix)]\n#[path = \"w/u/mod.rs\"]\nmod a;\n#[cfg(unix)]\n#[path = \"w/u/mod.rs\"]\nmod b;\n\
                 #[cfg(windows)]\nmod a;\n#[cfg(windows)]\nmod b;\n",
            ),
            ("w/u/mod.rs", "mod deep;\n#[path = \"in/x.rs\"]\nmod inner;\n"),
            ("w/u/deep.rs", &format!("{deletes}{plain}")),
            ("w/u/in/x.rs", "mod low;"),
            ("w/u/in/low.rs", &format!("{deletes}{plain}")),
            ("w/a.rs", "mod deep;\nmod inner;"),
            ("w/a/deep.rs", plain),
            ("w/a/inner.rs", "mod low;"),
            ("w/a/inner/low.rs", plain),
            ("w/b.rs", "mod deep;"),
            ("w/b/deep.rs", plain),
            // A path line in another spelling, and one inside a macro.
            ("r.rs", "#[cfg(unix)]\n#[path = r\"r/u.rs\"]\nmod os;\n#[cfg(windows)]\nmod os;\n"),
            ("r/u.rs", &format!("{deletes}{plain}")),
            ("r/os.rs", plain),
            (
                "m.rs",
                "cfg_select! {\n    unix => { #[path = \"m/u.rs\"] mod os; }\n    _ => { mod os; }\n}\n",
            ),
            ("m/u.rs", &format!("{deletes}{plain}")),
            ("m/os.rs", plain),
            // A module written out for one system and in a file of its own for the other.
            (
                "s.rs",
                &format!("#[cfg(unix)]\nmod os {{ {deletes}{plain} }}\n#[cfg(windows)]\nmod os;\n"),
            ),
            ("s/os.rs", plain),
        ] {
            let file = d.path().join("ws/a/src").join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        for args in [&["add", "-A"][..], &["commit", "-qm", "feat: two of one name"]] {
            super::super::new::tests::git_in(d.path(), args);
        }
        let list = MayRun::of(Os::Macos, &git, "HEAD", "ws").unwrap();
        let clauses = regex_of(list.input());
        let runs = |test: &str| clauses.iter().any(|c| c.is_match(test));
        assert!(runs("x::fine::t") && runs("v::alone::t"));
        for not in [
            "x::os::t",
            "x::again::t",
            "x::os_unix::t",
            "y::tests::t",
            "cases::t",
            "z::os::deep::t",
            "v::os::deep::t",
            "v::deep::t",
            "w::a::deep::t",
            "w::b::deep::t",
            "w::a::inner::low::t",
            "w::u::deep::t",
            "s::os::t",
            "r::os::t",
            "m::os::t",
            "q::deep::tests::t",
        ] {
            assert!(!runs(not), "{not}: {}", list.input());
        }
        let read = |p: &str| git.text_at("HEAD", p);
        let mounts = Mounts::read(&git, "HEAD").unwrap();
        assert!(by_code(&mounts, &read, "ws/a/src/cases.rs"), "y.rs deletes");
    }

    /// The list of a workspace: only the modules known to be fine, and only for the Mac.
    #[test]
    fn the_mac_gets_the_modules_that_only_compute() {
        let d = super::super::new::tests::repo();
        let git = Git::new(d.path());
        let write = |p: &str, text: &str| {
            std::fs::create_dir_all(d.path().join(p).parent().unwrap()).unwrap();
            std::fs::write(d.path().join(p), text).unwrap();
        };
        write(
            "ws/a/src/other.rs",
            "fn f() { fs::remove_file(p) }\n#[cfg(test)]\nmod tests { #[test] fn t() {} }\n",
        );
        write("ws/a/src/worktree.rs", "#[test] fn t() {}");
        // No program of the workspace: a package of its own, an excluded one, a library without tests and a folder of fixtures. nextest would
        // refuse a filter with their names.
        let plain = "#[test] fn t() {}";
        write("ws/own/Cargo.toml", "[package]\nname = \"own\"\n[workspace]\n");
        write("ws/own/src/lib.rs", plain);
        write(
            "ws/Cargo.toml",
            "[workspace]\nmembers = [\"a\", \"b\", \"c\", \"d\"]\nexclude = [\"vendor\"]\n",
        );
        write("ws/vendor/v/Cargo.toml", "[package]\nname = \"vendored\"\n");
        write("ws/vendor/v/src/lib.rs", plain);
        write("ws/c/Cargo.toml", "[package]\nname = \"silent\"\n[lib]\ntest = false\n");
        write("ws/c/src/lib.rs", plain);
        write("ws/b/tests/data/x.rs", plain);
        // A package without a library: its modules belong to its binary.
        write(
            "ws/d/Cargo.toml",
            "[package]\nname = \"d\"\n[[bin]]\nname = \"tool\"\npath = \"src/main.rs\"\n",
        );
        write("ws/d/src/main.rs", "mod part;");
        write("ws/d/src/part.rs", plain);
        // The names of files that a `#[path]` brings in come from that line.
        for (file, body) in [("side", ""), ("gone", "fn f() { fs::remove_file(p) }\n")] {
            write(
                &format!("ws/d/src/{file}.rs"),
                &format!("{body}#[cfg(test)]\n#[path = \"{file}_tests.rs\"]\nmod tests;"),
            );
            write(&format!("ws/d/src/{file}_tests.rs"), plain);
        }
        let commit = || {
            for args in [&["add", "-A"][..], &["commit", "-qm", "feat: more modules"]] {
                super::super::new::tests::git_in(d.path(), args);
            }
        };
        commit();
        // `--new` asks the same of each new test.
        let new = super::super::new::added_tests(&git, "HEAD~1", "HEAD").unwrap().new;
        let kept: Vec<&str> = new.iter().filter(|t| t.off_mac.is_some()).map(|t| t.path.as_str()).collect();
        assert_eq!(kept, ["other::tests::t", "worktree::t", "gone::tests::t", "side::tests::t"]);
        for path in ["part::t", "side::tests::t"] {
            assert!(new.iter().any(|t| t.path == path), "{path}: {new:?}");
        }
        write("ws/a/src/broken.rs", "#[test] fn t( {");
        commit();
        let of = |os: Os| MayRun::of(os, &git, "HEAD", "ws").unwrap().input().to_string();
        let mac = of(Os::Macos);
        assert!(mac.contains("modcfg::m::") && mac.contains("tests::"), "{mac}");
        for not in [
            "other",
            "broken",
            "worktree",
            "tree",
            "own",
            "vendored",
            "silent",
            "data",
            "(=d)",
            "gone",
            "side::tests",
        ] {
            assert!(!mac.contains(not), "{not}: {mac}");
        }
        assert!(mac.contains("binary_id(=d::bin/tool) & test(/^part::"), "{mac}");
        assert_eq!((of(Os::Linux), of(Os::Windows)), (String::new(), String::new()));
        // A run that would start nothing is known before it is begun, by the names of what it leaves out.
        let list = MayRun::of(Os::Macos, &git, "HEAD", "ws").unwrap();
        let left = |filter: &str| list.all_left_out(filter).map(|names| names.join(", "));
        let gone = Some("d::bin/tool gone::tests::t".to_string());
        for all in [
            "test(/^gone::tests::/)",
            "test(=gone::tests::t)",
            "(binary_id(=d::bin/tool) & test(/^gone::/))",
            "test(/^gone::tests::t?/)",
        ] {
            assert_eq!(left(all), gone, "{all}");
        }
        let two = left("test(/^gone::/) + test(=side::tests::t)").unwrap();
        assert_eq!(two, "d::bin/tool gone::tests::t, d::bin/tool side::tests::t");
        for not in [
            "test(/^part::/)",
            "test(/^gone::/) | test(/^part::/)",
            // The `x` may be left out, and `part::t` may run.
            "test(/^gone::/) | test(/^partx?::/)",
            // Not one that this reads, or no test that the code names.
            "test(gone::tests)",
            "test(/gone::/)",
            "test(/^gone::|^part::/)",
            "test(/^g(one|part)::/)",
            "not test(/^part::/)",
            "test(/^gone::/) - test(=gone::tests::t)",
            "test(/^nowhere::/)",
            "all()",
        ] {
            assert_eq!(left(not), None, "{not}");
        }
        assert_eq!(
            MayRun::of(Os::Linux, &git, "HEAD", "ws").unwrap().all_left_out("test(/^gone::/)"),
            None
        );
        // Without inputs nobody can start the run.
        let asked = |filter: &str| {
            let args = super::super::tests::args(Os::Macos, "ws", filter, 1, "fix/x", "2h");
            let tool = super::super::Tool::Mains("ab12".into());
            super::super::parse(&args).unwrap().inputs(&tool, &list)
        };
        assert!(asked("test(/^part::/)").is_ok());
        let no = asked("test(/^gone::/)").unwrap_err();
        assert_eq!(no.exit, paddock_cli::Exit::NotMeasured);
        let says = "not measured: 1 test left out on the user's Mac, so no run was started: d::bin/tool gone::tests::t.";
        assert!(no.message.starts_with(says), "{}", no.message);
        assert!(no.hint.contains("--os linux"), "{}", no.hint);
        // The list goes with the commit that it was read at, by its id: a name may point elsewhere by the time the job starts.
        let head = git.commit_id("HEAD").unwrap().unwrap();
        assert_eq!(MayRun::of(Os::Macos, &git, "HEAD", "ws").unwrap().at(), head);
        assert_ne!(MayRun::of(Os::Macos, &git, "HEAD~1", "ws").unwrap().at(), head);
        assert_eq!(MayRun::of(Os::Linux, &git, "HEAD", "ws").unwrap().at(), "");
        assert!(MayRun::of(Os::Macos, &git, "nowhere", "ws").is_err());
    }

    /// nextest refuses a filter that names a program which cargo doesn't build, and then nothing would run on the Mac.
    #[test]
    fn graph_the_list_names_only_programs_that_cargo_builds() {
        use paddock_repo_graph::CargoMetadata as _;
        crate::test_cost::charge(crate::test_cost::Class::Graph, "clean_up::tests").unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cargo = paddock_repo_graph::CargoCli::new(&root);
        let git = Git::new(&root);
        let head = git.commit_id("HEAD").unwrap().unwrap();
        let workspaces = ["tools/paddock-dev", "crates"];
        let answers = cargo.metadata(&workspaces.map(|ws| format!("{ws}/Cargo.toml")));
        assert_eq!(answers.len(), workspaces.len());
        for (ws, json) in workspaces.iter().zip(answers) {
            let json = json.unwrap();
            let list = MayRun::of(Os::Macos, &git, &head, ws).unwrap();
            let targets = paddock_repo_graph::parse_targets(&json, &root.display().to_string()).unwrap();
            let built: BTreeSet<String> = targets.iter().filter_map(|t| t.binary_id()).collect();
            let named: BTreeSet<String> = list
                .input()
                .split("binary_id(=")
                .skip(1)
                .filter_map(|r| r.split_once(')').map(|(id, _)| id.to_string()))
                .collect();
            assert!(!named.is_empty(), "{ws}");
            assert_eq!(named.difference(&built).collect::<Vec<_>>(), Vec::<&String>::new(), "{ws}");
            assert!(list.input().len() <= super::super::MAX_FILTER, "{ws}: {}", list.input().len());
        }
    }
}
