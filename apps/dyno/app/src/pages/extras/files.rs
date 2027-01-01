//! Large files and files with the same content, in a folder that the person chooses. It only looks.

use super::{kept, today};
use crate::data::{self, Asked, Counts, From, How, Question};
use crate::pages::lines;
use crate::pages::lines::{answered, file, fixed, hears, list, middle, name_of, number, wide, words, Group, Holds, Line, List};
use crate::pages::parts::{column, note, row, said, Tone};
use crate::pages::trouble;
use crate::pages::words::{count, moment};
use dyno_core::extras::files::{FinderMode, FinderQuery, FinderResult, FoundFile};
use dyno_core::jobs::{JobOutput, JobSpec};
use dyno_core::time::Timestamp;
use gpui::button::{Button, Kind};
use gpui::number::{Region, Thousand};
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{
    div, px, AnyElement, App, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled,
    Subscription, Window,
};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use paddock_desktop::state::Instead;

/// What a person can look for.
const MODES: [(FinderMode, &str); 3] = [
    (FinderMode::Both, "Both"),
    (FinderMode::Large, "Large files"),
    (FinderMode::Duplicates, "Copies"),
];

/// How large a file has to be, as file managers count.
const SIZES: [(u64, &str); 4] = [
    (50_000_000, "50 MB"),
    (100_000_000, "100 MB"),
    (500_000_000, "500 MB"),
    (1_000_000_000, "1 GB"),
];

/// What the person wants to find.
pub(super) struct Wanted {
    pub(super) folder: Option<String>,
    mode: FinderMode,
    min_bytes: u64,
    /// Why no folder was chosen.
    refused: Option<String>,
}

impl Default for Wanted {
    fn default() -> Self {
        Self {
            folder: None,
            mode: FinderMode::Both,
            min_bytes: SIZES[1].0,
            refused: None,
        }
    }
}

/// A search in a folder.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Find(FinderQuery);

impl Question for Find {
    type Answer = FinderResult;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<FinderResult> {
        How::Job(JobSpec::FindFiles { query: self.0.clone() }, |output| match output {
            JobOutput::Finder(found) => Some(*found),
            _ => None,
        })
    }

    /// "made-up, large files, at least 1 GB".
    fn words(&self, region: &Region) -> String {
        let looks_for = match self.0.mode {
            FinderMode::Both => "large files and copies",
            FinderMode::Large => "large files",
            FinderMode::Duplicates => "copies",
        };
        format!(
            "{}, {looks_for}, at least {}",
            middle(&self.0.folder, 48),
            size(self.0.min_bytes, region)
        )
    }

    fn from(_: &FinderResult) -> From {
        From::Asked
    }
}

/// The tab.
pub(super) struct Files {
    read: Entity<Asked<Find>>,
    wanted: Entity<Wanted>,
    list: List,
    /// The day that the times were written on.
    pub(super) today: Option<Date>,
    _hears: [Subscription; 3],
}

