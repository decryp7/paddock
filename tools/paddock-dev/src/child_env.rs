//! The environment of a child that must not hold the queue's credentials (docs/plans/merge-queue.md): the queue's tokens, git
//! credentials and anything else named like a secret are removed, git reads no global or system configuration.

/// The variables named as credentials, whatever their value.
const NAMED: [&str; 10] = [
    "GITEA_TOKEN",
    "QUEUE_BOT_TOKEN",
    "PLAN_TOKEN",
    "GITHUB_TOKEN",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "ACTIONS_RUNTIME_TOKEN",
    "ACTIONS_ID_TOKEN_REQUEST_TOKEN",
];

/// Words in a variable's name that say it is a secret.
const WORDS: [&str; 6] = ["TOKEN", "SECRET", "PASSWORD", "CREDENTIAL", "AUTH", "PRIVATE_KEY"];

/// Whether a variable is a credential or names itself a secret (any case): the queue's tokens, git credentials and configuration
/// that can carry one, and any name holding one of [`WORDS`].
pub fn is_secret(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    NAMED.contains(&up.as_str())
        || up.starts_with("GIT_CONFIG_KEY_")
        || up.starts_with("GIT_CONFIG_VALUE_")
        || WORDS.iter().any(|w| up.contains(w))
}

/// The variables and configuration a child must not see: the queue's tokens, git credentials, and any other variable whose name
/// says it is a secret ([`is_secret`]). `parent` is the environment names of this process.
pub fn scrub(cmd: &mut std::process::Command, parent: &[String]) {
    for name in parent {
        if is_secret(name) {
            cmd.env_remove(name);
        }
    }
    for n in NAMED {
        cmd.env_remove(n);
    }
    // No credential helper or extra header from any git configuration the job brought.
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    cmd.env("GIT_CONFIG_GLOBAL", null)
        .env("GIT_CONFIG_SYSTEM", null)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
}

/// Variables a child of the push gate may see besides the base list (every gate but the rows of CI's own tests, which take CI's job
/// environment less the secrets instead): the caller's account (CI's runner has it, and tests read it: paddock-env's
/// macOS ACL test writes `user:$USER`; ER-47), the toolchain, Docker, caches and Paddock's own settings.
pub const PASS: &[&str] = &[
    "USER",
    "LOGNAME",
    "CARGO_*",
    "RUSTUP_*",
    "RUSTFLAGS",
    "RUSTC_WRAPPER",
    "DOCKER*",
    "PADDOCK_*",
    "HEAVY_*",
    // The marker of the `throttle` slot this process runs in: a row's own `throttle run` runs inside it instead of queueing behind
    // its parent (ER-43, decision 418). It reached rows only through the legacy `HEAVY_HELD` before.
    "THROTTLE_HELD",
    // The queue switch (user decision 584): a row's own `throttle run` follows the caller's setting, on or off.
    "THROTTLE_QUEUE",
    "XWIN_*",
    "SCCACHE_*",
    "NODE_*",
    "CC",
    "CXX",
    "CLANG*",
    "LIBRARY_PATH",
    "SDKROOT",
    "TMPDIR",
    "NPM_CONFIG_*",
    "npm_config_*",
];

/// What a helper of this tool that outlives its CI step may see: what the OS needs, and the tool cache's folder, where the program holds
/// its own binary ([`crate::tool_cache::hold_self`]). Everything else such a helper needs comes as an argument.
pub fn of_step_helper() -> Vec<&'static str> {
    let mut names = paddock_proc::KEPT_ENV.to_vec();
    names.push(paddock_ci_config::settings::PADDOCK_DEV_HOME.name);
    names
}

/// The names of this process's variables that are not a secret ([`is_secret`]): for a detached run of the tool's own on a
/// developer's machine (the slow rows, the disk clean, the prune), whose rows follow the developer's settings.
pub fn without_secrets() -> Vec<String> {
    crate::process_env::vars().map(|(k, _)| k).filter(|k| !is_secret(k)).collect()
}

/// Starts `cmd` detached with [`without_secrets`].
///
/// # Errors
///
/// As [`paddock_proc::spawn_detached`].
pub fn spawn_own_run(cmd: &mut std::process::Command) -> Result<std::process::Child, paddock_proc::DetachError> {
    let names = without_secrets();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    paddock_proc::spawn_detached(cmd, paddock_proc::DetachedEnv::Only(&names))
}

/// Dummy credentials in the environment of a test that starts a real child, and the look at what reached the child.
#[cfg(test)]
pub(crate) mod planted {
    use std::path::Path;

    /// The credentials a step of CI has or had, then one variable a detached helper does need (the positive control: without it a child
    /// that recorded nothing would pass).
    pub const NAMES: [&str; 6] = [
        "PADDOCK_DEV_TOKEN",
        "BUILD_INPUTS_TOKEN",
        "ACTIONS_RUNTIME_TOKEN",
        "AWS_SECRET_ACCESS_KEY",
        "GITEA_TOKEN",
        "PADDOCK_DEV_HOME",
    ];

    /// Sets every credential to a dummy value and `PADDOCK_DEV_HOME` to `home`.
    pub fn plant(env: &mut paddock_testkit::EnvLock, home: &Path) {
        for n in &NAMES[..5] {
            env.set(n, "planted-dummy");
        }
        env.set(NAMES[5], home);
    }

    /// The one call of `child` saw `PADDOCK_DEV_HOME` and none of the credentials.
    pub fn assert_kept_out(child: &paddock_testkit::stand_in::Installed, home: &Path) {
        let calls = child.invocations().unwrap();
        assert_eq!(calls.len(), 1, "the child ran once");
        let seen: Vec<_> = calls[0].env.iter().filter(|(_, v)| v.is_some()).map(|(k, _)| k.as_str()).collect();
        assert_eq!(seen, ["PADDOCK_DEV_HOME"], "a detached child sees only what it was given");
        assert_eq!(calls[0].env[5].1.as_deref(), home.to_str());
    }
}

#[cfg(test)]
mod tests {
    use super::PASS;
    use crate::ci_tool::ToolCall;
    use std::collections::HashMap;

    /// The queue switch reaches a row's own `throttle run` (user decision 584); another `THROTTLE_` variable of the caller does not.
    #[test]
    fn the_queue_switch_passes_to_a_child_and_an_unlisted_throttle_variable_does_not() {
        let parent: HashMap<String, String> = [("THROTTLE_QUEUE", "1"), ("THROTTLE_SLOTS", "9")]
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .into();
        let child = ToolCall::new("x").pass(PASS.iter().copied()).child_env(&parent);
        assert!(child.contains(&("THROTTLE_QUEUE".to_string(), "1".to_string())), "{child:?}");
        assert!(
            !child.iter().any(|(k, _)| k == "THROTTLE_SLOTS"),
            "control: an unlisted variable stays out: {child:?}"
        );
    }
}
