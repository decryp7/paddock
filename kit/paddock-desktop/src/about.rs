//! What this program is, and what is new in it. `paddock-updater` holds the facts, the licences and the notes; here they are shown.

use crate::frame::{Frame, window_options};
use crate::windows::{self, Showing};
use gpui::button::{Button, Kind};
use gpui::component::scroll::ScrollableElement;
use gpui::number::Region;
use gpui::prelude::FluentBuilder;
use gpui::text::t;
use gpui::theme::{TextSize, Theme};
use gpui::{
    App, AppContext, ClipboardItem, Context, Div, FontWeight, Global, InteractiveElement, IntoElement, ParentElement, Pixels, Render,
    SharedString, Size, Styled, UniformListScrollHandle, Window, WindowBounds, WindowOptions, div, px, size, uniform_list,
};
use std::rc::Rc;
use std::sync::Arc;

pub use paddock_updater::{About, AboutInfo, RecordStore, ReleaseNotes, WhatsNewDecision};

const SIZE: Size<Pixels> = size(px(640.0), px(560.0));
const LEAST: Size<Pixels> = size(px(520.0), px(400.0));
/// So many characters of a licence stand in one line. A longer line goes on in the next one.
const WIDE: usize = 90;

struct Facts(Arc<About>);

impl Global for Facts {}

/// Gives the program its facts, to which the licences of the kit's fonts are added. `show` and `show_news` have something to show from now on.
pub fn start(mut about: About, cx: &mut App) -> gpui::Result<()> {
    for (id, title, text) in gpui::font::LICENCES {
        about = about.legal(id, title, text)?;
    }
    cx.set_global(Facts(Arc::new(about)));
    Ok(())
}

/// Shows what this program is. Before [`start`] nothing happens.
pub fn show(cx: &mut App) -> Option<Showing> {
    let about = cx.try_global::<Facts>()?.0.clone();
    let title = t("about-title").replace("{name}", &about.info().app_name);
    Some(windows::show("about", options(cx), cx, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|_| AboutWindow {
            title: title.into(),
            info: about.info(),
            about,
            legal: None,
        })
    }))
}

/// Shows what is new in this version. Before [`start`] nothing happens.
pub fn show_news(cx: &mut App) -> Option<Showing> {
    let news = cx.try_global::<Facts>()?.0.whats_new();
    let title = t("news-title").replace("{version}", &news.version);
    Some(windows::show("news", options(cx), cx, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|_| News {
            title: title.into(),
            version: news.version,
            notes: news.release,
        })
    }))
}

/// Shows what is new once after an update. Call it when the main window is shown; a start without a window leaves it for the next one.
pub fn news_after_update(cx: &mut App) -> Option<Showing> {
    let decision = cx.try_global::<Facts>()?.0.whats_new_on_start();
    (decision == WhatsNewDecision::Show).then(|| show_news(cx)).flatten()
}

fn options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, SIZE, cx)),
        window_min_size: Some(LEAST),
        ..window_options()
    }
}

