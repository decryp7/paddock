//! What Windows keeps about a service, judged against what this copy would make: whether a service that was set up again in place
//! ([`set_up_again`]) is now the same as a new one ([`difference`]). Pure text, read where the Service Control Manager keeps it, in the
//! registry: one question, and its names and numbers don't depend on the display language as those of `sc qc` do.

use super::{Start, Switch};
use crate::hardening::SDDL_DURING_UPDATE;
use crate::render::{ScmConfig, sc_commands};
use crate::spec::WindowsStart;
use std::collections::BTreeMap;

/// `SERVICE_WIN32_OWN_PROCESS` and `SERVICE_ERROR_NORMAL`: what `sc create` gives a service.
const NEW: [(&str, u64); 2] = [("Type", 0x10), ("ErrorControl", 1)];

/// The start kinds that a person can choose for a service: `SERVICE_AUTO_START`, `SERVICE_DEMAND_START` and `SERVICE_DISABLED`. The others are
/// for drivers.
pub(crate) fn start_kind(number: Option<u64>) -> Option<Start> {
    match number? {
        2 => Some(Start::On),
        3 => Some(Start::Manual),
        4 => Some(Start::Off),
        _ => None,
    }
}

/// The values that this copy judges, as `sc` writes them. Windows doesn't mind capitals in their names, and services have both
/// `DelayedAutostart` and `DelayedAutoStart`.
pub(crate) const KNOWN: [&str; 16] = [
    "Type",
    "Start",
    "ErrorControl",
    "ImagePath",
    "ObjectName",
    "DisplayName",
    "Description",
    "DelayedAutostart",
    "RequiredPrivileges",
    "FailureActions",
    "FailureActionsOnNonCrashFailures",
    // These a new service doesn't have.
    "ServiceSidType",
    "DependOnService",
    "DependOnGroup",
    "FailureCommand",
    "RebootMessage",
];

/// Whether these rights are ours: the planned ones, or those that an update that was cut off left behind.
pub(super) fn rights_are_ours(rights: &str, planned: &str) -> bool {
    [planned, SDDL_DURING_UPDATE]
        .iter()
        .any(|ours| same_rights(rights, ours))
}

pub(super) fn same_rights(rights: &str, ours: &str) -> bool {
    aces(ours).is_some() && aces(rights) == aces(ours)
}

/// The key that holds the service.
pub(crate) fn key(name: &str) -> String {
    format!(r"HKLM\SYSTEM\CurrentControlSet\Services\{name}")
}

/// The `sc` calls that give a service that is there the state of a new one. `sc config` changes only what it is given, so every property that
/// `sc create` sets by itself is given here. What these calls can't set back, [`difference`] finds. Two things neither of them sees, and only an
/// administrator could have changed: the owner of the service, and the rights on its key in the registry. The access list stays the one of an
/// update until the read-back is good: nobody starts a service that may have to be deleted. With [`Switch::Leave`] `start=` isn't given, so
/// Windows keeps what the person chose.
pub(super) fn set_up_again(c: &ScmConfig, switch: Switch) -> Vec<Vec<String>> {
    let own = |words: &[&str]| words.iter().map(|w| w.to_string()).collect::<Vec<_>>();
    let mut config = own(&["config", &c.name, "type=", "own"]);
    if switch == Switch::TurnOn {
        config.extend(own(&["start=", c.start.sc_word()]));
    }
    config.extend(own(&[
        "error=",
        "normal",
        "binPath=",
        &c.command_line,
        // No other service.
        "depend=",
        "/",
        "obj=",
        "LocalSystem",
        "DisplayName=",
        &c.display_name,
    ]));
    let mut calls = vec![
        own(&["sdset", &c.name, SDDL_DURING_UPDATE]),
        config,
        own(&["sidtype", &c.name, "none"]),
    ];
    if c.description.is_empty() {
        // An empty text removes one that is there.
        calls.push(own(&["description", &c.name, ""]));
    }
    for mut call in sc_commands(c).into_iter().skip(1) {
        if call[0] == "sdset" {
            continue;
        }
        if call[0] == "failure" {
            // Without these two it keeps a program that Windows runs, and a message that it shows, after a failure.
            call.extend(own(&["reboot=", "", "command=", ""]));
        }
        calls.push(call);
    }
    calls
}

