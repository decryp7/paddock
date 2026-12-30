//! `dev svg-drift` against the script it replaced (user decision 379): `tests/golden/svg-drift/cases.json` holds what
//! `scripts/svg-drift.mjs` answered, recorded by running the script: `normalise` and `differs` over a corpus of SVG pairs (every case
//! of its test file and more), and the whole check on small repositories with a fake draw.io (the stand-in the script's own test used:
//! a program that writes an SVG in draw.io's shape from the `.drawio` text). The port must print the same lines and exit alike.
//! Changed on purpose after the port (ER-33): `--list` exits 1 when it printed `::error::` for a source with no export (the script exited 0).
//! Not compared on purpose: the scenario where the pin line is missing (the script threw a stack trace; the port prints one
//! `::error::` line, exit 1 in both).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_cli::Exit;
use paddock_dev::svg_drift::{self, Ran, Runtime, Settings, committed_svg, differs, normalise, regenerate};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

fn golden() -> Value {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/svg-drift/cases.json");
    serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap()
}

#[test]
fn normalise_and_differs_answer_what_the_script_answered() {
    let g = golden();
    let pairs = g["pairs"].as_array().unwrap();
    assert!(pairs.len() > 35, "a loop over a few pairs proves little");
    let answer = |v: &Value| v.as_str().map(str::to_string);
    for p in pairs {
        let (a, b) = (p["a"].as_str().unwrap(), p["b"].as_str().unwrap());
        assert_eq!(normalise(a), p["na"].as_str().unwrap(), "normalise a of {a}");
        assert_eq!(normalise(b), p["nb"].as_str().unwrap(), "normalise b of {b}");
        assert_eq!(
            differs(&normalise(a), &normalise(b), 12.0),
            answer(&p["why"]),
            "differs of {a} and {b}"
        );
        assert_eq!(differs(a, b, 12.0), answer(&p["whyRaw"]), "raw differs of {a} and {b}");
    }
    // Positive controls: both answers occur.
    assert!(pairs.iter().any(|p| p["why"].is_null()) && pairs.iter().any(|p| p["why"].is_string()));
    for n in g["normalise"].as_array().unwrap() {
        assert_eq!(normalise(n["s"].as_str().unwrap()), n["out"].as_str().unwrap());
    }
}

/// The fake draw.io: `--version` prints the pin (or `fake_version`) after some D-Bus noise; an export writes `<name>.svg` per `.drawio`
/// of the input folder in draw.io's shape. Mirrors the script test's shim.
struct Fake {
    shim: String,
    version: String,
    shift: i64,
    fail: bool,
    skip: bool,
    started: Mutex<Vec<(String, Vec<String>)>>,
}

impl Runtime for Fake {
    fn tracked_files(&self, root: &Path) -> Result<String, String> {
        svg_drift::Real.tracked_files(root)
    }

    fn has_xvfb(&self) -> bool {
        false
    }

