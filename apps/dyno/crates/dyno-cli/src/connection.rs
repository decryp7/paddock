//! Finding and talking to the running agent: the same `agent.json`, token and protocol as the app (ADR 0014).

use dyno_core::limits::at_most;
use dyno_core::names::{self, AGENT_FOLDER};
use dyno_core::protocol::{LiveDetail, LiveUpdate, Message, Reply, Request, MAX_FRAME, PROTOCOL_VERSION, WIRE_MAJOR};
use paddock_ipc::handshake::HANDSHAKE_TIMEOUT;
use paddock_ipc::{BodyOptions, BodyPeer, Client, FrameLimit, IpcError, ProtocolVersion, Token};
use paddock_jobs::time::{Clock, SystemClock};
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

/// Where things are: the data folder holding `agent.json`.
#[derive(Debug, Clone)]
pub struct Env {
    /// The agent's data folder.
    pub data_dir: PathBuf,
    /// Whether somebody chose it ([`paddock_env::Source::is_supplied`]): only such a folder is checked before `agent.json` is believed (ADR 0092, revised
    /// 2026-11-12); the default per-user folder is the OS's protection, and a 0775 folder an older Dyno made under umask 002 is fine.
    pub supplied: bool,
}

impl Env {
    /// The folder of the current user, by the rule that the agent follows ([`paddock_env::Part`]).
    ///
    /// # Errors
    /// No per-user folder is known and the private fallback is not safe to use; the message says what to fix.
    pub fn from_process() -> Result<Env, String> {
        Env::of(|part| part.current())
    }

    fn of(look: impl FnOnce(&paddock_env::Part<'_>) -> Result<paddock_env::AppDirs, paddock_env::EnvError>) -> Result<Env, String> {
        let variable = names::DATA_VARIABLE;
        let places = paddock_env::AppId::new(names::SHORT, names::NAME)
            .and_then(|app| {
                look(&paddock_env::Part {
                    app: &app,
                    name: AGENT_FOLDER,
                    variable,
                })
            })
            .map_err(|e| format!("no data folder for this user ({e}). Set HOME or {variable} to a folder you own"))?;
        Ok(Env {
            supplied: places.source().is_supplied(),
            data_dir: places.data().to_path_buf(),
        })
    }

    /// The discovery file.
    pub fn discovery(&self) -> PathBuf {
        self.data_dir.join("agent.json")
    }
}

/// What `agent.json` says (the same fields the agent writes).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Discovery {
    /// The IPC endpoint name.
    pub endpoint: String,
    /// The per-launch token, hex.
    pub token: String,
    /// The agent's process id.
    pub pid: u32,
    /// The agent's build.
    pub version: String,
    /// The protocol the agent speaks.
    pub protocol: u32,
}

impl Discovery {
    /// Reads the file; `None` when it is missing, too big, damaged or in a folder that is not trusted.
    pub fn read(env: &Env) -> Option<Discovery> {
        Discovery::read_checked(env).ok().flatten()
    }

    /// [`Discovery::read`] that says when the folder is not trusted: a hint from a folder the user named that another account owns or
    /// can change is not used at all (rule 53). A link to the user's own folder is followed.
    ///
    /// # Errors
    /// The reason the data folder is not trusted, with the next step.
    pub fn read_checked(env: &Env) -> Result<Option<Discovery>, String> {
        let path = env.discovery();
        if env.supplied {
            // The one check of a named folder, the agent's and the app's (nothing is created by it).
            paddock_env::private::check_named_folder(&env.data_dir).map_err(|e| {
                format!(
                    "{e}. Run dyno as the account that runs Dyno, or set {} to a folder you own",
                    names::DATA_VARIABLE
                )
            })?;
        }
        Ok(Discovery::read_trusted(&path))
    }

    fn read_trusted(path: &std::path::Path) -> Option<Discovery> {
        let path = path.to_path_buf();
        if std::fs::metadata(&path).ok()?.len() > 16 * 1024 {
            return None;
        }
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    }
}

/// Why the CLI cannot work with this agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// No agent is running (or its discovery file is damaged).
    NotRunning,
    /// The agent speaks another protocol version.
    VersionMismatch {
        /// The agent's protocol.
        agent: u32,
        /// This command's protocol.
        ours: u32,
        /// The agent's build.
        agent_build: String,
    },
    /// Anything else, as a sentence.
    Failed(String),
}

impl Problem {
    /// The sentence shown to the user, saying what to do.
    pub fn message(&self) -> String {
        match self {
            Problem::NotRunning => "Dyno is not running. Open Dyno, or run its agent in this terminal with: dyno agent run".into(),
            Problem::VersionMismatch { agent, ours, agent_build } if agent > ours => format!(
                "The running Dyno ({agent_build}) speaks a newer protocol ({agent}) than this dyno command ({ours}). Update the dyno command to the same release as Dyno."
            ),
            Problem::VersionMismatch { agent, ours, agent_build } => format!(
                "The running Dyno ({agent_build}) speaks an older protocol ({agent}) than this dyno command ({ours}). Update and restart Dyno, or use the dyno command that came with it."
            ),
            Problem::Failed(m) => m.clone(),
        }
    }

