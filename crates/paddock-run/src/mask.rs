//! Secrets never reach a record or a log. Here are the values this machine knows ([`Secrets`]) and the shapes of well-known tokens, found
//! wherever they stand in a command's output ([`StreamMask`]). What may be kept of a command line is [`crate::safe`]'s.

use aho_corasick::AhoCorasick;
use paddock_env::secret_names::is_secret_name;
use paddock_env::{There, there};
use std::ffi::OsString;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

/// Whether `run` (a stretch of `[A-Za-z0-9_-]`) is a well-known token shape: GitHub (`ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`,
/// `github_pat_`), GitLab (`glpat-`), Slack (`xox?-`), AWS access key ids (`AKIA`, `ASIA`) and `sk-`/`sk_live_`/`sk_test_` keys.
fn token_shape(run: &str) -> bool {
    let long = |prefix: &str, min: usize| run.starts_with(prefix) && run.len() >= min;
    let b = run.as_bytes();
    [
        "ghp_", "gho_", "ghu_", "ghs_", "ghr_", "glpat-", "sk-", "sk_live_", "sk_test_",
    ]
    .iter()
    .any(|p| long(p, p.len() + 16))
        || long("github_pat_", 30)
        || (run.starts_with("xox")
            && b.get(3).is_some_and(|c| b"abprs".contains(c))
            && b.get(4) == Some(&b'-')
            && run.len() >= 16)
        || ((run.starts_with("AKIA") || run.starts_with("ASIA"))
            && run.len() == 20
            && b.iter()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
}

/// How the token shapes begin.
const PREFIXES: [&str; 13] = [
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "xox",
    "AKIA",
    "ASIA",
    "sk-",
    "sk_live_",
    "sk_test_",
];

/// The token that begins at `at` with one of the [`PREFIXES`], if one does.
fn token_at(text: &[u8], at: usize) -> Option<Range<usize>> {
    let part = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-');
    let run = text[at..].iter().take_while(|b| part(b)).count();
    let token = std::str::from_utf8(&text[at..at + run]).ok()?;
    if !token_shape(token) {
        return None;
    }
    // `task-housekeeping-of-the-disk` holds a `sk-`: such a short beginning counts only where a word begins.
    let short = token.starts_with("sk-") || token.starts_with('A');
    (!short || begins_a_word(&text[..at])).then_some(at..at + run)
}

/// Whether a word can begin after `before`: after anything that is no part of one, a `_`, a colour code, `\n` as two characters, and `%3D`.
fn begins_a_word(before: &[u8]) -> bool {
    let Some(last) = before.last() else {
        return true;
    };
    if !(last.is_ascii_alphanumeric() || *last == b'-') {
        return true;
    }
    let hex = |b: &u8| b.is_ascii_hexdigit();
    if let [.., b'%', a, b] = before
        && hex(a)
        && hex(b)
    {
        return true;
    }
    if let [.., b'\\', b'n' | b'r' | b't'] = before {
        return true;
    }
    let digits = |b: &&u8| b.is_ascii_digit() || matches!(b, b';' | b'[');
    let code = before.len()
        - 1
        - before[..before.len() - 1]
            .iter()
            .rev()
            .take_while(digits)
            .count();
    *last == b'm' && code > 0 && before[code - 1] == 0x1b
}

/// The shortest value that is masked: a shorter one is an ordinary word or number, and hiding it would blank ordinary text.
const SHORTEST: usize = 6;

/// The values that must not reach a file on this machine: those of the variables whose name
/// says secret ([`paddock_env::secret_names`]). A value of
/// several lines counts line by line, as the log is read. **Not found:** a secret in another form (Base64, percent-encoded), one of fewer
/// than [`SHORTEST`] characters, and one no variable holds, unless it has a well-known token shape.
#[derive(Clone)]
pub struct Secrets(Arc<Known>);

struct Known {
    /// How many values there are: the first patterns; the [`PREFIXES`] come behind them.
    values: usize,
    /// `None` only when it could not be built: then nothing can be told from a secret ([`Secrets::found`]).
    patterns: Option<AhoCorasick>,
}

impl Default for Secrets {
    /// Token shapes only.
    fn default() -> Secrets {
        Secrets::known(&[])
    }
}

impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Secrets({})", self.0.values)
    }
}

