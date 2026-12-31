//! "Online data" in the settings: what goes online for the map, and a switch for each.

use super::doing::{kept, looks_each};
use crate::data::{self, all, Asked, Counts, From, How, Question};
use crate::dto::CommandError;
use crate::pages::parts::{column, note, said, Tone};
use crate::pages::trouble;
use dyno_core::intel_lists::{GeoStatus, IntelEdit, IntelStatus, NetSwitches};
use dyno_core::protocol::{Reply, Request};
use gpui::component::checkbox::Checkbox;
use gpui::component::Disableable;
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{App, AppContext, Context, Div, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Task, Window};
use paddock_desktop::settings::{self, Part};
use std::time::Duration;

pub(super) const SECTION: &str = "online-data";

/// A download ends without a word.
const EACH: Duration = Duration::from_secs(60);

/// The switches, and what is there of the databases.
#[derive(Debug, Clone, PartialEq)]
struct Online;

impl Question for Online {
    type Answer = IntelStatus;
    const COUNTS: Counts = Counts::each(EACH);

    fn how(&self) -> How<IntelStatus> {
        How::Ask(Request::IntelStatus, |reply| match reply {
            Reply::Intel(status) => Some(*status),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the online data".into()
    }

    fn from(_: &IntelStatus) -> From {
        From::Asked
    }
}

/// A switch: its name in the window, its words, and where it stands.
type Row = (&'static str, &'static str, Switch);

/// Where one of them stands.
type Switch = fn(&mut NetSwitches) -> &mut bool;

const SWITCHES: [Row; 2] = [
    ("online-databases", "Download the location databases (DB-IP, once a month)", |s| {
        &mut s.location_databases
    }),
    (
        "online-own-location",
        "Find my location from my public IP (asks Cloudflare, or ipify, for your address)",
        |s| &mut s.own_location,
    ),
];

/// What is there of the databases, and where this computer is taken to be.
fn there(geo: &GeoStatus) -> String {
    let database = match (&geo.db_date, geo.database_on) {
        (Some(date), true) => format!("Location database of {date}."),
        (None, true) => "Location database of an unknown date.".into(),
        (_, false) => "No location database yet.".into(),
    };
    match geo.home_source.trim_end_matches('.') {
        "" => database,
        home => format!("{database} {home}."),
    }
}

struct Page {
    asked: Entity<Asked<Online>>,
    /// The change that is on its way.
    saves: Option<Task<()>>,
    wrong: Option<SharedString>,
    _looks: Task<()>,
    _hears: Subscription,
}

pub(super) fn start(cx: &mut App) {
    settings::add_part(
        SECTION,
        "online data, map, location, databases, DB-IP, Cloudflare, ipify, public IP, download",
        cx,
        |_, cx| cx.new(Page::new),
    );
}

impl Part for Page {}

impl Page {
    fn new(cx: &mut Context<Self>) -> Self {
        let asked = kept(Asked::<Online>::new, cx);
        asked.update(cx, |asked, cx| asked.ask(Online, cx));
        Self {
            _hears: cx.observe(&asked, |_, _, cx| cx.notify()),
            _looks: looks_each(EACH, &asked, cx),
            asked,
            saves: None,
            wrong: None,
        }
    }

    /// Turns this one on or off, whatever the others are by then. Whoever has seen the page has read what goes online.
    fn sets(&mut self, switch: Switch, on: bool, cx: &mut Context<Self>) {
        if self.saves.is_some() {
            return;
        }
        let saved = data::command(cx, move |commands| {
            let Reply::Intel(status) = commands.ask(Request::IntelStatus)? else {
                return Err(CommandError::internal(
                    "The agent gave another answer than its online data. Restart Dyno.",
                ));
            };
            let mut switches = status.geo.switches;
            *switch(&mut switches) = on;
            switches.first_run_note_seen = true;
            let edit = IntelEdit::SetSwitches { switches };
            commands.ask(Request::IntelEdit { edit })?;
            Ok(switches)
        });
        self.saves = Some(cx.spawn(async move |page, cx| {
            let saved = saved.await;
            // conformance: dropped-error — the settings are closed
            let _ = page.update(cx, |page, cx| {
                page.saves = None;
                page.wrong = saved.problem().map(|e| trouble::said(e).into());
                // Other lines of the page follow from the switches.
                page.asked.update(cx, |asked, cx| {
                    asked.takes(saved, |status, switches| status.geo.switches = switches);
                    asked.ask(Online, cx);
                });
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn known(&self, status: &IntelStatus, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let quiet = |words: String| said(t.text.label, words).text_color(t.colors.text_muted);
        let switches = SWITCHES.map(|(id, label, part)| {
            let is_on = *part(&mut status.geo.switches.clone());
            let set = cx.listener(move |page, on: &bool, _, cx| page.sets(part, *on, cx));
            Checkbox::new(id)
                .label(label)
                .checked(is_on)
                .disabled(self.saves.is_some())
                .on_change(set)
        });
        let wrong = self.wrong.clone().map(|why| note("online-wrong", Tone::Danger, why, cx));
        column(t.space.s3)
            .child(said(t.text.body, status.first_run_note.clone()))
            .children(switches)
            .children(wrong)
            .child(quiet(there(&status.geo)))
            .child(quiet(status.geo.attribution.clone()))
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let asked = self.asked.clone();
        let asked = asked.read(cx);
        all(asked).draw("online-now", |status| self.known(status, cx), cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_there_of_the_databases_is_said() {
        let geo = |database_on, date: Option<&str>, home: &str| GeoStatus {
            database_on,
            db_date: date.map(Into::into),
            home_source: home.into(),
            ..GeoStatus::default()
        };
        for (geo, says) in [
            (geo(false, None, ""), "No location database yet."),
            (
                geo(true, Some("2026-12-01"), "Your location: from your region setting"),
                "Location database of 2026-12-01. Your location: from your region setting.",
            ),
            (geo(true, None, "Not known."), "Location database of an unknown date. Not known."),
        ] {
            assert_eq!(there(&geo), says);
        }
    }
}
