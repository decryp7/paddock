//! Secrets never reach a record or a log: the command line is masked word by word (not by substring) before it is written.
//! `-u`/`-p` mean a credential only for known tools (`cargo -p crate` and `docker run -p 80:80` are left alone).

use crate::timefmt::oneline;
use paddock_env::secret_names::is_secret_name;
use std::ops::Range;
use std::path::Path;

const SECRET_WORDS: &[&str] = &[
    "token",
    "password",
    "passwd",
    "pass",
    "pwd",
    "secret",
    "key",
    "apikey",
    "pw",
    "passphrase",
    "credential",
    "credentials",
    "authorization",
    "auth",
    "bearer",
    "pat",
];

/// The longest masked command line kept (characters).
pub const MAX_CMD: usize = 500;

/// Whether `s` holds a whole secret word (split on non-alphanumerics and camelCase).
pub fn is_secret_word(s: &str) -> bool {
    let mut spaced = String::new();
    let mut prev: Option<char> = None;
    for c in s.chars() {
        if let Some(p) = prev
            && (p.is_ascii_lowercase() || p.is_ascii_digit())
            && c.is_ascii_uppercase()
        {
            spaced.push(' ');
        }
        spaced.push(if c.is_ascii_alphanumeric() {
            c.to_ascii_lowercase()
        } else {
            ' '
        });
        prev = Some(c);
    }
    spaced.split_whitespace().any(|w| SECRET_WORDS.contains(&w))
}

fn base(a: &str) -> &str {
    let b = a.rsplit(['/', '\\']).next().unwrap_or(a);
    b.strip_suffix(".exe").unwrap_or(b)
}

fn hide_url_credentials(a: &str) -> String {
    if let Some((scheme, rest)) = a.split_once("://") {
        let auth_end = rest.find('/').unwrap_or(rest.len());
        let auth = &rest[..auth_end];
        if let Some(at) = auth.rfind('@') {
            return format!("{scheme}://***@{}", &rest[at + 1..]);
        }
    }
    a.to_string()
}

/// The command line with secrets replaced by `***`, on one line, at most [`MAX_CMD`] characters.
pub fn mask_cmd(args: &[String], secrets: &Secrets) -> String {
    mask_cmd_to(args, secrets, MAX_CMD)
}

/// [`mask_cmd`] with the values of `secrets` masked too, at most `most` characters. Masked first and cut afterwards, so no half of a secret stays.
pub fn mask_cmd_to(args: &[String], secrets: &Secrets, most: usize) -> String {
    // Each word before the rules for whole words: a value may stand inside one.
    let words: Vec<String> = args.iter().map(|a| secrets.hide(a)).collect();
    oneline(&mask_args(&words).join(" "))
        .chars()
        .take(most)
        .collect()
}

/// The masked arguments, one for one.
pub fn mask_args(args: &[String]) -> Vec<String> {
    let (mut tool, mut login) = ("", false);
    for a in args {
        match base(a) {
            "mysql" | "mysqldump" | "mariadb" | "sshpass" if tool.is_empty() => tool = "mysql",
            // conformance: no-local-vm — compares a tool name to mask its arguments, starts nothing
            "docker" if tool.is_empty() => tool = "docker",
            "curl" if tool.is_empty() => tool = "curl",
            "login" => login = true,
            _ => {}
        }
    }
    // conformance: no-local-vm — compares a tool name to mask its arguments, starts nothing
    let pw = tool == "mysql" || (tool == "docker" && login);
    let curl = tool == "curl";
    let mut out: Vec<String> = Vec::with_capacity(args.len());
    let mut pending = false;
    for raw in args {
        let mut a = redact_shapes(&hide_url_credentials(raw));
        if pending && !a.starts_with('-') {
            a = "***".into();
            pending = false;
        } else {
            pending = false;
            if matches!(a.as_str(), "-u" | "--user" | "--proxy-user") {
                pending = curl;
            } else if a.starts_with("-u") && a.len() > 2 {
                if curl {
                    a = "-u***".into();
                }
            } else if a == "-p" {
                pending = pw;
            } else if a.starts_with("-p") && a.len() > 2 {
                if pw {
                    a = "-p***".into();
                }
            } else if let Some((k, v)) = a.split_once('=') {
                if is_secret_word(k) || ((v.contains(':') || v.contains(' ')) && is_secret_word(v))
                {
                    a = format!("{k}=***");
                }
            } else if a.starts_with('-') {
                pending = is_secret_word(&a);
            } else if (a.contains(':') || a.contains(' ')) && is_secret_word(&a) {
                // `X-Api-Key:` and `//reg/:_authToken` are keys: the next word is the value; `Authorization: Bearer x` is whole.
                if !a.contains(' ') {
                    pending = true;
                }
                a = "***".into();
            }
        }
        out.push(a);
    }
    out
}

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

/// Where well-known token shapes stand in `text`.
fn shapes(text: &[u8]) -> Vec<Range<usize>> {
    let part = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-');
    let mut out = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let run = text[at..].iter().take_while(|b| part(b)).count();
        // A run is ASCII by what it is made of.
        if run > 0 && std::str::from_utf8(&text[at..at + run]).is_ok_and(token_shape) {
            out.push(at..at + run);
        }
        at += run.max(1);
    }
    out
}

