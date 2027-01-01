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

/// `text` with the whole value of each [sign-in header](is_sign_in_header) replaced by `mask`, and how many pieces that were.
///
/// The value goes up to its closing quotation mark, and without one to the end of the line: what stands in it depends on the scheme (`Negotiate`,
/// `NTLM`, `Digest` with its list, one not known here), so no word of it is read. What follows it in the same line goes too.
///
/// Where the header's name is itself the value of a field (`{"name": "Cookie", "value": "a=1"}`), every other string value between the same
/// braces goes, before the name and behind it.
pub fn mask_sign_in(text: &str, mask: &str) -> (String, u32) {
    let (mut out, mut count) = (String::with_capacity(text.len()), 0);
    for line in text.split_inclusive('\n') {
        let mut done = 0;
        for (from, to) in sign_in_values(line.trim_end_matches(['\n', '\r'])) {
            // Two can overlap, and then the second one has only its rest to add.
            if from >= done {
                out.push_str(&line[done..from]);
                out.push_str(mask);
                count += 1;
            }
            done = done.max(to);
        }
        out.push_str(&line[done..]);
    }
    (out, count)
}

/// Where the values of the sign-in headers in `line` begin and end, without their quotation marks, in the order of the line.
fn sign_in_values(line: &str) -> Vec<(usize, usize)> {
    let mut all: Vec<(usize, usize)> = line
        .match_indices(['"', '\''])
        .filter(|(at, _)| {
            let word = &line[at + 1..];
            let end = word.find(|c| !in_a_name(c)).unwrap_or(word.len());
            word[end..].starts_with(['"', '\'', '\\'])
                && is_sign_in_header(&word[..end])
                && is_a_fields_value(&line[..*at])
        })
        .flat_map(|(at, _)| others_in_the_braces(line, at))
        .collect();
    let mut at = 0;
    while let Some((from, to)) = next_value(&line[at..]) {
        all.push((at + from, at + to));
        at += to;
    }
    all.sort_unstable();
    all
}

fn in_a_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_')
}

/// Whether a quoted word behind `before` is the value of a field: `"name": "Cookie"`.
fn is_a_fields_value(before: &str) -> bool {
    before
        .trim_end_matches(['"', '\'', '\\'])
        .trim_end()
        .ends_with(':')
}

/// The string values between the braces around the quotation mark at `name`, without the word that begins there. Where a brace is missing the
/// line ends the pair, and where the strings can't be told apart (one text inside another) all goes from the brace to the end of the line.
fn others_in_the_braces(line: &str, name: usize) -> Vec<(usize, usize)> {
    let (mut open, mut strings) = (Vec::new(), Vec::new());
    // Where the pair begins, and how many braces were open there.
    let mut pair: Option<(usize, usize)> = None;
    let mut end = line.len();
    let mut at = 0;
    while let Some(c) = line[at..].chars().next() {
        looked_at(1);
        match c {
            '"' | '\'' => match closing(&line[at..], c) {
                Some(len) => {
                    if at == name {
                        pair = Some((open.last().copied().unwrap_or(0), open.len()));
                    } else {
                        strings.push((at + 1, at + len));
                    }
                    at += len;
                }
                None if pair.is_some() => {
                    strings.push((at + 1, line.len()));
                    break;
                }
                None => {}
            },
            '{' => open.push(at),
            '}' if pair.is_some_and(|(_, depth)| depth >= open.len()) => {
                end = at;
                break;
            }
            '}' => {
                open.pop();
            }
            _ => {}
        }
        at += c.len_utf8();
    }
    let Some((begin, _)) = pair else {
        return vec![(line[..name].rfind('{').map_or(0, |at| at + 1), line.len())];
    };
    strings.retain(|&(from, to)| {
        let behind = line.get(to + 1..).unwrap_or_default();
        let is_a_key = behind.trim_start().starts_with(':');
        from > begin && from < to && to <= end && !is_a_key
    });
    strings
}

/// Where the value of the first sign-in header in `line` that has its value behind it begins and ends, without its quotation marks.
fn next_value(line: &str) -> Option<(usize, usize)> {
    line.match_indices([':', '=', ',']).find_map(|(at, mark)| {
        let before = line[..at].trim_end();
        let name = before.trim_end_matches(['"', '\'', '\\']);
        let begins = name.rfind(|c| !in_a_name(c)).map_or(0, |i| {
            i + name[i..].chars().next().map_or(1, char::len_utf8)
        });
        // A comma stands behind a name only in a list such as `("Cookie", "a=1")`.
        if mark == "," && (name.len() == before.len() || is_a_fields_value(&name[..begins])) {
            return None;
        }
        if !is_sign_in_header(&name[begins..]) {
            return None;
        }
        let value = line[at + 1..].trim_start();
        let from = line.len() - value.len();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
        let (from, to) = match quote {
            Some(quote) => (
                from + 1,
                closing(value, quote).map_or(line.len(), |end| from + end),
            ),
            None => (from, line.len()),
        };
        (from < to).then_some((from, to))
    })
}