impl Secrets {
    /// The secrets among `vars`. The path of something that exists is none (`SSH_AUTH_SOCK`): it says where, not what. Where nobody can tell
    /// whether it exists, the value stays hidden.
    ///
    /// A value that is not Unicode counts twice: with its own bytes, as a program prints it, and with the replacement characters that stand in
    /// a text for what is none.
    pub fn of<N: Into<OsString>, V: Into<OsString>>(
        vars: impl IntoIterator<Item = (N, V)>,
    ) -> Secrets {
        let mut out: Vec<Vec<u8>> = Vec::new();
        for (name, value) in vars {
            let (name, value): (OsString, OsString) = (name.into(), value.into());
            let path = Path::new(&value);
            let place = || path.is_absolute() && matches!(there(path.metadata()), There::Yes(_));
            if !is_secret_name(&name.to_string_lossy()) || place() {
                continue;
            }
            let text = value.to_string_lossy();
            out.extend(text.lines().map(|l| l.trim().as_bytes().to_vec()));
            if value.to_str().is_none() {
                let lines = value.as_encoded_bytes().split(|b| *b == b'\n');
                out.extend(lines.map(|l| l.trim_ascii().to_vec()));
            }
        }
        out.retain(|l| l.len() >= SHORTEST);
        out.sort();
        out.dedup();
        Secrets::known(&out)
    }

    /// The secrets in the environment of this process. `paddock_env::vars` would leave out one that is not Unicode, and nothing would hide it.
    pub fn of_process() -> Secrets {
        Secrets::of(std::env::vars_os())
    }

    fn known(values: &[Vec<u8>]) -> Secrets {
        let all = values
            .iter()
            .map(Vec::as_slice)
            .chain(PREFIXES.iter().map(|p| p.as_bytes()));
        Secrets(Arc::new(Known {
            values: values.len(),
            // conformance: dropped-error — without the patterns `found` takes everything for a secret
            patterns: AhoCorasick::new(all).ok(),
        }))
    }

    /// Where a secret or a token shape stands in `text`, in order and apart from one another.
    fn found(&self, text: &[u8]) -> Vec<Range<usize>> {
        let Some(patterns) = &self.0.patterns else {
            // Fail safe: without the patterns everything may be one.
            return std::iter::once(0..text.len())
                .filter(|r| !r.is_empty())
                .collect();
        };
        let mut all: Vec<Range<usize>> = patterns
            .find_overlapping_iter(text)
            .filter_map(|m| {
                if m.pattern().as_usize() < self.0.values {
                    Some(m.range())
                } else {
                    token_at(text, m.start())
                }
            })
            .collect();
        all.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
        let mut out: Vec<Range<usize>> = Vec::new();
        for r in all {
            match out.last_mut() {
                Some(l) if r.start < l.end => l.end = l.end.max(r.end),
                _ => out.push(r),
            }
        }
        out
    }

    /// `text` with every secret and token shape replaced by `***`.
    pub fn hide(&self, text: &str) -> String {
        let mut out = Vec::with_capacity(text.len());
        hide_into(text.as_bytes(), &self.found(text.as_bytes()), &mut out);
        // What is cut out begins and ends where a character does, but for a secret that is not Unicode: what is left of its first and last one is
        // then a replacement character.
        String::from_utf8_lossy(&out).into_owned()
    }
}

fn hide_into(text: &[u8], found: &[Range<usize>], out: &mut Vec<u8>) {
    let mut at = 0;
    for r in found {
        out.extend_from_slice(&text[at..r.start]);
        out.extend_from_slice(b"***");
        at = r.end;
    }
    out.extend_from_slice(&text[at..]);
}

/// The longest unfinished line that is held back. A longer one (a bundle on one line) is passed on in parts.
const HOLD: usize = 64 * 1024;
/// How much of such a line stays back: a secret of up to this length is still found when the line is passed on in parts.
const KEEP: usize = 8 * 1024;

/// Masks one stream as it arrives. An unfinished line is held until its end comes, so a secret that two reads cut is found.
#[derive(Debug, Default)]
pub struct StreamMask {
    held: Vec<u8>,
    /// Bytes that are missing before the next whole line, when some were left out ([`StreamMask::gap`]).
    missing: Option<u64>,
}

