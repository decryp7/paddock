//! The software of this computer, and the report about it and the hardware.

use super::kept;
use crate::commands::Export;
use crate::data::{self, Asked, Counts, From, How, Question};
use crate::dto::CommandError;
use crate::pages::lines::{answered, fixed, list, name_of, short, wide, words, Holds, Line, List};
use crate::pages::parts::{column, note, row, said, Tone};
use crate::pages::trouble;
use crate::pages::words::{count, moment, Short};
use dyno_core::extras::software::{InventoryFormat, SoftwareInventory, SoftwareItem};
use dyno_core::jobs::{JobOutput, JobSpec};
use dyno_core::protocol::Reply;
use gpui::button::{Button, Kind};
use gpui::component::input::{InputEvent, InputState};
use gpui::field::Field;
use gpui::menu::{self, At, Entry};
use gpui::number::{Region, Thousand};
use gpui::select::selectable;
use gpui::table::{Order, Sort};
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, App, AppContext, ClickEvent, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Window,
};
use jiff::tz::TimeZone;
use paddock_desktop::state::Instead;

/// What became of the report.
#[derive(Default)]
struct Report {
    saving: bool,
    /// What was saved and where, or why not.
    said: Option<Result<(String, String), String>>,
}

/// The tab.
pub(super) struct Inventory {
    read: Entity<Asked<Installed>>,
    report: Entity<Report>,
    list: List,
    /// The list has a column for the publisher.
    publishers: bool,
    search: Entity<InputState>,
    menu: menu::Open,
    _hears: [Subscription; 4],
}

/// What is installed.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Installed;

impl Question for Installed {
    type Answer = SoftwareInventory;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<SoftwareInventory> {
        How::Job(JobSpec::SoftwareInventory, |output| match output {
            JobOutput::Software(answer) => Some(*answer),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the software".into()
    }

    fn from(software: &SoftwareInventory) -> From {
        match (software.saved_at, software.read_at) {
            // The agent gives the list it has kept, and could not read the system again, or is reading it.
            (Some(at), _) if software.unavailable.is_some() => From::Then(at),
            (Some(at), _) => From::ReadsAnother(at),
            (None, Some(at)) => From::Then(at),
            (None, None) => From::Asked,
        }
    }
}

impl Inventory {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (read, report) = (Asked::<Installed>::kept(cx), kept::<Report>(cx));
        read.update(cx, |read, cx| read.first(Installed, cx));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search installed software"));
        let [came, draws] = super::hears(&read, Self::sees, cx);
        let mut tab = Self {
            list: programs_table(true, cx),
            publishers: true,
            _hears: [
                came,
                draws,
                cx.observe(&report, |_, _, cx| cx.notify()),
                cx.subscribe(&search, |tab: &mut Self, search, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        let text = search.read(cx).value().to_string();
                        tab.list.searches(&text, cx);
                        cx.notify();
                    }
                }),
            ],
            read,
            report,
            search,
            menu: None,
        };
        tab.sees(cx);
        tab
    }

    fn sees(&mut self, cx: &mut Context<Self>) {
        let software = answered(&self.read, cx);
        let publishers = software.is_none_or(|s| names_publishers(&s.items));
        let lines = software.map(|s| s.items.iter().map(line).collect());
        if publishers != self.publishers {
            self.publishers = publishers;
            self.list = programs_table(publishers, cx);
            let search = self.search.read(cx).value().to_string();
            self.list.searches(&search, cx);
        }
        self.list.holds_lines(lines.unwrap_or_default(), cx);
        cx.notify();
    }

    fn opens_menu(&mut self, click: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let entry = |label, format| {
            let tab = cx.weak_entity();
            Entry::new(label, move |_, cx| {
                // conformance: dropped-error — the menu closes with its page
                let _ = tab.update(cx, |tab, cx| tab.saves(format, cx));
            })
        };
        let entries = [
            entry("Markdown (readable)", InventoryFormat::Markdown),
            entry("JSON (for other tools)", InventoryFormat::Json),
        ];
        menu::open(
            entries,
            At::Point(click.position()),
            None,
            |tab: &mut Self| &mut tab.menu,
            self,
            window,
            cx,
        );
    }

    fn saves(&mut self, format: InventoryFormat, cx: &mut Context<Self>) {
        let saves = data::command(cx, move |commands| commands.export(Export::Inventory(format)));
        self.report.update(cx, |report, cx| {
            (report.saving, report.said) = (true, None);
            cx.notify();
            // It goes on when the person leaves the page.
            cx.spawn(async move |report, cx| {
                let answer = saves.await;
                // conformance: dropped-error — the program ends, and nobody reads the line
                let _ = report.update(cx, |report, cx| {
                    // at once: where the report was saved, which does not change.
                    (report.saving, report.said) = (false, saved(answer.into_result(), Region::get(cx)));
                    cx.notify();
                });
            })
            .detach();
        });
    }

    fn software(&self, software: &SoftwareInventory, cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        let kept = !software.items.is_empty();
        if let Some(why) = software.unavailable.as_ref().filter(|_| !kept) {
            return Instead::away("no-software", "The software list is not available", why.clone()).into_any_element();
        }
        if !kept {
            let more = "The system lists no installed programs that Dyno can read.";
            return Instead::nothing("no-software", "No software found", more).into_any_element();
        }
        let refused = software.unavailable.as_ref().map(|why| {
            let words = match software.saved_at {
                Some(at) => {
                    let (now, zone) = (data::standing(cx).time(), TimeZone::system());
                    let from = moment(at, now, &zone, Region::get(cx));
                    format!("The list is from {from}. Reading it again failed: {why}")
                }
                None => format!("Reading the list again failed: {why}"),
            };
            note("not-read-again", Tone::Warning, words, cx)
        });
        let cut = software.truncated.then(|| {
            let n = Region::get(cx).number(software.items.len() as f64, 0);
            let words = format!("This system has more packages than Dyno lists. The first {n} are shown.");
            note("cut-software", Tone::Info, words, cx)
        });
        column(t.space.s3)
            .size_full()
            .children(refused)
            .child(div().flex_1().min_h(px(0.0)).child(self.list.clone()))
            .children(cut)
            .into_any_element()
    }
}

