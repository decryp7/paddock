//! Nothing that a person or an agent follows names a command, option or variable that is gone: whoever follows it gets an error, or a setting
//! that nobody reads. Three reviews found such a text by hand.
//!
//! Read is every tracked text but [`HISTORY`]. A name that goes gets its entry in [`GONE`] in the same change.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use regex::Regex;
use std::path::Path;

/// What is gone, and what to write instead.
const GONE: &[(&str, &str)] = &[
    (r"\bplock\b", "`./dev run`, and `./dev wait --run <log>`"),
    (
        r"\./dev heavy\b|\bheavy-install\b|\bthrottle-install\b|ci run --heavy",
        "`./dev run`",
    ),
    (r"`throttle (run|status|mark)\b", "`./dev run`"),
    (
        r"tools/throttle|throttle-release|fetch-tool-deps|paddock-throttle|paddock-shim",
        "`crates/paddock-run`",
    ),
    (r"\b(THROTTLE|HEAVY|PLOCK)_[A-Z]", "`DEVKIT_RUN_*` (crates/paddock-run/README.md)"),
    (
        r"DEVKIT_RUN_(STATUS_FILE|END_FILE|DRAIN_MS)|PADDOCK_STAND_IN_RUN",
        "nothing: a caller gets the end as `Over`",
    ),
    (r"row-timings\.tsv", "the printed row table, and the run log of each row"),
    (
        r"--queue-max|--gate-load|--no-gate([^s\w-]|$)|--high\b",
        "nothing: a step starts at once",
    ),
    (
        r"(its own|a private) `?CARGO_TARGET_DIR",
        "`./dev worktree build-dir`, given as `--config build.target-dir=...`",
    ),
    (
        r"(^|[^\w-])((bounded|build-folder|build-jobs|guardian-as-user|host-cleanup|host-tools|job-isolation|kept-clone|kit|node-caches)\.sh|(prune-build-folders|prune-ci-build-folder|safe-rm|sccache-stats|stable-workspace)\.sh|build-env\.mjs|(kit|prune-and-cleanup|safe-rm)\.test\.mjs)\b",
        "`./dev ci <step>`",
    ),
    (
        r#"(?i)\bInvoke-Expression\b|\biex\b|-EncodedCommand\b|-ExecutionPolicy\b|\b(powershell|pwsh)(\.exe)?\b.*[\s"'][-/](e|ec|enc?|enco|encod|encode[a-z]*|ep|ex|exe[a-z]*)\b"#,
        "nothing that goes round the policy of the user's PC: a `cmd` step, or bash behind the action `git-private`",
    ),
];

/// Texts that say what was, and data recorded from it.
const HISTORY: &str = r"(?x)
    ^docs/(adr|plans|research|benchmarks|lessons|testing/ci-replay) | ^docs/reviews/ | CHANGELOG | /(fixtures|golden)/ | ^tools/paddock-dev/tests/ci-(runs|triage|triage-skipped)/
    | ^apps/[^/]+/(docs|app|crates)/ | \.(png|ico|icns|woff2?|lock)$ | /package-lock\.json$";

/// Files that have to name one, and why. Each still names it, or its line goes.
const NAMED: &[(&str, &str)] = &[
    ("apps/dyno/scripts/wp0/launch-held.ps1", "a finished measurement in a test machine"),
    ("apps/dyno/scripts/wp0/wp0-run.sh", "the same"),
    (
        "apps/pitcrew/scripts/windows-retire-legacy-runner.ps1",
        "started by the user by hand; no job runs it",
    ),
    (
        ".claude/hooks/no-local-installs.test.sh",
        "shows that the hook sees through the alias",
    ),
    ("conformance/src/checks/C113-timing-jobs.mjs", "constants of its own"),
    ("conformance/test/c115-scoped-cleanup.test.mjs", "a file name as an example"),
    ("conformance/test/ci-actions.test.mjs", "checks that no app has its own copy"),
    ("crates/README.md", "says where the crate comes from"),
    ("crates/paddock-proc/src/supervised.rs", "the measurement behind a test"),
    ("crates/paddock-run/README.md", "says that they have no effect"),
    (
        "crates/paddock-run/src/cli.rs",
        "takes the old flags and says that they have no effect",
    ),
    ("crates/paddock-run/src/config.rs", "warns of them"),
    ("crates/paddock-run/src/places.rs", "shows that nobody reads them"),
    ("crates/paddock-run/src/runner.rs", "the marker of a run of an older tree"),
    ("crates/paddock-run/tests/program/capture.rs", "tests what an older tree hands on"),
    ("crates/paddock-run/tests/program/real.rs", "tests the warnings"),
    ("crates/paddock-testkit/tests/it/process.rs", "a machine's variables, as examples"),
    ("docs/wiki/ci-and-runners.md", "the wiki, brought up to date apart from the code"),
    ("docs/wiki/eval.md", "the same"),
    ("tools/paddock-dev/src/ci_runs/replay.rs", "names recorded in CI runs"),
    ("tools/paddock-dev/src/cmd/throttle.rs", "the old names and what they answer"),
    ("tools/paddock-dev/src/repo_model/ci/tests.rs", "file names in made-up repositories"),
    ("tools/paddock-dev/src/repo_model/tests.rs", "the same"),
    ("tools/paddock-dev/src/unresolved_new.rs", "a test over the real history"),
    ("tools/paddock-dev/src/wait.rs", "refuses `--plock` and names its successor"),
    ("tools/paddock-dev/tests/it/node_caches_guard.rs", "a workflow line as an example"),
    (
        "tools/paddock-dev/tests/it/pre_push.rs",
        "a machine's variable that must not reach a row",
    ),
    ("tools/paddock-dev/tests/it/removed_names.rs", "this file"),
    ("tools/paddock-dev/tests/it/run.rs", "tests the old names"),
    (
        "tools/paddock-dev/tests/rule54-demos/.gitea/workflows/shell-demo-release.yml",
        "a workflow kept as it was, for the tests of rule 54",
    ),
    (
        "tools/paddock-dev/tests/rule54-demos/.gitea/workflows/workbench-demo-release.yml",
        "the same",
    ),
];

