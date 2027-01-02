//! Secrets in text. The union of Pitcrew's `redact.rs` (anything after a secret-sounding key, long hexadecimal strings, JSON
//! web tokens, credentials in URLs) and Debrief's detectors (bearer tokens, connection-string keys, passwords, card numbers
//! that pass the Luhn check). It errs on the side of removing too much.
//!
//! One set of rules, used in two ways ([`Use`]): a report leaves the machine, and a log line has to tell what went wrong.

mod named;

pub use named::{is_secret_key, is_signature_key};

use crate::email::mask_emails;
use paddock_env::secret_names::mask_sign_in;
use paddock_env::{Login, login_of};
use regex::{Captures, Regex};
use std::borrow::Cow;
use std::sync::OnceLock;

/// What replaces a secret.
pub const REDACTED: &str = "[redacted]";

/// What stands instead of a text that couldn't be checked.
pub const NOT_CHECKED: &str = "[line left out: couldn't be checked]";

/// Where the text goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// Into a file that leaves the machine: every rule.
    Report,
    /// Into the log: a value counts only behind `=`, `:` or a flag (`--token x`), so "token refresh failed" stays, and so do commits,
    /// checksums and long numbers. What a log holds is checked again as a report when it leaves the machine.
    Log,
}

struct Patterns {
    /// Something that each rule of [`Use::Log`] needs: a quick look before all of them.
    hint: Regex,
    /// A name and what stands between it and its value ([`named`]).
    names: Regex,
    /// `Bearer abcdef12`, `Negotiate YII...`, `NTLM TlRM...` without the name of their header.
    bearer: Regex,
    /// `AccountKey=...`, `SharedAccessKey=...`.
    connection: Regex,
    /// Gitea-style 40 hex digit tokens and the like.
    long_hex: Regex,
    jwt: Regex,
    /// An address and its scheme (group 1). Where its login ends says [`login_of`].
    address: Regex,
    /// 13 to 19 digits that pass the Luhn check.
    card: Regex,
    /// `password: correct horse`: the rest of the line after a colon.
    password_line: Regex,
    /// A PEM private key block (or the rest of the text when its end is missing).
    pem: Regex,
    /// Tokens that carry their own prefix: `ghp_...`, `AKIA...`, `pw_...`, `sk-...`.
    prefixed: Regex,
}

/// The rules. Without them nothing is written as it is.
fn patterns() -> Option<&'static Patterns> {
    static P: OnceLock<Option<Patterns>> = OnceLock::new();
    // conformance: dropped-error — the patterns are constants: a test builds them and tells why one is none, before anybody has the program
    P.get_or_init(|| build().ok()).as_ref()
}

fn build() -> Result<Patterns, regex::Error> {
    let compile = Regex::new;
    Ok(Patterns {
        hint: compile(
            r"(?i)token|pass|pw|secret|credential|key|auth|cookie|bearer|otp|pat(?:[^a-z]|$)|(?-i:[Pp]at[A-Z])|redis|git_config|sharedaccess|eyj|-----begin|gh[pousr]_|akia|asia|sk-|sig|@|%40|pmk_|negotiate|ntlm|authenticate",
        )?,
        names: compile(named::NAME)?,
        bearer: compile(
            r"(?i)(\bBearer\s+)[A-Za-z0-9._~+/=-]{8,}|(\b(?:Negotiate|NTLM)\s+)[A-Za-z0-9._~+/=-]{16,}",
        )?,
        connection: compile(
            r#"(?i)((?:AccountKey|SharedAccessKey|SharedAccessSignature)\s*=\s*)[^;\s"']+"#,
        )?,
        long_hex: compile(r"\b[0-9A-Fa-f]{32,}\b")?,
        jwt: compile(r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]*")?,
        address: compile(r#"(?i)\b([a-z][a-z0-9+.-]*://)([^\s"<>]+)"#)?,
        card: compile(r"\b\d(?:[ -]?\d){12,18}\b")?,
        password_line: compile(
            r#"(?i)(\b(?:password|passwd)\s*:\s*\[redacted\])[ \t]+[^\r\n"']+"#,
        )?,
        pem: compile(
            r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*PRIVATE KEY-----|$)",
        )?,
        // Pitwall's and the MCP keys have no word boundary before them: they come URL-encoded (`key%3Dpw_...`) or glued to a
        // name (`app_pw_...`), and their prefix is distinctive enough to match anywhere.
        prefixed: compile(
            r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|(?:AKIA|ASIA)[A-Z0-9]{16}|sk-[A-Za-z0-9_-]{16,})|(?:pw|pmk)_[A-Za-z0-9_-]{8,}",
        )?,
    })
}

