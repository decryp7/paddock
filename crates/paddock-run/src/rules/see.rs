//! The machine behind [`See`]: what a rule asks about the shell, the files and the processes here.

use super::copy::Checkout;
use super::{Place, See};
use paddock_env::{There, there};
use paddock_proc::{ProcessId, Table};
use std::path::{Path, PathBuf};

/// This machine, as the asking program sees it. An agent's hook has the environment of the shell that will run the command.
pub struct Machine {
    /// The git common folder of the repository whose rules hold.
    pub common: PathBuf,
    /// The process number of the agent's program, as it says itself ([`SESSION_VAR`]); `None`: the next `claude` above this program.
    pub session: Option<u32>,
}

/// Where Claude Code names its own process.
const SESSION_VAR: &str = "CLAUDE_PID";

impl Machine {
    /// This machine, for the repository with the git folder `common`.
    pub fn new(common: PathBuf) -> Machine {
        let session = paddock_env::var(SESSION_VAR);
        Machine {
            common,
            // One that is no number is as none: then the agent is looked for among the programs above this one.
            session: session.and_then(|pid| pid.trim().parse().ok()),
        }
    }

    /// The agent's program.
    fn agent(&self, table: &Table) -> Option<ProcessId> {
        if let Some(pid) = self.session {
            return paddock_proc::identity(table, pid);
        }
        let above = |pid: &u32| paddock_proc::parent_of(table, *pid);
        std::iter::successors(above(&std::process::id()), above)
            .take(64)
            .filter_map(|pid| paddock_proc::identity(table, pid))
            .find(|id| {
                let name = paddock_proc::program_name(*id);
                name.is_some_and(|n| n.strip_suffix(".exe").unwrap_or(&n) == "claude")
            })
    }
}

/// `path` with its links followed.
fn real(path: &Path) -> Result<PathBuf, String> {
    paddock_env::winpath::real(path).map_err(|e| format!("{} cannot be read: {e}", path.display()))
}

/// The working folder of the process `id`, or why it is not known.
fn folder_of(id: ProcessId) -> Result<PathBuf, String> {
    // conformance: pid-liveness — only the folder is read by the number, and whose number it is is asked after that, below
    let pid = sysinfo::Pid::from_u32(id.pid());
    let mut sys = sysinfo::System::new().map_err(|why| why.to_string())?;
    let what = sysinfo::ProcessRefreshKind::nothing().with_cwd(sysinfo::UpdateKind::Always);
    sys.refresh_processes_specifics(sysinfo::ProcessesToUpdate::Some(&[pid]), false, what);
    let folder = sys.process(pid).and_then(|p| p.cwd());
    let folder = folder.ok_or("the system does not say it")?.to_path_buf();
    // Read by its number: the folder is this process's only if the number is still its own (rule 53).
    match ProcessId::of(id.pid()) == Some(id) {
        true => Ok(folder),
        false => Err("the process has ended meanwhile".into()),
    }
}

impl See for Machine {
    fn var(&self, name: &str) -> Option<String> {
        paddock_env::var(name)
    }

    fn checkout(&self, folder: &str) -> Result<Option<Place>, String> {
        let Some(found) = Checkout::of(Path::new(folder))? else {
            return Ok(None);
        };
        let ours = real(&found.common)? == real(&self.common)?;
        let main = found.main && ours;
        let root = found.root.display().to_string();
        Ok(Some(Place { root, main, ours }))
    }

    fn is_folder(&self, path: &str) -> bool {
        // One that cannot be looked at is taken for a file, which is the stricter answer.
        matches!(there(Path::new(path).metadata()), There::Yes(of) if of.is_dir())
    }