/// `s` with every well-known token shape replaced by `***`, wherever it stands in the text.
pub fn redact_shapes(s: &str) -> String {
    Secrets::default().hide(s)
}

/// The shortest value that is masked: a shorter one is an ordinary word or number, and hiding it would blank ordinary text.
const SHORTEST: usize = 6;

/// The values that must not reach a file on this machine: those of the variables whose name
/// says secret ([`paddock_env::secret_names`]). A value of
/// several lines counts line by line, as the log is read. **Not found:** a secret in another form (Base64, percent-encoded), one of fewer
/// than [`SHORTEST`] characters, and one no variable holds, unless it has a well-known token shape.
#[derive(Clone, Default)]
pub struct Secrets(Vec<Vec<u8>>);

impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Secrets({})", self.0.len())
    }
}

impl Secrets {
    /// The secrets among `vars`. The path of something that exists is none (`SSH_AUTH_SOCK`): it says where, not what.
    pub fn of(vars: impl IntoIterator<Item = (String, String)>) -> Secrets {
        let mut out: Vec<Vec<u8>> = vars
            .into_iter()
            .filter(|(name, value)| {
                let path = Path::new(value);
                is_secret_name(name) && !(path.is_absolute() && path.exists())
            })
            .flat_map(|(_, value)| {
                value
                    .lines()
                    .map(str::trim)
                    .filter(|l| l.len() >= SHORTEST)
                    .map(|l| l.as_bytes().to_vec())
                    .collect::<Vec<_>>()
            })
            .collect();
        // The longest first: one that begins with another is hidden whole.
        out.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        out.dedup();
        Secrets(out)
    }

    /// Where a secret or a token shape stands in `text`, in order and apart from one another.
    fn found(&self, text: &[u8]) -> Vec<Range<usize>> {
        let mut starts = [false; 256];
        for s in &self.0 {
            starts[usize::from(s[0])] = true;
        }
        let mut all = shapes(text);
        for (at, b) in text.iter().enumerate() {
            if starts[usize::from(*b)]
                && let Some(s) = self.0.iter().find(|s| text[at..].starts_with(s))
            {
                all.push(at..at + s.len());
            }
        }
        all.sort_by_key(|r| r.start);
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
        // Lossless: what is cut out begins and ends where a character does.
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
    /// Takes the next bytes and writes what can be passed on to `out`.
    pub fn feed(&mut self, secrets: &Secrets, mut bytes: &[u8], out: &mut Vec<u8>) {
        if let Some(missing) = &mut self.missing {
            // The rest of a line whose beginning is missing may be the rest of a secret.
            let line = bytes.iter().position(|b| *b == b'\n').map(|i| i + 1);
            *missing += line.unwrap_or(bytes.len()) as u64;
            let Some(line) = line else { return };
            bytes = &bytes[line..];
            self.say_missing(out);
        }
        self.held.extend_from_slice(bytes);
        let line = self.held.iter().rposition(|b| matches!(b, b'\n' | b'\r'));
        let mut cut = match line {
            Some(i) => i + 1,
            None if self.held.len() > HOLD => self.held.len() - KEEP,
            None => return,
        };
        let mut found = secrets.found(&self.held);
        if let Some(r) = found.iter().find(|r| r.start < cut && cut < r.end) {
            cut = r.end;
        }
        found.retain(|r| r.end <= cut);
        hide_into(&self.held[..cut], &found, out);
        self.held.drain(..cut);
    }

    /// `lost` bytes that came next were left out. The unfinished line before them goes too: it may end in the first half of a secret.
    pub fn gap(&mut self, lost: u64) {
        *self.missing.get_or_insert(0) += lost + self.held.len() as u64;
        self.held.clear();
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
                format!("[throttle: {n} bytes of output are missing here: the disk was slower than the command]\n")
                    .as_bytes(),
            );
        }
    }
}

/// Masks free text (a command's stderr tail) line by line, word by word, with the same rules as a command line.
pub fn mask_text(text: &str) -> String {
    text.lines()
        .map(|l| {
            let words: Vec<String> = l.split_whitespace().map(String::from).collect();
            let mut masked = mask_args(&words);
            // `Authorization: Bearer xyz` split into words: the scheme word follows a hidden key, the secret follows it.
            for i in 2..words.len() {
                let scheme = words[i - 1].to_ascii_lowercase();
                if masked[i - 1] == "***"
                    && words[i - 2].ends_with(':')
                    && matches!(scheme.as_str(), "bearer" | "basic" | "token")
                {
                    masked[i] = "***".into();
                }
            }
            masked.join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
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

    #[test]
    fn a_command_line_is_masked_before_it_is_cut() {
        let v = value();
        let args = [
            "run".to_string(),
            format!("--as=bob:{v}@x"),
            "--token".into(),
            "ab".into(),
            "y".repeat(50),
        ];
        let all = mask_cmd_to(&args, &secrets(), 1000);
        assert_eq!(
            all,
            format!("run --as=bob:***@x --token *** {}", "y".repeat(50))
        );
        for most in 0..all.len() {
            let cut = mask_cmd_to(&args, &secrets(), most);
            assert!(cut.len() == most && all.starts_with(&cut), "{most}");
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
                "one\n[throttle: {lost} bytes of output are missing here: the disk was slower than the command]\ntwo\n"
            )
        );
    }
}
