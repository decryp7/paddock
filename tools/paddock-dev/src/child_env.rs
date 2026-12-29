//! The environment of a child that must not hold the queue's credentials (docs/plans/merge-queue.md): the queue's tokens, git
//! credentials and anything else named like a secret are removed, git reads no global or system configuration.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

/// Which names are credentials, and the ones always removed: [`paddock_env::secret_names`], the one definition for a child's environment.
pub use paddock_env::secret_names::{NAMED, is_secret_name as is_secret};

/// The variables and configuration a child must not see: the queue's tokens, git credentials, and any other variable whose name
/// says it is a secret ([`is_secret`]). `parent` is the environment names of this process.
pub fn scrub(cmd: &mut std::process::Command, parent: &[String]) {
    scrub_secrets(cmd, parent);
    // No credential helper or extra header from any git configuration the job brought.
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    cmd.env("GIT_CONFIG_GLOBAL", null)
        .env("GIT_CONFIG_SYSTEM", null)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
}

/// Only the variables, for a git that has to read files as the person's own does (line endings, filters).
pub fn scrub_secrets(cmd: &mut std::process::Command, parent: &[String]) {
    for name in parent {
        if is_secret(name) {
            cmd.env_remove(name);
        }
    }
    for n in NAMED {
        cmd.env_remove(n);
    }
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
    // The marker of the step this process runs in: a row's own `run` is a part of it and no step of its own.
    paddock_run::runner::HELD_VAR,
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

/// The command that runs `argv` so that the system refuses it what the rights of a file forbid. Linux' root may read and write every file, so
/// there util-linux' `setpriv` takes these two rights away (roadmap 1826); they leave the bounding set, so no program below gets them back. For a
/// user, and on another system, it is `argv` itself.
pub fn obeying_file_rights(argv: &[String]) -> Vec<String> {
    #[cfg(target_os = "linux")]
    let passes_over = paddock_proc::effective_uid() == 0;
    #[cfg(not(target_os = "linux"))]
    let passes_over = false;
    if passes_over { without_two_rights(argv) } else { argv.to_vec() }
}

fn without_two_rights(argv: &[String]) -> Vec<String> {
    const TAKEN: &str = "-dac_override,-dac_read_search";
    let setpriv = ["setpriv", &format!("--bounding-set={TAKEN}"), &format!("--inh-caps={TAKEN}"), "--"];
    setpriv.into_iter().map(String::from).chain(argv.iter().cloned()).collect()
}

#[cfg(test)]
#[test]
fn the_two_rights_are_taken_from_the_command_and_all_below_it() {
    assert_eq!(
        without_two_rights(&["cargo", "--", "a b"].map(String::from)),
        [
            "setpriv",
            "--bounding-set=-dac_override,-dac_read_search",
            "--inh-caps=-dac_override,-dac_read_search",
            "--",
            "cargo",
            "--",
            "a b"
        ]
    );
}

/// Tells the command of a line where its tests say that they could not look.
pub type Tell<'a> = &'a dyn Fn(&mut std::process::Command);

/// Runs a phase (its last argument), then says which of its tests could not look; the exit code is the phase's own (`ci_runs::step::asking`).
pub type Ask<'a> = &'a dyn Fn(paddock_run::programs::Work, &dyn Fn(&str) -> Option<String>, &mut dyn FnMut(Tell<'_>) -> i32) -> i32;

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

    /// The marker of a step reaches a row's own `run`; another `DEVKIT_RUN_` variable of the caller does not.
    #[test]
    fn the_marker_of_a_step_passes_to_a_child_and_an_unlisted_variable_does_not() {
        let parent: HashMap<String, String> = [("DEVKIT_RUN_HELD", "r:4242"), ("DEVKIT_RUN_OTHER", "9")]
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .into();
        let child = ToolCall::new("x").pass(PASS.iter().copied()).child_env(&parent);
        assert_eq!(child, [("DEVKIT_RUN_HELD".to_string(), "r:4242".to_string())]);
    }

    #[test]
    fn a_child_sees_no_token_and_no_git_credentials() {
        let gone = [
            "GITEA_TOKEN",
            "QUEUE_BOT_TOKEN",
            "GIT_ASKPASS",
            "GIT_CONFIG_KEY_0",
            "GIT_CONFIG_VALUE_0",
            "NPM_AUTH_THING",
            "MY_SECRET",
            "RUNNER_PASSWORD",
            "CARGO_REGISTRIES_X_TOKEN",
            "GITHUB_TOKEN",
        ];
        let mut parent: Vec<String> = gone.iter().map(|s| s.to_string()).collect();
        parent.extend(["PATH".to_string(), "HOME".to_string()]);
        let mut cmd = paddock_proc::command("true");
        super::scrub(&mut cmd, &parent);
        let envs: HashMap<String, Option<String>> = cmd
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
            .collect();
        for name in gone {
            assert_eq!(envs.get(name), Some(&None), "{name} must be removed from the child's environment");
        }
        assert!(
            !envs.contains_key("PATH") && !envs.contains_key("HOME"),
            "ordinary variables are left alone"
        );
        assert_eq!(envs.get("GIT_CONFIG_NOSYSTEM"), Some(&Some("1".into())));
        assert!(
            envs.get("GIT_CONFIG_GLOBAL").is_some_and(|v| v.is_some()),
            "no global git configuration (credential helpers)"
        );
    }
}
