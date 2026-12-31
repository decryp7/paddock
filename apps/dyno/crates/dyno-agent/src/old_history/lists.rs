//! The user's lists of internet addresses, without the keys that an address to fetch from may hold. A key is a password, and those stay
//! with the earlier Dyno.

use dyno_core::intel_lists::{ListSource, UserLists};

/// Reads the file as [`crate::intel_centre`] does, and says when it can't.
pub fn parse(text: &str) -> (UserLists, Option<String>) {
    match serde_json::from_str::<UserLists>(text) {
        Ok(lists) if lists.version <= 1 => (lists, None),
        Ok(lists) => (
            UserLists::default(),
            Some(format!("a newer Dyno wrote it (version {})", lists.version)),
        ),
        // The words of the reader may hold a part of the file.
        Err(_) => (UserLists::default(), Some("it is damaged".into())),
    }
}

/// Takes the keys out. A list that had one is off, and its address ends where the key began. The number of such lists comes back.
pub fn without_keys(lists: &mut UserLists) -> u32 {
    let mut cut = 0;
    for list in &mut lists.lists {
        if let ListSource::Url { url, .. } = &mut list.source {
            let kept = before_a_key(url);
            if kept != url {
                *url = kept.to_string();
                list.enabled = false;
                cut += 1;
            }
        }
    }
    cut
}

/// `url` up to where a key may begin. Whether something is a key can't be told for sure, so everything behind `?` counts as one, and so
/// does a part of the path that looks like chance.
fn before_a_key(url: &str) -> &str {
    let Some(rest) = url.strip_prefix("https://") else {
        return "";
    };
    let host = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    if rest[..host].contains('@') || rest[..host].split('.').any(looks_like_chance) {
        return "https://";
    }
    let path = rest[host..].find(['?', '#']).map_or(rest.len(), |at| host + at);
    let mut from = host;
    for part in rest[host..path].split_inclusive('/') {
        if looks_like_chance(part.trim_end_matches('/')) {
            return &url[.."https://".len() + from];
        }
        from += part.len();
    }
    &url[.."https://".len() + path]
}

/// As keys are written, and names seldom: 16 or more letters and digits without a pause and both kinds among them, or 32 of them with hyphens
/// or underscores between, as in a random id.
fn looks_like_chance(part: &str) -> bool {
    let both = |run: &str| run.contains(|c: char| c.is_ascii_digit()) && run.contains(|c: char| c.is_ascii_alphabetic());
    let long = |run: &str, least| both(run) && run.chars().filter(char::is_ascii_alphanumeric).count() >= least;
    part.split(|c: char| !c.is_ascii_alphanumeric()).any(|run| long(run, 16))
        || part
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .any(|run| long(run, 32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_ends_where_a_key_may_begin() {
        let chance = "ab12".repeat(5);
        for (url, kept) in [
            ("https://lists.example/drop/v4.txt", "https://lists.example/drop/v4.txt"),
            (
                "https://lists.example/firehol_level1_netset",
                "https://lists.example/firehol_level1_netset",
            ),
            ("https://lists.example", "https://lists.example"),
            ("https://lists.example/a?key=x", "https://lists.example/a"),
            ("https://lists.example?x", "https://lists.example"),
            ("https://lists.example/a#x", "https://lists.example/a"),
            ("https://me:x@lists.example/a", "https://"),
            ("http://lists.example/a", ""),
            (
                "https://lists.example/feed/3f2b8c1a-9d4e-4f6a-8b1c-2d3e4f5a6b7c/list.txt",
                "https://lists.example/feed/",
            ),
            (
                "https://lists.example/3f2b8c1a_9d4e4f6a_8b1c2d3e_4f5a6b7c",
                "https://lists.example/",
            ),
            ("https://3f2b8c1a-9d4e-4f6a-8b1c-2d3e4f5a6b7c.lists.example/v4.txt", "https://"),
            ("https://ab12ab12ab12ab12ab12.lists.example/v4.txt", "https://"),
            // 31 letters and digits: a long name with a number.
            (
                "https://lists.example/abcdefg-abcdefgh-abcdefgh-abcdefg4",
                "https://lists.example/abcdefg-abcdefgh-abcdefgh-abcdefg4",
            ),
        ] {
            assert_eq!(before_a_key(url), kept);
        }
        for end in ["", "/list.txt", ".txt"] {
            let url = format!("https://lists.example/by/{chance}{end}");
            assert_eq!(before_a_key(&url), "https://lists.example/by/");
        }
    }
}
