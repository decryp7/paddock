//! How an address is shown in a message or a log line: without its login, query and fragment. This is the one place that says where a
//! login ends, for a whole address ([`shown_address`], [`shown_host`]) and for a text with addresses in it ([`login_of`], which
//! `paddock-run` masks a line of output with).
//!
//! By the standard a login ends at the last `@` before the first `/`, `?` or `#`. People paste passwords that hold these signs all the
//! same, and an address that nobody could read is shown too. So a later `@` counts as well, and where the login then ends is not clear.

/// The longest address that is shown whole.
const SHOWN_CHARS: usize = 120;

/// What stands for a part that is not shown.
const LEFT_OUT: &str = "…";

/// Where the login of an address ends ([`login_of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Login {
    /// There is none.
    None,
    /// It ends at the `@` that starts at this byte.
    Until(usize),
    /// It may end at the last `@`, which starts at this byte, or before: what stands in front of it is not to be shown.
    Unclear(usize),
}

/// Where the login in `address` ends. `address` is what follows `://`, or the whole text when it has no scheme.
#[must_use]
pub fn login_of(address: &str) -> Login {
    let end = address.find(['/', '?', '#', '\\']).unwrap_or(address.len());
    let (host, after) = address.split_at(end);
    let login = last(host, '@', "%40");
    match (login, last(after, '@', "%40")) {
        (Some(at), None) => Login::Until(at),
        (None, None) => Login::None,
        (Some(at), Some(_)) if last(host, ':', "%3a").is_none() => Login::Until(at),
        (None, Some(at)) if starts_with_host(host, &after[..at]) => Login::None,
        (_, Some(at)) => Login::Unclear(end + at),
    }
}

/// Whether `host` is the host although an `@` follows after `path`: a name with a dot and no colon anywhere (`host.example/pkg@1`),
/// this computer, or a package scope (`host/@scope`).
fn starts_with_host(host: &str, path: &str) -> bool {
    let colon = |text: &str| last(text, ':', "%3a").is_some();
    !colon(host)
        && !colon(path)
        && (host.contains('.') || host.eq_ignore_ascii_case("localhost") || path.ends_with('/'))
}

/// The last `sign` in `text`, written as itself or as `escaped` (`%40`, in either case).
fn last(text: &str, sign: char, escaped: &str) -> Option<usize> {
    let plain = text.rfind(sign);
    let coded = text.to_ascii_lowercase().rfind(escaped);
    plain.max(coded)
}

/// `address` split at its scheme (empty when it has none).
fn split_scheme(address: &str) -> (&str, &str) {
    match address.split_once("://") {
        Some((scheme, rest))
            if scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) =>
        {
            (&address[..scheme.len() + 3], rest)
        }
        _ => ("", address),
    }
}

/// `rest` (an address after its scheme) without the login; `None` when it is not clear where the login ends.
fn past_login(rest: &str) -> Option<&str> {
    match login_of(rest) {
        Login::Unclear(_) => None,
        Login::Until(at) => Some(&rest[at + if rest[at..].starts_with('@') { 1 } else { 3 }..]),
        // What follows a colon and is no port may be a password whose `@` is missing.
        Login::None => {
            let host = host_of(rest);
            let port = host.rsplit_once(':').map_or("", |(_, port)| port);
            let known = host.starts_with('[') || port.chars().all(|c| c.is_ascii_digit());
            known.then_some(rest)
        }
    }
}

fn host_of(rest: &str) -> &str {
    rest.split(['/', '?', '#', '\\']).next().unwrap_or("")
}

/// `address` for a message or a log line: scheme, host and path. The login, the query and the fragment are left out (they can hold
/// secrets), and a long one is cut. When it is not clear where the login ends, only the scheme is shown. The text needs not be a valid address.
#[must_use]
pub fn shown_address(address: &str) -> String {
    let address: String = address.trim().chars().filter(|c| !c.is_control()).collect();
    let (scheme, rest) = split_scheme(&address);
    let Some(rest) = past_login(rest) else {
        return format!("{scheme}{LEFT_OUT}");
    };
    let shown = rest.split(['?', '#']).next().unwrap_or("");
    let text = format!("{scheme}{shown}");
    match text.char_indices().nth(SHOWN_CHARS) {
        Some((at, _)) => format!("{}{LEFT_OUT}", &text[..at]),
        None => text,
    }
}