    fn run(&self, program: &str, args: &[String]) -> Ran {
        self.started.lock().unwrap().push((program.to_string(), args.to_vec()));
        let done = |code, stdout: &str, stderr: &str| Ran {
            code: Some(code),
            stdout: stdout.into(),
            stderr: stderr.into(),
            error: None,
            ms: 7,
        };
        if program != self.shim {
            return Ran {
                code: None,
                stdout: String::new(),
                stderr: String::new(),
                error: Some("ENOENT".into()),
                ms: 0,
            };
        }
        if args.iter().any(|a| a == "--version") {
            return done(0, &format!("[1:0:ERROR:dbus] noise\n{}\n", self.version), "");
        }
        if self.fail {
            return done(3, "", "boom one\nboom two\nboom three\nboom four\n");
        }
        let out = PathBuf::from(&args[args.iter().position(|a| a == "--output").unwrap() + 1]);
        let src = args
            .iter()
            .rev()
            .find(|a| !a.starts_with("--") && !["false", "svg", "16"].contains(&a.as_str()) && **a != out.display().to_string())
            .unwrap();
        std::fs::create_dir_all(&out).unwrap();
        let mut names: Vec<_> = std::fs::read_dir(src)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        for f in names.iter().filter(|f| f.ends_with(".drawio")) {
            if self.skip {
                continue;
            }
            let x = std::fs::read_to_string(Path::new(src).join(f)).unwrap();
            let pick = |key: &str, close: &str| {
                x.find(key).and_then(|i| {
                    x[i + key.len()..]
                        .find(close)
                        .map(|j| x[i + key.len()..i + key.len() + j].to_string())
                })
            };
            let label = pick("value=\"", "\"").unwrap_or_default();
            let fill = pick("fillColor=", "\"")
                .map(|f| f.chars().take_while(|c| *c == '#' || c.is_ascii_hexdigit()).collect::<String>())
                .unwrap_or("#ffffff".into());
            let w = pick("width=\"", "\"").unwrap_or("100".into());
            let wrapped = if self.shift != 0 {
                label.replacen(' ', "</tspan><tspan x=\"16\" y=\"99\">", 1)
            } else {
                label.clone()
            };
            let s = self.shift;
            let svg = format!(
                "<svg width=\"{}px\" height=\"90px\" viewBox=\"0 0 {} 90\"><g data-cell-id=\"1\"><rect x=\"{}\" y=\"16\" width=\"{w}\" height=\"40\" fill=\"{fill}\" stroke-width=\"1\"/><switch><foreignObject><div>{label}</div></foreignObject><image x=\"0\" y=\"0\" xlink:href=\"data:image/png;base64,AAAA\" width=\"10\" height=\"10\"/><text x=\"20\" y=\"30\"><tspan x=\"16\" y=\"20\">{wrapped}</tspan></text></switch></g></svg>",
                200 + s,
                200 + s,
                16 + s
            );
            std::fs::write(out.join(f.replace(".drawio", ".svg")), svg).unwrap();
        }
        done(0, "", "")
    }
}

fn git(root: &Path, args: &[&str]) {
    let mut cmd = paddock_proc::command("git");
    cmd.args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(root);
    let out = paddock_proc::run_bounded(cmd, paddock_proc::Limits::hang_guarded()).unwrap();
    assert!(out.success(), "git {args:?}: {}", paddock_dev::log_text::describe_output(&out));
}

fn write_all(root: &Path, files: &Value) {
    for (p, t) in files.as_object().unwrap() {
        let f = root.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, t.as_str().unwrap()).unwrap();
    }
}

