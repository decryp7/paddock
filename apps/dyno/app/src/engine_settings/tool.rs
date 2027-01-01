//! "Disk health tool" in the settings: smartmontools, fetched from its publisher when the person clicks, and installed by the helper.

use super::doing::{kept, Doing, Over};
use super::helper::{Helper, Looks};
use crate::data::{all, Asked, Came, Counts, From, How, Question};
use crate::pages::parts::{badge, column, note, row, said, Tone};
use dyno_core::jobs::JobSpec;
use dyno_core::protocol::{Reply, Request};
use dyno_core::tool_offer::{OfferState, ToolOffer, ToolSource};
use gpui::button::{Button, Kind};
use gpui::number::{Region, Thousand};
use gpui::theme::Theme;
use gpui::{App, AppContext, Context, Div, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Window};
use paddock_desktop::browser;
use paddock_desktop::settings::{self, Part};

pub(super) const SECTION: &str = "disk-tool";

/// What Dyno can install, and what is there.
#[derive(Debug, Clone, PartialEq)]
struct Offer;

impl Question for Offer {
    type Answer = ToolOffer;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<ToolOffer> {
        How::Ask(Request::ToolOffer, |reply| match reply {
            Reply::ToolOffer(offer) => Some(*offer),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the disk health tool".into()
    }

    fn from(_: &ToolOffer) -> From {
        From::Asked
    }
}

/// How an offer stands, in a word and a sentence that says what to do.
fn face(offer: &ToolOffer) -> (String, Tone, String) {
    let name = &offer.name;
    match &offer.state {
        OfferState::Available => (
            "Not installed".into(),
            Tone::Info,
            format!("Disk wear and health need {name}. Dyno can download it from its publisher and install it through the helper."),
        ),
        OfferState::Installed(version) => (
            format!("Installed (version {version})"),
            Tone::Good,
            match &offer.source {
                Some(ToolSource::Helper) => format!("{name} is installed by the helper; disk health readings use that copy."),
                Some(ToolSource::Dyno) => format!("{name} is installed in Dyno's own folder; disk health readings use that copy."),
                Some(ToolSource::Own(place)) => format!(
                    "Dyno found {name} that you installed ({place}); disk health readings use it for the disks that the system lets an \
                     ordinary account read. Turn on administrator readings to read the others."
                ),
                None => format!("{name} is installed; disk health readings use it."),
            },
        ),
        OfferState::NeedsHelper(why) => ("Needs the helper".into(), Tone::Info, why.clone()),
        OfferState::NotHere(why) => ("Not offered here".into(), Tone::Info, why.clone()),
    }
}

struct Tool {
    asked: Entity<Asked<Offer>>,
    doing: Entity<Doing>,
    /// What came of the last installation that ended well.
    installed: Installed,
    _hears: [Subscription; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Installed {
    /// There was none, or the tool is seen.
    Nothing,
    /// It is not known yet whether Dyno sees the tool.
    IsLooked,
    /// Dyno doesn't see it.
    Unseen,
}

impl Tool {
    fn new(cx: &mut Context<Self>) -> Self {
        let asked = cx.new(Asked::new);
        let doing = cx.new(|_| Doing::default());
        let ends = cx.subscribe(&doing, |this: &mut Self, _, over: &Over, cx| {
            if over.done {
                this.installed = Installed::IsLooked;
            }
            this.asks(cx);
        });
        let came = cx.subscribe(&asked, |this: &mut Self, _, _: &Came, cx| {
            let is_there = |offer: &ToolOffer| matches!(offer.state, OfferState::Installed(_));
            let Ok(is_there) = this.asked.read(cx).current(cx).map(is_there) else {
                return;
            };
            if is_there {
                this.installed = Installed::Nothing;
            } else if this.installed == Installed::IsLooked {
                this.installed = Installed::Unseen;
            }
        });
        // The helper installs it and says whether it is there, so what is known of the helper decides what is offered.
        let helper = kept(Helper::new, cx);
        let helper = cx.subscribe(&helper, |this: &mut Self, _, _: &Came, cx| {
            this.asked.update(cx, Asked::again_quietly);
        });
        Self {
            asked,
            doing,
            installed: Installed::Nothing,
            _hears: [ends, came, helper],
        }
    }

    fn asks(&mut self, cx: &mut Context<Self>) {
        self.asked.update(cx, |asked, cx| asked.ask(Offer, cx));
    }
}

struct Page {
    tool: Entity<Tool>,
    /// What is offered depends on the helper, also when nobody opens the helper's own section.
    _looks: Entity<Looks>,
    _hears: [Subscription; 2],
}

pub(super) fn start(cx: &mut App) {
    settings::add_part(
        SECTION,
        "disk health tool, smartmontools, SMART, wear, download, install",
        cx,
        |_, cx| cx.new(Page::new),
    );
}

impl Part for Page {}

impl Page {
    fn new(cx: &mut Context<Self>) -> Self {
        let tool = kept(Tool::new, cx);
        let (asked, doing) = (tool.read(cx).asked.clone(), tool.read(cx).doing.clone());
        tool.update(cx, Tool::asks);
        Self {
            tool,
            _looks: cx.new(Looks::new),
            _hears: [
                cx.observe(&asked, |_, _, cx| cx.notify()),
                cx.observe(&doing, |_, _, cx| cx.notify()),
            ],
        }
    }

    fn known(&self, offer: &ToolOffer, cx: &App) -> Div {
        let (t, tool) = (Theme::get(cx), self.tool.read(cx));
        let (label, tone, words) = face(offer);
        let doing = tool.doing.read(cx);
        let is_at_work = doing.is_at_work();
        // What was offered before it began is no longer so.
        let (label, tone) = if is_at_work {
            ("Installing".into(), Tone::Info)
        } else {
            (label, tone)
        };
        let facts = (offer.size > 0).then(|| {
            let words = format!(
                "{} {}, {} from {}. Licence {}. Dyno checks the size and the SHA-256 that it knows before the helper installs it, and keeps \
                 no copy of the installer.",
                offer.name,
                offer.version,
                Region::get(cx).size(offer.size, Thousand::Storage),
                offer.from,
                offer.licence
            );
            said(t.text.label, words).text_color(t.colors.text_muted)
        });
        let page = column(t.space.s3)
            .child(row(t.space.s2).child(badge(label, tone, cx)))
            .children((!is_at_work).then(|| said(t.text.body, words)))
            .children(facts)
            .children(doing.draw("tool-ended", None, cx));
        if is_at_work {
            return page;
        }
        let unseen = (tool.installed == Installed::Unseen).then(|| {
            let words = format!(
                "The installation finished, but Dyno can't see {} yet: the helper doesn't name it. Wait a moment and choose \"Check again\". \
                 If it stays like this, turn administrator readings off and on again. That installs the helper anew.",
                offer.name
            );
            note("tool-unseen", Tone::Warning, words, cx)
        });
        let install = (offer.state == OfferState::Available).then(|| {
            let (doing, tool) = (self.tool.read(cx).doing.clone(), offer.tool);
            Button::new("tool-install", Kind::Main, format!("Download and install {}", offer.name)).on_click(move |_, _, cx| {
                let says = "Dyno downloads the tool, checks it, and has it installed.";
                doing.update(cx, |doing, cx| doing.begins(JobSpec::InstallTool { tool }, says, cx));
            })
        });
        let source = offer.source_url.clone();
        // Another program opens it, so only a web address goes there.
        let source = (offer.size > 0 && source.starts_with("https://")).then(|| {
            Button::new("tool-source", Kind::Ordinary, "Open the source and signing key")
                .on_click(move |_, _, cx| browser::open(&source, cx).detach())
        });
        let tool = self.tool.clone();
        let again = Button::new("tool-again", Kind::Ordinary, "Check again").on_click(move |_, _, cx| tool.update(cx, Tool::asks));
        page.children(unseen)
            .child(row(t.space.s2).flex_wrap().children(install).children(source).child(again))
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let asked = self.tool.read(cx).asked.read(cx);
        all(asked).draw("tool-offer", |offer| self.known(offer, cx), cx)
    }
}

#[cfg(test)]
pub(super) fn answers(offer: ToolOffer, cx: &mut App) {
    let asked = kept(Tool::new, cx).read(cx).asked.clone();
    asked.update(cx, |asked, cx| asked.answer(Ok(offer), cx));
}

#[cfg(test)]
pub(super) fn is_over(cx: &mut App) {
    let doing = kept(Tool::new, cx).read(cx).doing.clone();
    doing.update(cx, |_, cx| cx.emit(Over { done: true }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::helper::HelperHost;
    use dyno_core::tool_offer::{smartmontools_offer, InstalledTool, PinFacts};

    #[test]
    fn each_offer_says_what_to_do() {
        let pin = || {
            Some(PinFacts {
                version: "7.5".into(),
                size: 1_500_000,
                from: "example.org".into(),
                licence: "GPL-2.0-or-later".into(),
                source_url: "https://example.org".into(),
            })
        };
        let there = |source| {
            Some(InstalledTool {
                version: "7.4".into(),
                source,
            })
        };
        let windows = HelperHost::Windows;
        for (offer, label, tone, says) in [
            (
                smartmontools_offer(windows, pin(), true, None),
                "Not installed",
                Tone::Info,
                "download it from its publisher",
            ),
            (
                smartmontools_offer(windows, pin(), false, None),
                "Needs the helper",
                Tone::Info,
                "Turn on",
            ),
            (
                smartmontools_offer(HelperHost::Linux, None, true, None),
                "Not offered here",
                Tone::Info,
                "package manager",
            ),
            (
                smartmontools_offer(windows, pin(), true, there(ToolSource::Helper)),
                "Installed (version 7.4)",
                Tone::Good,
                "installed by the helper",
            ),
            (
                smartmontools_offer(windows, pin(), true, there(ToolSource::Dyno)),
                "Installed (version 7.4)",
                Tone::Good,
                "Dyno's own folder",
            ),
            (
                smartmontools_offer(windows, pin(), true, there(ToolSource::Own("/usr/sbin/smartctl".into()))),
                "Installed (version 7.4)",
                Tone::Good,
                "that you installed (/usr/sbin/smartctl)",
            ),
        ] {
            let (found, colour, words) = face(&offer);
            assert_eq!((found.as_str(), colour), (label, tone));
            assert!(words.contains(says), "{words}");
        }
    }
}