/// The system as a person says it. What isn't known here is shown as it came.
fn system(os: &str, arch: &str) -> String {
    let name = match os {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    let kind = match (os, arch) {
        ("macos", "aarch64") => "Apple silicon",
        ("macos", "x86_64") => "Intel",
        (_, "x86_64") => "64-bit",
        (_, "aarch64") => "ARM",
        (_, other) => other,
    };
    format!("{name} ({kind})")
}

/// A day like 2026-12-30 as the person's region writes it. Anything else is shown as it came.
fn day(day: &str, cx: &App) -> String {
    day.parse().map_or_else(|_| day.to_owned(), |day| Region::get(cx).date(day))
}

/// The lines of a text, none longer than `wide` characters. They break at a space where there is one.
fn lines(text: &str, wide: usize) -> Vec<SharedString> {
    let mut all = Vec::new();
    for line in text.lines() {
        let mut rest = line.trim_end();
        while let Some((end, _)) = rest.char_indices().nth(wide) {
            let space = if rest[end..].starts_with(' ') {
                Some(end)
            } else {
                rest[..end].rfind(' ')
            };
            let cut = space.filter(|cut| !rest[..*cut].trim().is_empty()).unwrap_or(end);
            all.push(rest[..cut].trim_end().to_owned().into());
            rest = rest[cut..].trim_start();
        }
        all.push(rest.to_owned().into());
    }
    all
}

fn text(size: TextSize) -> Div {
    div().text_size(size.size).line_height(size.line)
}

struct Legal {
    id: String,
    lines: Rc<Vec<SharedString>>,
    scroll: UniformListScrollHandle,
}

struct AboutWindow {
    title: SharedString,
    about: Arc<About>,
    info: AboutInfo,
    legal: Option<Legal>,
}

impl AboutWindow {
    /// The facts, each with its name.
    fn facts(&self, cx: &App) -> Vec<(SharedString, SharedString)> {
        let info = &self.info;
        let updates = if info.updates_available {
            t("about-updates-itself")
        } else {
            t("about-no-updates")
        };
        let facts = [
            (t("about-version"), Some(info.version.clone())),
            (t("about-commit"), info.commit.clone()),
            (t("about-built"), info.built.as_deref().map(|d| day(d, cx))),
            (t("about-system"), Some(system(&info.os, &info.arch))),
            (t("about-updates"), Some(updates.to_string())),
        ];
        facts.into_iter().filter_map(|(name, fact)| Some((name, fact?.into()))).collect()
    }

    fn toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        let same = self.legal.as_ref().is_some_and(|l| l.id == id);
        self.legal = if same {
            None
        } else {
            match self.about.legal_text(id) {
                Ok(text) => Some(Legal {
                    id: id.into(),
                    lines: Rc::new(lines(&text, WIDE)),
                    scroll: UniformListScrollHandle::new(),
                }),
                Err(e) => {
                    // The buttons come from the same list as the texts.
                    log::error!("{e}");
                    None
                }
            }
        };
        cx.notify();
    }
}

impl Render for AboutWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let (space, c) = (theme.space, theme.colors);
        let facts = self.facts(cx);
        let copied = {
            let facts: Vec<_> = facts.iter().map(|(name, fact)| format!("{name}: {fact}")).collect();
            format!("{}\n{}", self.info.app_name, facts.join("\n"))
        };
        let row = |(name, fact): (SharedString, SharedString)| {
            let seen = fact.to_string();
            div()
                .flex()
                .gap(space.s4)
                .child(div().w(px(90.0)).flex_none().text_color(c.text_muted).child(name))
                .child(div().debug_selector(move || seen).flex_1().min_w(px(0.0)).child(fact))
        };
        let copy = Button::new("copy-facts", Kind::Ordinary, t("about-copy"))
            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone())));
        let page = |id: &'static str, label: SharedString, url: &Option<String>| {
            let url = url.clone()?;
            Some(Button::new(id, Kind::Ordinary, label).on_click(move |_, _, cx| cx.open_url(&url)))
        };
        let docs = self.info.legal.iter().map(|doc| {
            let id = doc.id.clone();
            Button::new(SharedString::from(id.clone()), Kind::Ordinary, doc.title.clone())
                .chosen(self.legal.as_ref().is_some_and(|l| l.id == id))
                .on_click(cx.listener(move |view, _, _, cx| view.toggle(&id, cx)))
        });
        let legal = self.legal.as_ref().map(|legal| {
            let (lines, line) = (legal.lines.clone(), theme.text.label);
            let list = uniform_list("legal", lines.len(), move |shown, _, _| {
                let one = |i: usize| {
                    let words = lines[i].clone();
                    let seen = words.to_string();
                    text(line).h(line.line).debug_selector(move || seen).child(words)
                };
                shown.map(one).collect()
            });
            div()
                .flex_1()
                .min_h(px(0.0))
                .relative()
                .p(space.s3)
                .rounded(theme.radius.card)
                .border_1()
                .border_color(c.hairline)
                .bg(c.surface_1)
                .child(list.track_scroll(&legal.scroll).size_full())
                .vertical_scrollbar(&legal.scroll)
        });
        let links = div()
            .flex()
            .flex_wrap()
            .gap(space.s2)
            .child(copy)
            .children(page("homepage", t("about-homepage"), &self.info.homepage))
            .children(page("releases", t("about-releases"), &self.info.releases_page))
            .child(Button::new("news", Kind::Ordinary, t("about-news")).on_click(|_, _, cx| drop(show_news(cx))));
        let heading = |size, words: SharedString| text(size).font_weight(FontWeight::SEMIBOLD).child(words);
        Frame::new(self.title.clone()).child(
            div()
                .size_full()
                .p(space.s6)
                .flex()
                .flex_col()
                .gap(space.s4)
                .child(heading(theme.text.title, self.info.app_name.clone().into()))
                .child(
                    text(theme.text.body)
                        .flex()
                        .flex_col()
                        .gap(space.s1)
                        .children(facts.into_iter().map(row)),
                )
                .child(links)
                .when(!self.info.legal.is_empty(), |d| {
                    d.child(heading(theme.text.subtitle, t("about-legal")))
                        .child(div().flex().flex_wrap().gap(space.s2).children(docs))
                })
                .children(legal),
        )
    }
}