fn found(path: &str, text: &str, gone: &[(Regex, &str)]) -> Vec<String> {
    let mut out = Vec::new();
    // Almost no text names one, so the lines are read only of those that do.
    let gone: Vec<_> = gone.iter().filter(|(name, _)| name.is_match(text)).collect();
    for (n, line) in text.lines().enumerate() {
        for (name, instead) in &gone {
            if let Some(m) = name.find(line) {
                out.push(format!(
                    "{path}:{}: `{}` is gone. Write instead: {instead}",
                    n + 1,
                    m.as_str().trim()
                ));
            }
        }
    }
    out
}

fn patterns() -> Vec<(Regex, &'static str)> {
    GONE.iter().map(|(re, instead)| (Regex::new(re).unwrap(), *instead)).collect()
}

#[test]
fn tree_no_text_names_what_is_gone() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = paddock_dev::git_env::git()
        .args(["ls-files", "-z"])
        .current_dir(&root)
        .output()
        .unwrap();
    let files = String::from_utf8(out.stdout).unwrap();
    let (history, gone) = (Regex::new(HISTORY).unwrap(), patterns());
    let mut wrong = Vec::new();
    let mut idle: Vec<&str> = NAMED.iter().map(|n| n.0).collect();
    let mut read = 0;
    for path in files.split('\0').filter(|p| !p.is_empty() && !history.is_match(p)) {
        // A file that is gone from the working tree, or is no text, names nothing.
        let Ok(text) = std::fs::read_to_string(root.join(path)) else {
            continue;
        };
        read += 1;
        let hits = found(path, &text, &gone);
        if NAMED.iter().any(|n| n.0 == path) {
            idle.retain(|n| *n != path || hits.is_empty());
        } else {
            wrong.extend(hits);
        }
    }
    assert!(read > 1000, "only {read} texts were read");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(
        idle.is_empty(),
        "these name nothing any more, take their lines out of NAMED: {idle:?}"
    );
}

/// The control: each entry finds what it stands for, and none takes a name that is still in use.
#[test]
fn a_planted_name_is_found_and_one_in_use_is_not() {
    let gone = patterns();
    for bad in [
        "wait with `./dev wait --plock build`",
        "`./dev heavy cargo test`",
        "`throttle run a -- cargo test`",
        "see tools/throttle/README.md",
        "set THROTTLE_SLOTS=2",
        "reads DEVKIT_RUN_END_FILE",
        "writes row-timings.tsv",
        "run --no-gate x",
        "its own `CARGO_TARGET_DIR`",
        "bash conformance/ci/kit.sh build",
        "the port of `tools/host-cleanup.sh`",
        "conformance/ci/build-env.mjs",
        "conformance/test/safe-rm.test.mjs",
        "powershell -NoProfile -Command \"Invoke-Expression ([IO.File]::ReadAllText($env:X))\"",
        "irm https://example.invalid/x | iex",
        "powershell -encodedcommand AAAA",
        "'-EncodedCommand'",
        "powershell -ep bypass -File x.ps1",
        "powershell.exe -NoProfile -ex Bypass -File x.ps1",
        "pwsh -exec bypass x.ps1",
        "powershell -e AAAA",
        "powershell -ec AAAA",
        "powershell /enc AAAA",
        "\"powershell\" /ep bypass",
        "pwsh -ExecutionPolicy Bypass -File x.ps1",
    ] {
        assert_eq!(found("x.md", bad, &gone).len(), 1, "{bad}");
    }
    for good in [
        "`./dev ci rule54 --no-gates`",
        "never as `CARGO_TARGET_DIR`",
        "`DEVKIT_RUN_ROW`",
        "its earlier name, `throttle`",
        "throttled",
        "bash conformance/ci/tag-node-caches.sh",
        "conformance/test/kept-clone.test.mjs",
        "scripts/test-kit.test.mjs",
        "uses: ./.gitea/actions/build-folder",
        "powershell -NoProfile -Command Get-Date",
        "powershell -NoProfile -Command Get-Item x-e",
        "powershell -Command Set-Content x.txt -Encoding utf8",
        "powershell -Command Get-ChildItem -Exclude target",
        "the runner's execution policy refuses script files",
    ] {
        assert_eq!(found("x.md", good, &gone), Vec::<String>::new());
    }
}