impl Render for Inventory {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let report = self.report.read(cx);
        let label = if report.saving { "Saving…" } else { "Export report…" };
        let export = Button::new("export", Kind::Ordinary, label)
            .off(report.saving)
            .on_click(cx.listener(Self::opens_menu));
        let became = report.said.clone().map(|became| match became {
            Ok((words, path)) => column(t.space.s1)
                .child(note("report-saved", Tone::Good, words, cx))
                .child(selectable("report-path", path))
                .into_any_element(),
            Err(why) => note("report-refused", Tone::Danger, why, cx).into_any_element(),
        });
        let many = answered(&self.read, cx).map(|software| {
            let words = programs(self.list.shows(cx), software.items.len() as u64, Region::get(cx));
            said(t.text.body, words).text_color(t.colors.text_muted)
        });
        let list = self.read.read(cx).draw("software", |software| self.software(software, cx), cx);
        let search = Field::text("search-software", "", &self.search, cx).on(t.colors.bg);
        column(t.space.s3)
            .size_full()
            .child(
                row(t.space.s3)
                    .child(div().w(px(280.0)).child(search))
                    .children(many)
                    .child(div().flex_1())
                    .child(self.read.read(cx).refresh("read-software"))
                    .child(export),
            )
            .children(became)
            .child(div().flex_1().min_h(px(0.0)).child(list))
            .children(menu::shown(&self.menu))
    }
}

/// Not every system says who made a program. A column in which nothing is known helps nobody.
fn names_publishers(items: &[SoftwareItem]) -> bool {
    items.is_empty() || items.iter().any(|item| item.publisher.is_some())
}

fn programs_table(publishers: bool, cx: &mut App) -> List {
    let mut columns = vec![
        wide("name", "Name", 2.0).always().sorts(Order::Up),
        fixed("version", "Version", 190.0).from_width(520.0).sorts(Order::Up),
    ];
    let nothing = if publishers {
        columns.push(wide("publisher", "Publisher", 1.5).from_width(640.0).sorts(Order::Up));
        "Nothing matches. Try a shorter name or the publisher."
    } else {
        "Nothing matches. Try a shorter name."
    };
    let by_name = Sort {
        column: "name",
        order: Order::Up,
    };
    list(columns, Some(by_name), nothing, cx)
}