/// Where the `quote` that `value` begins with is closed: one behind a `\` belongs to the value.
fn closing(value: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    value.char_indices().skip(1).find_map(|(at, c)| {
        looked_at(1);
        let here = !escaped && c == quote;
        escaped = !escaped && c == '\\';
        here.then_some(at)
    })
}

/// Counts the bytes that the masking looks at, for the test that a long line is read once. Nothing outside the tests.
#[cfg_attr(not(test), expect(unused_variables, reason = "only the tests count"))]
fn looked_at(bytes: usize) {
    #[cfg(test)]
    tests::LOOKED_AT.set(tests::LOOKED_AT.get() + bytes);
}

#[cfg(test)]
mod tests {
    use super::{is_secret_name, is_sign_in_header, mask_sign_in, says_secret};
    use std::cell::Cell;

    thread_local! {
        pub(super) static LOOKED_AT: Cell<usize> = const { Cell::new(0) };
    }

    #[test]
    fn a_long_line_is_read_once_however_many_names_it_has() {
        let filler = "x".repeat(130);
        for one in [
            r#"{\"name\": \"Cookie\", \"value\": \"a=1\", \"u\": \"@\"},"#,
            r#"{"name": "Cookie", "value": "a=1", "u": "@"},"#,
            r#"("Cookie", "a=1", '@'), "#,
            r#"Cookie="a=1"; u="@"; "#,
        ] {
            let line = one.replace('@', &filler).repeat(100);
            LOOKED_AT.set(0);
            let (masked, count) = mask_sign_in(&line, "***");
            assert!(count > 0 && !masked.contains("a=1"), "{one}");
            let bytes = LOOKED_AT.get();
            // Once for a quoted name, once for a plain one and once up to the closing mark.
            assert!(
                (1..=3 * line.len()).contains(&bytes),
                "{one}: {bytes} of {}",
                line.len()
            );
        }
    }

    #[test]
    fn a_structured_line_goes_from_its_first_brace() {
        for (before, hidden) in [
            ("", r#"{"authorization": "Negotiate a\"b c", "x": 1}"#),
            ("", r#"{\"Authorization\": \"NTLM abc\"}"#),
            (
                "sent ",
                r#"{"a": "b"} [{"name": "Authorization", "value": "Digest a"}, {"x": "y"}]"#,
            ),
            (
                "it's Header ",
                r#"{ name: "Cookie", value: Some("a=\"1\"") }, "x""#,
            ),
            ("", r#"{'value': "a='1'", 'name': 'Cookie'}"#),
            ("", r#"{"name": "set-cookie", "n": 1, "value": "cut off"#),
            ("", r#""value": "no brace", "name": "Cookie""#),
            ("", r#"{"a": "{\"value\": \"b\", \"name\": \"Cookie\"}"}"#),
            (
                "",
                r#"{\"value\": \"SECRET\", \"meta\": {\"k\":1}, \"name\": \"Cookie\"}"#,
            ),
            ("", r#"{"names": ["a", "Cookie"], "values": [1, 2]}"#),
            ("\u{e4} ", "{\"\u{f6}\": \"COOKIE\"}"),
        ] {
            let text = format!("{before}{hidden}\r\nnext");
            let characters = hidden.chars().count();
            let want = format!(
                "{before}*** (sign-in data and what stood beside it, {characters} characters)\r\nnext"
            );
            assert_eq!(mask_sign_in(&text, "***"), (want.clone(), 1), "{text}");
            assert_eq!(
                mask_sign_in(&want, "***"),
                (want, 0),
                "a second time changes nothing"
            );
        }
        let both = mask_sign_in(r#"Cookie: a=1 {"name": "Cookie"}"#, "***");
        let want = "Cookie: ****** (sign-in data and what stood beside it, 18 characters)";
        assert_eq!(both, (want.to_string(), 2));
    }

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
                r#"[("Authorization", "NTLM abc"), ("Accept", "x")]"#,
                r#"[("Authorization", "***"), ("Accept", "x")]"#,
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
        for text in [
            "",
            "Authorization:",
            "the authorization, when it fails",
            "authorization failed: no right",
            "author: me",
            "Cookies: none",
            r#"{"name": "Accept", "value": "x"}"#,
            r#"the header "Cookie" is missing {1}"#,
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
