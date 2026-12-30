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
    if rest[..host].contains('@') {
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

/// 16 or more letters and digits without a pause, and both kinds among them: as keys are written, and names seldom.
fn looks_like_chance(part: &str) -> bool {
    part.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|run| run.len() >= 16 && run.contains(|c: char| c.is_ascii_digit()) && run.contains(|c: char| c.is_ascii_alphabetic()))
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
        ] {
            assert_eq!(before_a_key(url), kept);
        }
        for end in ["", "/list.txt", ".txt"] {
            let url = format!("https://lists.example/by/{chance}{end}");
            assert_eq!(before_a_key(&url), "https://lists.example/by/");
        }
    }
}