impl StreamMask {
    /// Takes the next bytes and writes what can be passed on to `out`. Gives how many of them are left out, with the gap before them.
    pub fn feed(&mut self, secrets: &Secrets, mut bytes: &[u8], out: &mut Vec<u8>) -> u64 {
        let mut left_out = 0;
        if let Some(missing) = &mut self.missing {
            // The rest of a line whose beginning is missing may be the rest of a secret.
            let line = bytes.iter().position(|b| *b == b'\n').map(|i| i + 1);
            left_out = line.unwrap_or(bytes.len()) as u64;
            *missing += left_out;
            let Some(line) = line else { return left_out };
            bytes = &bytes[line..];
            self.say_missing(out);
        }
        self.held.extend_from_slice(bytes);
        let line = self.held.iter().rposition(|b| matches!(b, b'\n' | b'\r'));
        let mut cut = match line {
            Some(i) => i + 1,
            None if self.held.len() > HOLD => self.held.len() - KEEP,
            None => return left_out,
        };
        let mut found = secrets.found(&self.held);
        if let Some(r) = found.iter().find(|r| r.start < cut && cut < r.end) {
            cut = r.end;
        }
        found.retain(|r| r.end <= cut);
        hide_into(&self.held[..cut], &found, out);
        self.held.drain(..cut);
        left_out
    }

    /// `lost` bytes that came next were left out. The unfinished line before them goes too: it may end in the first half of a secret.
    /// Gives how many bytes that line has.
    pub fn gap(&mut self, lost: u64) -> u64 {
        let line = self.held.len() as u64;
        *self.missing.get_or_insert(0) += lost + line;
        self.held.clear();
        line
    }

    /// Everything still held, with a line break when it has none: nothing more comes.
    pub fn rest(&mut self, secrets: &Secrets, out: &mut Vec<u8>) {
        self.say_missing(out);
        if !self.held.is_empty() {
            hide_into(&self.held, &secrets.found(&self.held), out);
            out.push(b'\n');
            self.held.clear();
        }
    }

