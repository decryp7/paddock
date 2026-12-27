//! `run front install` with the command rules of a repository, through the real program: program and rules change together or not at all,
//! every way out that is named works, and an agent's shell leaves the folder of all sessions alone. Everything lies in the world of the test.

use crate::procutil::*;
use paddock_env::winpath::real;
use paddock_testkit::TestCommand;
use paddock_testkit::path::under;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

const RULE: &str = "[[rule]]\nid='no-force-push'\nkind='built-in'\ninstead='x'\n";
const ONE_MORE: &str = "[[rule]]\nid='no-plain-cargo-test'\nkind='built-in'\ninstead='x'\n";
const COPY: &str = ".git/devkit/agent-commands.toml";

/// A home with the usual folder of the fronts in it, and a clone of a server whose default branch holds rules; all of it behind a link.
struct Project {
    w: World,
    server: PathBuf,
    here: PathBuf,
    front: PathBuf,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let mut c = TestCommand::new("git");
    let out = c.arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn all(out: &std::process::Output) -> String {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    text(&out.stdout) + &text(&out.stderr)
}

fn started(command: TestCommand) -> Guard {
    let label = "run".into();
    let child = Held::start(command);
    Guard { child, label }
}

impl Project {
    fn new() -> Project {
        let w = World::linked();
        let (server, here) = (w.path("server"), w.path("here"));
        for dir in [&server, &w.path("home")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let front = w.path("home/.devkit/front");
        // Before anything is written: this home is the test's own, and no folder of the person who runs it.
        let own = real(&w.path("")).unwrap();
        assert!(real(&w.path("home")).unwrap().starts_with(&own));
        assert!(Some(own) != std::env::home_dir().and_then(|h| real(&h).ok()));
        git(&server, &["init", "-q", "-b", "trunk"]);
        let here_text = here.to_str().unwrap().to_string();
        let p = Project {
            w,
            server,
            here,
            front,
        };
        p.lands(RULE);
        git(&p.server, &["clone", "-q", ".", &here_text]);
        p
    }

    /// `text` is the rules file of the default branch now; its commit.
    fn lands(&self, text: &str) -> String {
        std::fs::write(self.server.join(".agent-commands.toml"), text).unwrap();
        git(&self.server, &["add", "."]);
        git(&self.server, &["commit", "-qm", "rules", "--allow-empty"]);
        if self.here.try_exists().unwrap() {
            git(&self.here, &["fetch", "-q"]);
        }
        git(&self.server, &["rev-parse", "HEAD"])
    }

    /// Another build of the program: the same with one byte more.
    fn newer(&self) -> PathBuf {
        let dir = self.w.path("newer");
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(format!("run{}", std::env::consts::EXE_SUFFIX));
        std::fs::copy(BIN, &exe).unwrap();
        let mut file = std::fs::File::options().append(true).open(&exe).unwrap();
        file.write_all(b"\n").unwrap();
        exe
    }

    fn command(&self, program: &Path, args: &[&str], agent: &str) -> TestCommand {
        let mut c = TestCommand::new(program);
        base_env(&mut c, &self.w);
        c.env("CLAUDE_CODE_CHILD_SESSION", agent)
            .current_dir(&self.here)
            .args(args);
        c
    }

    fn install_args(&self) -> [&str; 5] {
        let (front, here) = (self.front.to_str().unwrap(), self.here.to_str().unwrap());
        ["front", "install", front, "--rules", here]
    }

    fn install(&self, program: &Path) -> (bool, String) {
        let mut c = self.command(program, &self.install_args(), "");
        let out = c.output().unwrap();
        (out.status.success(), all(&out))
    }

    fn installed(&self, program: &Path) {
        let (done, said) = self.install(program);
        assert!(done, "{said}");
    }

    fn run(&self) -> PathBuf {
        let name = format!("run{}", std::env::consts::EXE_SUFFIX);
        self.front.join(name)
    }

    /// What the hook in the folder of the fronts says to a shell command.
    fn hook(&self, command: &str) -> String {
        let mut c = self.command(&self.run(), &["hook", "pre-tool-use"], "");
        c.env("CLAUDE_PROJECT_DIR", &self.here)
            .current_dir(self.w.root());
        let input = self.w.path("call.json");
        let call = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": command}});
        std::fs::write(&input, call.to_string()).unwrap();
        c.stdin(std::fs::File::open(&input).unwrap());
        let out = c.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn status(&self) -> String {
        let mut c = self.command(&self.run(), &["rules", "status"], "");
        all(&c.output().unwrap())
    }

    /// Which program judges, by its size: the newer one is a byte longer.
    fn judges_with(&self, program: &Path) -> bool {
        std::fs::metadata(self.run()).unwrap().len() == std::fs::metadata(program).unwrap().len()
    }

    /// Nothing half made lies about.
    fn tidy(&self) {
        for dir in [&self.front, &self.here.join(".git/devkit")] {
            for entry in std::fs::read_dir(dir).unwrap() {
                let name = entry.unwrap().file_name().into_string().unwrap();
                assert!(
                    !name.starts_with(".front-") && !name.ends_with(".next"),
                    "{name}"
                );
            }
        }
    }
}

/// The line between the last pair of back ticks: what a person is told to type.
#[cfg(unix)]
fn line_of(said: &str) -> String {
    let answer: Result<serde_json::Value, _> = serde_json::from_str(said);
    let reason = answer.map_or(said.to_string(), |a| {
        a["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap()
            .to_string()
    });
    let line = reason
        .lines()
        .find(|l| l.contains(" front install "))
        .unwrap();
    line.rsplit('`').nth(1).unwrap().to_string()
}

/// The line is typed as it stands, in a new shell and in a folder that has nothing to do with the project.
#[cfg(unix)]
#[test]
fn the_line_that_is_named_puts_the_rules_back() {
    let p = Project::new();
    p.installed(Path::new(BIN));
    for damage in [None, Some("damaged"), Some("")] {
        let copy = p.here.join(COPY);
        match damage {
            None => std::fs::remove_file(&copy).unwrap(),
            Some(text) => std::fs::write(&copy, text).unwrap(),
        }
        let said = p.hook("ls");
        let line = line_of(&said);
        let shown = p.status();
        assert!(
            shown.contains(&line),
            "one line everywhere: {line}\n{shown}"
        );
        let mut shell = p.command(Path::new("/bin/sh"), &["-c", &line], "");
        let out = shell.current_dir(p.w.path("home")).output().unwrap();
        assert!(out.status.success(), "{line}: {}", all(&out));
        assert_eq!(p.hook("ls"), "", "{damage:?}");
        assert!(p.hook("git push --force").contains("no-force-push"));
    }
}

/// Before the first install the folder is named as the system knows it, like the one of an installed program.
#[test]
fn the_folder_in_the_line_has_its_real_name() {
    let p = Project::new();
    let out = p.command(Path::new(BIN), &["rules", "status"], "").output();
    let shown = all(&out.unwrap());
    let home = real(&p.w.path("home")).unwrap();
    let front = under(&home, ".devkit/front");
    let named = format!(" front install '{}'", front.display());
    assert!(shown.contains(&named), "{named}: {shown}");
}

/// No project: no line that cannot work.
#[test]
fn a_session_without_a_known_project_is_told_so() {
    let p = Project::new();
    p.installed(Path::new(BIN));
    std::fs::remove_dir_all(&p.here).unwrap();
    std::fs::create_dir_all(&p.here).unwrap();
    let said = p.hook("ls");
    assert!(
        said.contains("\"deny\"") && said.contains("is in no git checkout"),
        "{said}"
    );
    assert!(!said.contains("--rules"), "{said}");
}

/// The state that an install leaves which was killed after the names moved and before the rules were renamed: the new program, the old rules
/// and the old record. It allows nothing that was not allowed before, it is named, and both ways end it.
#[test]
fn an_install_that_was_killed_half_way_allows_no_more_than_before_and_is_healed() {
    let p = Project::new();
    p.installed(Path::new(BIN));
    let copy = p.here.join(COPY);
    let record = p.front.join("devkit-front.json");
    let old = [&copy, &record].map(|f| (f, std::fs::read(f).unwrap()));
    let commit = p.lands(&(RULE.to_string() + ONE_MORE));
    let newer = p.newer();
    p.installed(&newer);
    assert!(p.hook("cargo test").contains("no-plain-cargo-test"));

    let landing = [&p.install_args()[..], &["--landed", &commit]].concat();
    for unknown in [false, true] {
        for by_landing in [false, true] {
            for (file, text) in &old {
                std::fs::write(file, text).unwrap();
            }
            if unknown {
                // Old rules that the new program does not know any more.
                let text = std::fs::read_to_string(&copy).unwrap();
                std::fs::write(&copy, text.replace("no-force-push", "of-yesterday")).unwrap();
            }
            assert!(p.judges_with(&newer));
            let said = p.hook("git push --force");
            assert!(said.contains("\"deny\""), "{unknown}: {said}");
            assert_eq!(p.hook("ls").contains("\"deny\""), unknown);
            let shown = p.status();
            assert!(shown.contains("did not come to its end"), "{shown}");
            if by_landing {
                let out = p.command(&newer, &landing, "1").output().unwrap();
                assert!(out.status.success(), "{}", all(&out));
            } else {
                #[cfg(unix)]
                {
                    let line = shown
                        .lines()
                        .find(|l| l.contains("the installed program"))
                        .unwrap();
                    let mut shell = p.command(Path::new("/bin/sh"), &["-c", &line_of(line)], "");
                    let out = shell.current_dir("/").output().unwrap();
                    assert!(out.status.success(), "{}", all(&out));
                }
                #[cfg(not(unix))]
                p.installed(&p.run());
            }
            assert!(p.hook("cargo test").contains("no-plain-cargo-test"));
            let shown = p.status();
            assert!(!shown.contains("did not come to its end"), "{shown}");
            p.tidy();
        }
    }
}

/// The last step, the rename of the rules, fails: the old program judges again.
#[test]
fn rules_that_cannot_be_put_in_force_leave_the_old_program() {
    let p = Project::new();
    p.installed(Path::new(BIN));
    let record = std::fs::read(p.front.join("devkit-front.json")).unwrap();
    let copy = p.here.join(COPY);
    std::fs::remove_file(&copy).unwrap();
    std::fs::create_dir_all(copy.join("in the way")).unwrap();
    let (done, said) = p.install(&p.newer());
    assert!(!done && said.contains("cannot replace"), "{said}");
    assert!(said.contains("are as they were"), "{said}");
    assert!(p.judges_with(Path::new(BIN)));
    assert_eq!(
        std::fs::read(p.front.join("devkit-front.json")).unwrap(),
        record
    );
    let programs = std::fs::read_dir(&p.front).unwrap();
    let programs = programs.filter(|e| {
        let name = e.as_ref().unwrap().file_name();
        name.to_string_lossy().starts_with("front-")
    });
    assert_eq!(programs.count(), 1);
    p.tidy();
}

/// The new program is asked with the new rules before a name runs it: a pair that refuses what must pass is not put in force.
#[test]
fn a_pair_that_judges_wrongly_changes_nothing() {
    let p = Project::new();
    p.installed(Path::new(BIN));
    let all = "[[tool]]\nname='git'\ncommands=['git']\n[[rule]]\nid='x'\nkind='arguments'\ntool='git'\nstarts=[['status']]\nreason='x'\ninstead='x'\n";
    p.lands(all);
    let (done, said) = p.install(&p.newer());
    assert!(
        !done && said.contains("it must allow `git status`"),
        "{said}"
    );
    assert!(p.judges_with(Path::new(BIN)));
    assert_eq!(p.hook("git status"), "");
    p.tidy();
}

/// Rules that this program does not know: it says so before anything is changed, and what to do about it.
#[test]
fn rules_of_tomorrow_change_nothing() {
    let p = Project::new();
    p.installed(Path::new(BIN));
    p.lands(&RULE.replace("built-in", "of-tomorrow"));
    let (done, said) = p.install(&p.newer());
    assert!(!done && said.contains("of-tomorrow"), "{said}");
    // Nothing was installed from a checkout here, so none is named and no git step for one.
    assert!(
        said.contains("must be the newest too. Next: ") && !said.contains("git checkout"),
        "{said}"
    );
    assert!(p.judges_with(Path::new(BIN)));
    assert!(p.hook("git push --force").contains("no-force-push"));
    p.tidy();
}

/// A folder outside a repository holds no rules: the step does not name that folder once more.
#[test]
fn rules_from_no_checkout_name_another_folder() {
    let p = Project::new();
    let elsewhere = p.w.path("home");
    let elsewhere = elsewhere.to_str().unwrap();
    let front = p.front.to_str().unwrap();
    let args = ["front", "install", front, "--rules", elsewhere];
    let out = p.command(Path::new(BIN), &args, "").output().unwrap();
    let said = all(&out);
    assert!(!out.status.success(), "{said}");
    assert!(said.contains("is in no git checkout"), "{said}");
    let step = said.split_once("Next: ").expect("a next step").1;
    assert!(
        step.contains("--rules '<a checkout of the project>'"),
        "{said}"
    );
    assert!(!step.contains(&format!("--rules '{elsewhere}")), "{said}");
}

/// "The main checkout" is said only of one that is known to be: a folder without a repository, or with one that cannot be read, is none.
#[test]
fn only_a_main_checkout_is_called_so() {
    let p = Project::new();
    let step = |tree: &Path| paddock_run::program::renew_step("run", tree, &p.front, tree);
    let main = step(&p.here);
    assert!(main.contains("is the main checkout"), "{main}");
    let other = p.w.path("home");
    for git_file in [None, Some("no repository")] {
        if let Some(text) = git_file {
            std::fs::write(other.join(".git"), text).unwrap();
        }
        let said = step(&other);
        assert!(
            said.contains("install it once more from a checkout"),
            "{said}"
        );
        assert!(
            !said.contains("main checkout") && !said.contains("`git "),
            "{said}"
        );
    }
}

/// Many at once, of two builds: each ends well, and the pair that is there belongs together.
#[test]
fn installs_at_the_same_time_come_one_after_the_other() {
    let p = Project::new();
    let programs = [PathBuf::from(BIN), p.newer()];
    let installs: Vec<Guard> = (0..6)
        .map(|n| {
            let mut c = p.command(&programs[n % 2], &p.install_args(), "");
            c.stdout(Stdio::null()).stderr(Stdio::null());
            started(c)
        })
        .collect();
    for mut install in installs {
        let status = install.finish();
        assert!(status.success(), "{status}");
    }
    assert!(p.hook("git push --force").contains("no-force-push"));
    assert!(!p.status().contains("did not come to its end"));
    p.tidy();
}

/// The program that judges is running while it is renewed. Where a running program cannot be replaced (Windows), all stays as it was, and
/// the same install works a moment later.
#[test]
fn a_program_in_use_is_renewed_or_left_whole() {
    let p = Project::new();
    p.installed(Path::new(BIN));
    let newer = p.newer();
    let mut c = p.command(&p.run(), &["hook", "pre-tool-use"], "");
    c.stdin(Stdio::piped()).stdout(Stdio::null());
    let mut hook = started(c);
    let (done, said) = p.install(&newer);
    if done {
        assert!(p.judges_with(&newer));
    } else {
        assert_eq!(std::env::consts::OS, "windows", "{said}");
        assert!(
            said.contains("are as they were") && said.contains("Next: end"),
            "{said}"
        );
        assert!(p.judges_with(Path::new(BIN)));
    }
    assert!(p.hook("git push --force").contains("no-force-push"));
    drop(hook.child.stdin.take());
    assert!(hook.finish().success());
    p.installed(&newer);
    assert!(p.judges_with(&newer));
    p.tidy();
}

/// Against a mistake: an agent that tries its branch's program in the folder of all sessions is told where to go. The landing may.
#[test]
fn an_agents_shell_leaves_the_usual_folder_alone() {
    let p = Project::new();
    let own = p.w.path("mine");
    let own = own.to_str().unwrap();
    let front = p.front.to_str().unwrap();
    let ask = |args: &[&str]| {
        let out = p.command(Path::new(BIN), args, "1").output().unwrap();
        (out.status.success(), all(&out))
    };
    // Nothing is there yet, and the home has two names.
    let other = under(real(&p.w.path("home")).unwrap(), ".devkit/front");
    // And a disk may know no difference between large and small letters.
    let large = p.w.path("home/.DevKit/Front");
    for folder in [front, other.to_str().unwrap(), large.to_str().unwrap()] {
        let (done, said) = ask(&["front", "install", folder]);
        assert!(!done && said.contains("a folder of your own"), "{said}");
    }
    assert!(!p.front.try_exists().unwrap() && !p.here.join(COPY).try_exists().unwrap());
    assert!(ask(&["front", "install", own]).0);
    assert!(ask(&["front", "remove", own]).0);
    let landing = [&p.install_args()[..], &["--landed", "abc"]].concat();
    assert!(ask(&landing).0);
    let (done, said) = ask(&["front", "remove", front]);
    assert!(!done && p.run().try_exists().unwrap(), "{said}");
    let mut person = p.command(Path::new(BIN), &["front", "remove", front], "");
    assert!(person.output().unwrap().status.success() && !p.front.try_exists().unwrap());
}

/// Nobody installs or removes while another one does.
#[test]
fn an_install_and_a_removal_wait_for_the_lock_of_the_folder() {
    use paddock_proc::waiting_lock::LockWait;
    let p = Project::new();
    p.installed(Path::new(BIN));
    let mut lock = real(&p.front).unwrap().into_os_string();
    lock.push(".lock");
    let front = p.front.to_str().unwrap();
    for (args, there) in [
        (&p.install_args()[..], true),
        (&["front", "remove", front][..], false),
    ] {
        let held = LockWait::new(Path::new(&lock), "the test")
            .take(&mut |_| {})
            .unwrap();
        let mut c = p.command(Path::new(BIN), args, "");
        c.stdout(Stdio::null()).stderr(Stdio::piped());
        let mut g = Guard {
            child: Held::start(c),
            label: args[1].into(),
        };
        let mut said = BufReader::new(g.child.stderr.take().unwrap()).lines();
        // It ends without a word when it doesn't wait.
        let first = said.next().map(Result::unwrap).unwrap_or_default();
        assert!(first.contains("`the test`"), "{args:?}: {first}");
        assert!(p.run().try_exists().unwrap(), "{args:?} went on");
        drop(held);
        let rest: Vec<String> = said.map(Result::unwrap).collect();
        assert!(g.finish().success(), "{args:?}: {rest:?}");
        assert_eq!(p.run().try_exists().unwrap(), there, "{args:?}: {rest:?}");
    }
}

/// The folder of the fronts may be a link to another disk: it is one folder, with one lock, by both of its names.
#[test]
fn a_linked_folder_of_the_fronts_is_one_folder() {
    let p = Project::new();
    let far = p.w.path("far");
    std::fs::create_dir_all(p.front.parent().unwrap()).unwrap();
    link_folder(&far, &p.front);
    let args = ["front", "install", far.to_str().unwrap()];
    let out = p.command(Path::new(BIN), &args, "1").output().unwrap();
    assert!(!out.status.success(), "an agent: {}", all(&out));
    p.installed(Path::new(BIN));
    let out = p.command(Path::new(BIN), &args, "").output().unwrap();
    assert!(out.status.success(), "{}", all(&out));
    let locks = [
        far.with_file_name("far.lock"),
        p.front.with_file_name("front.lock"),
    ];
    assert_eq!(locks.map(|l| l.try_exists().unwrap()), [true, false]);
    assert_eq!(p.hook("ls"), "");
}

/// Which folder it is cannot be told: a link on the way leads nowhere (a disk that is away), a folder cannot be read, or `..` follows a name
/// that is not there. Then nobody changes it, under none of its names.
#[test]
fn a_folder_that_cannot_be_told_is_refused() {
    let p = Project::new();
    let (home, away) = (p.w.path("home"), p.w.path("away/devkit"));
    let dead = |target: &Path, link: &Path| {
        link_folder(target, link);
        std::fs::remove_dir(target).unwrap();
    };
    dead(&away, &home.join(".devkit"));
    let ask = |what: &str, folder: &Path, agent: &str| {
        let args = ["front", what, folder.to_str().unwrap()];
        let out = p.command(Path::new(BIN), &args, agent).output().unwrap();
        assert!(!out.status.success(), "{what} {folder:?}: {}", all(&out));
        all(&out)
    };
    // The folder of all sessions by the name that it will have: only the look at the usual one can tell.
    let said = ask("install", &away.join("front"), "1");
    assert!(said.contains("leads to nothing"), "{said}");
    assert!(
        said.contains(NOT_KNOWN) && !said.contains("another folder"),
        "{said}"
    );
    for (what, agent) in [("install", ""), ("remove", ""), ("install", "1")] {
        let said = ask(what, &p.front, agent);
        assert!(
            said.contains(".devkit") && said.contains("Next: "),
            "{said}"
        );
        assert!(said.contains("leads to nothing"), "{said}");
    }
    assert!(!away.try_exists().unwrap());
    dead(&p.w.path("away/other"), &home.join("other"));
    for name in ["other", "other/"] {
        let said = ask("install", &home.join(name), "");
        assert!(said.contains("leads to nothing"), "{name}: {said}");
    }
    // Not tried on Windows: a folder that cannot be read. It resolves `..` itself, before anybody asks.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let said = ask("install", &home.join("none/../else"), "");
        assert!(said.contains("`..`") && said.contains("Next: "), "{said}");
        let shut = home.join("shut");
        std::fs::create_dir(&shut).unwrap();
        let mode = |mode| std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(mode));
        mode(0o000).unwrap();
        // No right stops the user of a container.
        if std::fs::read_dir(&shut).is_err() {
            let said = ask("install", &shut.join("in/front"), "");
            assert!(said.contains("shut") && said.contains("Next: "), "{said}");
        }
        mode(0o700).unwrap();
    }
}

/// The disk behind `~/.devkit` is away: nobody can say what is installed there, and no line is named that would be refused.
#[test]
fn a_disk_that_is_away_does_not_mean_nothing_is_installed() {
    let p = Project::new();
    let (disk, away) = (p.w.path("disk"), p.w.path("away"));
    link_folder(&disk, &p.w.path("home/.devkit"));
    p.installed(Path::new(BIN));
    let status = || {
        let out = p.command(Path::new(BIN), &["rules", "status"], "").output();
        let shown = all(&out.unwrap());
        let line = shown.lines().find(|l| l.contains("the installed program"));
        line.expect("a line about the program").to_string()
    };
    std::fs::rename(&disk, &away).unwrap();
    let line = status();
    assert!(
        line.contains("is not known") && line.contains("leads to nothing"),
        "{line}"
    );
    assert!(
        line.contains("Next: ") && !line.contains(" front install "),
        "{line}"
    );
    std::fs::rename(&away, &disk).unwrap();
    assert!(!status().contains("leads to nothing"));
}

/// What an agent is told when nobody can say which folder judges all sessions: to stop, for no folder of its own would help.
const NOT_KNOWN: &str = "the usual folder of the fronts is not known";

#[test]
fn an_agent_without_a_known_home_is_told_to_ask() {
    let p = Project::new();
    let own = p.w.path("mine");
    let args = ["front", "install", own.to_str().unwrap()];
    let mut c = p.command(Path::new(BIN), &args, "1");
    let out = c
        .env_remove("HOME")
        .env_remove("USERPROFILE")
        .output()
        .unwrap();
    let said = all(&out);
    assert!(
        !out.status.success() && !own.try_exists().unwrap(),
        "{said}"
    );
    assert!(
        said.contains(NOT_KNOWN) && said.contains("tell the user"),
        "{said}"
    );
    assert!(!said.contains("folder of your own"), "{said}");
}

/// The checkout may be named from where one stands, and the install says at once which commit the program is from and whether it is old.
#[test]
fn the_checkout_may_be_a_dot_and_the_age_is_said_at_once() {
    let p = Project::new();
    let first = git(&p.server, &["rev-parse", "HEAD"]);
    let front = p.front.to_str().unwrap();
    let from = |commit: &str| {
        let args = [
            "front", "install", front, "--rules", ".", "--landed", commit,
        ];
        let out = p.command(Path::new(BIN), &args, "").output().unwrap();
        assert!(out.status.success(), "{}", all(&out));
        all(&out)
    };
    let said = from(&first);
    assert!(
        said.contains(&format!(
            "the program from commit {first}: as on origin's default branch (as fetched last)"
        )),
        "{said}"
    );
    p.lands(RULE);
    let said = from(&first);
    assert!(
        said.contains(&format!("the program from commit {first}: NOT as on"))
            && said.contains("commits since then: 1. Next: "),
        "{said}"
    );
}

/// How old both are, against the default branch as it was fetched last.
#[test]
fn the_status_says_what_is_older_than_the_default_branch() {
    let p = Project::new();
    let commit = git(&p.server, &["rev-parse", "HEAD"]);
    p.installed(Path::new(BIN));
    let shown = p.status();
    assert!(
        shown.contains("no commit was written down that it was built from"),
        "{shown}"
    );
    let landing = [&p.install_args()[..], &["--landed", &commit]].concat();
    let out = p.command(Path::new(BIN), &landing, "1").output().unwrap();
    assert!(out.status.success(), "{}", all(&out));
    let shown = p.status();
    for line in [
        &format!(
            "the installed program from commit {commit}: as on origin's default branch (as fetched last)"
        ),
        "the rules: as on origin's default branch (as fetched last)",
    ] {
        assert!(shown.contains(line), "{shown}");
    }
    p.lands(RULE);
    let shown = p.status();
    assert!(
        shown.contains(&format!(
            "from commit {commit}: NOT as on origin's default branch (as fetched last): commits since then: 1. Next"
        )),
        "{shown}"
    );
    assert!(
        shown.contains("the rules: as on"),
        "the same rules: {shown}"
    );
    p.lands(&(RULE.to_string() + ONE_MORE));
    let shown = p.status();
    assert!(shown.contains("the rules: NOT as on"), "{shown}");
}

/// Settings that are there and cannot be read (here each is a folder, which no system reads as a file) are not "none", neither the machine's
/// own nor what the last install left.
#[test]
fn settings_that_cannot_be_read_are_said_and_not_taken_for_none() {
    let p = Project::new();
    p.installed(Path::new(BIN));
    // The name as Windows has it: a file of its own and no link to the copy.
    std::fs::remove_file(p.run()).unwrap();
    std::fs::copy(BIN, p.run()).unwrap();
    let left = p.front.join("devkit-front.json");
    std::fs::remove_file(&left).unwrap();
    std::fs::create_dir(&left).unwrap();
    let shown = p.status();
    assert!(
        shown.contains(
            "the installed program: whether it is as on origin's default branch (as fetched last) is not known"
        ) && shown.contains("devkit-front.json"),
        "{shown}"
    );
    // On Unix that file is nobody's name for the copy, and an install would leave it alone.
    std::fs::remove_file(p.run()).unwrap();
    let (done, said) = p.install(Path::new(BIN));
    assert!(
        !done && said.contains("the last file is not") && said.contains("Next: run this again"),
        "{said}"
    );
    std::fs::remove_dir(&left).unwrap();
    // The three places, one for each system.
    let home = p.w.path("home");
    for place in ["Library/Application Support", ".config", "AppData/Roaming"] {
        std::fs::create_dir_all(home.join(place).join("devkit-run/config.toml")).unwrap();
    }
    let (done, said) = p.install(Path::new(BIN));
    assert!(
        done && said.contains("config.toml") && said.contains("None of its settings hold"),
        "{said}"
    );
    assert!(paddock_testkit::path::is_file(&left));
}

/// What a removal did not do is no success, and a folder without a front is said.
#[test]
fn a_removal_that_does_not_come_to_its_end_fails() {
    let p = Project::new();
    p.installed(Path::new(BIN));
    let left = p.front.join("devkit-front.json");
    std::fs::remove_file(&left).unwrap();
    std::fs::create_dir(&left).unwrap();
    let remove = || {
        let args = ["front", "remove", p.front.to_str().unwrap()];
        let out = p.command(Path::new(BIN), &args, "").output().unwrap();
        (out.status.success(), all(&out))
    };
    let (done, said) = remove();
    assert!(
        !done && said.contains("devkit-front.json") && said.contains("These stay"),
        "{said}"
    );
    std::fs::remove_dir(&left).unwrap();
    let (done, said) = remove();
    assert!(
        done && said.contains("nothing of the front lies in"),
        "{said}"
    );
}
