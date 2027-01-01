//! Which environment variables are credentials, told by their names: the one definition for a child's environment (a detached program of
//! `paddock_proc`, the rows and the git calls of the developer tool), and for the names in a text that `paddock_run` masks: a flag, a key
//! before a colon or an equals sign ([`says_secret`]).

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

/// Words of a flag or a key that say it as whole words, beside the names above.
const LABELS: [&str; 11] = [
    "PASSWD",
    "PWD",
    "KEY",
    "APIKEY",
    "PW",
    "PASSPHRASE",
    "CREDENTIALS",
    "BEARER",
    "PAT",
    "OTP",
    "COOKIE",
];
/// Endings that say it when a word is glued to them (`storepass`, `ldappwd`).
const GLUED: [&str; 5] = ["PASS", "PASSWD", "PWD", "PASSPHRASE", "APIKEY"];

/// Whether the name of a value in a text says that the value is a secret: a flag (`--accesstoken`), a header (`X-Api-Key`), a form field, a
/// variable. Judged like [`is_secret_name`] and by the words it is made of (`apiKey` is two). Wider than that one: hiding a harmless value in
/// a text costs a word, and taking a harmless variable from a child can break it.
pub fn says_secret(name: &str) -> bool {
    let mut words = String::from("_");
    let mut before = ' ';
    for c in name.chars() {
        let new_word =
            c.is_ascii_uppercase() && (before.is_ascii_lowercase() || before.is_ascii_digit());
        if !c.is_ascii_alphanumeric() || new_word {
            words.push('_');
        }
        if c.is_ascii_alphanumeric() {
            words.push(c.to_ascii_uppercase());
        }
        before = c;
    }
    is_secret_name(name)
        || is_secret_name(&words)
        || words.split('_').any(|w| {
            LABELS.contains(&w) || GLUED.iter().any(|g| w.len() > g.len() && w.ends_with(g))
        })
}

/// The ends of the names of headers whose whole value signs somebody in, without their `-` and `_`.
const SIGN_IN: [&str; 4] = [
    "AUTHORIZATION",
    "WWWAUTHENTICATE",
    "PROXYAUTHENTICATE",
    "COOKIE",
];

/// Whether `name` is such a header (`Proxy-Authorization`, `WWW-Authenticate`, `Set-Cookie`), also as the name of a field (`WwwAuthenticate`).
pub fn is_sign_in_header(name: &str) -> bool {
    let up: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    SIGN_IN.iter().any(|end| up.ends_with(end))
}

/// `text` with the whole value of each [sign-in header](is_sign_in_header) replaced by `mask`, and how many there were.
///
/// The value goes up to its closing quotation mark, and without one to the end of the line: what stands in it depends on the scheme (`Negotiate`,
/// `NTLM`, `Digest` with its list, one not known here), so no word of it is read. What follows it in the same line goes too.
pub fn mask_sign_in(text: &str, mask: &str) -> (String, u32) {
    let (mut out, mut count) = (String::with_capacity(text.len()), 0);
    for line in text.split_inclusive('\n') {
        let mut rest = line;
        while let Some((from, to)) = sign_in_value(rest) {
            out.push_str(&rest[..from]);
            out.push_str(mask);
            rest = &rest[to..];
            count += 1;
        }
        out.push_str(rest);
    }
    (out, count)
}

/// Where the value of the first sign-in header in `line` begins and ends, without its quotation marks.
fn sign_in_value(line: &str) -> Option<(usize, usize)> {
    let part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    let whole = line.trim_end_matches(['\n', '\r']);
    whole.match_indices([':', '=', ',']).find_map(|(at, mark)| {
        let before = whole[..at].trim_end();
        let name = before.trim_end_matches(['"', '\'', '\\']);
        // A comma stands behind a name only in a list such as `("Cookie", "a=1")`.
        if mark == "," && name.len() == before.len() {
            return None;
        }
        let begins = name.rfind(|c| !part(c)).map_or(0, |i| {
            i + name[i..].chars().next().map_or(1, char::len_utf8)
        });
        if !is_sign_in_header(&name[begins..]) {
            return None;
        }
        let value = whole[at + 1..].trim_start();
        let from = whole.len() - value.len();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
        let (from, to) = match quote {
            Some(quote) => (
                from + 1,
                closing(value, quote).map_or(whole.len(), |end| from + end),
            ),
            None => (from, whole.len()),
        };
        (from < to).then_some((from, to))
    })
}

/// Where the `quote` that `value` begins with is closed: one behind a `\` belongs to the value.
fn closing(value: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    value.char_indices().skip(1).find_map(|(at, c)| {
        let here = !escaped && c == quote;
        escaped = !escaped && c == '\\';
        here.then_some(at)
    })
}

#[cfg(test)]
mod tests {
    use super::{is_secret_name, is_sign_in_header, mask_sign_in, says_secret};

