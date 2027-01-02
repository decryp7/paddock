//! The 36 pictures that a marker can have. Each is one line on a field of 24 by 24, two points thick, with round ends.

/// A picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Icon {
    /// Its name, as a profile writes it (`MARKER_ICONS`).
    pub name: &'static str,
    /// The line, in SVG's words.
    pub path: &'static str,
    /// More words to find it by.
    pub words: &'static str,
}

/// All pictures, in the order in which they are offered.
pub const ICONS: [Icon; 36] = [
    Icon {
        name: "alert",
        path: "M12 3.5L2.8 19.5h18.4zM12 9.5v4.5M12 17v.01",
        words: "warning error problem triangle",
    },
    Icon {
        name: "bug",
        path: "M8.5 9a3.5 3.5 0 0 1 7 0v5.5a3.5 3.5 0 0 1-7 0zM8.5 11H4.5M15.5 11h4M8.5 15H5M15.5 15H19M9.5 6L7.5 3.5M14.5 6l2-2.5M12 9v10",
        words: "defect insect issue",
    },
    Icon {
        name: "flag",
        path: "M5 21V4M5 4h12l-2.5 4.5L17 13H5",
        words: "milestone note",
    },
    Icon {
        name: "star",
        path: "M12 3l2.7 5.6 6.1.9-4.4 4.3 1 6.1L12 17l-5.4 2.9 1-6.1L3.2 9.5l6.1-.9z",
        words: "favourite favorite important",
    },
    Icon {
        name: "pin",
        path: "M12 21s-6.5-6-6.5-11a6.5 6.5 0 0 1 13 0c0 5-6.5 11-6.5 11zM9.5 10a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0 -5 0",
        words: "location map place",
    },
    Icon {
        name: "bookmark",
        path: "M6.5 3.5h11v17.5L12 16.5 6.5 21z",
        words: "save remember",
    },
    Icon {
        name: "info",
        path: "M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0M12 11v6M12 7.5v.01",
        words: "information note help",
    },
    Icon {
        name: "check",
        path: "M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0M8 12.5l3 3 5-6",
        words: "ok success done tick",
    },
    Icon {
        name: "x-circle",
        path: "M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0M9 9l6 6M15 9l-6 6",
        words: "fail failure cancel close",
    },
    Icon {
        name: "user",
        path: "M8 8a4 4 0 1 0 8 0a4 4 0 1 0 -8 0M4.5 20.5a7.5 7.5 0 0 1 15 0",
        words: "person account login",
    },
    Icon {
        name: "users",
        path: "M5.5 8.5a3.5 3.5 0 1 0 7 0a3.5 3.5 0 1 0 -7 0M2.5 20a6.5 6.5 0 0 1 13 0M16 5.5a3.2 3.2 0 0 1 0 6.2M18 14a6 6 0 0 1 3.5 6",
        words: "people team group",
    },
    Icon {
        name: "lock",
        path: "M5.5 11h13v9.5h-13zM8 11V8a4 4 0 0 1 8 0v3M12 15v2",
        words: "security private auth",
    },
    Icon {
        name: "key",
        path: "M4 15.5a4 4 0 1 0 8 0a4 4 0 1 0 -8 0M11 12.5L20 3.5M16 7.5l2.5 2.5M18.5 5l2 2",
        words: "secret token credential",
    },
    Icon {
        name: "shield",
        path: "M12 3l8 3v5.5c0 5-3.5 8.3-8 9.5-4.5-1.2-8-4.5-8-9.5V6zM8.5 12l2.5 2.5 4.5-5",
        words: "security protect firewall",
    },
    Icon {
        name: "database",
        path: "M4 6c0-1.7 3.6-3 8-3s8 1.3 8 3-3.6 3-8 3-8-1.3-8-3zM4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3",
        words: "sql db storage",
    },
    Icon {
        name: "network",
        path: "M9.5 3h5v5h-5zM3 16h5v5H3zM16 16h5v5h-5zM12 8v4M5.5 16v-4h13v4",
        words: "connection topology tcp",
    },
    Icon {
        name: "cloud",
        path: "M7 18a4.5 4.5 0 0 1-.6-8.96A6 6 0 0 1 17.9 9.2 4.4 4.4 0 0 1 17 18z",
        words: "azure aws remote",
    },
    Icon {
        name: "server",
        path: "M3.5 4h17v6h-17zM3.5 14h17v6h-17zM7 7h.01M7 17h.01",
        words: "host machine node",
    },
    Icon {
        name: "credit-card",
        path: "M3 6h18v12H3zM3 10h18M6.5 15h3",
        words: "payment billing",
    },
    Icon {
        name: "cart",
        path: "M2.5 4h3l2.6 11h10.4l2-8H6.3M9 19.5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0M16 19.5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0",
        words: "order shop checkout",
    },
    Icon {
        name: "mail",
        path: "M3 5.5h18v13H3zM3.5 6.5L12 13l8.5-6.5",
        words: "email smtp message",
    },
    Icon {
        name: "clock",
        path: "M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0M12 7v5l3.5 2",
        words: "time schedule",
    },
    Icon {
        name: "timer",
        path: "M9.5 2.5h5M4.5 14a7.5 7.5 0 1 0 15 0a7.5 7.5 0 1 0 -15 0M12 10v4.5M18 6.5l1.5-1.5",
        words: "timeout slow duration",
    },
    Icon {
        name: "rocket",
        path: "M12 2.5c3.5 2 5 6 4.5 10.5H7.5C7 8.5 8.5 4.5 12 2.5zM7.5 13L5 17h4.5M16.5 13L19 17h-4.5M10.5 9a1.5 1.5 0 1 0 3 0a1.5 1.5 0 1 0 -3 0M10.5 17c.3 2 .8 3 1.5 4 .7-1 1.2-2 1.5-4",
        words: "deploy release launch",
    },
    Icon {
        name: "power",
        path: "M12 3v8.5M7 6.2a8 8 0 1 0 10 0",
        words: "shutdown on off",
    },
    Icon {
        name: "restart",
        path: "M19.5 12a7.5 7.5 0 1 1-2.2-5.3M19.5 4v4.5H15",
        words: "reboot reload retry",
    },
    Icon {
        name: "cpu",
        path: "M6.5 6.5h11v11h-11zM9.5 9.5h5v5h-5zM9 3v3.5M15 3v3.5M9 17.5V21M15 17.5V21M3 9h3.5M3 15h3.5M17.5 9H21M17.5 15H21",
        words: "processor load",
    },
    Icon {
        name: "memory",
        path: "M2.5 7.5h19v9h-19zM6 16.5V19M10 16.5V19M14 16.5V19M18 16.5V19M6 11h3M11 11h3M16 11h2",
        words: "ram heap leak",
    },
    Icon {
        name: "disk",
        path: "M3.5 12l3-7h11l3 7v6.5h-17zM3.5 12h17M16.5 15.5h.01M13 15.5h.01",
        words: "drive storage io",
    },
    Icon {
        name: "file",
        path: "M6 3h8l4 4v14H6zM14 3v4h4M9 12h6M9 16h6",
        words: "document log",
    },
    Icon {
        name: "download",
        path: "M12 4v11M7.5 10.5L12 15l4.5-4.5M4.5 19.5h15",
        words: "receive pull",
    },
    Icon {
        name: "upload",
        path: "M12 15V4M7.5 8.5L12 4l4.5 4.5M4.5 19.5h15",
        words: "send push",
    },
    Icon {
        name: "link",
        path: "M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1",
        words: "url reference chain",
    },
    Icon {
        name: "zap",
        path: "M13 2.5L4.5 13.5H12l-1 8 8.5-11H12z",
        words: "lightning power spike",
    },
    Icon {
        name: "fire",
        path: "M12 21c-3.9 0-6.5-2.6-6.5-6 0-3 2-4.8 3.5-7 .5 1.6 1.4 2.5 2.4 3 0-3 1.4-5.6 3.6-7.5.3 3.3 4 5.4 4 11.5 0 3.4-2.6 6-6.5 6z",
        words: "hot critical burn",
    },
    Icon {
        name: "heart",
        path: "M12 20.5S3.5 15 3.5 8.8A4.6 4.6 0 0 1 12 6.6a4.6 4.6 0 0 1 8.5 2.2C20.5 15 12 20.5 12 20.5z",
        words: "health like",
    },
];

