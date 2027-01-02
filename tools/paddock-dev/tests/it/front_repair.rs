//! The ways back that the installed `run` names, typed word for word as a person would: by this tool as it is built and by the real `./dev`
//! of this repository, in a new terminal, in a home and a repository of the test. Only the compiler is a stand-in: it "builds" by putting
//! the tool under test in place. (With a stand-in for the tool two lines looked right that no terminal could run.)
// windows-twin: none: it types the lines into a POSIX shell and starts `./dev`; the install and its lines run on every OS in crates/paddock-run/tests/program/install.rs
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use crate::wrapper::{BUILD_FOLDER, Fixture, building, fake_rustc, git, install_cargo};
use paddock_env::winpath::real;
use paddock_testkit::{Actions, Exec, TestCommand};
use std::path::{Path, PathBuf};

const RULES: &str = include_str!("../../../../.agent-commands.toml");

/// A home, the repository of a session, and the checkout beside it in which the person works.
struct Machine {
    f: Fixture,
    home: tempfile::TempDir,
    /// The checkout of the session.
    project: PathBuf,
    /// The checkout that the front is installed from.
    tree: PathBuf,
    front: PathBuf,
}

struct Said {
    ok: bool,
    /// Its standard output.
    out: String,
    /// All that it said.
    text: String,
}