    fn process(&self, pid: u32, root: &str) -> Result<(), String> {
        let table = paddock_proc::snapshot();
        if table.is_empty() {
            return Err("which processes run could not be read".into());
        }
        let id = paddock_proc::identity(&table, pid)
            .ok_or_else(|| format!("no process {pid} is found"))?;
        let agent = self
            .agent(&table)
            .ok_or("which process this session is could not be found")?;
        let below = paddock_proc::descendants(&table, agent).ok_or_else(|| {
            format!(
                "which programs this session started isn't known: who has its number {} now can't be read",
                agent.pid()
            )
        })?;
        if !below.contains(&id) {
            return Err(format!("process {pid} was not started from this session"));
        }
        let folder = folder_of(id)
            .map_err(|why| format!("the folder process {pid} works in could not be read: {why}"))?;
        let text = folder.to_string_lossy();
        let same = match self.checkout(&text)? {
            Some(place) => real(Path::new(&place.root))? == real(Path::new(root))?,
            None => false,
        };
        if !same {
            return Err(format!(
                "process {pid} works in {text}, not in this checkout"
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_of_a_process_is_told_or_the_reason_why_not() {
        let me = ProcessId::of(std::process::id()).unwrap();
        assert_eq!(
            real(&folder_of(me).unwrap()),
            real(&std::env::current_dir().unwrap())
        );
        // The same number, and a process that had it before.
        let before = paddock_proc::StartTime::from_micros(1);
        let why = folder_of(ProcessId::new(me.pid(), before)).unwrap_err();
        assert!(why.contains("has ended meanwhile"), "{why}");
        let why = folder_of(ProcessId::new(u32::MAX - 1, before)).unwrap_err();
        assert!(why.contains("the system does not say it"), "{why}");
    }

    #[test]
    fn the_main_checkout_is_the_one_with_the_git_folder_of_the_rules() {
        let t = tempfile::tempdir().unwrap();
        let at = |name: &str| t.path().join(name);
        for dir in ["main/.git/worktrees/w", "main/a", "clone/.git", "none", "w"] {
            std::fs::create_dir_all(at(dir)).unwrap();
        }
        let own = at("main/.git/worktrees/w");
        std::fs::write(own.join("commondir"), "../..\n").unwrap();
        std::fs::write(at("w/.git"), format!("gitdir: {}\n", own.display())).unwrap();
        let common = at("main/a/../.git");
        let main = |folder: &str| {
            let place = Machine {
                common: common.clone(),
                session: None,
            }
            .checkout(at(folder).to_str().unwrap());
            place.map(|p| p.map(|p| (p.main, p.ours)))
        };
        assert_eq!(main("main/a"), Ok(Some((true, true))));
        assert_eq!(main("main/not/there"), Ok(Some((true, true))));
        assert_eq!(main("w"), Ok(Some((false, true))));
        assert_eq!(main("clone"), Ok(Some((false, false))));
        assert_eq!(main("none"), Ok(None));
        std::fs::write(at("w/.git"), "damaged").unwrap();
        assert!(main("w").is_err());
    }

    #[test]
    fn a_process_is_the_agents_when_it_started_it_and_it_works_in_the_checkout() {
        let t = tempfile::tempdir().unwrap();
        let at = |name: &str| t.path().join(name).to_str().unwrap().to_string();
        for dir in ["a/.git", "a/deep", "b/.git"] {
            std::fs::create_dir_all(at(dir)).unwrap();
        }
        let start = |folder: &str| {
            let mut cmd = paddock_testkit::TestCommand::new(std::env::current_exe().unwrap());
            cmd.args([
                "--exact",
                "rules::see::tests::waits_for_the_end_of_its_input",
                "--nocapture",
            ]);
            cmd.env(HELPER, "1")
                .current_dir(at(folder))
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null());
            cmd.spawn().unwrap()
        };
        let mut inside = start("a/deep");
        let mut elsewhere = start("b");
        let seen_by = |session: u32, pid: u32| {
            let machine = Machine {
                common: at("a/.git").into(),
                session: Some(session),
            };
            machine.process(pid, &at("a"))
        };
        let me = std::process::id();
        assert_eq!(seen_by(me, inside.id()), Ok(()));
        let said = |answer: Result<(), String>| answer.unwrap_err();
        assert!(said(seen_by(me, elsewhere.id())).contains("not in this checkout"));
        assert!(
            said(seen_by(elsewhere.id(), inside.id())).contains("not started from this session")
        );
        assert!(said(seen_by(me, me)).contains("not started from this session"));
        // No system gives a process this number.
        assert!(said(seen_by(me, u32::MAX - 7)).contains("no process"));
        assert!(said(seen_by(u32::MAX - 7, inside.id())).contains("could not be found"));
        for child in [&mut inside, &mut elsewhere] {
            drop(child.stdin.take());
            assert!(child.wait().unwrap().success());
        }
    }

    /// Set for this program as the helper of the test above.
    const HELPER: &str = "SEE_TEST_HELPER";

    /// The program that the test above starts; it ends when the test closes its input or is gone. Alone it does nothing.
    #[test]
    fn waits_for_the_end_of_its_input() {
        if std::env::var_os(HELPER).is_some() {
            std::io::copy(&mut std::io::stdin(), &mut std::io::sink()).unwrap();
        }
    }
}
