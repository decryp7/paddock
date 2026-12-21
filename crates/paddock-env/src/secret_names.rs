//! Which environment variables are credentials, told by their names: the one definition for a child's environment (a detached program of
//! `paddock_proc`, the rows and the git calls of the developer tool). What a log masks is decided apart, by `paddock_log` and
//! `paddock_throttle`, which judge keys and words of a text.

/// The variables named as credentials, whatever their value: tokens, git's ways to sign in or to carry a header, and the Redis addresses of
/// the compile cache, whose URL can hold a password.
pub const NAMED: [&str; 14] = [
    "GITEA_TOKEN",
    "QUEUE_BOT_TOKEN",
    "PLAN_TOKEN",
    "GITHUB_TOKEN",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "SSH_AUTH_SOCK",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "ACTIONS_RUNTIME_TOKEN",
    "ACTIONS_ID_TOKEN_REQUEST_TOKEN",
    "PADDOCK_SCCACHE_REDIS_ENDPOINT",
    "SCCACHE_REDIS",
    "SCCACHE_REDIS_ENDPOINT",
];

/// Names that sound like a secret and are none: the switches of `paddock-secrets` that keep a test or a child off the real key store. A child
/// that lost `PADDOCK_SECRETS_FORBID_REAL` could reach the user's keychain.
const SWITCHES: [&str; 2] = ["PADDOCK_SECRETS_FORBID_REAL", "PADDOCK_SECRETS_REAL"];

/// Text in a name that says it is a secret, wherever it stands (`authToken`, `PEERTOKEN`).
const PARTS: [&str; 5] = ["TOKEN", "SECRET", "PASSWORD", "CREDENTIAL", "PRIVATE_KEY"];

/// Last words that say it: a key, or the id that goes with one (`DYNO_MCP_KEY`, `PADDOCK_TEST_CACHE_KEY_ID`). A public key held in a
/// variable of such a name is left out too: a child that needs it is given it by name.
const ENDS: [&str; 2] = ["_KEY", "_KEY_ID"];

/// Whole words that say it; inside a longer word they mean something else (`GIT_AUTHOR_NAME`, `COMPASS_HOME`).
const WORDS: [&str; 5] = ["AUTH", "AUTHORIZATION", "API_KEY", "ACCESS_KEY", "PASS"];

/// Whether a variable is a credential or names itself one (any case): one of [`NAMED`], git configuration given by variables, a name holding
/// one of the telling parts (`TOKEN`, `SECRET`, ...), ending as a key does (`_KEY`, `_KEY_ID`) or holding one of the whole words (`AUTH`,
/// `API_KEY`, ...).
pub fn is_secret_name(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    if SWITCHES.contains(&up.as_str()) {
        return false;
    }
    if NAMED.contains(&up.as_str())
        || up.starts_with("GIT_CONFIG_KEY_")
        || up.starts_with("GIT_CONFIG_VALUE_")
        || PARTS.iter().any(|w| up.contains(w))
        || ENDS.iter().any(|w| up.ends_with(w))
    {
        return true;
    }
    let words: String = up
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let words = format!("_{words}_");
    WORDS.iter().any(|w| words.contains(&format!("_{w}_")))
}

#[cfg(test)]
mod tests {
    use super::is_secret_name;

    #[test]
    fn a_secret_is_told_by_the_words_of_its_name() {
        for n in [
            "gitea_token",
            "GIT_CONFIG_VALUE_0",
            "NPM_AUTH_THING",
            "PACKAGE_AUTH",
            "SOME_API_KEY",
            "AWS_ACCESS_KEY_ID",
            "GIT_AUTH_PASS",
            "SSH_AUTH_SOCK",
            "npm_config_//registry/:_authToken",
            "DYNO_MCP_KEY",
            "PITWALL_ADMIN_KEY",
            "DEBRIEF_EVAL_PITWALL_KEY",
            "PADDOCK_TEST_CACHE_KEY_ID",
            "SCCACHE_REDIS_ENDPOINT",
        ] {
            assert!(is_secret_name(n), "{n}");
        }
        for n in [
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_DATE",
            "XAUTHORITY",
            "COMPASS_HOME",
            "PASSTHROUGH",
            "KEYBOARD_LAYOUT",
            "PADDOCK_SECRETS_FORBID_REAL",
            "TAURI_UPDATER_PUBKEY",
            "PADDOCK_SCCACHE_S3_ENDPOINT",
            "PATH",
            "",
        ] {
            assert!(!is_secret_name(n), "{n}");
        }
    }
}