/// Luhn checksum over the digits of `s`; 13 to 19 digits.
pub fn luhn_ok(s: &str) -> bool {
    let digits: Vec<u32> = s.chars().filter_map(|c| c.to_digit(10)).collect();
    if !(13..=19).contains(&digits.len()) {
        return false;
    }
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, d)| {
            if i % 2 == 1 {
                let x = d * 2;
                if x > 9 { x - 9 } else { x }
            } else {
                *d
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

fn replace(
    re: &Regex,
    text: String,
    count: &mut u32,
    with: impl Fn(&Captures<'_>) -> Option<String>,
) -> String {
    if !re.is_match(&text) {
        return text;
    }
    re.replace_all(&text, |c: &Captures<'_>| match with(c) {
        Some(s) => {
            *count += 1;
            s
        }
        None => c[0].to_string(),
    })
    .into_owned()
}

/// `text` with secrets replaced by [`REDACTED`], and how many were replaced. For a file that leaves the machine.
pub fn redact_secrets(text: &str) -> (String, u32) {
    match patterns() {
        Some(rules) => redact(rules, text, Use::Report),
        None => (NOT_CHECKED.into(), 1),
    }
}

/// `text` as a log may hold it. Never raw: without rules it is [`NOT_CHECKED`].
pub(crate) fn for_log(text: &str) -> Cow<'_, str> {
    for_log_by(patterns(), text)
}

fn for_log_by<'a>(rules: Option<&Patterns>, text: &'a str) -> Cow<'a, str> {
    match rules {
        None => NOT_CHECKED.into(),
        Some(rules) if !rules.hint.is_match(text) => text.into(),
        Some(rules) => mask_emails(&redact(rules, text, Use::Log).0).0.into(),
    }
}

