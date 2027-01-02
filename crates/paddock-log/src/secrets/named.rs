//! Values behind a name that says secret: `token=abc`, `"password": "x"`, `--api-key "a b"`. Whether a name says so is decided in one place,
//! [`is_secret_key`], for the fields of a log line and for the words of a text.

use super::{REDACTED, Use};
use paddock_env::secret_names::says_secret;
use regex::Regex;

/// Whether `key` names a secret whatever it contains: `ApiKey`, `serviceKey`, `Token`, `Passphrase`, `Authorization`, ... (but not `Keys` or
/// `Keybinding`, which name things). In doubt it does: the log shows `***`, and the developer gives the property another name.
pub fn is_secret_key(key: &str) -> bool {
    let low = key.to_ascii_lowercase();
    says_secret(key)
        || paddock_env::secret_names::is_sign_in_header(key)
        || low.ends_with("key")
        || ["_key", "apikey", "passwd", "cookie", "authorization"]
            .iter()
            .any(|part| low.contains(part))
}

/// Whether `key` names a signature. A log keeps one that is a field of its own; an address or a report loses it, for `&sig=` opens a door.
pub fn is_signature_key(key: &str) -> bool {
    ["sig", "signature"]
        .iter()
        .any(|k| key.eq_ignore_ascii_case(k))
}

/// What stands between a name and its value.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Behind {
    /// `=` or `:`.
    Sign,
    /// The name is a flag (`--token x`), and only spaces or a comma stand there.
    Flag,
    /// Only spaces: a sentence has such words too.
    Space,
}

/// A name, its quotation mark, and then a sign, the end of a tag, or a comma or spaces. The sign may be `=>` or `:=`, stand behind the bracket
/// of `a["password"]`, or be written for an address (`%3D`).
pub(super) const NAME: &str =
    r#"([A-Za-z](?:[\w.-]*\w)?)(\\*["'])?(?:(\]?\s*(?:[:=]+>?|%3[DdAa])\s*)|(>)|(\s*,\s*|\s+))"#;

/// Whether the value behind `name` goes.
fn goes(name: &str, behind: Behind, goes_to: Use) -> bool {
    let low = name.to_ascii_lowercase();
    match behind {
        Behind::Flag => is_secret_key(name),
        // "Key" alone is the key of a registry, a cache or a list more often than a secret.
        Behind::Sign => low != "key" && (is_signature_key(name) || is_secret_key(name)),
        Behind::Space => {
            let a_key_that_opens = ["api", "access", "private", "session"]
                .iter()
                .any(|kind| low.contains(kind));
            goes_to == Use::Report
                && !["auth", "pass", "pat"].contains(&low.as_str())
                && !low.ends_with('s')
                && (!low.ends_with("key") || a_key_that_opens)
                // Only when the last word says it: `token_count 5` is no token.
                && name.rsplit(['-', '_', '.']).next().is_some_and(is_secret_key)
        }
    }
}

/// `text` without these values, and how many went.
pub(super) fn mask(names: &Regex, text: &str, goes_to: Use) -> (String, u32) {
    let (mut out, mut count, mut kept, mut at) = (String::with_capacity(text.len()), 0, 0, 0);
    while let Some(found) = names.captures_at(text, at) {
        let (Some(all), Some(name)) = (found.get(0), found.get(1)) else {
            break;
        };
        at = name.end();
        // `<password>x</password>`. What only looks like a tag, such as `Vec<Token>`, is never closed.
        let tag = found
            .get(4)
            .map(|_| closing_tag(text, name.start(), name.as_str(), all.end()));
        if tag == Some(None) {
            continue;
        }
        let behind = match found.get(3).or(found.get(4)) {
            Some(_) => Behind::Sign,
            None if is_flag(&text[..name.start()]) => Behind::Flag,
            None => Behind::Space,
        };
        // A comma leads to a value only in a list: `["--token", "x"]`.
        let comma = found.get(5).is_some_and(|m| m.as_str().contains(','));
        let in_a_list = behind == Behind::Flag && found.get(2).is_some();
        if comma && !in_a_list || !goes(name.as_str(), behind, goes_to) {
            continue;
        }
        let (from, to) = match tag.flatten() {
            Some(length) => (0, length),
            None => value(&text[all.end()..]),
        };
        let (from, to) = (all.end() + from, all.end() + to);
        let value = &text[from..to];
        // How many tokens a model read is no secret.
        let counted = name.as_str().to_ascii_lowercase().ends_with("tokens")
            && value.bytes().all(|b| b.is_ascii_digit());
        if value.is_empty() || value == REDACTED || counted {
            continue;
        }
        out.push_str(&text[kept..from]);
        out.push_str(REDACTED);
        count += 1;
        (kept, at) = (to, to);
    }
    out.push_str(&text[kept..]);
    (out, count)
}