#[test]
fn the_whole_check_prints_what_the_script_printed_on_each_recorded_repository() {
    let g = golden();
    let scenarios = g["scenarios"].as_array().unwrap();
    assert!(scenarios.len() > 15);
    let mut exits = BTreeSet::new();
    for sc in scenarios {
        let name = sc["name"].as_str().unwrap();
        let d = tempfile::tempdir().unwrap();
        let (root, tmp) = (d.path().join("repo"), d.path().join("tmp"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&tmp).unwrap();
        git(&root, &["init", "-q"]);
        write_all(&root, &sc["files"]);
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", "x"]);
        write_all(&root, &sc["after"]);
        for p in sc["remove"].as_array().unwrap() {
            git(&root, &["rm", "-q", p.as_str().unwrap()]);
        }
        if !sc["after"].as_object().unwrap().is_empty() {
            git(&root, &["add", "-A"]);
        }
        let shim = d.path().join("drawio-shim").display().to_string();
        let env = |k: &str| sc["env"][k].as_str().map(str::to_string);
        let fake = Fake {
            shim: shim.clone(),
            version: env("FAKE_VERSION").unwrap_or("1.2.3".into()),
            shift: env("FAKE_SHIFT").map_or(0, |s| s.parse().unwrap()),
            fail: env("FAKE_FAIL").is_some(),
            skip: env("FAKE_SKIP").is_some(),
            started: Mutex::new(Vec::new()),
        };
        let args: Vec<&str> = sc["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
        let settings = Settings {
            root: root.clone(),
            drawio: if sc["drawio"] == "shim" {
                shim.clone()
            } else {
                d.path().join("no-such-drawio").display().to_string()
            },
            list: args.contains(&"--list"),
            keep: None,
            display: sc["display"].as_bool().unwrap(),
            tmp: tmp.clone(),
        };
        let mut lines = Vec::new();
        let exit = svg_drift::check(&fake, &settings, &mut |l| lines.push(l.to_string()));
        let mask = |t: String| {
            let t = t
                .replace(&root.display().to_string(), "<ROOT>")
                .replace(&shim, "<SHIM>")
                .replace(&d.path().join("no-such-drawio").display().to_string(), "<SHIM>")
                .replace(&tmp.display().to_string(), "<TMP>");
            // The tool joins paths with the platform's separator (`<TMP>\svg-drift-<T>\0` on Windows); the script was recorded on
            // Unix and its answers hold no `\` (nightly 10759 compared the two spellings).
            let t = if cfg!(windows) { t.replace('\\', "/") } else { t };
            let t = regex::Regex::new("svg-drift-[A-Za-z0-9]{6}")
                .unwrap()
                .replace_all(&t, "svg-drift-<T>")
                .into_owned();
            regex::Regex::new(r"in \d+ ms").unwrap().replace_all(&t, "in <N> ms").into_owned()
        };
        assert_eq!(i64::from(exit.code()), sc["exit"].as_i64().unwrap(), "{name}");
        exits.insert(exit.code());
        if name == "a pin line missing" {
            assert!(lines.iter().any(|l| l.contains("has no ARG DRAWIO_VERSION")), "{name}: {lines:?}");
            continue;
        }
        // The one deliberate difference in the text: the hint names the file that holds EXPORT_DIRS now.
        let want = sc["stdout"]
            .as_str()
            .unwrap()
            .replace("(scripts/svg-drift.mjs)", "(tools/paddock-dev/src/svg_drift.rs)");
        // The mask above turns `\` into `/` on Windows: a recorded `\` would then never match there.
        assert!(!want.contains('\\'), "{name}: a recorded answer holds a `\\`");
        assert_eq!(mask(format!("{}\n", lines.join("\n"))), want, "{name}");
        // The scratch folder is removed.
        assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0, "{name}: scratch left behind");
    }
    assert_eq!(exits, BTreeSet::from([0, 1]), "positive control: the cases pass and fail");
}

#[test]
fn headless_it_runs_under_xvfb_with_no_sandbox_and_a_missing_xvfb_runs_draw_io_itself() {
    struct Spy(Fake, bool);
    impl Runtime for Spy {
        fn tracked_files(&self, root: &Path) -> Result<String, String> {
            self.0.tracked_files(root)
        }
        fn has_xvfb(&self) -> bool {
            self.1
        }
        fn run(&self, program: &str, args: &[String]) -> Ran {
            self.0.started.lock().unwrap().push((program.to_string(), args.to_vec()));
            Ran {
                code: Some(0),
                stdout: "1.2.3\n".into(),
                stderr: String::new(),
                error: None,
                ms: 1,
            }
        }
    }
    let d = tempfile::tempdir().unwrap();
    git(d.path(), &["init", "-q"]);
    write_all(
        d.path(),
        &serde_json::json!({"ci-image/Dockerfile": "ARG DRAWIO_VERSION=1.2.3\n", "a/x.drawio": "<mxfile/>", "a/svg/x.svg": "<svg/>"}),
    );
    git(d.path(), &["add", "-A"]);
    let fake = Fake {
        shim: "dio".into(),
        version: "1.2.3".into(),
        shift: 0,
        fail: false,
        skip: false,
        started: Mutex::new(Vec::new()),
    };
    let settings = |display| Settings {
        root: d.path().to_path_buf(),
        drawio: "dio".into(),
        list: false,
        keep: None,
        display,
        tmp: d.path().to_path_buf(),
    };
    let spy = Spy(fake, true);
    svg_drift::check(&spy, &settings(false), &mut |_| {});
    let calls = spy.0.started.lock().unwrap().clone();
    assert_eq!(calls[0].0, "xvfb-run");
    assert_eq!(&calls[0].1[..3], ["-a", "dio", "--version"]);
    assert!(calls[0].1.contains(&"--no-sandbox".to_string()));
    let spy = Spy(
        Fake {
            started: Mutex::new(Vec::new()),
            ..spy.0
        },
        true,
    );
    svg_drift::check(&spy, &settings(true), &mut |_| {});
    assert_eq!(spy.0.started.lock().unwrap()[0].0, "dio", "with a display draw.io runs itself");
    let _ = Exit::Ok;
}

#[test]
fn layout_pairs_a_source_with_its_export_and_names_the_command_that_regenerates_it() {
    let files: BTreeSet<String> = [
        "apps/x/docs/diagrams/a.drawio",
        "apps/x/docs/diagrams/svg/a.svg",
        "apps/x/scripts/export-diagrams.sh",
        "diagrams/templates/t.drawio",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    assert_eq!(
        committed_svg("apps/x/docs/diagrams/a.drawio").unwrap(),
        "apps/x/docs/diagrams/svg/a.svg"
    );
    assert_eq!(
        committed_svg("docs/images/src/drawio/paddock-handoffs.drawio").unwrap(),
        "docs/images/paddock-handoffs.svg"
    );
    assert_eq!(
        committed_svg("apps/sighter/docs/diagrams/uml-seq-locate.drawio").unwrap(),
        "apps/sighter/docs/images/diagrams/svg/uml-seq-locate.svg"
    );
    assert_eq!(committed_svg("diagrams/templates/t.drawio"), None);
    assert_eq!(
        regenerate("apps/x/docs/diagrams/a.drawio", &files),
        "(cd apps/x && scripts/export-diagrams.sh docs/diagrams docs/diagrams a)"
    );
    assert_eq!(
        regenerate("docs/images/src/drawio/p.drawio", &files),
        r#"out=$(mktemp -d) && diagrams/scripts/export-diagrams.sh "$PWD/docs/images/src/drawio" "$out" p && cp "$out/svg/p.svg" docs/images/p.svg"#
    );
    let mut sighter = files.clone();
    sighter.insert("apps/sighter/scripts/export-diagrams.sh".into());
    assert_eq!(
        regenerate("apps/sighter/docs/diagrams/q.drawio", &sighter),
        "(cd apps/sighter && scripts/export-diagrams.sh docs/diagrams docs/images/diagrams q)"
    );
}

#[test]
fn the_pin_is_read_from_the_dockerfile() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("ci-image")).unwrap();
    std::fs::write(d.path().join("ci-image/Dockerfile"), "FROM x\nARG DRAWIO_VERSION=32.6.10\nRUN y\n").unwrap();
    assert_eq!(svg_drift::pinned_version(d.path()).unwrap(), "32.6.10");
    std::fs::write(d.path().join("ci-image/Dockerfile"), "FROM x\n").unwrap();
    assert!(svg_drift::pinned_version(d.path()).is_err(), "positive control: no pin is an error");
}