    fn say_missing(&mut self, out: &mut Vec<u8>) {
        if let Some(n) = self.missing.take() {
            out.extend_from_slice(
                format!("[run: {n} bytes of output are missing here: the log could not keep up with the command]\n")
                    .as_bytes(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An invented value, put together here so that no scan takes it for a real one.
    fn value() -> String {
        ["quiet", "Harbour", "72", "lantern"].concat()
    }

    fn secrets() -> Secrets {
        let var = |k: &str, v: &str| (k.to_string(), v.to_string());
        Secrets::of([
            var("NAS_PASSWORD", &value()),
            var("SIGNING_KEY", "first line of it\nsecond line of it\nend"),
            var("HOME_COLOUR", "turquoise"),
            var("DOOR_PIN_KEY", "1234"),
            var("SSH_AUTH_SOCK", &std::env::temp_dir().to_string_lossy()),
        ])
    }

    fn through(parts: &[&[u8]]) -> String {
        let (secrets, mut mask, mut out) = (secrets(), StreamMask::default(), Vec::new());
        for p in parts {
            mask.feed(&secrets, p, &mut out);
        }
        mask.rest(&secrets, &mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_secret_is_hidden_wherever_two_reads_cut_it() {
        let text = format!("user bob {} ok\nnext\n", value());
        for cut in 0..text.len() {
            let (a, b) = text.as_bytes().split_at(cut);
            assert_eq!(through(&[a, b]), "user bob *** ok\nnext\n", "cut at {cut}");
        }
        // One byte at a time, and as the last thing said, without a line break.
        let bytes: Vec<&[u8]> = text.trim_end().as_bytes().chunks(1).collect();
        assert_eq!(through(&bytes), "user bob *** ok\nnext\n");
    }

    #[test]
    fn a_secret_that_is_not_unicode_is_hidden_as_bytes_and_as_text() {
        #[cfg(unix)]
        let odd: OsString =
            std::os::unix::ffi::OsStringExt::from_vec([value().as_bytes(), b"\xff\xfe9"].concat());
        #[cfg(windows)]
        let odd: OsString = {
            let wide: Vec<u16> = value().encode_utf16().chain([0xD800, 0x39]).collect();
            std::os::windows::ffi::OsStringExt::from_wide(&wide)
        };
        let secrets = Secrets::of([(OsString::from("NAS_PASSWORD"), odd.clone())]);
        let text = format!("it is {}!", odd.to_string_lossy());
        assert_eq!(secrets.hide(&text), "it is ***!");
        let (mut mask, mut out) = (StreamMask::default(), Vec::new());
        for part in [&b"it is "[..], odd.as_encoded_bytes(), b"!"] {
            mask.feed(&secrets, part, &mut out);
        }
        mask.rest(&secrets, &mut out);
        assert_eq!(out, b"it is ***!\n");
    }

    #[test]
    fn only_what_is_secret_is_hidden() {
        let dir = std::env::temp_dir().to_string_lossy().into_owned();
        let token = ["gh", "p_", &"a1".repeat(18)].concat();
        for (said, want) in [
            // Line by line, as a tool prints a key; its last line is too short to be told from a word.
            ("> second line of it <".to_string(), "> *** <".to_string()),
            (
                "the end, turquoise, 1234".into(),
                "the end, turquoise, 1234".into(),
            ),
            (format!("in {dir}"), format!("in {dir}")),
            (
                format!("url=https://x:{token}@h/"),
                "url=https://x:***@h/".into(),
            ),
        ] {
            assert_eq!(through(&[said.as_bytes()]), format!("{want}\n"));
        }
        assert_eq!(format!("{:?}", secrets()), "Secrets(3)", "never its values");
        // Bytes that are no text pass as they are.
        let (secrets, mut mask, mut out) = (secrets(), StreamMask::default(), Vec::new());
        mask.feed(&secrets, b"\xff\xfe\n", &mut out);
        assert_eq!(out, b"\xff\xfe\n");
    }

    /// A token stands anywhere, also right behind a colour code or an escaped line break; an ordinary word that holds the beginning of one stays.
    #[test]
    fn a_token_shape_is_found_right_behind_other_characters() {
        let long = ["gh", "p_", &"a1".repeat(18)].concat();
        let short = ["s", "k-", &"b2".repeat(12)].concat();
        for token in [&long, &short] {
            for before in ["\x1b[31m", "\x1b[1;32m", "\\n", "key%3D", "x_", "\"", " "] {
                assert_eq!(
                    through(&[format!("{before}{token} z").as_bytes()]),
                    format!("{before}*** z\n"),
                    "{before:?}"
                );
            }
        }
        for word in [
            "task-housekeeping-of-the-whole-disk",
            "mask-abcdefghijklmnopqrstuvw",
            "form-sk-x",
        ] {
            assert_eq!(through(&[word.as_bytes()]), format!("{word}\n"));
        }
    }

    #[test]
    fn a_line_without_an_end_is_passed_on_in_parts_and_still_masked() {
        // Where the first part ends when a thousand bytes come at a time: the secret lies across it.
        let first = (HOLD / 1000 + 1) * 1000 - KEEP;
        for before in [HOLD - 6, first - 4, HOLD * 2] {
            let after = "y ".repeat(KEEP);
            let text = format!("{}{} {after}tail", "x ".repeat(before / 2), value());
            let parts: Vec<&[u8]> = text.as_bytes().chunks(1000).collect();
            let got = through(&parts);
            assert!(
                got.ends_with(&format!(" *** {after}tail\n")) && !got.contains(&value()),
                "{before}"
            );
            let (secrets, mut mask, mut out) = (secrets(), StreamMask::default(), Vec::new());
            for p in &parts {
                mask.feed(&secrets, p, &mut out);
                assert!(mask.held.len() <= HOLD + 1000);
            }
        }
    }

    #[test]
    fn what_is_left_out_is_counted_and_takes_the_cut_lines_with_it() {
        let (secrets, mut mask, mut out) = (secrets(), StreamMask::default(), Vec::new());
        let v = value();
        let (a, b) = v.split_at(9);
        mask.feed(&secrets, format!("one\nsecret {a}").as_bytes(), &mut out);
        mask.gap(100);
        mask.gap(10);
        mask.feed(&secrets, b.as_bytes(), &mut out);
        mask.feed(&secrets, format!("{b} \ntwo\n").as_bytes(), &mut out);
        let lost = 110 + "secret ".len() + a.len() + b.len() * 2 + 2;
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!(
                "one\n[run: {lost} bytes of output are missing here: the log could not keep up with the command]\ntwo\n"
            )
        );
    }
}
