//! The privacy guard for anything headed to the web (search queries, browser actions). A search query is built by
//! the ENGINE from an intent (exception type, error code, a message pattern, a product), then redacted. Redaction removes hostnames, addresses, e-mails, user names, file paths, GUIDs, URLs, tokens,
//! keys and long numbers, and the result is capped in length. Everything that survives is generic enough
//! to type into a search box.

use super::leaving::LeakReport;
use debrief_collect::{RedactConfig, Redactor};
use regex::Regex;
use serde::Deserialize;
use std::ops::Range;
use std::sync::OnceLock;

pub const MAX_QUERY_CHARS: usize = 200;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct QueryIntent {
    pub exception_type: Option<String>,
    pub error_code: Option<String>,
    /// A message pattern id from the `patterns` tool; the engine looks the template up itself.
    pub pattern_id: Option<usize>,
    pub product: Option<String>,
    pub free_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafeQuery {
    /// Empty when only sentences of the logs were in the text: then there is `with_sentences`.
    pub query: String,
    /// What was removed, for the approval dialog ("2 file paths"; a sentence of the logs with its words).
    pub removed: Vec<String>,
    /// The search text with the sentences that stand in the logs, which the user can let go this once.
    pub with_sentences: Option<String>,
    /// Names from the logs may still stand in the text: why that couldn't be checked.
    pub not_checked: Option<String>,
}

struct Rules {
    url: Regex,
    guid: Regex,
    ipv4: Regex,
    ipv6_full: Regex,
    ipv6_short: Regex,
    win_path: Regex,
    unc: Regex,
    domain_user: Regex,
    unix_path: Regex,
    unix_file: Regex,
    user_kv: Regex,
    hostname: Regex,
    long_number: Regex,
    long_hex: Regex,
    long_token: Regex,
    email: Regex,
    placeholder: Regex,
    template_hole: Regex,
}

fn re(p: &str) -> Regex {
    Regex::new(p).unwrap_or_else(|e| unreachable!("static pattern {p}: {e}"))
}

fn rules() -> &'static Rules {
    static R: OnceLock<Rules> = OnceLock::new();
    R.get_or_init(|| Rules {
        url: re(r#"(?i)\b(?:https?|ftp|file|ldap|smb|jdbc:[a-z]+)://[^\s"'<>]+|\bwww\.[^\s"'<>]+"#),
        guid: re(r"(?i)\{?\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b\}?"),
        ipv4: re(r"\b(?:\d{1,3}\.){3}\d{1,3}(?::\d{1,5})?\b"),
        ipv6_full: re(r"(?i)\b(?:[0-9a-f]{1,4}:){7}[0-9a-f]{1,4}\b"),
        ipv6_short: re(r"(?i)(?:[0-9a-f]{1,4}:){1,6}:(?:[0-9a-f]{1,4}(?::[0-9a-f]{1,4}){0,5})?(?:%\w+)?|::[0-9a-f]{1,4}(?::[0-9a-f]{1,4}){0,6}"),
        win_path: re(r#"(?i)\b[a-z]:\\[^\s"'<>|*?]*"#),
        unc: re(r#"\\\\[\w.$-]+(?:\\[^\s"'<>|*?]*)?"#),
        domain_user: re(r"\b[A-Za-z][\w-]{1,30}\\[A-Za-z][\w.$-]{0,40}\b"),
        unix_path: re(r#"(^|[\s"'(=:,\[])((?:~|\.{1,2})?(?:/[\w.\-+@%~$]+){2,}/?)"#),
        unix_file: re(r#"(^|[\s"'(=:,\[])(/[\w\-]+\.[A-Za-z0-9]{1,6})\b"#),
        user_kv: re(r"(?i)\b(?:user(?:name)?|login|account|uid|owner|usr|userid)\s*[=:]\s*\S+"),
        hostname: re(r"\b[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?)*\.(?:com|net|org|io|dev|local|internal|corp|lan|intranet|home|cloud|co|edu|gov|info|biz|app|us|uk|de|fr|cn|ru|jp|in|au)\b"),
        long_number: re(r"\b\d{7,}\b"),
        long_hex: re(r"\b(?:0[xX])?[0-9a-fA-F]{17,}\b"),
        long_token: re(r"\b[A-Za-z0-9+/_=-]{32,}\b"),
        email: re(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}\b|@[A-Za-z0-9_-]{3,}\b"),
        placeholder: re(r"\[(?:REDACTED|email|ipv4|ipv6)\](?::\d{1,5})?|\bBearer\s*\[REDACTED\]"),
        template_hole: re(r"<\*>|\{\d*\}|%[sd]"),
    })
}

/// Redacts free text. Returns the cleaned text and what was removed.
pub fn redact(text: &str) -> (String, Vec<String>) {
    let (s, removed) = redact_parts(text);
    let s = rules().placeholder.replace_all(&s, " ").replace('@', " ");
    let cleaned = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned = cleaned
        .trim_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ':' | '=' | '-'))
        .to_string();
    (cleaned, removed)
}

/// Redacts text that keeps its shape (web page text, code): line breaks, indentation and punctuation stay;
/// only what is removed collapses into one space.
pub fn redact_text(text: &str) -> (String, Vec<String>) {
    let (s, removed) = redact_parts(text);
    let s = rules().placeholder.replace_all(&s, " ");
    let lines: Vec<String> = s
        .lines()
        .map(|line| {
            let body = line.trim_start();
            let indent = &line[..line.len() - body.len()];
            let mut out = String::with_capacity(line.len());
            out.push_str(indent);
            let mut space = false;
            for c in body.chars() {
                if c == ' ' {
                    space = true;
                    continue;
                }
                if space && !out.ends_with(' ') && out.len() > indent.len() {
                    out.push(' ');
                }
                space = false;
                out.push(c);
            }
            out
        })
        .collect();
    (lines.join("\n"), removed)
}

/// Where `text` holds something that is private by its form, each with what it is. The secrets are found by the same rules that protect
/// diagnostic bundles.
pub(super) fn private_ranges(text: &str) -> Vec<(Range<usize>, &'static str)> {
    let r = rules();
    let mut out: Vec<(Range<usize>, &'static str)> = Vec::new();
    let plain: [(&Regex, &'static str); 13] = [
        (&r.placeholder, "masked values"),
        (&r.url, "URLs"),
        (&r.email, "e-mail addresses"),
        (&r.guid, "GUIDs"),
        (&r.win_path, "file paths"),
        (&r.unc, "file paths"),
        (&r.domain_user, "user names"),
        (&r.user_kv, "user names"),
        (&r.ipv4, "IP addresses"),
        (&r.ipv6_full, "IP addresses"),
        (&r.long_hex, "keys and hashes"),
        (&r.long_token, "keys and hashes"),
        (&r.long_number, "long numbers"),
    ];
    for (re, kind) in plain {
        out.extend(re.find_iter(text).map(|m| (m.range(), kind)));
    }
    for re in [&r.unix_path, &r.unix_file] {
        out.extend(re.captures_iter(text).filter_map(|c| c.get(2)).map(|m| (m.range(), "file paths")));
    }
    // "::" alone, or letters only such as "std::add", is code, not an address.
    let short = r
        .ipv6_short
        .find_iter(text)
        .filter(|m| m.as_str().contains(|c: char| c.is_ascii_digit()));
    out.extend(short.map(|m| (m.range(), "IP addresses")));
    out.extend(
        r.hostname
            .find_iter(text)
            .filter(|m| is_host(text, m))
            .map(|m| (m.range(), "host names")),
    );
    // After the others: they say more about the same letters.
    out.extend(secrets().find(text).into_iter().map(|range| (range, "secrets")));
    out
}

/// Whether a dotted name with the ending of a host is one.
fn is_host(text: &str, found: &regex::Match) -> bool {
    let mut next = text[found.end()..].chars();
    // Part of a longer dotted name (java.net.SocketException): not a host.
    if next.next() == Some('.') && next.next().is_some_and(char::is_alphanumeric) {
        return false;
    }
    // Dotted type names (System.Net) are PascalCase; hosts are lower case or have several labels.
    found.as_str().split('.').count() >= 3 || !found.as_str().contains(|c: char| c.is_ascii_uppercase())
}

fn secrets() -> &'static Redactor {
    static R: OnceLock<Redactor> = OnceLock::new();
    // The built-in rules are constants that tests compile.
    R.get_or_init(|| Redactor::new(&RedactConfig::default()).unwrap_or_else(|e| unreachable!("the built-in rules: {e}")))
}

/// `text` with one space for each private part, and what was taken out.
fn redact_parts(text: &str) -> (String, Vec<String>) {
    let mut found = private_ranges(text);
    found.retain(|(range, _)| !range.is_empty());
    found.sort_by_key(|(range, _)| (range.start, std::cmp::Reverse(range.end)));
    let mut out = String::with_capacity(text.len());
    let mut counts: Vec<(&'static str, usize)> = Vec::new();
    let mut at = 0;
    for (range, kind) in found {
        if range.start >= at {
            out.push_str(&text[at..range.start]);
            out.push(' ');
            match counts.iter_mut().find(|(k, _)| *k == kind) {
                Some((_, n)) => *n += 1,
                None => counts.push((kind, 1)),
            }
        }
        at = at.max(range.end);
    }
    out.push_str(&text[at..]);
    (out, counts.into_iter().map(|(kind, n)| format!("{n} {kind}")).collect())
}

fn cap(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max).collect();
    match cut.rfind(' ') {
        Some(i) if i > max / 2 => cut[..i].to_string(),
        _ => cut,
    }
}

/// Whether `name` stands in a namespace of a framework that everybody knows.
pub(super) fn is_public_name(name: &str) -> bool {
    const OPEN: &[&str] = &[
        "System.",
        "Microsoft.",
        "Windows.",
        "java.",
        "javax.",
        "jakarta.",
        "org.apache.",
        "org.springframework.",
        "com.microsoft.",
        "com.sun.",
        "sun.",
        "Newtonsoft.",
        "Npgsql.",
        "MySql.",
        "Oracle.",
        "Grpc.",
        "Azure.",
    ];
    OPEN.iter().any(|p| name.starts_with(p))
}

/// Framework types are public knowledge; anything else is reduced to its last segment (a company or
/// product namespace could identify the user).
pub fn public_type_name(t: &str) -> String {
    let t: String = t
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '`' | '+'))
        .take(160)
        .collect();
    if is_public_name(&t) {
        t
    } else {
        t.rsplit('.').find(|s| !s.is_empty()).unwrap_or("").to_string()
    }
}

/// The longest text of a part of an intent that is read.
const MAX_PART_CHARS: usize = 2_000;

/// Builds a search text from `intent` and lets [`super::read`] say what of it may leave. `resolve_template` maps a pattern id to the
/// engine's message template (variable parts are already `<*>`); `guard` reads one text.
pub fn compose_query(
    intent: &QueryIntent,
    resolve_template: &dyn Fn(usize) -> Option<String>,
    guard: &dyn Fn(&str) -> LeakReport,
) -> Result<SafeQuery, String> {
    fn given(s: &Option<String>) -> Option<&str> {
        s.as_deref().map(str::trim).filter(|s| !s.is_empty())
    }
    // An "exception type" that is really a sentence or a path is read as free text, not as a type name.
    let is_type = |t: &str| {
        t.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '`' | '+' | '<' | '>'))
    };
    let (type_name, spoken) = match given(&intent.exception_type) {
        Some(t) if is_type(t) => (Some(public_type_name(t)), None),
        other => (None, other),
    };
    let template = intent.pattern_id.and_then(resolve_template);
    let parts: Vec<String> = [
        given(&intent.product).map(str::to_string),
        type_name,
        given(&intent.error_code).map(str::to_string),
        template,
        given(&intent.free_text).or(spoken).map(str::to_string),
    ]
    .into_iter()
    .flatten()
    .map(|part| rules().template_hole.replace_all(&cap(&part, MAX_PART_CHARS), " ").into_owned())
    .collect();
    // One reading of the whole, so nothing that the logs know can hide in a part that isn't looked at.
    SafeQuery::of(&guard(&parts.join(" ")))
}