impl Files {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let columns = vec![
            wide("file", "File", 1.0).always(),
            fixed("size", "Size", 120.0).number(),
            fixed("changed", "Changed", 170.0).number().from_width(560.0),
        ];
        let (read, wanted) = (Asked::<Find>::kept(cx), kept::<Wanted>(cx));
        let [came, draws] = hears(&read, Self::sees, cx);
        let mut tab = Self {
            list: list(columns, None, "", cx),
            today: None,
            _hears: [came, draws, cx.observe(&wanted, |_, _, cx| cx.notify())],
            read,
            wanted,
        };
        tab.sees(cx);
        tab
    }

    fn sees(&mut self, cx: &mut Context<Self>) {
        self.today = today(cx);
        let now = data::standing(cx).time();
        let groups = answered(&self.read, cx).map(|found| groups(found, now, &TimeZone::system(), Region::get(cx)));
        self.list.holds(groups.unwrap_or_default(), cx);
        cx.notify();
    }

    /// Changes what is wanted, and looks for it when there is a folder.
    fn wants(&mut self, change: impl FnOnce(&mut Wanted), cx: &mut Context<Self>) {
        let query = self.wanted.update(cx, |wanted, cx| {
            change(wanted);
            cx.notify();
            wanted.folder.clone().map(|folder| FinderQuery {
                folder,
                mode: wanted.mode,
                min_bytes: wanted.min_bytes,
            })
        });
        if let Some(query) = query {
            self.read.update(cx, |read, cx| read.ask(Find(query), cx));
        }
    }

    fn chooses(&mut self, cx: &mut Context<Self>) {
        let picks = data::command(cx, |commands| commands.pick_folder());
        cx.spawn(async move |tab, cx| {
            let picked = picks.await;
            // conformance: dropped-error — the person left the page, and nothing is looked for
            let _ = tab.update(cx, |tab, cx| {
                // at once: the folder that the person chose.
                match picked.into_result() {
                    Ok(Some(folder)) => tab.wants(
                        |wanted| {
                            wanted.folder = Some(folder);
                            wanted.refused = None;
                        },
                        cx,
                    ),
                    Ok(None) => {}
                    Err(e) => tab.wanted.update(cx, |wanted, cx| {
                        wanted.refused = Some(trouble::said(&e));
                        cx.notify();
                    }),
                }
            });
        })
        .detach();
    }

    fn bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = Theme::get(cx);
        let wanted = self.wanted.read(cx);
        let muted = |words: &'static str| said(t.text.body, words).text_color(t.colors.text_muted);
        let label = if wanted.folder.is_some() {
            "Choose another folder…"
        } else {
            "Choose a folder…"
        };
        let folder = wanted.folder.clone().map(|folder| {
            div()
                .id("folder")
                .debug_selector(|| "folder".into())
                .min_w(px(0.0))
                .truncate()
                .text_color(t.colors.text_muted)
                .child(middle(&folder, 48))
                .tooltip(tip(folder))
        });
        let modes = MODES.map(|(mode, label)| {
            let button = Button::new(label, Kind::Ordinary, label).chosen(mode == wanted.mode);
            button.on_click(cx.listener(move |tab, _, _, cx| {
                if tab.wanted.read(cx).mode != mode {
                    tab.wants(|wanted| wanted.mode = mode, cx);
                }
            }))
        });
        let sizes = SIZES.map(|(bytes, label)| {
            let button = Button::new(label, Kind::Ordinary, label).chosen(bytes == wanted.min_bytes);
            button.on_click(cx.listener(move |tab, _, _, cx| {
                if tab.wanted.read(cx).min_bytes != bytes {
                    tab.wants(|wanted| wanted.min_bytes = bytes, cx);
                }
            }))
        });
        let choose = Button::new("choose-folder", Kind::Main, label).on_click(cx.listener(|tab, _, _, cx| tab.chooses(cx)));
        column(t.space.s2).child(row(t.space.s3).child(choose).children(folder)).child(
            row(t.space.s2)
                .flex_wrap()
                .child(muted("Look for"))
                .children(modes)
                .child(muted("of at least"))
                .children(sizes),
        )
    }

    fn found(&self, found: &FinderResult, cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        let mut looked = looked(found, Region::get(cx));
        if found.large.is_empty() && found.duplicates.is_empty() {
            let more = format!("{} {looked}", nothing(found, Region::get(cx)));
            return Instead::nothing("no-files", "Nothing found in this folder", more).into_any_element();
        }
        if !found.duplicates.is_empty() {
            looked += " Copies are listed oldest first.";
        }
        column(t.space.s3)
            .size_full()
            .child(
                row(t.space.s2)
                    .children(super::folds(&self.list, false, cx))
                    .child(said(t.text.body, looked).flex_1().min_w(px(0.0)).text_color(t.colors.text_muted)),
            )
            .child(div().flex_1().min_h(px(0.0)).child(self.list.clone()))
            .into_any_element()
    }
}

