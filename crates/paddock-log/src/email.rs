//! E-mail addresses in a text. One rule, for the log and for a report.

use regex::Regex;
use std::sync::OnceLock;

/// What replaces an address.
pub const EMAIL: &str = "<email>";

/// A name, `@` and a host whose last part begins with a letter, so `tool@1.2.3` is none. What follows a colon belongs to it
/// (`me@files.example:work/x`).
const ADDRESS: &str = r#"[^\s"'<>,;()@/=:\[\]]+@[\p{L}\p{N}-]+(?:\.[\p{L}\p{N}-]+)*\.\p{L}[\p{L}\p{N}-]*(?::[^\s"'<>,;()]+)?"#;

/// `text` with its e-mail addresses replaced by [`EMAIL`], and how many were replaced.
pub fn mask_emails(text: &str) -> (String, u32) {
    static RULE: OnceLock<Option<Regex>> = OnceLock::new();
    if !text.contains('@') {
        return (text.into(), 0);
    }
    // conformance: dropped-error — the pattern is a constant, and every test of an address fails without it
    let Some(rule) = RULE.get_or_init(|| Regex::new(ADDRESS).ok()) else {
        return (crate::secrets::NOT_CHECKED.into(), 1);
    };
    let count = rule.find_iter(text).count();
    (rule.replace_all(text, EMAIL).into_owned(), count as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_goes_and_what_looks_like_one_stays() {
        for (text, want) in [
            ("write to alex@example.com.", "write to <email>."),
            ("(Ärger.x@mail.exämple.de)", "(<email>)"),
            ("a@b.example,c@d.example", "<email>,<email>"),
            ("a@b.example/c@d.example", "<email>/<email>"),
            ("git@files.example:work/x y", "<email> y"),
            ("user=alex@example.com: no", "user=<email>: no"),
            (
                "at https://[redacted]@host.example/x",
                "at https://[redacted]@host.example/x",
            ),
            ("tool@1.2.3 and @scope/x", "tool@1.2.3 and @scope/x"),
            ("at me@home", "at me@home"),
        ] {
            assert_eq!(mask_emails(text).0, want, "{text}");
        }
    }
    #[test]
    fn the_log_holds_none() {
        let line = crate::secrets::for_log("sent to alex@example.com");
        assert_eq!(line, "sent to <email>");
    }
}