    /// The exit code for this problem.
    pub fn exit_code(&self) -> i32 {
        match self {
            Problem::NotRunning => 4,
            Problem::VersionMismatch { .. } => 3,
            Problem::Failed(_) => 1,
        }
    }
}

/// Whether this command may talk to an agent that speaks `agent`. Every request, read-only ones included, needs the
/// same protocol: a request one side does not know would otherwise fail in confusing ways (there is no minor version).
pub fn check_version(discovery: &Discovery, ours: u32) -> Result<(), Problem> {
    if discovery.protocol == ours {
        Ok(())
    } else {
        Err(Problem::VersionMismatch {
            agent: discovery.protocol,
            ours,
            agent_build: discovery.version.clone(),
        })
    }
}

/// The agent as the commands see it. The real one speaks IPC; tests give a fake.
pub trait Agent {
    /// Sends one request and returns the reply (the agent's own message when it refuses).
    fn call(&self, request: Request) -> Result<Reply, Problem>;
    /// The next live update at the given detail.
    fn live(&self, detail: LiveDetail) -> Result<LiveUpdate, Problem>;
    /// The agent's build and protocol, for `status`.
    fn about(&self) -> AgentInfo;
}

/// What `status` reports about the agent itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentInfo {
    /// Process id.
    pub pid: u32,
    /// Build.
    pub version: String,
    /// Protocol.
    pub protocol: u32,
}

/// The agent over its private local IPC.
pub struct IpcAgent {
    peer: BodyPeer<Message>,
    updates: Mutex<mpsc::Receiver<LiveUpdate>>,
    info: AgentInfo,
}

impl IpcAgent {
    /// Connects to the agent named in the discovery file after checking its protocol version.
    pub fn connect(env: &Env) -> Result<IpcAgent, Problem> {
        let d = Discovery::read_checked(env).map_err(Problem::Failed)?.ok_or(Problem::NotRunning)?;
        check_version(&d, PROTOCOL_VERSION)?;
        let token = Token::from_hex(&d.token).ok_or_else(|| Problem::Failed("The discovery file is damaged; restart Dyno.".into()))?;
        let conn = Client::connect_on(
            &d.endpoint,
            &token,
            FrameLimit::new(MAX_FRAME),
            ProtocolVersion::new(WIRE_MAJOR, 0),
            &(Arc::new(SystemClock) as Arc<dyn Clock>),
            at_most(HANDSHAKE_TIMEOUT),
        )
        .map_err(|e| {
            let text = e.to_string();
            if matches!(e, IpcError::Version(_)) {
                Problem::VersionMismatch {
                    agent: d.protocol,
                    ours: PROTOCOL_VERSION,
                    agent_build: d.version.clone(),
                }
            } else {
                // A stale file names an agent that is gone.
                Problem::Failed(format!(
                    "Dyno did not answer ({text}). If it is not running, start it and try again."
                ))
            }
        })?;
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let peer = BodyPeer::start(
            {
                dyno_core::red::pause("hello", 0);
                conn
            },
            BodyOptions::new("the agent").on_push(move |m| {
                if let Message::Live(l) = m {
                    dyno_core::red::pause("live", 17);
                    if let Ok(tx) = tx.lock() {
                        let _ = tx.send(*l);
                    }
                }
            }),
        )
        .map_err(|e| Problem::Failed(e.to_string()))?;
        Ok(IpcAgent {
            peer,
            updates: Mutex::new(rx),
            info: AgentInfo {
                pid: d.pid,
                version: d.version,
                protocol: d.protocol,
            },
        })
    }
}

/// The longest any request may take.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// How long to wait for a live update (the agent pushes about once a second).
const LIVE_TIMEOUT: Duration = Duration::from_secs(15);

impl Agent for IpcAgent {
    fn call(&self, request: Request) -> Result<Reply, Problem> {
        match self.peer.call(Message::request(request), at_most(CALL_TIMEOUT)) {
            Ok(Message::Reply(r)) => (*r).map_err(|e| Problem::Failed(e.message)),
            Ok(_) => Err(Problem::Failed("Dyno sent something unexpected.".into())),
            Err(e) => Err(Problem::Failed(format!("Dyno did not answer: {e}"))),
        }
    }

    fn live(&self, detail: LiveDetail) -> Result<LiveUpdate, Problem> {
        let rx = self
            .updates
            .lock()
            .map_err(|_| Problem::Failed("The connection is broken.".into()))?;
        while rx.try_recv().is_ok() {}
        self.call(Request::Subscribe { detail })?;
        rx.recv_timeout(at_most(LIVE_TIMEOUT))
            .map_err(|_| Problem::Failed("Dyno did not send a measurement in time.".into()))
    }