/// What became of a service that was set up again.
#[derive(Debug)]
pub(super) enum SetUp {
    /// It reads back like a new one, with this start kind.
    AsNew(Start),
    /// It can't be made like a new one.
    Differs(Differs),
    /// Anything else, and why: a step failed and its property is still the old one, or the service could not be read in full.
    NotKnown(String),
}

/// The proof that a service that was there before may be deleted: every step of the set-up succeeded, the service was read back in full, and it
/// is not like a new one. Only [`judged`] makes one, and the one place that deletes in an update takes it.
#[derive(Debug)]
pub(super) struct Differs {
    why: String,
    start: Option<Start>,
}

impl Differs {
    /// The first difference.
    pub(super) fn why(&self) -> &str {
        &self.why
    }

    /// The start kind that it has, if it is one that a person can choose.
    pub(super) fn start(&self) -> Option<Start> {
        self.start
    }
}

/// Judges the set-up. `failed` are the steps that failed, `read` is what `reg query` and `sc sdshow` print, or why they don't.
pub(super) fn judged(
    failed: &[String],
    read: Result<(&str, &str), String>,
    c: &ScmConfig,
    switch: Switch,
) -> SetUp {
    let (registry, rights) = match read {
        Ok(read) => read,
        Err(why) => return SetUp::NotKnown(why),
    };
    if !read_in_full(registry, &c.name) || aces(rights).is_none() {
        return SetUp::NotKnown("what Windows says about it could not be read in full".into());
    }
    let start = start_kind(entries(registry).0.get("Start").and_then(|v| number(v)));
    let why = match (difference(registry, rights, c, switch), start) {
        (None, Some(start)) => return SetUp::AsNew(start),
        (None, None) => "Start is not one that a person can choose".into(),
        (Some(why), _) => why,
    };
    if failed.is_empty() {
        SetUp::Differs(Differs { why, start })
    } else {
        SetUp::NotKnown(format!("{}; {why}", failed.join("; ")))
    }
}

/// Whether this is the text about the service `name`: its key and at least one value. That the text is whole says the run
/// (`RunError::NoReply` otherwise), so a line that isn't understood, such as the rest of a value with a line break, is no fault.
fn read_in_full(registry: &str, name: &str) -> bool {
    let first = registry.lines().find(|l| !l.trim().is_empty());
    let last = first.and_then(|l| l.trim_end().rsplit('\\').next());
    first.is_some_and(|l| l.starts_with("HKEY_"))
        && last.is_some_and(|l| l.eq_ignore_ascii_case(name))
        && !entries(registry).0.is_empty()
}

/// Whether the value `name` is what `c` asks for, when it is one of the four that say how Windows starts the service and starts it again:
/// the start kind, its delay, the restarts, and that they come after an ordinary failure too. `start` is the kind that was asked for; `None`:
/// any that a person can choose. The delay counts only for a service that starts with the computer.
fn starts_as_asked(
    name: &str,
    values: &BTreeMap<&str, &str>,
    c: &ScmConfig,
    start: Option<Start>,
) -> Option<bool> {
    let held = values.get(name).map_or(Some(0), |v| number(v));
    Some(match name {
        "Start" => start_kind(held).is_some_and(|held| start.is_none_or(|asked| asked == held)),
        "DelayedAutostart" => {
            start != Some(Start::On) || held == Some(u64::from(c.start == WindowsStart::Delayed))
        }
        "FailureActions" => {
            let held = values.get(name).and_then(|v| failure_actions(v));
            held.as_ref() == Some(&planned_actions(c))
        }
        "FailureActionsOnNonCrashFailures" => held == Some(1),
        _ => return None,
    })
}