/// The window "What's new".
struct News {
    title: SharedString,
    version: String,
    notes: Option<ReleaseNotes>,
}

impl Render for News {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let space = theme.space;
        let column = || div().flex().flex_col();
        let body = match &self.notes {
            // Never another version's notes.
            None => {
                let none = t("news-none").replace("{version}", &self.version);
                let seen = none.clone();
                column().child(div().debug_selector(move || seen).child(none))
            }
            Some(notes) => {
                let date = notes.date.as_ref().map(|d| t("news-released").replace("{date}", &day(d, cx)));
                let groups = notes.groups.iter().map(|g| {
                    let items = g.items.iter().map(|item| {
                        let seen = item.clone();
                        div()
                            .flex()
                            .gap(space.s2)
                            .child("\u{2022}")
                            .child(div().debug_selector(move || seen).flex_1().min_w(px(0.0)).child(item.clone()))
                    });
                    let title = text(theme.text.subtitle).font_weight(FontWeight::SEMIBOLD).child(g.title.clone());
                    column().gap(space.s2).child(title).children(items)
                });
                column()
                    .gap(space.s4)
                    .children(date.map(|d| div().text_color(theme.colors.text_muted).child(d)))
                    .children(groups)
            }
        };
        let page = div().size_full().overflow_y_scrollbar().id("notes");
        Frame::new(self.title.clone()).child(page.child(text(theme.text.body).p(space.s6).child(body)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_line_goes_on_in_the_next_one() {
        let of = |text| lines(text, 10).iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(of("one two three four"), ["one two", "three four"]);
        assert_eq!(of("exactly 10"), ["exactly 10"]);
        assert_eq!(of("abcdefghijklm"), ["abcdefghij", "klm"]);
        assert_eq!(of("ééééééééééé"), ["éééééééééé", "é"]);
        assert_eq!(of("   indented words"), ["   indente", "d words"]);
        assert_eq!(of("a\n\nb"), ["a", "", "b"]);
    }

    #[test]
    fn a_system_has_a_persons_name() {
        assert_eq!(system("macos", "aarch64"), "macOS (Apple silicon)");
        assert_eq!(system("windows", "x86_64"), "Windows (64-bit)");
        assert_eq!(system("linux", "aarch64"), "Linux (ARM)");
        assert_eq!(system("freebsd", "riscv64"), "freebsd (riscv64)");
    }
}