impl Render for Files {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.today != today(cx) {
            self.sees(cx);
        }
        let t = Theme::get(cx);
        let wanted = self.wanted.read(cx);
        let refused = wanted
            .refused
            .clone()
            .map(|why| note("folder-refused", Tone::Danger, why, cx).into_any_element());
        let body = if wanted.folder.is_some() {
            let found = self.read.read(cx).draw("files", |found| self.found(found, cx), cx);
            div().flex_1().min_h(px(0.0)).child(found).into_any_element()
        } else {
            let more =
                "Choose a folder and Dyno lists its biggest files and files with identical content. It only reads and never moves or \
                        removes a file.";
            Instead::nothing("no-folder", "Find big and duplicate files", more).into_any_element()
        };
        column(t.space.s3).size_full().child(self.bar(cx)).children(refused).child(body)
    }
}

/// As file managers count.
fn size(bytes: u64, region: &Region) -> String {
    region.size(bytes, Thousand::Storage)
}

/// The large files first, then each set of copies.
fn groups(found: &FinderResult, now: Timestamp, zone: &TimeZone, region: &Region) -> Vec<Group> {
    let line = |f: &FoundFile| -> Line {
        vec![
            file(&f.path),
            number(f.bytes as f64, |_| size(f.bytes, region)),
            words(moment(f.modified, now, zone, region)),
        ]
    };
    let large = (!found.large.is_empty()).then(|| {
        let bytes = found.large.iter().fold(0_u64, |sum, f| sum.saturating_add(f.bytes));
        let many = count(found.large.len() as u64, "file", "files", region);
        Group {
            heading: Some(format!("Large files ({many}, {})", size(bytes, region))),
            lines: found.large.iter().map(line).collect(),
        }
    });
    let copies = found.duplicates.iter().map(|group| {
        let many = count(group.files.len() as u64, "copy", "copies", region);
        let name = group.files.first().map_or("a file", |f| name_of(&f.path));
        let (each, wasted) = (size(group.bytes_each, region), size(group.wasted_bytes, region));
        Group {
            heading: Some(format!("{many} of {name} ({each} each, {wasted} wasted)")),
            lines: group.files.iter().map(line).collect(),
        }
    });
    large.into_iter().chain(copies).collect()
}

/// What was not found, and what the person can do.
fn nothing(found: &FinderResult, region: &Region) -> String {
    let least = size(found.min_bytes, region);
    let what = match found.mode {
        FinderMode::Large => format!("No file of at least {least} was found."),
        FinderMode::Duplicates => format!("No files of at least {least} with the same content were found."),
        FinderMode::Both => format!("No file of at least {least} and no copies of that size were found."),
    };
    let next = if found.min_bytes > SIZES[0].0 {
        "Choose a smaller size or another folder."
    } else {
        "Choose another folder."
    };
    format!("{what} {next}")
}