/// Why a service that was just made is not started: how Windows starts it, or starts it again, is not what was written. `None`: it is.
/// `registry` is what `reg query` prints for [`key`].
pub(super) fn not_started_as_asked(registry: &str, c: &ScmConfig) -> Option<String> {
    if !read_in_full(registry, &c.name) {
        return Some("what Windows says about it could not be read in full".into());
    }
    let (values, _) = entries(registry);
    KNOWN
        .into_iter()
        .find(|n| starts_as_asked(n, &values, c, Some(c.switch)) == Some(false))
        .map(|n| held(n, &values))
}

/// What Windows holds under `name`, in words.
fn held(name: &str, values: &BTreeMap<&str, &str>) -> String {
    match values.get(name) {
        Some(held) => format!("{name} is `{held}`"),
        None => format!("{name} is not set"),
    }
}

/// What is different from a new service, in words for the log; `None`: nothing in its values, its keys and its access list, which is still the
/// one of an update. `registry` is what `reg query` prints for [`key`], `rights` what `sc sdshow` prints. A value that a new service doesn't
/// have is a difference too, whatever it means. With [`Switch::Leave`] the start kind and its delay are the person's: the Services window changes
/// both.
fn difference(registry: &str, rights: &str, c: &ScmConfig, switch: Switch) -> Option<String> {
    let (values, keys) = entries(registry);
    let number = |name: &str| values.get(name).map_or(Some(0), |v| number(v));
    let text = |name: &str| values.get(name).copied().unwrap_or_default();
    let list = |name: &str| {
        let mut all: Vec<&str> = text(name).split(r"\0").filter(|w| !w.is_empty()).collect();
        all.sort_unstable();
        all.dedup();
        all
    };
    let mut privileges: Vec<&str> = c.privileges.iter().map(String::as_str).collect();
    privileges.sort_unstable();
    privileges.dedup();
    let asked = (switch == Switch::TurnOn).then_some(Start::On);
    let same = |name: &str| match name {
        "Type" | "ErrorControl" => NEW
            .iter()
            .any(|(n, new)| *n == name && number(name) == Some(*new)),
        "ServiceSidType" => number(name) == Some(0),
        "ImagePath" => text(name).eq_ignore_ascii_case(c.command_line.trim()),
        "ObjectName" => text(name).eq_ignore_ascii_case("LocalSystem"),
        "DisplayName" => text(name) == c.display_name,
        "Description" => text(name) == c.description,
        "DependOnService" | "DependOnGroup" | "FailureCommand" | "RebootMessage" => {
            text(name).is_empty()
        }
        "RequiredPrivileges" => list(name) == privileges,
        // Another value is one that a new service doesn't have.
        _ => starts_as_asked(name, &values, c, asked).unwrap_or(false),
    };
    if let Some(name) = KNOWN
        .into_iter()
        .chain(values.keys().copied())
        .find(|n| !same(n))
    {
        return Some(held(name, &values));
    }
    if let Some(name) = keys.iter().find(|k| !k.eq_ignore_ascii_case("Security")) {
        return Some(format!("it has the key {name}"));
    }
    match &c.sddl {
        Some(_) if same_rights(rights, SDDL_DURING_UPDATE) => None,
        Some(_) => Some(format!("its rights are `{}`", rights.trim())),
        // What Windows gives a new service isn't written down here, so nobody can say whether they were changed.
        None => Some("its rights can't be set back".into()),
    }
}

/// The values (name and data) and the names of the keys below it in what `reg query <key>` prints.
fn entries(registry: &str) -> (BTreeMap<&str, &str>, Vec<&str>) {
    let mut values = BTreeMap::new();
    let mut keys = Vec::new();
    for line in registry.lines().map(str::trim_end) {
        if let Some(value) = line.strip_prefix("    ") {
            if let Some((name, rest)) = value.split_once("    REG_") {
                let known = KNOWN.into_iter().find(|k| k.eq_ignore_ascii_case(name));
                values.insert(
                    known.unwrap_or(name),
                    rest.split_once("    ").map_or("", |(_, data)| data),
                );
            }
        } else if line.starts_with("HKEY_") {
            keys.push(line);
        }
    }
    // The first is the service's own.
    let below = keys.into_iter().skip(1);
    let last = |k: &'_ str| k.rsplit('\\').next().map(str::len).unwrap_or_default();
    (values, below.map(|k| &k[k.len() - last(k)..]).collect())
}

