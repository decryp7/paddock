//! Windows' service manager as a fake: it remembers what `sc` told it about each service, as Windows keeps it in the registry, and answers
//! `sc` and `reg query` from that. `sc config` changes only what it is given, like the real one.

use super::FakeSystem;
use crate::parse::sc_exit;
use crate::port::Output;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// What Windows gives a new service.
const NEW_RIGHTS: &str = "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)(A;;CCLCSWLOCRRC;;;IU)(A;;CCLCSWLOCRRC;;;SU)";
const AUDIT: &str = "S:(AU;FA;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;WD)";
const KEY: &str = r"HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Services\";

/// One service as Windows holds it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HeldService {
    /// The values of its key: name, then kind and data as `reg query` prints them.
    pub values: BTreeMap<String, String>,
    /// The keys below it.
    pub keys: Vec<String>,
    /// Its access list.
    pub rights: String,
    /// Whether it runs.
    pub runs: bool,
}

impl HeldService {
    fn set(&mut self, name: &str, kind: &str, data: &str) {
        self.values.insert(name.into(), format!("{kind}    {data}"));
    }

    fn number(&mut self, name: &str, value: u32) {
        self.set(name, "REG_DWORD", &format!("0x{value:x}"));
    }

    fn data(&self, name: &str) -> &str {
        self.values
            .get(name)
            .and_then(|v| v.split_once("    "))
            .map_or("", |(_, data)| data)
    }

    /// The `word= value` pairs of `sc create`, `sc config` and `sc failure`.
    fn take(&mut self, pairs: &[String]) {
        for pair in pairs.chunks(2) {
            let value = pair.get(1).map(String::as_str).unwrap_or_default();
            match pair[0].as_str() {
                "binPath=" => self.set("ImagePath", "REG_EXPAND_SZ", value),
                "DisplayName=" => self.set("DisplayName", "REG_SZ", value),
                "obj=" => self.set("ObjectName", "REG_SZ", value),
                "type=" => self.number("Type", if value == "own" { 0x10 } else { 0x20 }),
                "error=" => self.number("ErrorControl", u32::from(value == "normal")),
                "start=" => {
                    let kind = match value {
                        "demand" => 3,
                        "disabled" => 4,
                        _ => 2,
                    };
                    self.number("Start", kind);
                    self.number("DelayedAutostart", u32::from(value == "delayed-auto"));
                }
                "depend=" if value == "/" => {
                    self.values.remove("DependOnGroup");
                    self.values.remove("DependOnService");
                }
                "depend=" => self.set("DependOnService", "REG_MULTI_SZ", value),
                "reboot=" | "command=" => {
                    let name = if pair[0] == "command=" {
                        "FailureCommand"
                    } else {
                        "RebootMessage"
                    };
                    if value.is_empty() {
                        self.values.remove(name);
                    } else {
                        self.set(name, "REG_SZ", value);
                    }
                }
                "reset=" => {
                    let rest = self
                        .data("FailureActions")
                        .get(8..)
                        .unwrap_or_default()
                        .to_string();
                    let all = format!("{}{rest}", little(value.parse().unwrap_or(0)));
                    self.set("FailureActions", "REG_BINARY", &all);
                }
                "actions=" => {
                    let words: Vec<&str> = value.split('/').collect();
                    let reset = self
                        .data("FailureActions")
                        .get(..8)
                        .unwrap_or("00000000")
                        .to_string();
                    let mut all = format!("{reset}{}{}", little(0), little(0));
                    all += &little(u32::try_from(words.len() / 2).unwrap_or(0));
                    all += &little(20);
                    for action in words.chunks(2) {
                        all += &little(u32::from(action[0] == "restart"));
                        all += &little(action.get(1).and_then(|d| d.parse().ok()).unwrap_or(0));
                    }
                    self.set("FailureActions", "REG_BINARY", &all);
                }
                other => panic!("the fake service manager doesn't know `{other}`"),
            }
        }
    }
}

fn little(n: u32) -> String {
    n.to_le_bytes().iter().map(|b| format!("{b:02X}")).collect()
}

/// The services of the machine. Clones share them.
#[derive(Clone, Default)]
pub struct FakeScm {
    held: Arc<Mutex<BTreeMap<String, HeldService>>>,
}

impl FakeScm {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, HeldService>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The service `name`, when there is one.
    pub fn service(&self, name: &str) -> Option<HeldService> {
        self.lock().get(name).cloned()
    }

    /// Changes the service `name`, as somebody else would.
    pub fn change(&self, name: &str, change: impl FnOnce(&mut HeldService)) -> &Self {
        change(self.lock().get_mut(name).expect("the service is there"));
        self
    }

    /// What `sc` with these arguments says and does.
    pub fn answer(&self, args: &[String]) -> Output {
        self.sc(&args[1..])
    }