fn line(item: &SoftwareItem) -> Line {
    let named = |text: &Option<String>| short(Short::or(text.clone(), "The system's list does not name it."));
    vec![words(item.name.clone()), named(&item.version), named(&item.publisher)]
}

/// "120 programs", "3 of 120 programs", or nothing when there is no list.
fn programs(shown: u64, all: u64, region: &Region) -> String {
    match (shown, count(all, "program", "programs", region)) {
        _ if all == 0 => String::new(),
        (shown, all_of_them) if shown == all => all_of_them,
        (shown, all_of_them) => format!("{} of {all_of_them}", region.number(shown as f64, 0)),
    }
}

/// What is said about the report. `None`: the person did not choose a place.
fn saved(answer: Result<Option<Reply>, CommandError>, region: &Region) -> Option<Result<(String, String), String>> {
    match answer {
        Ok(Some(Reply::InventorySaved(saved))) => {
            let size = region.size(saved.bytes, Thousand::Storage);
            Some(Ok((format!("Saved {} ({size}) to:", name_of(&saved.path)), saved.path)))
        }
        Ok(Some(_)) => Some(Err(
            "It is not known whether the report was saved: the agent gave an answer of another kind.".into(),
        )),
        Ok(None) => None,
        Err(e) => Some(Err(trouble::said(&e))),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{british, plain};
    use super::*;
    use dyno_core::protocol::SavedInventory;
    use dyno_core::time::Timestamp;

    #[test]
    fn what_is_not_known_of_a_program_is_said() {
        let item = SoftwareItem {
            name: "Player".into(),
            version: None,
            publisher: Some("Studio".into()),
        };
        assert_eq!(super::super::tests::line(&line(&item)), "Player | not known | Studio");
    }

    #[test]
    fn publishers_have_a_column_where_the_system_names_any() {
        let item = |publisher: Option<&str>| SoftwareItem {
            name: "Player".into(),
            version: None,
            publisher: publisher.map(Into::into),
        };
        assert!(!names_publishers(&[item(None), item(None)]));
        assert!(names_publishers(&[item(None), item(Some("Studio"))]));
        assert!(names_publishers(&[]), "nobody has said anything yet");
    }

    /// A list that the agent has kept never looks as if it was read for this question (381).
    #[test]
    fn a_kept_list_has_the_time_of_its_reading() {
        let says = |saved_at, read_at, why: Option<&str>| {
            let list = SoftwareInventory {
                saved_at,
                read_at,
                unavailable: why.map(Into::into),
                ..SoftwareInventory::default()
            };
            match <Installed as Question>::from(&list) {
                From::Asked => "asked".into(),
                From::Then(at) => format!("then {}", at.millis()),
                From::ReadsAnother(at) => format!("reads another, then {}", at.millis()),
            }
        };
        let (saved, read) = (Some(Timestamp(5)), Some(Timestamp(7)));
        assert_eq!(says(None, None, None), "asked");
        assert_eq!(says(None, read, None), "then 7");
        assert_eq!(says(saved, None, None), "reads another, then 5");
        assert_eq!(says(saved, None, Some("No list.")), "then 5", "it could not be read again");
    }

    #[test]
    fn the_number_of_programs_follows_the_search() {
        let says = [(0, 0), (1, 1), (1204, 1204), (0, 1), (3, 1204)].map(|(shown, all)| plain(&programs(shown, all, &british())));
        assert_eq!(says, ["", "1 program", "1,204 programs", "0 of 1 program", "3 of 1,204 programs"]);
    }

    #[test]
    fn it_is_said_what_became_of_the_report() {
        let path = "/made/up/dyno-inventory.md";
        let reply = Reply::InventorySaved(SavedInventory {
            path: path.into(),
            bytes: 9,
        });
        let saved = |answer| super::saved(answer, &british());
        let (words, place) = saved(Ok(Some(reply))).unwrap().unwrap();
        assert_eq!(
            (plain(&words).as_str(), place.as_str()),
            ("Saved dyno-inventory.md (9 B) to:", path)
        );
        assert_eq!(saved(Ok(None)), None);
        assert_eq!(saved(Err(CommandError::bad("No room."))), Some(Err("No room.".into())));
        assert!(saved(Ok(Some(Reply::Ok))).unwrap().unwrap_err().contains("not known"));
    }
}