pub(crate) fn number(data: &str) -> Option<u64> {
    let data = data.trim();
    match data.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => data.parse().ok(),
    }
}

/// When failures are forgotten (seconds), and each action (1: restart) with its delay (milliseconds).
type Actions = (u32, Vec<(u32, u32)>);

fn planned_actions(c: &ScmConfig) -> Actions {
    let millis = |d: &std::time::Duration| u32::try_from(d.as_millis()).unwrap_or(u32::MAX);
    (
        u32::try_from(c.reset_after.as_secs()).unwrap_or(u32::MAX),
        c.restart_delays.iter().map(|d| (1, millis(d))).collect(),
    )
}

/// `SERVICE_FAILURE_ACTIONS` as the registry holds it: numbers of 4 bytes, the reset time, two for the texts (they stand in values of their
/// own), how many actions, where they begin, and the actions.
fn failure_actions(hex: &str) -> Option<Actions> {
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    let (numbers, []) = bytes.as_chunks::<4>() else {
        return None;
    };
    let numbers: Vec<u32> = numbers.iter().map(|b| u32::from_le_bytes(*b)).collect();
    let [reset, _, _, count, _, actions @ ..] = numbers.as_slice() else {
        return None;
    };
    let (actions, []) = actions.as_chunks::<2>() else {
        return None;
    };
    let actions: Vec<(u32, u32)> = actions
        .iter()
        .map(|[kind, delay]| (*kind, *delay))
        .collect();
    (usize::try_from(*count).ok()? == actions.len()).then_some((*reset, actions))
}