    #[test]
    fn a_sign_in_header_is_known_by_its_name() {
        for n in [
            "Authorization",
            "Proxy-Authorization",
            "HTTP_AUTHORIZATION",
            "WWW-Authenticate",
            "WwwAuthenticate",
            "cookie",
            "Set-Cookie",
        ] {
            assert!(is_sign_in_header(n), "{n}");
        }
        for n in ["authenticate", "Author", "Cookies", "WWW-Authenticated", ""] {
            assert!(!is_sign_in_header(n), "{n}");
        }
    }

    #[test]
    fn the_value_of_a_sign_in_header_goes_whole() {
        for (text, want) in [
            ("Authorization: Negotiate YII+x/y==", "Authorization: ***"),
            (
                "< WWW-Authenticate: NTLM TlRM==\r\n< Date: today",
                "< WWW-Authenticate: ***\r\n< Date: today",
            ),
            (
                "Authorization: Digest username=\"a b\", realm=\"c d\", response=\"e\"",
                "Authorization: ***",
            ),
            (
                "Authorization: Invented-7 one two three",
                "Authorization: ***",
            ),
            ("Cookie: a=1; b=2", "Cookie: ***"),
            (
                r#"{"authorization": "Negotiate a\"b c", "x": 1}"#,
                r#"{"authorization": "***", "x": 1}"#,
            ),
            (
                r#"[("Authorization", "NTLM abc"), ("Accept", "x")]"#,
                r#"[("Authorization", "***"), ("Accept", "x")]"#,
            ),
            (
                r#"{\"Authorization\": \"NTLM abc\"}"#,
                r#"{\"Authorization\": ***"#,
            ),
            (
                r#"[{"name": "Authorization", "value": "Digest a"}, {"name": "Accept", "value": "x"}]"#,
                r#"[{"name": "Authorization", "value": "***"}, {"name": "Accept", "value": "x"}]"#,
            ),
            (
                r#"{"a": {"value": "Digest a", "name": "Authorization"}, "b": "x"}"#,
                r#"{"a": {"value": "***", "name": "Authorization"}, "b": "x"}"#,
            ),
            (
                r#"it's Header { name: "Cookie", value: Some("a=\"1\"") }, "x""#,
                r#"it's Header { name: "Cookie", value: Some("***") }, "x""#,
            ),
            (
                r#"{'value': "a='1'", 'name': 'Cookie'}"#,
                r#"{'value': "***", 'name': 'Cookie'}"#,
            ),
            (
                r#"{"name": "Cookie", "n": 1, "value": "cut off"#,
                r#"{"name": "Cookie", "n": 1, "value": "***"#,
            ),
            (
                r#""value": "no brace", "name": "Cookie""#,
                r#""value": "***", "name": "Cookie""#,
            ),
            (
                r#"{"a": "{\"value\": \"b\", \"name\": \"Cookie\"}"}"#,
                r#"{"a": "{***"#,
            ),
            ("proxy_authorization=NTLM abc", "proxy_authorization=***"),
            ("Authorization: \"cut off", "Authorization: \"***"),
            (
                "\u{e4}Authorization: \u{f6} \u{fc}",
                "\u{e4}Authorization: ***",
            ),
        ] {
            assert_eq!(mask_sign_in(text, "***"), (want.to_string(), 1), "{text}");
        }
        let two = mask_sign_in("Cookie: a\nCookie: b\n", "***");
        assert_eq!(two, ("Cookie: ***\nCookie: ***\n".to_string(), 2));
        let both = mask_sign_in(r#"{"kind": "a", "name": "Cookie", "value": "b"}"#, "***");
        let want = r#"{"kind": "***", "name": "Cookie", "value": "***"}"#;
        assert_eq!(both, (want.to_string(), 2));
        for text in [
            "",
            "Authorization:",
            "the authorization, when it fails",
            "authorization failed: no right",
            "author: me",
            "Cookies: none",
            r#"{"name": "Authorization", "value":"#,
            r#"{"name": "Authorization"}, {"name": "Accept", "value": "x"}"#,
        ] {
            assert_eq!(mask_sign_in(text, "***"), (text.to_string(), 0), "{text}");
        }
    }

    #[test]
    fn the_name_of_a_value_in_a_text_is_judged_by_its_words() {
        for n in [
            "--password",
            "-token",
            "--authtoken",
            "--accesstoken",
            "--storepass",
            "X-Api-Key",
            "apiKey",
            "PGPASSWORD",
            "GITHUB_PAT",
            "Authorization",
            "//registry/:_authToken",
            "http.extraheader.token",
            "client_secret",
            "--otp",
        ] {
            assert!(says_secret(n), "{n}");
        }
        for n in [
            "--features",
            "--package",
            "keyboard",
            "monkey",
            "--compat",
            "path",
            "spinner",
            "https",
            "--test-threads",
            "",
        ] {
            assert!(!says_secret(n), "{n}");
        }
    }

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
            "PADDOCK_UPDATE_PUBKEY",
            "PADDOCK_SCCACHE_S3_ENDPOINT",
            "PATH",
            "",
        ] {
            assert!(!is_secret_name(n), "{n}");
        }
    }
}