impl SafeQuery {
    /// The search text that is left of a read text: its harmless parts, at most [`MAX_QUERY_CHARS`] characters.
    pub fn of(report: &LeakReport) -> Result<SafeQuery, String> {
        let query = cap(&report.leaving(), MAX_QUERY_CHARS);
        let with_sentences = report.leaving_with_sentences().map(|text| cap(&text, MAX_QUERY_CHARS));
        if query.is_empty() && with_sentences.is_none() {
            return Err("nothing was left to search for after removing private details".into());
        }
        Ok(SafeQuery {
            query,
            removed: report.left_out(),
            with_sentences,
            not_checked: report.not_checked().map(str::to_string),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::guard;
    use super::*;
    use proptest::prelude::*;

    fn clean(s: &str) -> String {
        redact(s).0
    }

    #[test]
    fn removes_each_kind_of_private_detail() {
        let cases: &[(&str, &[&str])] = &[
            ("failed for alice@contoso.com now", &["alice", "contoso"]),
            ("connect to 10.20.30.40:8080 failed", &["10.20", "8080"]),
            ("connect to fe80::1ff:fe23:4567:890a failed", &["fe80", "890a"]),
            ("peer 2001:0db8:85a3:0000:0000:8a2e:0370:7334 reset", &["2001", "7334"]),
            ("peer ::1 refused", &["::1"]),
            ("session 3f2504e0-4f89-11d3-9a0c-0305e82c3301 expired", &["3f2504e0"]),
            ("id {3F2504E0-4F89-11D3-9A0C-0305E82C3301} gone", &["3F2504E0"]),
            (
                "cannot open C:\\Users\\jdoe\\Documents\\secret plan.docx",
                &["jdoe", "Documents", "C:\\"],
            ),
            (
                "cannot open \\\\fileserver01\\share\\hr\\salaries.xlsx",
                &["fileserver01", "salaries"],
            ),
            ("cannot open /home/jdoe/.ssh/id_rsa today", &["jdoe", "id_rsa"]),
            ("cannot read /etc/passwd", &["passwd"]),
            ("cannot read /var/log/app.log", &["app.log"]),
            ("logon CORP\\jdoe failed", &["jdoe", "CORP"]),
            ("user=jdoe password=hunter2 failed", &["jdoe", "hunter2"]),
            ("username: bob.smith rejected", &["bob.smith"]),
            (
                "GET https://api.contoso.com/v1/orders?token=abc123&x=1 returned 500",
                &["contoso", "token", "orders"],
            ),
            ("lookup db01.prod.contoso.corp timed out", &["db01", "contoso"]),
            (
                "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abcdefghijk",
                &["eyJ"],
            ),
            ("api_key=sk_live_abcdef1234567890abcdef", &["sk_live"]),
            (
                "secret blob 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08 end",
                &["9f86d081"],
            ),
            ("account 12345678901 locked", &["12345678901"]),
            ("token QWxhZGRpbjpvcGVuIHNlc2FtZQQWxhZGRpbjpvcGVuIHNlc2FtZQ used", &["QWxhZGRpbjp"]),
            ("card 4111 1111 1111 1111 declined", &["4111"]),
            ("Server=tcp:db;Password=Sup3rS3cret!;User ID=sa", &["Sup3rS3cret"]),
        ];
        for (input, banned) in cases {
            let (out, removed) = redact(input);
            for b in *banned {
                assert!(!out.contains(b), "{input:?} -> {out:?} still has {b:?}");
            }
            assert!(!removed.is_empty(), "{input:?} reported nothing removed");
        }
    }

    #[test]
    fn keeps_what_is_useful_for_a_search() {
        assert_eq!(
            clean("System.Net.Sockets.SocketException 0x80072746 connection reset"),
            "System.Net.Sockets.SocketException 0x80072746 connection reset"
        );
        assert_eq!(
            clean("java.net.SocketTimeoutException: Read timed out"),
            "java.net.SocketTimeoutException: Read timed out"
        );
        assert_eq!(
            clean("ERROR_ACCESS_DENIED (5) opening the registry key"),
            "ERROR_ACCESS_DENIED (5) opening the registry key"
        );
        assert_eq!(clean("CS0103 name does not exist"), "CS0103 name does not exist");
        assert_eq!(clean("std::add failed at 12:30:45"), "std::add failed at 12:30:45");
        assert_eq!(clean("TCP/IP and/or DNS failure"), "TCP/IP and/or DNS failure");
        assert_eq!(
            clean("Value cannot be null. (Parameter 'connectionString')"),
            "Value cannot be null. (Parameter 'connectionString')"
        );
    }

    #[test]
    fn empty_and_junk_inputs() {
        assert_eq!(redact("").0, "");
        assert_eq!(redact("   \n\t ").0, "");
        assert_eq!(redact("[REDACTED] [email] Bearer [REDACTED]").0, "");
    }

    #[test]
    fn type_names_keep_only_public_namespaces() {
        assert_eq!(
            public_type_name("System.Data.SqlClient.SqlException"),
            "System.Data.SqlClient.SqlException"
        );
        assert_eq!(
            public_type_name("Contoso.Billing.InvoiceTimeoutException"),
            "InvoiceTimeoutException"
        );
        assert_eq!(public_type_name("java.lang.OutOfMemoryError"), "java.lang.OutOfMemoryError");
        assert_eq!(
            public_type_name("Bad Type!<script>"),
            "Bad Type!<script>"
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect::<String>()
        );
        assert_eq!(public_type_name(""), "");
    }

    fn no_templates(_: usize) -> Option<String> {
        None
    }

    fn composed<const N: usize>(intent: QueryIntent, known: [&'static str; N]) -> Result<SafeQuery, String> {
        let template = |id: usize| (id == 7).then(|| "Failed to connect <*> for order <*> after <*> seconds".to_string());
        compose_query(&intent, &template, &guard(known))
    }

    #[test]
    fn the_query_is_composed_from_the_intent_parts_in_a_fixed_order() {
        let q = composed(
            QueryIntent {
                exception_type: Some("Contoso.Billing.ConnectionTimeoutException".into()),
                error_code: Some("0x80072EE2".into()),
                pattern_id: Some(7),
                product: Some("nginx WEB02".into()),
                free_text: Some("on server db01.prod.contoso.corp for user=jdoe".into()),
            },
            ["WEB02"],
        )
        .unwrap();
        assert_eq!(
            q.query,
            "nginx ConnectionTimeoutException 0x80072EE2 Failed to connect for order after seconds on server for"
        );
        assert_eq!(q.removed, ["1 names from your logs", "1 host names", "1 user names"]);
    }

    #[test]
    fn whatever_field_a_name_stands_in_it_stays() {
        for intent in [
            QueryIntent {
                error_code: Some("SRV1234".into()),
                ..Default::default()
            },
            QueryIntent {
                exception_type: Some("SRV1234".into()),
                ..Default::default()
            },
            QueryIntent {
                product: Some("SRV1234".into()),
                ..Default::default()
            },
            QueryIntent {
                free_text: Some("SRV1234".into()),
                ..Default::default()
            },
        ] {
            assert!(composed(intent.clone(), ["SRV1234"]).is_err(), "a name of the logs: {intent:?}");
            assert!(composed(intent.clone(), []).is_err(), "not known: {intent:?}");
        }
        assert!(composed(QueryIntent::default(), []).is_err());
    }

    #[test]
    fn a_path_or_a_sentence_in_the_exception_field_is_free_text() {
        let q = composed(
            QueryIntent {
                exception_type: Some("Could not open file at C:\\apps\\erp.dll".into()),
                ..Default::default()
            },
            [],
        )
        .unwrap();
        assert_eq!(q.query, "Could not open file at");
        // When both are given, the real free text wins.
        let q = composed(
            QueryIntent {
                exception_type: Some("two words".into()),
                free_text: Some("timeout".into()),
                ..Default::default()
            },
            [],
        )
        .unwrap();
        assert_eq!(q.query, "timeout");
    }

    #[test]
    fn queries_are_capped_on_word_boundaries() {
        let q = composed(
            QueryIntent {
                free_text: Some("timeout while reading ".repeat(40)),
                ..Default::default()
            },
            [],
        )
        .unwrap();
        assert!(q.query.chars().count() <= MAX_QUERY_CHARS && !q.query.ends_with("whil"), "{q:?}");
    }

    #[test]
    fn page_text_keeps_its_shape() {
        let (t, removed) = redact_text("Mail alice@contoso.com now;\n    ip = 10.20.30.40; port 80\n\n- item");
        assert_eq!(t, "Mail now;\n    ip = ; port 80\n\n- item");
        assert_eq!(removed, ["1 e-mail addresses", "1 IP addresses"]);
    }

    proptest! {
        #[test]
        fn redaction_never_panics_and_never_leaks_structured_pii(
            pre in "[a-zA-Z ]{0,20}",
            user in "[a-z]{3,10}",
            host in "[a-z]{3,10}",
            a in 1u8..255, b in 0u8..255, c in 0u8..255, d in 1u8..255,
            tail in "\\PC{0,40}",
        ) {
            let text = format!("{pre} mail {user}@{host}.com ip {a}.{b}.{c}.{d} path C:\\Users\\{user}\\f.txt unix /home/{user}/x.log host {host}.corp.com {tail}");
            let (out, _) = redact(&text);
            let at = format!("{}@", user);
            prop_assert!(!out.contains(&at));
            let ip = format!("{}.{}.{}.{}", a, b, c, d);
            prop_assert!(!out.contains(&ip));
            prop_assert!(!out.contains("C:\\Users"));
            prop_assert!(!out.contains("/home/"));
            let fq = format!("{}.corp.com", host);
            prop_assert!(!out.contains(&fq));
        }

        #[test]
        fn composed_queries_respect_the_cap(
            et in "\\PC{0,300}", code in "\\PC{0,30}", prod in "\\PC{0,100}", free in "\\PC{0,500}",
        ) {
            let intent = QueryIntent { exception_type: Some(et), error_code: Some(code), product: Some(prod), free_text: Some(free), pattern_id: None };
            if let Ok(q) = compose_query(&intent, &no_templates, &guard([])) {
                prop_assert!(q.query.chars().count() <= MAX_QUERY_CHARS);
                prop_assert!(!q.query.contains('@'));
            }
        }
    }
}