/// The entries of the access list (`D:`) of a security descriptor, sorted, and the rights in each sorted too: Windows writes them in an order
/// of its own. `None` when the text has no such list or one that isn't understood. The list for auditing (`S:`) gives nobody a right.
pub(super) fn aces(sddl: &str) -> Option<Vec<Vec<String>>> {
    let list = sddl.trim().strip_prefix("D:")?;
    let list = list.split("S:").next()?;
    // Before the entries the list can say that it takes none, or takes some, from above ("ACL Strings").
    let (flags, list) = list.split_at(list.find('(')?);
    if !flags.chars().all(|c| "PAIR".contains(c)) {
        return None;
    }
    let mut all = Vec::new();
    if !flags.is_empty() {
        all.push(vec![flags.to_string()]);
    }
    for ace in list.split_inclusive(')') {
        let mut fields: Vec<String> = ace
            .strip_prefix('(')?
            .strip_suffix(')')?
            .split(';')
            .map(str::to_string)
            .collect();
        let rights = fields.get_mut(2)?;
        let mut words: Vec<String> = rights
            .as_bytes()
            .chunks(2)
            .map(|w| String::from_utf8_lossy(w).into_owned())
            .collect();
        words.sort();
        *rights = words.concat();
        all.push(fields);
    }
    all.sort();
    Some(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn config() -> ScmConfig {
        ScmConfig {
            name: "Pitwall".into(),
            display_name: "Pitwall server".into(),
            description: "Serves models.".into(),
            command_line: r#""C:\Program Files\Pitwall\pitwall-server.exe" --service"#.into(),
            restart_delays: [10, 60, 300].map(Duration::from_secs),
            reset_after: Duration::from_secs(86_400),
            privileges: vec![
                "SeImpersonatePrivilege".into(),
                "SeChangeNotifyPrivilege".into(),
            ],
            sddl: Some("D:(A;;CCLCSW;;;SY)(A;;LCRP;;;IU)".into()),
            start: WindowsStart::Delayed,
            switch: Start::On,
        }
    }

    /// As `reg query` prints the key of a service that was made with `sc create` and the calls after it.
    const REGISTRY: &str = "\r\nHKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Services\\Pitwall\r\n    DelayedAutostart    REG_DWORD    0x1\r\n    Description    REG_SZ    Serves models.\r\n    DisplayName    REG_SZ    Pitwall server\r\n    ErrorControl    REG_DWORD    0x1\r\n    FailureActions    REG_BINARY    805101000000000000000000030000001400000001000000102700000100000060EA000001000000E0930400\r\n    FailureActionsOnNonCrashFailures    REG_DWORD    0x1\r\n    ImagePath    REG_EXPAND_SZ    \"C:\\Program Files\\Pitwall\\pitwall-server.exe\" --service\r\n    ObjectName    REG_SZ    LocalSystem\r\n    RequiredPrivileges    REG_MULTI_SZ    SeChangeNotifyPrivilege\\0SeImpersonatePrivilege\r\n    Start    REG_DWORD    0x2\r\n    Type    REG_DWORD    0x10\r\n\r\nHKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Services\\Pitwall\\Security\r\n";
    /// The rights of an update, in Windows' order.
    const RIGHTS: &str = "\r\nD:(A;;LORCLC;;;IU)(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)S:(AU;FA;CC;;;WD)\r\n";

    #[test]
    fn a_service_that_was_just_made_has_no_difference() {
        assert_eq!(
            difference(REGISTRY, RIGHTS, &config(), Switch::TurnOn),
            None
        );
        // An empty value that `sc config` may leave.
        let more = REGISTRY.replace(
            "    Start  ",
            "    DependOnService    REG_MULTI_SZ    \r\n    FailureCommand    REG_SZ    \r\n    Start  ",
        );
        assert_eq!(difference(&more, RIGHTS, &config(), Switch::TurnOn), None);
        // Real services have it in both spellings.
        let other = REGISTRY.replace("DelayedAutostart", "DelayedAutoStart");
        assert_ne!(other, REGISTRY);
        assert_eq!(difference(&other, RIGHTS, &config(), Switch::TurnOn), None);
    }

    /// Each line of the good text is missing once, and damaged once: every one of them counts.
    #[test]
    fn every_property_that_is_missing_or_other_is_named() {
        let lines: Vec<&str> = REGISTRY.lines().filter(|l| l.starts_with("    ")).collect();
        assert_eq!(lines.len(), 11);
        for line in lines {
            let name = line.trim_start().split("    ").next().unwrap();
            for other in [String::new(), format!("{line}9")] {
                let changed = REGISTRY.replacen(line, &other, 1);
                let why = difference(&changed, RIGHTS, &config(), Switch::TurnOn);
                assert!(
                    why.as_ref().is_some_and(|w| w.starts_with(name)),
                    "{name}: {why:?}"
                );
            }
        }
        for odd in ["", "ERROR: Access is denied.", "HKEY_LOCAL_MACHINE\\X"] {
            assert!(
                difference(odd, RIGHTS, &config(), Switch::TurnOn).is_some(),
                "{odd}"
            );
        }
    }

    /// The person can choose three start kinds. A kind for a driver, or none, is a difference whatever was asked for.
    #[test]
    fn the_start_kind_is_the_persons_unless_the_caller_turns_it_on() {
        let judge = |start: &str, delay: &str, switch| {
            let text = REGISTRY
                .replace("Start    REG_DWORD    0x2", start)
                .replace("    DelayedAutostart    REG_DWORD    0x1\r\n", delay);
            match judged(&[], Ok((&text, RIGHTS)), &config(), switch) {
                SetUp::AsNew(start) => (true, Some(start)),
                SetUp::Differs(proof) => (false, proof.start()),
                SetUp::NotKnown(why) => panic!("{why}"),
            }
        };
        let late = "    DelayedAutostart    REG_DWORD    0x1\r\n";
        for (number, kind) in [
            ("0x0", None),
            ("0x1", None),
            ("0x2", Some(Start::On)),
            ("0x3", Some(Start::Manual)),
            ("0x4", Some(Start::Off)),
            ("0x5", None),
        ] {
            let start = format!("Start    REG_DWORD    {number}");
            assert_eq!(judge(&start, late, Switch::Leave), (kind.is_some(), kind));
            assert_eq!(judge(&start, "", Switch::Leave), (kind.is_some(), kind));
            let on = kind == Some(Start::On);
            assert_eq!(judge(&start, late, Switch::TurnOn), (on, kind));
            assert_eq!(judge(&start, "", Switch::TurnOn), (false, kind));
        }
        let none = "Group    REG_SZ    Base";
        assert_eq!(judge(none, late, Switch::Leave), (false, None));
    }

    /// An update that leaves the switch alone never names it.
    #[test]
    fn only_turning_on_writes_the_start_kind() {
        let writes = |switch| {
            let calls = set_up_again(&config(), switch);
            calls.iter().flatten().any(|word| word == "start=")
        };
        assert!(writes(Switch::TurnOn) && !writes(Switch::Leave));
    }

    /// Only every step done, everything read, and a difference: together they make the proof that deletes.
    #[test]
    fn a_service_is_deleted_only_for_a_difference_that_was_read_after_every_step_was_done() {
        let other = REGISTRY.replace("Serves models.", "Something else.");
        let failed = ["sc description: 1722".to_string()];
        let judge = |failed: &[String], registry: &str, rights: &str| match judged(
            failed,
            Ok((registry, rights)),
            &config(),
            Switch::TurnOn,
        ) {
            SetUp::AsNew(_) => "as new",
            SetUp::Differs(_) => "differs",
            SetUp::NotKnown(_) => "not known",
        };
        assert_eq!(judge(&[], REGISTRY, RIGHTS), "as new");
        assert_eq!(judge(&failed, REGISTRY, RIGHTS), "as new");
        assert_eq!(judge(&[], &other, RIGHTS), "differs");
        assert_eq!(judge(&failed, &other, RIGHTS), "not known");
        assert_eq!(judge(&[], REGISTRY, "D:(A;;GA;;;WD)"), "differs");
        assert_eq!(judge(&[], REGISTRY, "Access is denied."), "not known");
        let no_value = "HKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Services\\Pitwall\r\n";
        let of_another = other.replace("Services\\Pitwall", "Services\\Pitwall2");
        for odd in ["", "ERROR: Access is denied.", no_value, &of_another] {
            assert_eq!(judge(&[], odd, RIGHTS), "not known", "{odd}");
        }
        // The rest of a value with a line break: this service is set back in place, and its next update is judged like any other.
        let broken = REGISTRY.replace("    Start", "of two lines\r\n    Start");
        assert_eq!(judge(&[], &broken, RIGHTS), "as new");
        let unread = judged(&[], Err("sc sdshow: 5".into()), &config(), Switch::TurnOn);
        assert!(matches!(unread, SetUp::NotKnown(why) if why.contains("sdshow")));
    }

    #[test]
    fn the_rights_of_an_update_that_was_cut_off_are_ours() {
        use crate::hardening::SDDL_USERS_MAY_START;
        // As Windows prints them.
        let audit = "S:(AU;FA;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;WD)";
        for ours in [SDDL_USERS_MAY_START, SDDL_DURING_UPDATE] {
            let printed = format!("\r\n{}{audit}\r\n", ours.replace("LCLORC", "LOLCRC"));
            assert!(rights_are_ours(&printed, SDDL_USERS_MAY_START), "{printed}");
        }
        let during = aces(SDDL_DURING_UPDATE).unwrap();
        let planned = aces(SDDL_USERS_MAY_START).unwrap();
        assert_eq!(during.len(), planned.len());
        assert!(during.iter().any(|a| a[5] == "IU" && !a[2].contains("RP")));
        for other in ["", "D:(A;;GA;;;WD)", "D:"] {
            assert!(!rights_are_ours(other, SDDL_USERS_MAY_START), "{other}");
        }
    }

    #[test]
    fn rights_that_are_other_or_not_understood_are_a_difference() {
        let cut = &SDDL_DURING_UPDATE[..SDDL_DURING_UPDATE.len() - 1];
        for odd in [
            "D:(A;;LCLORC;;;IU)",
            &format!("{SDDL_DURING_UPDATE}(A;;GA;;;WD)"),
            &SDDL_DURING_UPDATE.replace("LCLORC", "LCLORCWD"),
            &SDDL_DURING_UPDATE.replace("D:", "D:PAI"),
            crate::hardening::SDDL_USERS_MAY_START,
            cut,
            "D:(A)",
            "",
        ] {
            assert!(
                difference(REGISTRY, odd, &config(), Switch::TurnOn).is_some(),
                "{odd}"
            );
        }
        // Not known what they were.
        let c = ScmConfig {
            sddl: None,
            ..config()
        };
        assert!(difference(REGISTRY, RIGHTS, &c, Switch::TurnOn).is_some());
    }

    /// The rights that the entries of a service's access list name (Microsoft, "ACE Strings").
    const RIGHT_WORDS: [&str; 18] = [
        "CC", "DC", "LC", "SW", "RP", "WP", "DT", "LO", "CR", "RC", "SD", "WD", "WO", "GA", "GR",
        "GW", "GX", "AS",
    ];

    /// What the functions above can't read in what Windows printed about a service; a value that isn't there is no fault.
    fn not_read(registry: &str, rights: &str) -> Vec<String> {
        let mut faults = Vec::new();
        let (values, _) = entries(registry);
        let own = registry.lines().filter(|l| l.starts_with("    "));
        let lines = own.count();
        if lines != values.len() || lines == 0 {
            faults.push(format!("{lines} lines, {} values", values.len()));
        }
        for name in [
            "Type",
            "Start",
            "ErrorControl",
            "ImagePath",
            "ObjectName",
            "DisplayName",
        ] {
            if values.get(name).is_none_or(|v| v.is_empty()) {
                faults.push(format!("{name} is not there"));
            }
        }
        for name in [
            "Type",
            "Start",
            "ErrorControl",
            "DelayedAutostart",
            "ServiceSidType",
            "FailureActionsOnNonCrashFailures",
        ] {
            if let Some(held) = values.get(name)
                && number(held).is_none()
            {
                faults.push(format!("{name} is `{held}`"));
            }
        }
        if let Some(held) = values.get("RequiredPrivileges") {
            let good =
                |w: &str| w.starts_with("Se") && w.ends_with("Privilege") && !w.contains(' ');
            if !held.split(r"\0").filter(|w| !w.is_empty()).all(good) || held.is_empty() {
                faults.push(format!("RequiredPrivileges is `{held}`"));
            }
        }
        if let Some(held) = values.get("FailureActions")
            && failure_actions(held).is_none()
        {
            faults.push(format!("FailureActions is `{held}`"));
        }
        match aces(rights) {
            Some(all) if !all.is_empty() => {
                for ace in all {
                    let known = |w: &[u8]| RIGHT_WORDS.iter().any(|r| r.as_bytes() == w);
                    if ace.len() != 6 || !ace[2].as_bytes().chunks(2).all(known) {
                        faults.push(format!("an entry of its rights is {ace:?}"));
                    }
                }
            }
            _ => faults.push(format!("its rights are `{}`", rights.trim())),
        }
        faults
    }

    #[test]
    fn what_cannot_be_read_is_named() {
        assert_eq!(not_read(REGISTRY, RIGHTS), Vec::<String>::new());
        for (good, bad, says) in [
            (
                "Start    REG_DWORD    0x2",
                "Start    REG_DWORD    two",
                "Start is",
            ),
            (
                "    ObjectName    REG_SZ    LocalSystem\r\n",
                "",
                "ObjectName is not there",
            ),
            ("Type    REG_DWORD", "Type\tREG_DWORD", "values"),
            ("8051010000", "80510100", "FailureActions is"),
            (
                "SeChangeNotifyPrivilege\\0",
                "SeChangeNotifyPrivilege ",
                "RequiredPrivileges is",
            ),
        ] {
            let faults = not_read(&REGISTRY.replacen(good, bad, 1), RIGHTS);
            assert!(
                faults.iter().any(|f| f.contains(says)),
                "{says}: {faults:?}"
            );
        }
        for rights in ["", "D:", "D:(A;;0x20005;;;IU)", "D:(A;;LCRP;;IU)"] {
            assert!(!not_read(REGISTRY, rights).is_empty(), "{rights}");
        }
    }

    /// The access list with its entries, and the rights in each, the other way round.
    #[cfg(windows)]
    fn turned_round(sddl: &str) -> String {
        let list = sddl.trim().trim_start_matches("D:");
        let list = list.split("S:").next().unwrap();
        let turned = |ace: &str| {
            let mut fields: Vec<String> = ace.split(';').map(str::to_string).collect();
            fields[2] = fields[2]
                .as_bytes()
                .chunks(2)
                .rev()
                .map(|w| std::str::from_utf8(w).unwrap())
                .collect();
            format!("({})", fields.join(";"))
        };
        let aces: Vec<&str> = list.trim_matches(['(', ')']).split(")(").collect();
        format!(
            "D:{}",
            aces.into_iter().rev().map(turned).collect::<String>()
        )
    }

    /// The real thing: what this Windows says about services that every Windows has is read, each property of it. It only asks, and changes
    /// nothing. Were its text another one, every update would delete the service and make it again.
    #[cfg(windows)]
    #[test]
    fn what_this_windows_says_about_its_own_services_is_read() {
        use crate::parse::sc_config;
        use crate::paths::{REG, SC};
        use crate::port::System as _;
        let mut sys = crate::RealSystem::new();
        let mut seen = std::collections::BTreeSet::new();
        for name in [
            "EventLog",
            "BFE",
            "Dnscache",
            "Schedule",
            "LanmanServer",
            "Spooler",
        ] {
            let key = key(name);
            let mut ask = |program: &str, args: &[&str]| match sys.run(program, args) {
                Ok(out) if out.success() => Ok(out.stdout),
                Ok(out) => Err(format!("{program} {}: {}", args.join(" "), out.reason())),
                Err(e) => Err(format!("{program} {}: {e}", args.join(" "))),
            };
            let (registry, rights, qc) = match (
                ask(REG, &["query", &key]),
                ask(SC, &["sdshow", name]),
                ask(SC, &["qc", name]),
            ) {
                (Ok(registry), Ok(rights), Ok(qc)) => (registry, rights, qc),
                (Err(why), ..) | (_, Err(why), _) | (.., Err(why)) => {
                    paddock_testkit::not_measured!(&why);
                }
            };
            assert_eq!(
                not_read(&registry, &rights),
                Vec::<String>::new(),
                "{name}: {registry}"
            );
            let (values, _) = entries(&registry);
            seen.extend(values.keys().map(|k| k.to_string()));
            assert!(
                aces(&rights).is_some_and(|a| Some(a) == aces(&turned_round(&rights))),
                "{rights}"
            );
            let (program, start) = sc_config(&qc);
            assert!(program.is_some() && start.is_some(), "{qc}");
        }
        for property in [
            "RequiredPrivileges",
            "ServiceSidType",
            "FailureActions",
            "DependOnService",
            "Description",
        ] {
            assert!(
                seen.contains(property),
                "no service has {property}: {seen:?}"
            );
        }
    }

    #[test]
    fn damaged_failure_actions_are_none() {
        for odd in [
            "",
            "8",
            "80510100",
            "8051010000000000000000000300000014000000",
            "ä1510100",
        ] {
            assert_eq!(failure_actions(odd), None, "{odd}");
        }
    }
}
