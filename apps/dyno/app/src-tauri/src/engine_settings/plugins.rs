//! "Plugins" in the settings: which ones there are, and how each one is.

use super::doing::{kept, looks_each};
use crate::data::{all, Asked, Counts, From, How, Question};
use crate::pages::parts::{badge, column, row, said, Tone};
use dyno_core::protocol::{PluginInfo, PluginState, Reply, Request};
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{px, App, AppContext, Context, Div, Entity, FontWeight, IntoElement, ParentElement, Render, Styled, Subscription, Task, Window};
use paddock_desktop::settings::{self, Part};
use std::time::Duration;

pub(super) const SECTION: &str = "plugins";

/// One can stop at any time, without a word.
const EACH: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq)]
struct Plugins;

impl Question for Plugins {
    type Answer = Vec<PluginInfo>;
    const COUNTS: Counts = Counts::each(EACH);

    fn how(&self) -> How<Vec<PluginInfo>> {
        How::Ask(Request::Plugins, |reply| match reply {
            Reply::Plugins(all) => Some(all),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the plugins".into()
    }

    fn from(_: &Vec<PluginInfo>) -> From {
        From::Asked
    }
}

const fn face(state: PluginState) -> (&'static str, Tone) {
    match state {
        PluginState::Running => ("Running", Tone::Good),
        PluginState::Stopped => ("Stopped", Tone::Info),
        PluginState::Failed => ("Failed", Tone::Danger),
        PluginState::Quarantined => ("Paused after failures", Tone::Warning),
    }
}

struct Page {
    asked: Entity<Asked<Plugins>>,
    _looks: Task<()>,
    _hears: Subscription,
}

pub(super) fn start(cx: &mut App) {
    settings::add_part(SECTION, "plugins, extensions, sensors", cx, |_, cx| cx.new(Page::new));
}

/// The engine of a test has no plugins.
#[cfg(test)]
pub(super) fn answers(all: Result<Vec<PluginInfo>, crate::dto::CommandError>, cx: &mut App) {
    kept(Asked::<Plugins>::new, cx).update(cx, |asked, cx| asked.answer(all, cx));
}

impl Part for Page {}

impl Page {
    fn new(cx: &mut Context<Self>) -> Self {
        let asked = kept(Asked::<Plugins>::new, cx);
        asked.update(cx, |asked, cx| asked.ask(Plugins, cx));
        Self {
            _hears: cx.observe(&asked, |_, _, cx| cx.notify()),
            _looks: looks_each(EACH, &asked, cx),
            asked,
        }
    }
}

fn known(all: &[PluginInfo], cx: &App) -> Div {
    let t = Theme::get(cx);
    let quiet = |words: String| said(t.text.label, words).text_color(t.colors.text_muted);
    if all.is_empty() {
        return column(t.space.s1)
            .child(said(t.text.body, "No plugins installed").font_weight(FontWeight::MEDIUM))
            .child(quiet("Plugins run in their own process and can never take Dyno down.".into()));
    }
    column(t.space.s4).children(all.iter().map(|plugin| {
        let (label, tone) = face(plugin.state);
        let about = plugin.error.clone().unwrap_or_else(|| match plugin.contributes.join(", ") {
            none if none.is_empty() => "Nothing contributed yet".into(),
            some => some,
        });
        let name = row(t.space.s2)
            .child(said(t.text.body, plugin.name.clone()).font_weight(FontWeight::MEDIUM))
            .child(quiet(plugin.version.clone()))
            .child(badge(label, tone, cx));
        column(t.space.s1).min_w(px(0.0)).child(name).child(quiet(about))
    }))
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        all(self.asked.read(cx)).draw("plugins-now", |plugins| known(plugins, cx), cx)
    }
}