impl Machine {
    fn new() -> Machine {
        let f = Fixture::new();
        let home = tempfile::tempdir().unwrap();
        let project = real(f.root()).unwrap();
        let place = real(home.path()).unwrap();
        // Before anything is written: both are folders of the test's own, and neither is or holds the home of the person who runs it.
        let person = std::env::home_dir().and_then(|h| real(&h).ok()).unwrap();
        for dir in [&project, &place] {
            assert!(!person.starts_with(dir), "{dir:?}");
        }
        std::fs::write(project.join(".agent-commands.toml"), RULES).unwrap();
        git(&project, &["add", "."]);
        git(&project, &["commit", "-qm", "rules"]);
        git(&project, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(&project, &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"]);
        git(
            &project,
            &["config", "paddock.worktreeRoot", place.join("dev-targets/wt").to_str().unwrap()],
        );
        let tree = place.join("dev-targets/wt/its own");
        git(&project, &["worktree", "add", "-q", "--detach", tree.to_str().unwrap()]);
        // An input that is not committed: `./dev` builds, and looks for no tool that was built before.
        std::fs::write(tree.join("tools/paddock-dev/src/main.rs"), "fn main() { }\n").unwrap();
        let shims = f.cargo_home.path().join("shims");
        let built = format!("{BUILD_FOLDER}/release");
        // One copy for the machine, so that nothing typed here can reach the tool that other tests run. Each "build" is a name for it
        // where a program may run through a link, as the installer itself does it.
        let tool = place.join("the tool under test");
        std::fs::copy(crate::dev_bin::PATH, &tool).unwrap();
        let (tool, program) = (tool.to_str().unwrap(), format!("{built}/paddock-dev"));
        let builds = Actions::new().makes_dir(&built);
        let builds = if paddock_env::program_file::LINKS_PROGRAMS {
            let link = Exec::program("/bin/ln").without_call_arguments();
            builds.execs(&link.args(["-f", tool, &program]))
        } else {
            builds.copies_file(tool, &program)
        };
        install_cargo(&shims, true, |cargo| building(cargo, builds));
        fake_rustc(&shims, "rustc", "1.0.0", "abc", "host");
        let front = place.join(".devkit/front");
        Machine {
            f,
            home,
            project,
            tree,
            front,
        }
    }

    /// `line` typed into a new terminal, which stands in the home folder and has the front first on its `PATH`.
    fn types(&self, line: &str) -> Said {
        // Nothing is built there yet: the tool from before would do where a front hides the build.
        let _ = std::fs::remove_dir_all(self.tree.join("tools/paddock-dev/target"));
        let mut c = TestCommand::new("/bin/sh");
        crate::dev_bin::harden(&mut c);
        c.args(["-c", line])
            .path_first(&self.f.cargo_home.path().join("shims"))
            .path_first(&self.front)
            .current_dir(self.home.path())
            .env("HOME", self.home.path())
            .env("CARGO_HOME", self.f.cargo_home.path())
            .env("RUSTUP_HOME", self.f.cargo_home.path().join("rustup"));
        for var in [
            "RUSTC",
            "CARGO_TARGET_DIR",
            "CARGO_BUILD_TARGET_DIR",
            "GITHUB_ACTIONS",
            "PADDOCK_DEV",
        ] {
            c.env_remove(var);
        }
        c.env_remove(paddock_run::rules::AGENT_VAR);
        let out = c.output().unwrap();
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        let all = text(&out.stdout) + &text(&out.stderr);
        // Whatever is typed: nothing that is printed takes the main checkout off its branch or asks to give up changes there.
        let main = self.project.display();
        for bad in [format!("cd '{main}' && git"), format!("{main} has changes")] {
            assert!(!all.contains(&bad), "{line}: {all}");
        }
        Said {
            ok: out.status.success(),
            out: text(&out.stdout),
            text: all,
        }
    }

    /// The hook as the settings start it, asked about a shell command: its whole answer.
    fn hook(&self, command: &str) -> String {
        let call = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": command}});
        let input = self.home.path().join("call.json");
        std::fs::write(&input, call.to_string()).unwrap();
        self.types(&format!(
            "CLAUDE_PROJECT_DIR='{}' '{}/run' hook pre-tool-use < '{}'",
            self.project.display(),
            self.front.display(),
            input.display()
        ))
        .out
    }

    /// The line that the hook names when the rules are gone.
    fn named(&self) -> String {
        let answer: serde_json::Value = serde_json::from_str(&self.hook("ls")).unwrap();
        let reason = answer["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap();
        let line = reason.lines().find(|l| l.contains(" front install ")).unwrap();
        line.rsplit('`').nth(1).unwrap().to_string()
    }

    fn rules(&self) -> PathBuf {
        self.project.join(".git/devkit/agent-commands.toml")
    }

    /// Program and rules are there and work.
    fn whole(&self, after: &str) {
        assert_eq!(self.hook("git status"), "", "{after}");
        assert!(self.hook("git push --force").contains("no-force-push"), "{after}");
    }

    /// The copy of the program that the names run.
    fn program(&self) -> PathBuf {
        real(&self.front.join("run")).unwrap()
    }
}

/// A person installs it as the README says; then each part is damaged in turn, and the line that is named puts all of it back.
#[test]
fn the_line_that_is_named_repairs_what_is_damaged() {
    let m = Machine::new();
    let first = format!("cd '{}' && ./dev run front install ~/.devkit/front --rules .", m.tree.display());
    let said = m.types(&first);
    assert!(said.ok, "{}", said.text);
    m.whole("the first install");

    std::fs::remove_file(m.rules()).unwrap();
    let line = m.named();
    assert!(line.starts_with(&format!("cd '{}' && ./dev run ", m.tree.display())), "{line}");
    let shown = m.types(&format!("cd '{}' && '{}/run' rules status", m.project.display(), m.front.display()));
    assert!(
        !shown.ok && shown.text.contains(&line),
        "one line everywhere: {line}\n{}",
        shown.text
    );

    let empty = |file: &Path| {
        // A new file, as a cut write leaves it: the copy may share its content with others.
        std::fs::remove_file(file).unwrap();
        paddock_testkit::exe::write_program(file, "").unwrap();
    };
    let damages: [(&str, &dyn Fn()); 5] = [
        ("no rules", &|| ()),
        ("damaged rules", &|| std::fs::write(m.rules(), "x").unwrap()),
        ("no program", &|| std::fs::remove_file(m.program()).unwrap()),
        // `cargo` is that program too, and a shell runs an empty file as a script that does nothing and ends well.
        ("an empty program", &|| empty(&m.program())),
        ("no folder", &|| std::fs::remove_dir_all(&m.front).unwrap()),
    ];
    for (what, damage) in damages {
        damage();
        let said = m.types(&line);
        assert!(said.ok, "{what}: {line}\n{}", said.text);
        m.whole(what);
    }
}

impl Machine {
    /// The server of the project, with all that the checkout holds on its default branch.
    fn with_a_server(&self) {
        let origin = self.home.path().join("origin.git");
        git(self.home.path(), &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
        git(&self.project, &["remote", "add", "origin", origin.to_str().unwrap()]);
        git(&self.tree, &["commit", "-qam", "the tool"]);
        git(&self.tree, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
        git(&self.project, &["fetch", "-q", "origin"]);
        git(&self.project, &["merge", "-q", "--ff-only", "origin/main"]);
        // Again an input for which `./dev` builds. Git does not know it, so the checkout has no changes.
        std::fs::write(self.tree.join("tools/paddock-dev/src/other.rs"), "").unwrap();
    }

    /// One more landing: what the server's default branch holds, and this machine has heard of it.
    fn main_goes_on(&self) {
        git(&self.project, &["commit", "-q", "--allow-empty", "-m", "x"]);
        git(&self.project, &["push", "-q", "origin", "main"]);
    }

    /// The first step that the status names for the program or the rules, as it stands there.
    fn step(&self) -> Option<String> {
        let shown = self.types(&format!(
            "cd '{}' && '{}/run' rules status",
            self.project.display(),
            self.front.display()
        ));
        let ours = ["rules in force: ", "the installed program", "the rules"];
        let mut lines = shown.text.lines().filter(|l| ours.iter().any(|o| l.starts_with(o)));
        assert!(lines.clone().count() > 1, "{}", shown.text);
        lines.find_map(|l| l.split_once(" Next").map(|(_, step)| step.to_string()))
    }
}

/// Every state that needs a person: the lines are typed as they are printed, one after the other, and none is named twice. At the end program
/// and rules are the newest, or nothing but words is left. In three parts, which run beside each other: a state takes about 4 seconds.
#[test]
fn no_step_leads_in_a_circle_1() {
    no_step_leads_in_a_circle(0);
}

#[test]
fn no_step_leads_in_a_circle_2() {
    no_step_leads_in_a_circle(1);
}

#[test]
fn no_step_leads_in_a_circle_3() {
    no_step_leads_in_a_circle(2);
}

/// Every third state, from the one with the number `part`.
fn no_step_leads_in_a_circle(part: usize) {
    let m = Machine::new();
    m.with_a_server();
    let first = format!("cd '{}' && ./dev run front install ~/.devkit/front --rules .", m.tree.display());
    let left = m.front.join("devkit-front.json");
    let (tree, gone) = (m.tree.clone(), m.home.path().join("gone"));
    let source = tree.join("tools/paddock-dev/src/main.rs");
    let no_rules = || std::fs::remove_file(m.rules()).unwrap();
    let states: [(&str, &dyn Fn()); 12] = [
        ("all is well", &|| ()),
        ("no rules", &no_rules),
        ("damaged rules", &|| std::fs::write(m.rules(), "x").unwrap()),
        ("main went on", &|| m.main_goes_on()),
        ("main went on, and no rules", &|| {
            m.main_goes_on();
            no_rules();
        }),
        ("the checkout is on a branch", &|| {
            git(&tree, &["commit", "-q", "--allow-empty", "-m", "of a branch"]);
            assert!(m.types(&first).ok);
        }),
        ("the checkout has changes", &|| {
            std::fs::write(&source, "fn main() { () }\n").unwrap();
            assert!(m.types(&first).ok);
        }),
        ("the default branch is not known", &|| {
            git(&m.project, &["symbolic-ref", "-d", "refs/remotes/origin/HEAD"]);
        }),
        ("an install that was cut", &|| {
            let text = std::fs::read_to_string(&left).unwrap();
            std::fs::write(&left, text.replace("front-", "front-0")).unwrap();
        }),
        ("the last file is gone", &|| std::fs::remove_file(&left).unwrap()),
        ("the last file is damaged", &|| std::fs::write(&left, "x").unwrap()),
        ("the checkout is gone, and main went on", &|| {
            std::fs::rename(&tree, &gone).unwrap();
            m.main_goes_on();
        }),
    ];
    for (state, comes_about) in states.into_iter().skip(part).step_by(3) {
        let said = m.types(&first);
        assert!(said.ok, "{state}: {}", said.text);
        comes_about();
        let mut steps: Vec<String> = Vec::new();
        while let Some(step) = m.step() {
            assert!(!steps.contains(&step), "{state}: named again after it was done: {steps:#?}");
            // What only a person can decide comes before the line, in words.
            if step.contains("Commit them or take them back") {
                git(&tree, &["checkout", "-q", "--", "."]);
            }
            let line = step
                .contains(" front install ")
                .then(|| step.rsplit('`').nth(1).unwrap().to_string());
            steps.push(step);
            let Some(line) = line else { break };
            let said = m.types(&line);
            assert!(said.ok, "{state}: {line}\n{}", said.text);
        }
        m.whole(state);
        let words = steps.last().is_some_and(|s| !s.contains(" front install "));
        assert_eq!(
            words,
            state.contains("the last file") || state.contains("is gone, and"),
            "{state}: {steps:#?}"
        );
        assert_eq!(steps.is_empty(), state == "all is well", "{state}");
        if gone.try_exists().unwrap() {
            std::fs::rename(&gone, &tree).unwrap();
        }
        git(&tree, &["checkout", "-q", "--detach", "origin/main"]);
    }
}

/// The checkout that it was installed from is gone: the installed program puts the rules back itself, under its own name.
#[test]
fn without_the_checkout_the_installed_program_repairs_the_rules() {
    let m = Machine::new();
    let first = format!("cd '{}' && ./dev run front install ~/.devkit/front --rules .", m.tree.display());
    let said = m.types(&first);
    assert!(said.ok, "{}", said.text);
    std::fs::remove_dir_all(&m.tree).unwrap();
    std::fs::remove_file(m.rules()).unwrap();
    let line = m.named();
    assert!(line.starts_with(&format!("'{}/run' front install ", m.front.display())), "{line}");
    let said = m.types(&line);
    assert!(said.ok, "{line}\n{}", said.text);
    m.whole("the installed program");
    assert!(m.types(&line).ok, "an install is safe to run twice");
}

/// Asked with the tool of a checkout, from the main one: the step names the checkout that the installed program is from, and where nobody
/// knows that one, no line that would change the main checkout.
#[test]
fn asked_in_the_main_checkout_the_step_is_for_the_other_one() {
    let m = Machine::new();
    m.with_a_server();
    let first = format!("cd '{}' && ./dev run front install ~/.devkit/front --rules .", m.tree.display());
    assert!(m.types(&first).ok);
    m.main_goes_on();
    std::fs::write(m.project.join("tools/paddock-dev/src/other.rs"), "").unwrap();
    let step = |changed: bool| {
        std::fs::write(m.project.join(".agent-commands.toml"), if changed { "x" } else { RULES }).unwrap();
        let shown = m.types(&format!("cd '{}' && ./dev run rules status", m.project.display())).text;
        let line = shown.lines().find(|l| l.starts_with("the installed program"));
        line.unwrap_or_else(|| panic!("{shown}")).to_string()
    };
    for changed in [false, true] {
        let line = step(changed);
        assert!(line.contains(&format!("cd '{}' && git fetch origin", m.tree.display())), "{line}");
    }
    std::fs::remove_file(m.front.join("devkit-front.json")).unwrap();
    let said = m.types(&format!(
        "cd '{}' && ./dev run front install '{}' --rules .",
        m.project.display(),
        m.front.display()
    ));
    assert!(said.ok, "{}", said.text);
    m.main_goes_on();
    for changed in [false, true] {
        let line = step(changed);
        assert!(line.contains("is the main checkout") && line.contains("git worktree add"), "{line}");
    }
}

/// `./dev land` knows the usual folder: its plan names it when something is installed there.
#[test]
fn the_plan_of_a_landing_names_the_folder_it_will_renew() {
    let m = Machine::new();
    let origin = m.home.path().join("origin.git");
    git(m.home.path(), &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    git(&m.project, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&m.project, &["push", "-q", "origin", "main", "main:fix/x"]);
    git(&m.project, &["commit", "-q", "--allow-empty", "-m", "x"]);
    git(&m.project, &["push", "-q", "origin", "HEAD:fix/x"]);
    let plan = |m: &Machine| {
        let server = paddock_testkit::ci_server::url();
        let line = format!(
            "cd '{}' && '{}' land --dry-run --server {server} fix/x",
            m.project.display(),
            crate::dev_bin::PATH
        );
        m.types(&line).text
    };
    assert!(plan(&m).contains("landing-held") && !plan(&m).contains("the installed `run`"));
    std::fs::create_dir_all(&m.front).unwrap();
    std::fs::write(m.front.join("devkit-front.json"), "{}").unwrap();
    let said = plan(&m);
    let names = format!("the installed `run` in {}", m.home.path().join(".devkit/front").display());
    assert!(said.contains(&names), "{said}");
}