    fn about(&self) -> AgentInfo {
        self.info.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(protocol: u32) -> Discovery {
        Discovery {
            endpoint: "x".into(),
            token: "00".into(),
            pid: 1,
            version: "9.9.9".into(),
            protocol,
        }
    }

    #[test]
    fn equal_protocols_pass_and_others_say_which_side_to_update() {
        assert!(check_version(&d(1), 1).is_ok());
        let newer = check_version(&d(2), 1).unwrap_err();
        assert_eq!(newer.exit_code(), 3);
        assert!(newer.message().contains("Update the dyno command"));
        assert!(newer.message().contains("9.9.9"));
        let older = check_version(&d(1), 2).unwrap_err();
        assert!(older.message().contains("Update and restart Dyno"));
    }

    #[test]
    fn problems_have_distinct_exit_codes_and_helpful_text() {
        assert_eq!(Problem::NotRunning.exit_code(), 4);
        let says = Problem::NotRunning.message();
        // `paddock-dyno-agent` is on nobody's PATH; `dyno` is what the person has just started.
        assert!(says.contains("not running") && says.ends_with(": dyno agent run"), "{says}");
        assert_eq!(Problem::Failed("x".into()).exit_code(), 1);
    }

    #[test]
    fn discovery_is_read_from_the_data_folder_and_damage_means_not_running() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let env = Env {
            data_dir: tmp.path().into(),
            supplied: false,
        };
        assert!(Discovery::read(&env).is_none());
        std::fs::write(env.discovery(), "{ not json").unwrap();
        assert!(Discovery::read(&env).is_none());
        std::fs::write(env.discovery(), vec![b' '; 20_000]).unwrap();
        assert!(Discovery::read(&env).is_none());
        std::fs::write(
            env.discovery(),
            r#"{"endpoint":"e","token":"ab","pid":7,"started":1,"version":"0.1.0","protocol":1,"extra":true}"#,
        )
        .unwrap();
        assert_eq!(Discovery::read(&env).unwrap().pid, 7);
        assert!(matches!(
            IpcAgent::connect(&Env {
                data_dir: tmp.path().join("none"),
                supplied: false,
            }),
            Err(Problem::NotRunning)
        ));
    }

    #[test]
    fn with_no_home_the_data_folder_is_private_and_never_the_shared_fixed_path() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let none = paddock_env::MapVars::new();
        match Env::of(|part| part.resolve(&none, None, true, tmp.path())) {
            Ok(env) => {
                assert_ne!(env.data_dir, tmp.path().join(names::NAME));
                assert_eq!(paddock_env::check_own_folder(&env.data_dir, paddock_env::Links::Follow), Ok(()));
            }
            Err(why) => assert!(cfg!(windows) && why.contains(names::DATA_VARIABLE), "{why}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_discovery_file_behind_a_link_to_the_users_own_folder_is_read_and_one_in_a_foreign_folder_says_why() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let real = tmp.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let body = r#"{"endpoint":"e","token":"ab","pid":7,"started":1,"version":"0.1.0","protocol":1}"#;
        std::fs::write(real.join("agent.json"), body).unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(
            Discovery::read(&Env {
                data_dir: link,
                supplied: false
            })
            .unwrap()
            .pid,
            7
        );
        if paddock_env::current_uid() != 0 {
            // `/` is root's: a data folder that leads there is not trusted, and the CLI says so instead of "not running".
            let foreign = Env {
                data_dir: "/".into(),
                supplied: true,
            };
            let why = Discovery::read_checked(&foreign).unwrap_err();
            assert!(why.contains("not by this account") && why.contains(names::DATA_VARIABLE), "{why}");
            assert!(matches!(IpcAgent::connect(&foreign), Err(Problem::Failed(_))));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_default_folder_with_mode_0775_is_read_and_only_a_named_one_is_checked() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let dir = tmp.path().join("data");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o775)).unwrap();
        std::fs::write(
            dir.join("agent.json"),
            r#"{"endpoint":"e","token":"ab","pid":7,"started":1,"version":"0.1.0","protocol":1}"#,
        )
        .unwrap();
        // What an older Dyno left under umask 002: used by the default resolution.
        assert_eq!(
            Discovery::read(&Env {
                data_dir: dir.clone(),
                supplied: false
            })
            .unwrap()
            .pid,
            7
        );
        // The same folder named with the variable is refused, with the next step.
        let why = Discovery::read_checked(&Env {
            data_dir: dir,
            supplied: true,
        })
        .unwrap_err();
        assert!(why.contains(names::DATA_VARIABLE), "{why}");
    }

    #[test]
    fn the_command_looks_where_the_agent_writes() {
        // The folder below the app's, and the one that the variable names without anything added.
        // conformance: abs-path — a path of another system as text; nothing here asks this system about it
        let of = |vars: paddock_env::MapVars| Env::of(|part| part.resolve(&vars, None, true, std::path::Path::new("/none"))).unwrap();
        let home = || paddock_env::MapVars::new().with("HOME", "/u").with("USERPROFILE", "C:\\u");
        let env = of(home());
        assert!(env.data_dir.ends_with(AGENT_FOLDER) && !env.supplied, "{env:?}");
        let named = of(home().with(names::DATA_VARIABLE, "/named"));
        // conformance: abs-path — a path of another system as text; nothing here asks this system about it
        assert!(named.data_dir == std::path::Path::new("/named") && named.supplied);
        assert!(env.discovery().ends_with("agent.json"));
    }
}