/// How far the search came.
fn looked(found: &FinderResult, region: &Region) -> String {
    let mut words = format!("Looked at {}", count(found.scanned.into(), "file", "files", region));
    match &found.limit {
        Some(limit) => words += &format!(" before a limit. {}", limit.message),
        None => words.push('.'),
    }
    if found.unreadable > 0 {
        let were = if found.unreadable == 1 { "was" } else { "were" };
        let folders = count(found.unreadable.into(), "folder", "folders", region);
        words += &format!(" {folders} could not be read and {were} left out.");
    }
    for (listed, left_out, what) in [
        (found.large.len(), found.large_left_out, "largest files"),
        (
            found.duplicates.len(),
            found.duplicates_left_out,
            "sets of copies that waste the most",
        ),
    ] {
        if left_out > 0 {
            let listed = region.number(listed as f64, 0);
            words += &format!(" Only the {listed} {what} are listed{}", lines::left_out(left_out, region));
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::super::tests::{british, plain, said_by};
    use super::*;
    use dyno_core::extras::files::{DuplicateGroup, FinderLimit, LimitHit};

    fn found(path: &str, bytes: u64) -> FoundFile {
        FoundFile {
            id: path.into(),
            path: path.into(),
            bytes,
            modified: Timestamp(0),
        }
    }

    /// Who looks for copies often has two folders of one name (383).
    #[test]
    fn an_earlier_search_names_the_whole_folder() {
        let words = |folder: &str| {
            let query = FinderQuery {
                folder: folder.into(),
                mode: FinderMode::Both,
                min_bytes: SIZES[0].0,
            };
            plain(&Find(query).words(&british()))
        };
        assert!(words("/old/Photos").starts_with("/old/Photos, large files and copies, at least "));
        assert_ne!(words("/old/Photos"), words("/backup/Photos"));
    }

    #[test]
    fn large_files_come_before_the_copies() {
        let result = FinderResult {
            large: vec![found("/films/raw.mov", 3_000_000_000), found("/films/cut.mov", 1_200_000_000)],
            duplicates: vec![DuplicateGroup {
                bytes_each: 400_000_000,
                wasted_bytes: 400_000_000,
                files: vec![found(r"C:\a\one.zip", 400_000_000), found("/b/two.zip", 400_000_000)],
            }],
            ..FinderResult::default()
        };
        let groups = groups(&result, Timestamp(86_400_000), &TimeZone::UTC, &british());
        assert_eq!(
            said_by(&groups),
            [
                "Large files (2 files, 4.2 GB)",
                "/films/raw.mov | 3 GB | 1 Jan 1970, 00:00",
                "/films/cut.mov | 1.2 GB | 1 Jan 1970, 00:00",
                "2 copies of one.zip (400 MB each, 400 MB wasted)",
                r"C:\a\one.zip | 400 MB | 1 Jan 1970, 00:00",
                "/b/two.zip | 400 MB | 1 Jan 1970, 00:00",
            ]
        );
        assert!(super::groups(&FinderResult::default(), Timestamp(0), &TimeZone::UTC, &british()).is_empty());
    }

    #[test]
    fn it_says_what_was_not_found() {
        let says = |mode, min_bytes| {
            let result = FinderResult {
                mode,
                min_bytes,
                ..FinderResult::default()
            };
            plain(&nothing(&result, &british()))
        };
        assert_eq!(
            says(FinderMode::Large, 1_000_000_000),
            "No file of at least 1 GB was found. Choose a smaller size or another folder."
        );
        assert_eq!(
            says(FinderMode::Duplicates, 100_000_000),
            "No files of at least 100 MB with the same content were found. Choose a smaller size or another folder."
        );
        assert_eq!(
            says(FinderMode::Both, 50_000_000),
            "No file of at least 50 MB and no copies of that size were found. Choose another folder."
        );
    }

    #[test]
    fn a_list_that_was_cut_says_how_many_are_left_out() {
        let result = FinderResult {
            scanned: 9000,
            large: vec![found("/a", 1); 200],
            large_left_out: 1300,
            duplicates_left_out: 0,
            ..FinderResult::default()
        };
        assert_eq!(
            plain(&looked(&result, &british())),
            "Looked at 9,000 files. Only the 200 largest files are listed, 1,300 more are not."
        );
        let both = FinderResult {
            large_left_out: 0,
            duplicates: vec![
                DuplicateGroup {
                    bytes_each: 1,
                    wasted_bytes: 1,
                    files: Vec::new()
                };
                100
            ],
            duplicates_left_out: 1,
            ..result
        };
        assert!(plain(&looked(&both, &british())).ends_with("Only the 100 sets of copies that waste the most are listed, 1 more is not."));
    }

    #[test]
    fn it_says_how_far_it_looked() {
        let says = |scanned, unreadable, limit: Option<&str>| {
            let result = FinderResult {
                scanned,
                unreadable,
                limit: limit.map(|message| LimitHit {
                    limit: FinderLimit::Files,
                    message: message.into(),
                }),
                ..FinderResult::default()
            };
            plain(&looked(&result, &british()))
        };
        assert_eq!(says(1, 0, None), "Looked at 1 file.");
        assert_eq!(
            says(1204, 1, None),
            "Looked at 1,204 files. 1 folder could not be read and was left out."
        );
        assert_eq!(
            says(9, 2, Some("It stops there.")),
            "Looked at 9 files before a limit. It stops there. 2 folders could not be read and were left out."
        );
    }
}