/// What draw.io wrote can't be listed: an error of its own, not "draw.io wrote no x.svg".
#[test]
fn an_export_folder_that_cannot_be_read_is_an_error_of_its_own() {
    struct Swapped;
    impl Runtime for Swapped {
        fn tracked_files(&self, root: &Path) -> Result<String, String> {
            svg_drift::Real.tracked_files(root)
        }
        fn has_xvfb(&self) -> bool {
            false
        }
        fn run(&self, _program: &str, args: &[String]) -> Ran {
            if let Some(at) = args.iter().position(|a| a == "--output") {
                let out = PathBuf::from(&args[at + 1]);
                std::fs::rename(&out, out.with_extension("away")).unwrap();
                std::fs::write(&out, "a file").unwrap();
            }
            Ran {
                code: Some(0),
                stdout: "1.2.3\n".into(),
                stderr: String::new(),
                error: None,
                ms: 1,
            }
        }
    }
    let d = tempfile::tempdir().unwrap();
    git(d.path(), &["init", "-q"]);
    write_all(
        d.path(),
        &serde_json::json!({"ci-image/Dockerfile": "ARG DRAWIO_VERSION=1.2.3\n", "a/x.drawio": "<mxfile/>", "a/svg/x.svg": "<svg/>"}),
    );
    git(d.path(), &["add", "-A"]);
    let settings = Settings {
        root: d.path().to_path_buf(),
        drawio: "dio".into(),
        list: false,
        keep: None,
        display: true,
        tmp: d.path().join("tmp"),
    };
    let mut lines = Vec::new();
    let exit = svg_drift::check(&Swapped, &settings, &mut |l| lines.push(l.to_string()));
    assert_eq!(exit, Exit::Failure);
    let last = lines.last().unwrap();
    assert!(
        last.contains("what draw.io wrote for a is not known") && last.contains("cannot be read"),
        "{lines:?}"
    );
    // The folder is the run's own and gone by now: the step names what can be set.
    assert!(last.contains("Fix: set SVG_DRIFT_TMP to another folder"), "{last}");
}