/// The picture with this name.
pub fn icon(name: &str) -> Option<&'static Icon> {
    ICONS.iter().find(|icon| icon.name == name)
}

/// The pictures that have every typed word in their name or beside it. Without a word: all.
pub fn find(typed: &str) -> Vec<&'static Icon> {
    let typed = typed.to_lowercase();
    let has = |icon: &&Icon| {
        typed
            .split_whitespace()
            .all(|word| icon.name.contains(word) || icon.words.contains(word))
    };
    ICONS.iter().filter(has).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use debrief_core::profile::MARKER_ICONS;

    #[test]
    fn there_is_a_picture_for_every_name_that_a_profile_may_use() {
        assert_eq!(ICONS.map(|icon| icon.name).as_slice(), MARKER_ICONS);
        for icon in ICONS {
            let known = |c: char| c.is_ascii_digit() || " .,-MmLlHhVvAaCcQqSsZz".contains(c);
            assert!(icon.path.starts_with('M') && icon.path.chars().all(known), "{}", icon.name);
        }
    }

    #[test]
    fn a_picture_is_found_by_its_name_and_by_other_words() {
        let found = |typed| find(typed).iter().map(|icon| icon.name).collect::<Vec<_>>();
        assert_eq!(found("bug"), ["bug"]);
        assert_eq!(found("SQL storage"), ["database"]);
        assert_eq!(found("sql rocket"), [""; 0]);
        assert_eq!(found(" ").len(), 36);
        assert_eq!(icon("heart").map(|icon| icon.words), Some("health like"));
        assert_eq!(icon("unicorn"), None);
    }
}