    /// What `reg query` prints about the service `name`.
    pub fn printed(&self, name: &str) -> String {
        let services = self.lock();
        let s = services.get(name).expect("the service is there");
        let mut out = format!("\r\n{KEY}{name}\r\n");
        for (value, data) in &s.values {
            out += &format!("    {value}    {data}\r\n");
        }
        out += "\r\n";
        for key in &s.keys {
            out += &format!("{KEY}{name}\\{key}\r\n");
        }
        out
    }

    /// Answers `sc` and `reg query` for the services on `sys`.
    pub fn answer_on(&self, sys: &FakeSystem) {
        for verb in [
            "create",
            "config",
            "delete",
            "description",
            "privs",
            "sidtype",
            "sdset",
            "failure",
            "start",
            "stop",
            "query",
            "qc",
            "qprivs",
            "sdshow",
        ] {
            let scm = self.clone();
            sys.on(&format!("sc {verb}"), move |args, _| Ok(scm.sc(&args[1..])));
        }
        let scm = self.clone();
        sys.on(
            r"reg query HKLM\SYSTEM\CurrentControlSet\Services\",
            move |args, _| {
                let name = args[2].rsplit('\\').next().unwrap_or_default();
                let there = scm.service(name).is_some();
                Ok(if there {
                    Output::ok(&scm.printed(name))
                } else {
                    Output::code(1)
                })
            },
        );
    }

    fn sc(&self, args: &[String]) -> Output {
        let mut all = self.lock();
        let (verb, name, rest) = (args[0].as_str(), &args[1], &args[2..]);
        if verb == "create" {
            if all.contains_key(name) {
                return Output::code(sc_exit::EXISTS);
            }
            let mut new = HeldService {
                rights: NEW_RIGHTS.into(),
                keys: vec!["Security".into()],
                ..HeldService::default()
            };
            new.take(
                &["type=", "own", "error=", "normal", "obj=", "LocalSystem"].map(String::from),
            );
            new.take(rest);
            all.insert(name.clone(), new);
            return Output::code(0);
        }
        let Some(s) = all.get_mut(name) else {
            return Output::code(sc_exit::DOES_NOT_EXIST);
        };
        match verb {
            "delete" => {
                all.remove(name);
            }
            "config" | "failure" => s.take(rest),
            "failureflag" => s.number(
                "FailureActionsOnNonCrashFailures",
                rest[0].parse().unwrap_or(0),
            ),
            "description" if rest[0].is_empty() => {
                s.values.remove("Description");
            }
            "description" => s.set("Description", "REG_SZ", &rest[0]),
            "privs" => s.set(
                "RequiredPrivileges",
                "REG_MULTI_SZ",
                &rest[0].replace('/', r"\0"),
            ),
            "sidtype" => s.number("ServiceSidType", u32::from(rest[0] != "none")),
            "sdset" => s.rights = rest[0].clone(),
            "start" if s.runs => return Output::code(1056),
            // Nobody can start one that is disabled (`ERROR_SERVICE_DISABLED`).
            "start" if s.data("Start") == "0x4" => return Output::code(1058),
            "start" => s.runs = true,
            "stop" if !s.runs => return Output::code(sc_exit::NOT_ACTIVE),
            "stop" => s.runs = false,
            "query" | "queryex" if s.runs => return Output::ok("STATE : 4  RUNNING\nPID : 0\n"),
            "query" | "queryex" => {
                return Output::ok(
                    "STATE : 1  STOPPED\nWIN32_EXIT_CODE : 1077  (0x435)\nPID : 0\n",
                );
            }
            "qc" => {
                let start = s.data("Start").trim_start_matches("0x").to_string();
                return Output::ok(&format!(
                    "[SC] QueryServiceConfig SUCCESS\r\n\r\nSERVICE_NAME: {name}\r\n        TYPE               : 10  WIN32_OWN_PROCESS\r\n        START_TYPE         : {start}   AUTO_START  (DELAYED)\r\n        ERROR_CONTROL      : 1   NORMAL\r\n        BINARY_PATH_NAME   : {}\r\n",
                    s.data("ImagePath")
                ));
            }
            "qprivs" => {
                return Output::ok(&format!(
                    "SERVICE_NAME: {name}\r\n        PRIVILEGES       : {}\r\n",
                    s.data("RequiredPrivileges")
                        .replace(r"\0", "\r\n                         : ")
                ));
            }
            // Windows writes the entries as it likes, and adds the list for auditing.
            "sdshow" => {
                return Output::ok(&format!(
                    "\r\n{}{AUDIT}\r\n",
                    s.rights.replace("LCRPLORC", "LCRPRCLO")
                ));
            }
            other => panic!("the fake service manager doesn't know `sc {other}`"),
        }
        Output::code(0)
    }
}
