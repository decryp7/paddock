//! The environment of a child that must not hold the queue's credentials (docs/plans/merge-queue.md): the queue's tokens, git
//! credentials and anything else named like a secret are removed, git reads no global or system configuration.

/// Which names are credentials, and the ones always removed: [`paddock_env::secret_names`], the one definition for a child's environment.
pub use paddock_env::secret_names::{NAMED, is_secret_name as is_secret};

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

/// Starts `cmd`, a detached run of the tool's own on a developer's machine (the slow rows, the disk clean, the prune), with the
/// developer's settings and, of the credentials, only those in `needs`: the ones the run itself reads. A run that silently loses one falls
/// back to something slower or weaker and nothing turns red, so each caller names what it needs, or `&[]`.
///
/// # Errors
///
/// As [`paddock_proc::spawn_detached`].
pub fn spawn_own_run(cmd: &mut std::process::Command, needs: &[&str]) -> Result<std::process::Child, paddock_proc::DetachError> {
    for (name, value) in crate::process_env::vars().filter(|(k, _)| needs.contains(&k.as_str())) {
        cmd.env(name, value);
    }
    paddock_proc::spawn_detached(cmd, paddock_proc::DetachedEnv::Session("the run follows the developer's settings"))
}

/// Dummy credentials in the environment of a test that starts a real child, and the look at what reached the child.
#[cfg(test)]
pub(crate) mod planted {
    use std::path::Path;

    /// What must never reach a helper that does not name it.
    const CREDENTIALS: [&str; 6] = [
        "PADDOCK_DEV_TOKEN",
        "BUILD_INPUTS_TOKEN",
        "ACTIONS_RUNTIME_TOKEN",
        "AWS_SECRET_ACCESS_KEY",
        "GITEA_TOKEN",
        "SSH_AUTH_SOCK",
    ];
    /// A setting of the developer, for the tool's own runs only.
    pub const SETTING: &str = "PADDOCK_WORKTREE_ROOT";
    /// What every detached helper must get: its tool cache, the download ban (ER-47; a cleared environment lost it once) and the runner's
    /// mark, by which it ends what a job left.
    pub const ALWAYS: [&str; 3] = ["PADDOCK_DEV_HOME", "PADDOCK_DEV_DOWNLOAD", "RUNNER_TRACKING_ID"];

    /// Every planted name, for the stand-in's record.
    pub fn names() -> Vec<&'static str> {
        CREDENTIALS.into_iter().chain([SETTING]).chain(ALWAYS).collect()
    }

    /// Sets every credential and setting to a dummy value, the download ban to its restricting one and `PADDOCK_DEV_HOME` to `home`.
    pub fn plant(env: &mut paddock_testkit::EnvLock, home: &Path) {
        for n in names() {
            env.set(n, "planted-dummy");
        }
        env.set("PADDOCK_DEV_DOWNLOAD", "0");
        env.set("PADDOCK_DEV_HOME", home);
    }

    /// The one call of `child` saw [`ALWAYS`] and, of the other planted names, exactly `also`: what must arrive and what must not.
    pub fn assert_seen(child: &paddock_testkit::stand_in::Installed, also: &[&str], home: &Path) {
        let calls = child.invocations().unwrap();
        assert_eq!(calls.len(), 1, "the child ran once");
        let seen: Vec<_> = calls[0].env.iter().filter(|(_, v)| v.is_some()).map(|(k, _)| k.as_str()).collect();
        let want: Vec<&str> = also.iter().copied().chain(ALWAYS).collect();
        assert_eq!(seen, want, "a detached child sees what it needs and nothing else");
        let got_home = calls[0].env.iter().find(|(k, _)| k == "PADDOCK_DEV_HOME");
        assert_eq!(got_home.unwrap().1.as_deref(), home.to_str());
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