/// Whether what stands before a name makes it a flag: dashes that belong to no word.
fn is_flag(before: &str) -> bool {
    let word = before.trim_end_matches('-');
    word.len() < before.len() && !word.ends_with(|c: char| c.is_alphanumeric() || c == '_')
}

/// How long the value of a tag is whose name begins at `name_at` and which ends at `from`. `None`: it isn't a tag.
fn closing_tag(text: &str, name_at: usize, name: &str, from: usize) -> Option<usize> {
    let is_open = text[..name_at].ends_with('<');
    // Only the next end is looked at: a value has no tags in it.
    let length = is_open.then(|| text[from..].find("</")).flatten()?;
    text[from + length + 2..]
        .starts_with(name)
        .then_some(length)
}

/// Where the value that `text` begins with begins and ends: without its quotation marks, and up to the end of the line when they aren't closed.
fn value(text: &str) -> (usize, usize) {
    if let Some((from, to, _)) = quoted(text) {
        return (from, to);
    }
    let word = |from: usize| from + end_of_word(&text[from..]);
    let mut to = word(0);
    // `Bearer abc`: the first word only says how the second one is meant.
    let schemes = ["bearer", "token", "basic"];
    if schemes.iter().any(|s| text[..to].eq_ignore_ascii_case(s)) {
        let next = text.len() - text[to..].trim_start_matches([' ', '\t']).len();
        to = if next > to { to.max(word(next)) } else { to };
    }
    // `Some("abc")`, `["a", "b"]`, `{"value": "a"}`: all of it.
    let wrapped = text.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_');
    if wrapped.starts_with(['(', '[', '{']) && !text.starts_with(REDACTED) {
        to = to.max(closed(text));
    }
    // A backslash in front of a quotation mark belongs to the mark.
    if text[to..].starts_with(['"', '\'']) {
        to = text[..to].trim_end_matches('\\').len();
    }
    (0, to)
}

/// Where a value without quotation marks ends: at a space, or at a sign behind which something new begins. `ab,cd` is one value, and of
/// `ab, cd` and `ab&page=2` it is the first part.
fn end_of_word(text: &str) -> usize {
    let ends = |at: usize, sign: char| {
        let rest = &text[at + sign.len_utf8()..];
        let word =
            rest.trim_start_matches(|c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
        let another = word.len() < rest.len()
            && (word.starts_with('=') || sign == ',' && word.starts_with(':'));
        another || !rest.starts_with(|c: char| c.is_alphanumeric())
    };
    let mut signs = text.char_indices();
    signs
        .find(|(at, c)| {
            c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | '&') && ends(*at, *c)
        })
        .map_or(text.len(), |(at, _)| at)
}

/// So far behind the end of its line the closing mark of a value is looked for.
const LONG_VALUE: usize = 16 * 1024;

/// A value in quotation marks: where it begins, where it ends, and where the text goes on. In a text inside another one the marks have
/// backslashes before them, and a mark that belongs to the value has more of them, or stands there twice. When no mark closes it, it ends with
/// its line.
fn quoted(text: &str) -> Option<(usize, usize, usize)> {
    let slashes = text.len() - text.trim_start_matches('\\').len();
    let mark = text[slashes..]
        .chars()
        .next()
        .filter(|c| matches!(c, '"' | '\''))?;
    let from = slashes + 1;
    let line = from + text[from..].find(['\n', '\r']).unwrap_or(text.len() - from);
    let (mut run, mut twice) = (0, false);
    for (at, c) in text[from..].char_indices() {
        if from + at > line + LONG_VALUE {
            break;
        }
        if c == mark && !twice && run % (2 * (slashes + 1)) == slashes {
            twice = slashes == 0 && text[from + at + 1..].starts_with(mark);
            if !twice {
                return Some((from, from + at - slashes, from + at + 1));
            }
            continue;
        }
        twice = false;
        run = if c == '\\' { run + 1 } else { 0 };
    }
    Some((from, line, line))
}

/// Where the first bracket of `text` is closed, or the line ends. Brackets in quotation marks don't count.
fn closed(text: &str) -> usize {
    let (mut depth, mut at) = (0_u32, 0);
    while let Some(c) = text[at..].chars().next() {
        if let Some((_, _, on)) = quoted(&text[at..]) {
            at += on;
            continue;
        }
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' if depth == 1 => return at + 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            '\n' | '\r' => return at,
            _ => {}
        }
        at += c.len_utf8();
    }
    text.len()
}