/// The host of `address` with its port, for a message; `None` when there is none or when it is not clear where the login ends.
#[must_use]
pub fn shown_host(address: &str) -> Option<String> {
    let address: String = address.trim().chars().filter(|c| !c.is_control()).collect();
    let host = host_of(past_login(split_scheme(&address).1)?);
    (!host.is_empty()).then(|| host.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_part_of_a_login_is_ever_shown() {
        // Every sign that can end the login too early, at the start, in the middle and at the end of a password.
        let mut read = 0;
        for scheme in ["", "https://", "http://", "ftp://", "https:/", "https:\\\\"] {
            for sign in [
                "#", "?", "@", "/", "%", "\\", ":", "%40", "%2F", "%3A", "://", "\t", "a",
            ] {
                for password in [
                    format!("{sign}secret"),
                    format!("sec{sign}ret"),
                    format!("secret{sign}"),
                    format!("7{sign}secret"),
                    format!("s{sign}ec{sign}ret"),
                ] {
                    for tail in ["", "/a/b", "/a?k=1#f", "/a@b/c"] {
                        let address = format!("{scheme}someone:{password}@files.example{tail}");
                        let host = shown_host(&address).unwrap_or_default();
                        for text in [shown_address(&address), host] {
                            for part in ["someone", "sec", "ret", "7"] {
                                assert!(!text.contains(part), "{address} is shown as {text}");
                            }
                        }
                        read += 1;
                    }
                }
            }
        }
        assert_eq!(read, 6 * 13 * 5 * 4);
    }

    #[test]
    fn an_address_is_shown_with_what_helps() {
        for (address, shown, host) in [
            (
                "https://files.example/a/b?key=1#x",
                "https://files.example/a/b",
                Some("files.example"),
            ),
            (
                "https://user:pw@files.example:8443/a?key=1",
                "https://files.example:8443/a",
                Some("files.example:8443"),
            ),
            (
                "ftp://user:p%40ss@files.example/a",
                "ftp://files.example/a",
                Some("files.example"),
            ),
            (
                "https://user:p@ss@files.example/a",
                "https://files.example/a",
                Some("files.example"),
            ),
            (
                "user:pw@files.example",
                "files.example",
                Some("files.example"),
            ),
            (
                "https://user:pw@bad host/a",
                "https://bad host/a",
                Some("bad host"),
            ),
            (
                "https://token@files.example/a@1",
                "https://files.example/a@1",
                Some("files.example"),
            ),
            (
                "https://files.example/pkg@1.2/x.zip",
                "https://files.example/pkg@1.2/x.zip",
                Some("files.example"),
            ),
            (
                "https://nas/@scope/pkg",
                "https://nas/@scope/pkg",
                Some("nas"),
            ),
            ("http://[::1]:80/x", "http://[::1]:80/x", Some("[::1]:80")),
            ("no address", "no address", Some("no address")),
            ("", "", None),
            // Nobody can say where the login ends, or whether there is one: only the scheme is shown.
            ("https://user:p/w@files.example/a", "https://…", None),
            ("https://token/x@files.example", "https://…", None),
            ("https://user:secret", "https://…", None),
            ("https:/user:pw@files.example", "…", None),
        ] {
            assert_eq!(shown_address(address), shown, "{address}");
            assert_eq!(shown_host(address).as_deref(), host, "{address}");
        }
        let long = shown_address(&format!("https://h/{}", "ä".repeat(300)));
        assert!(
            long.ends_with('…') && long.chars().count() == SHOWN_CHARS + 1,
            "{long}"
        );
    }
}