fn redact(p: &Patterns, text: &str, goes_to: Use) -> (String, u32) {
    let mut n = 0;
    let mut out = text.to_string();
    let after_key =
        |c: &Captures<'_>| (!c[0].ends_with(REDACTED)).then(|| format!("{}{REDACTED}", &c[1]));
    // First what goes over several lines: any other rule could take away the line that it begins with.
    out = replace(&p.pem, out, &mut n, |_| Some(REDACTED.into()));
    out = replace(&p.address, out, &mut n, |c| {
        let rest = &c[2];
        let (Login::Until(at) | Login::Unclear(at)) = login_of(rest) else {
            return None;
        };
        (&rest[..at] != REDACTED).then(|| format!("{}{REDACTED}{}", &c[1], &rest[at..]))
    });
    // Before the names and their next word: the value of such a header has as many words as its scheme likes.
    let (masked, headers) = mask_sign_in(&out, REDACTED);
    (out, n) = (masked, n + headers);
    out = replace(&p.bearer, out, &mut n, |c| {
        let scheme = c.get(1).or(c.get(2)).map_or("", |m| m.as_str());
        Some(format!("{scheme}{REDACTED}"))
    });
    let (masked, named) = named::mask(&p.names, &out, goes_to);
    (out, n) = (masked, n + named);
    out = replace(&p.password_line, out, &mut n, |c| Some(c[1].to_string()));
    out = replace(&p.prefixed, out, &mut n, |_| Some(REDACTED.into()));
    out = replace(&p.connection, out, &mut n, after_key);
    out = replace(&p.jwt, out, &mut n, |_| Some(REDACTED.into()));
    if goes_to == Use::Report {
        out = replace(&p.long_hex, out, &mut n, |_| Some(REDACTED.into()));
        out = replace(&p.card, out, &mut n, |c| {
            luhn_ok(&c[0]).then(|| REDACTED.to_string())
        });
    }
    (out, n)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef01234567";

    /// What goes into a log and into a report, line by line: `HIDE` is where a secret stood. `None`: the same as in the log.
    const LINES: &[(&str, &str, Option<&str>)] = &[
        // Plain.
        ("token=abc123 other=1", "token=HIDE other=1", None),
        ("password=\"correct horse\" x", "password=\"HIDE\" x", None),
        ("password='it stays', x", "password='HIDE', x", None),
        ("password: correct horse", "password: HIDE", None),
        ("password=\"never closed", "password=\"HIDE", None),
        ("dbPassword = abc; x", "dbPassword = HIDE; x", None),
        (
            "token refresh failed",
            "token refresh failed",
            Some("token HIDE failed"),
        ),
        ("key=build-7 read", "key=build-7 read", None),
        (
            "read 812 of maxTokens=4096",
            "read 812 of maxTokens=4096",
            None,
        ),
        (
            "the auth failed, no pass left",
            "the auth failed, no pass left",
            None,
        ),
        ("hotkey pressed, 3 keys", "hotkey pressed, 3 keys", None),
        // JSON, and JSON as a text inside another.
        (
            r#"{"password":"hunter2","user":"x"}"#,
            r#"{"password":"HIDE","user":"x"}"#,
            None,
        ),
        (
            r#"{"password":"a\"b","user":"x"}"#,
            r#"{"password":"HIDE","user":"x"}"#,
            None,
        ),
        (
            r#"{\"password\":\"hunter2\",\"user\":\"x\"}"#,
            r#"{\"password\":\"HIDE\",\"user\":\"x\"}"#,
            None,
        ),
        (
            r#"{\"password\": \"a\\\"b\", \"user\": 1}"#,
            r#"{\"password\": \"HIDE\", \"user\": 1}"#,
            None,
        ),
        (
            r#"{\"password\":\"ends\\\\\",\"user\":1}"#,
            r#"{\"password\":\"HIDE\",\"user\":1}"#,
            None,
        ),
        (
            r#"{\\\"password\\\":\\\"hunter2\\\",\\\"user\\\":1}"#,
            r#"{\\\"password\\\":\\\"HIDE\\\",\\\"user\\\":1}"#,
            None,
        ),
        (
            r#"{"tokens":[1,2],"user":1}"#,
            r#"{"tokens":HIDE,"user":1}"#,
            None,
        ),
        (
            r#"{"token":["a","b"],"user":1}"#,
            r#"{"token":HIDE,"user":1}"#,
            None,
        ),
        (
            r#"{"token":{"v":"a}b"},"user":1}"#,
            r#"{"token":HIDE,"user":1}"#,
            None,
        ),
        // What `{:?}` writes of a structure and of a command.
        (
            r#"Login { token: Some("hunter2"), user: 1 }"#,
            r#"Login { token: HIDE, user: 1 }"#,
            None,
        ),
        (
            r#""tool" "--token" "hunter2" "-v""#,
            r#""tool" "--token" "HIDE" "-v""#,
            None,
        ),
        (
            r#"["--token", "hunter2", "-v"]"#,
            r#"["--token", "HIDE", "-v"]"#,
            None,
        ),
        (
            r#"[\"--token\", \"hunter2\", \"-v\"]"#,
            r#"[\"--token\", \"HIDE\", \"-v\"]"#,
            None,
        ),
        (
            r#""tool" "--token=hunter2" "-v""#,
            r#""tool" "--token=HIDE" "-v""#,
            None,
        ),
        // Other signs between a name and its value.
        (
            "password => \"hunter2\", x",
            "password => \"HIDE\", x",
            None,
        ),
        ("password := hunter2 x", "password := HIDE x", None),
        ("password == hunter2 x", "password == HIDE x", None),
        ("a[password]=hunter2 x", "a[password]=HIDE x", None),
        (
            r#"a["password"] = "hunter2" x"#,
            r#"a["password"] = "HIDE" x"#,
            None,
        ),
        (
            "at /x?password%3Dhunter2 x",
            "at /x?password%3DHIDE x",
            None,
        ),
        (
            "<user>x</user><password>hunt er2</password>",
            "<user>x</user><password>HIDE</password>",
            None,
        ),
        ("a Vec<Token> of 3", "a Vec<Token> of 3", None),
        // A value with a sign in it, without quotation marks and with them.
        ("password=hunt,er2 x", "password=HIDE x", None),
        ("password=hunt;er2 x", "password=HIDE x", None),
        ("token=hunt&er2 x", "token=HIDE x", None),
        ("password=hunt'er2 x", "password=HIDE x", None),
        ("password=hunter2,user=x", "password=HIDE,user=x", None),
        ("{password:hunter2,user:x}", "{password:HIDE,user:x}", None),
        ("password='hunt''er2' x", "password='HIDE' x", None),
        ("password='' x", "password='' x", None),
        ("password=\"hunt\ner2\" x", "password=\"HIDE\" x", None),
        ("password=\"hunter2\nx", "password=\"HIDE\nx", None),
        // A private key behind a name: over several lines, and in a text inside a text.
        (
            "private_key=PEM-BEGINS\nhunt\ner2\nPEM-ENDS x",
            "private_key=HIDE x",
            None,
        ),
        (
            "private_key=\"PEM-BEGINS\nhunt\ner2\nPEM-ENDS\" x",
            "private_key=\"HIDE\" x",
            None,
        ),
        (
            r#"{"private_key":"PEM-BEGINS\nhunt\nPEM-ENDS\n","x":1}"#,
            r#"{"private_key":"HIDE","x":1}"#,
            None,
        ),
        (
            "private_key: PEM-BEGINS\nhunt\ner2",
            "private_key: HIDE",
            None,
        ),
        // A flag.
        ("tool --token hunter2 -v", "tool --token HIDE -v", None),
        (
            "tool --token \"hunter 2\" -v",
            "tool --token \"HIDE\" -v",
            None,
        ),
        (
            "tool --api-key='hunter 2' -v",
            "tool --api-key='HIDE' -v",
            None,
        ),
        ("tool --storepass x -v", "tool --storepass HIDE -v", None),
        (
            "needs --token, and --user",
            "needs --token, and --user",
            None,
        ),
        // An address.
        (
            "GET https://me:hunter2@host/x",
            "GET https://HIDE@host/x",
            None,
        ),
        (
            "GET https://hunter2@host/x",
            "GET https://HIDE@host/x",
            None,
        ),
        // Without a user, and with a password that holds the sign of the end.
        (
            "to redis://:hunter2@host:6379",
            "to redis://HIDE@host:6379",
            None,
        ),
        (
            "GET https://me:hunt@er2@host/x",
            "GET https://HIDE@host/x",
            None,
        ),
        (
            "GET https://me:hunt/er2@host/x",
            "GET https://HIDE@host/x",
            None,
        ),
        (
            "GET https://me:hunter2%40host/x",
            "GET https://HIDE%40host/x",
            None,
        ),
        // Where a login ends isn't clear, so nothing in front of the sign stays.
        ("GET https://host:80/x?mail=a@b", "GET https://HIDE@b", None),
        (
            "GET https://host/x?token=a&page=2",
            "GET https://host/x?token=HIDE&page=2",
            None,
        ),
        (
            "GET https://host/x?sig=a&page=2",
            "GET https://host/x?sig=HIDE&page=2",
            None,
        ),
        (
            "GET https://host.example/x?mail=a@b",
            "GET https://host.example/x?mail=a@b",
            None,
        ),
        // A value that tells by itself what it is: no word of the quick look beside it.
        ("got AKIAIOSFODNN7EXAMPL1", "got HIDE", None),
        ("got ASIAIOSFODNN7EXAMPL1", "got HIDE", None),
        ("got sk-abcdefgh12345678", "got HIDE", None),
        ("got pmk_abcdefgh", "got HIDE", None),
        ("got pw_abcdefgh", "got HIDE", None),
        ("got ghp_abcdefghij0123456789", "got HIDE", None),
        ("got ghs_abcdefghij0123456789", "got HIDE", None),
        ("got eyJhbGciOiJI.eyJzdWIiOiIx.abc", "got HIDE", None),
        ("got Bearer abcdefgh", "got Bearer HIDE", None),
        ("got NTLM TlRMTVNTUAABAAAAB4II", "got NTLM HIDE", None),
        (
            "got Negotiate TlRMTVNTUAABAAAAB4II",
            "got Negotiate HIDE",
            None,
        ),
        (
            "SharedAccessSignature=sr;x",
            "SharedAccessSignature=HIDE;x",
            None,
        ),
        ("got PEM-BEGINS\nabc", "got HIDE", None),
        (
            "WWW-Authenticate: Invented a b",
            "WWW-Authenticate: HIDE",
            None,
        ),
        // What a log needs and a report doesn't.
        (
            "at 0123456789abcdef0123456789abcdef01234567",
            "at 0123456789abcdef0123456789abcdef01234567",
            Some("at HIDE"),
        ),
        (
            "size 4111111111111111",
            "size 4111111111111111",
            Some("size HIDE"),
        ),
    ];

    #[test]
    fn each_line_loses_its_secret_and_nothing_else() {
        for (line, log, report) in LINES {
            let shown = |want: &str| want.replace("HIDE", REDACTED);
            // Put together here, so that no search for real keys finds one in this file.
            let mark = |word| format!("-----{word} PRIVATE KEY-----");
            let line = &line
                .replace("PEM-BEGINS", &mark("BEGIN"))
                .replace("PEM-ENDS", &mark("END"));
            assert_eq!(for_log(line), shown(log), "log: {line}");
            assert_eq!(
                redact_secrets(line).0,
                shown(report.unwrap_or(log)),
                "report: {line}"
            );
        }
    }

    /// Names that say secret. Each stands alone in its line, so that the quick look has to know it.
    const SECRET_NAMES: &[&str] = &[
        "Token",
        "Password",
        "Passwd",
        "Passphrase",
        "Pwd",
        "Pw",
        "Pass",
        "Secret",
        "Credential",
        "Credentials",
        "ApiKey",
        "api_key",
        "x-access-key",
        "PrivateKey",
        "SessionKey",
        "Auth",
        "Authorization",
        "Cookie",
        "Set-Cookie",
        "WWW-Authenticate",
        "Otp",
        "Pat",
        "gitPat",
        "PatOfGit",
        "storepass",
        "SSH_AUTH_SOCK",
        "SCCACHE_REDIS",
        "GIT_CONFIG_COUNT",
    ];

    #[test]
    fn a_name_that_says_secret_says_it_in_a_field_and_in_a_text() {
        for name in SECRET_NAMES {
            assert!(is_secret_key(name), "{name}");
            let text = format!("{name}=hunter2");
            assert_eq!(for_log(&text), format!("{name}={REDACTED}"));
            assert_eq!(redact_secrets(&text).0, format!("{name}={REDACTED}"));
        }
        for name in [
            "Keys",
            "Keybinding",
            "Path",
            "Passed",
            "Author",
            "Count",
            "Signature",
        ] {
            assert!(!is_secret_key(name), "{name}");
        }
    }

    /// The quick look may say "look" too often, never too seldom.
    #[test]
    fn the_quick_look_sees_each_line_that_a_rule_would_change() {
        let rules = build().unwrap();
        let named = SECRET_NAMES.iter().map(|name| format!("{name}=hunter2"));
        let (mut changed, mut kept) = (0, 0);
        for line in LINES.iter().map(|l| l.0.to_string()).chain(named) {
            if redact(&rules, &line, Use::Log).0 == line {
                kept += 1;
                continue;
            }
            changed += 1;
            assert!(rules.hint.is_match(&line), "{line}");
        }
        assert!(changed > 60 && kept > 5, "{changed} changed, {kept} kept");
        for plain in ["Opened C:\\Path\\to\\file in 12 ms", "a hot path"] {
            assert!(!rules.hint.is_match(plain), "{plain}");
        }
    }

    #[test]
    fn pitcrews_cases_still_pass() {
        let cases = [
            (
                format!("register --token {TOKEN} --name x"),
                "register --token [redacted] --name x",
            ),
            (
                "token=abc123 other=1".to_string(),
                "token=[redacted] other=1",
            ),
            (
                r#"{"token": "abc", "name": "x"}"#.to_string(),
                r#"{"token": "[redacted]", "name": "x"}"#,
            ),
            (
                "Authorization: Bearer abc.def".to_string(),
                "Authorization: [redacted]",
            ),
            ("password: hunter2".to_string(), "password: [redacted]"),
            (format!("id {TOKEN} end"), "id [redacted] end"),
            (
                "jwt eyJhbGciOiJI.eyJzdWIiOiIx.SflKxwRJSMeKKF2Q".to_string(),
                "jwt [redacted]",
            ),
            (
                "https://user:pass@git.example.com/x".to_string(),
                "https://[redacted]@git.example.com/x",
            ),
        ];
        for (input, want) in cases {
            assert_eq!(redact_secrets(&input).0, want, "{input}");
        }
    }

    /// Regression (Pitwall B4 review): a Pitwall or MCP key right after a word character (URL-encoded in a query, glued to
    /// a name) kept its value, because the rule began at a word boundary.
    #[test]
    fn pitwall_and_mcp_keys_are_removed_wherever_they_start() {
        for (input, want) in [
            (
                "GET /x?key%3Dpw_Zk9Qx2LmZk9Qx2Lm HTTP/1.1",
                "GET /x?key%3D[redacted] HTTP/1.1",
            ),
            ("app_pw_Zk9Qx2LmZk9Qx2Lm", "app_[redacted]"),
            ("first line\npw_Zk9Qx2LmZk9Qx2Lm", "first line\n[redacted]"),
            ("mcp=pmk_Q2xpZW50S2V5Rm9y;", "mcp=[redacted];"),
            ("xpmk_Q2xpZW50S2V5Rm9y", "x[redacted]"),
        ] {
            assert_eq!(redact_secrets(input).0, want, "{input}");
        }
        // Too short to be a key: left as it is.
        assert_eq!(redact_secrets("a pw_short b").0, "a pw_short b");
    }

    #[test]
    fn debriefs_detectors_are_covered() {
        let (s, n) = redact_secrets("call with Bearer abcdefgh12345678 now");
        assert_eq!((s.as_str(), n), ("call with Bearer [redacted] now", 1));
        let (s, _) = redact_secrets("Server=x;AccountKey=abc123def456==;Other=1");
        assert_eq!(s, "Server=x;AccountKey=[redacted];Other=1");
        let (s, _) = redact_secrets("pwd=hunter2 and passwd: s3cret");
        assert_eq!(s, "pwd=[redacted] and passwd: [redacted]");
        // A card number passes Luhn; an order number of the same length does not.
        let (s, n) = redact_secrets("card 4111 1111 1111 1111 order 1234 5678 9012 3456");
        assert_eq!(s, "card [redacted] order 1234 5678 9012 3456");
        assert_eq!(n, 1);
        assert!(luhn_ok("4111111111111111") && !luhn_ok("4111111111111112") && !luhn_ok("123"));
    }

    #[test]
    fn sign_in_headers_are_removed_whole_whatever_the_scheme() {
        for (input, want, n) in [
            (
                "> Authorization: Negotiate YII+x/y==",
                "> Authorization: [redacted]",
                1,
            ),
            (
                "WWW-Authenticate: NTLM TlRMTVNT\nnext",
                "WWW-Authenticate: [redacted]\nnext",
                1,
            ),
            (
                "Authorization: Invented-7 one two",
                "Authorization: [redacted]",
                1,
            ),
            ("Cookie: a=1; b=2", "Cookie: [redacted]", 1),
            (
                r#"{"Authorization": "Digest a b", "x": 1}"#,
                "[redacted] (sign-in data and what stood beside it, 39 characters)",
                1,
            ),
            (
                "sent NTLM TlRMTVNTUAABAAAAB4II again",
                "sent NTLM [redacted] again",
                1,
            ),
        ] {
            assert_eq!(redact_secrets(input), (want.to_string(), n), "{input}");
        }
        let told = "Negotiate authentication failed, NTLM is off";
        assert_eq!(redact_secrets(told), (told.to_string(), 0));
    }

    #[test]
    fn ordinary_lines_are_kept() {
        let line = r#"time="2026-10-22T13:36:25+08:00" level=info msg="task started" job=build job_id=8288 run_id=5983"#;
        assert_eq!(redact_secrets(line), (line.to_string(), 0));
        assert_eq!(
            redact_secrets("work/bd9356900cdd427a").0,
            "work/bd9356900cdd427a",
            "short hashes stay"
        );
        assert_eq!(redact_secrets("").1, 0);
    }

    #[test]
    fn junk_never_panics() {
        for t in [
            "\u{0}",
            "token",
            "token=",
            "Bearer ",
            "https://:@",
            "eyJ..",
            "😀 token=😀",
            &"a".repeat(100_000),
        ] {
            let _ = redact_secrets(t);
        }
    }

    /// One line of each kind, as a report and as a log hold it.
    #[test]
    fn a_log_keeps_what_tells_the_fault() {
        let hash = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        // In two parts, so that no search for real keys finds one in this file.
        let header = format!("-----{} PRIVATE KEY-----\nabc", "BEGIN");
        let same = [
            ("password=x rest", "password=[redacted] rest"),
            ("password: hunter2", "password: [redacted]"),
            (r#"{"api_key":"abc"}"#, r#"{"api_key":"[redacted]"}"#),
            (
                r#"password="correct horse, 2" rest"#,
                r#"password="[redacted]" rest"#,
            ),
            (r#"pwd='a;b\"c' rest"#, "pwd='[redacted]' rest"),
            (
                r#"{"secret": "a\"b c", "n": 1}"#,
                r#"{"secret": "[redacted]", "n": 1}"#,
            ),
            ("run --token abc now", "run --token [redacted] now"),
            ("run --db-password abc", "run --db-password [redacted]"),
            ("Authorization: Basic dTpw", "Authorization: [redacted]"),
            (
                "call with Bearer abcdefgh12345678",
                "call with Bearer [redacted]",
            ),
            ("Passphrase=abc;", "Passphrase=[redacted];"),
            ("AccountKey=abc==;x=1", "AccountKey=[redacted];x=1"),
            // A value may hold such a sign. Only behind a name something new begins.
            ("AccountKey=abc==;x", "AccountKey=[redacted]"),
            ("GET https://u:p@h/x", "GET https://[redacted]@h/x"),
            ("jwt eyJhbGciOiJI.eyJzdWIiOiIx.SflKxw", "jwt [redacted]"),
            ("key pmk_Q2xpZW50S2V5", "key [redacted]"),
            (header.as_str(), "[redacted]"),
            ("pass=abc", "pass=[redacted]"),
            ("?sig=abc&x=1", "?sig=[redacted]&x=1"),
            ("the keyboard has 3 keys", "the keyboard has 3 keys"),
        ];
        for (line, want) in same {
            assert_eq!(redact_secrets(line).0, want);
            assert_eq!(for_log(line), want);
        }
        for (line, report) in [
            (
                "token refresh failed",
                "token [redacted] failed".to_string(),
            ),
            (
                &*format!("the key file has sha256 {hash}"),
                "the key file has sha256 [redacted]".into(),
            ),
            (
                "the key of order 4111 1111 1111 1111",
                "the key of order [redacted]".into(),
            ),
        ] {
            assert_eq!(redact_secrets(line).0, report);
            assert_eq!(for_log(line), line);
        }
    }

    #[test]
    fn a_value_is_counted_once() {
        assert_eq!(redact_secrets(r#"token="a" pw=b password: c"#).1, 3);
    }

    #[test]
    fn without_rules_no_text_is_written() {
        assert_eq!(for_log_by(None, "harmless"), NOT_CHECKED);
        build().unwrap();
    }
}
