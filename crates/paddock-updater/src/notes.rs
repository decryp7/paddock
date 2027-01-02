//! Reads `CHANGELOG.md` for the release that is made from it ([`crate::release::notes`]). The window holds no notes: it opens
//! the page of its release ([`crate::release::page`]).
//!
//! The notes are always those of the version asked for: when the changelog has no section for it, there are none, and another version's are
//! never given in their place.
//!
//! Format read: `## <version>` per release, with an optional `v`, square brackets and a date as `(2026-10-24)` or
//! `- 2026-10-24`; `### <Group>` per group; `- item` or `* item` per entry, wrapped lines (indented) joined to it.
//! `## Unreleased` and anything before the first release is ignored. Bounded; never panics.

/// A changelog longer than this many characters is read up to there.
pub const MAX_CHANGELOG_CHARS: usize = 4 << 20;
const MAX_ITEM_CHARS: usize = 4000;
const MAX_ITEMS: usize = 500;
const MAX_GROUPS: usize = 32;

/// One release's notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseNotes {
    pub version: String,
    /// `YYYY-MM-DD`, when the heading has one.
    pub date: Option<String>,
    pub groups: Vec<NotesGroup>,
}

/// One group of a release (Added, Changed, Fixed…). Items are plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotesGroup {
    pub title: String,
    pub items: Vec<String>,
}

/// The notes of `version` in `changelog` (exact semantic version; never another release's).
pub fn release_for(changelog: &str, version: &str) -> Option<ReleaseNotes> {
    let want = semver::Version::parse(version.trim().trim_start_matches('v')).ok()?;
    parse(changelog)
        .into_iter()
        .find(|r| semver::Version::parse(&r.version).is_ok_and(|v| v == want))
}

/// Every release of the changelog, in the order written (newest first by convention). Empty groups are dropped.
pub fn parse(changelog: &str) -> Vec<ReleaseNotes> {
    let text = match changelog.char_indices().nth(MAX_CHANGELOG_CHARS) {
        Some((i, _)) => &changelog[..i],
        None => changelog,
    };
    let mut releases: Vec<ReleaseNotes> = Vec::new();
    // Whether lines belong to a release (false under `## Unreleased` or before the first release).
    let mut open = false;
    for raw in text.lines() {
        let line = raw.trim_end();
        if let Some(head) = line.strip_prefix("## ") {
            open = match heading(head) {
                Some((version, date)) => {
                    releases.push(ReleaseNotes {
                        version,
                        date,
                        groups: Vec::new(),
                    });
                    true
                }
                None => false,
            };
            continue;
        }
        let Some(release) = releases.last_mut().filter(|_| open) else {
            continue;
        };
        if let Some(title) = line.strip_prefix("### ") {
            if release.groups.len() < MAX_GROUPS {
                release.groups.push(NotesGroup {
                    title: clean(title),
                    items: Vec::new(),
                });
            }
            continue;
        }
        let Some(group) = release.groups.last_mut() else {
            continue;
        };
        let trimmed = line.trim_start();
        if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .filter(|_| raw.len() - trimmed.len() < 2)
        {
            if group.items.len() < MAX_ITEMS {
                group.items.push(clean(item));
            }
        } else if !trimmed.is_empty() && raw.starts_with(char::is_whitespace) {
            // A wrapped line of the item above.
            if let Some(last) = group.items.last_mut() {
                let joined = format!("{last} {}", clean(trimmed));
                *last = clip(&joined);
            }
        }
    }
    for r in &mut releases {
        r.groups.retain(|g| !g.items.is_empty());
    }
    releases
}

/// `[v]1.2.3[-pre]` with optional brackets, then an optional `(YYYY-MM-DD)` or `- YYYY-MM-DD`.
pub(crate) fn heading(head: &str) -> Option<(String, Option<String>)> {
    let head = head.trim();
    let (version, rest) = match head.strip_prefix('[') {
        Some(inner) => {
            let end = inner.find(']')?;
            (&inner[..end], &inner[end + 1..])
        }
        None => head.split_once(char::is_whitespace).unwrap_or((head, "")),
    };
    let version = version.trim().trim_start_matches('v');
    let parsed = semver::Version::parse(version).ok()?;
    let rest = rest.trim().trim_start_matches(['-', '–', '—']).trim();
    let rest = rest
        .strip_prefix('(')
        .and_then(|r| r.strip_suffix(')'))
        .unwrap_or(rest)
        .trim();
    let date = is_date(rest).then(|| rest.to_string());
    Some((parsed.to_string(), date))
}

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
}

/// Plain text: Markdown emphasis markers removed, control characters dropped, bounded.
fn clean(s: &str) -> String {
    clip(
        &s.replace("**", "")
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>(),
    )
    .trim()
    .to_string()
}

fn clip(s: &str) -> String {
    match s.char_indices().nth(MAX_ITEM_CHARS) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}
