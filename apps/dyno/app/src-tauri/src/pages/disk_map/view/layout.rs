//! How the page is laid out: the buttons and the notes above, then the rings with the list, or the table.

use super::*;
use crate::pages::disk_map::model::{Crumb, Main, Stale};
use crate::pages::disk_map::words::Said;
use crate::pages::disk_map::SCAN_AGAIN;
use crate::pages::parts::{self, card, Tone};
use dyno_core::disk::scan::ScanState;
use gpui::button::{focus_ring, Button, Kind};
use gpui::component::scroll::ScrollableElement;
use gpui::field::Field;
use gpui::prelude::FluentBuilder;
use gpui::theme::Theme;
use gpui::{
    canvas, div, px, relative, AnyElement, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, Role,
    SharedString, StatefulInteractiveElement, Styled,
};
use paddock_desktop::state::Instead;

/// The rings and the list need this height; in a lower window the page scrolls.
const LEAST_HEIGHT: f32 = 380.0;

impl DiskMap {
    /// A button that tells the model something.
    fn tells(&self, id: &'static str, kind: Kind, label: impl Into<SharedString>, does: Does, cx: &Context<Self>) -> Button {
        Button::new(id, kind, label).on_click(cx.listener(move |page, _, _, cx| {
            let asks = does(&mut page.model);
            page.does(asks, cx);
        }))
    }

    fn head(&self, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let shown = self.model.shown();
        let line = words::subtitle(
            shown,
            self.model.volume(),
            self.stale(cx).is_some(),
            self.standing(cx).time(),
            &TimeZone::system(),
            Region::get(cx),
        );
        let ended =
            shown.is_some_and(|s| s.state != ScanState::Running) && !matches!(self.model.main(&self.standing(cx)), Main::NoAccess(_));
        let again = ended.then(|| {
            self.tells("scan-again", Kind::Main, SCAN_AGAIN, Model::scan_again, cx)
                .off(self.model.starting || self.model.rescan().is_some() || !self.is_current(cx))
        });
        let title = div()
            .text_size(t.text.title.size)
            .line_height(t.text.title.line)
            .font_weight(FontWeight::SEMIBOLD);
        let titles = div()
            .flex_1()
            .min_w(px(0.0))
            .child(title.child("Disk map"))
            .child(div().truncate().text_color(t.colors.text_muted).child(line));
        div()
            .flex()
            .items_center()
            .gap(t.space.s4)
            .child(titles)
            .children(again)
            .into_any_element()
    }

    fn toolbar(&self, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let name = match (self.model.shown(), self.model.volume()) {
            (_, Some(volume)) => volume.name.clone(),
            (Some(status), None) => status.name.clone(),
            (None, None) => "Choose a volume".into(),
        };
        let place = self.picker.clone();
        let picker = div()
            .relative()
            .child(Button::new("pick-volume", Kind::Ordinary, format!("{name} ▾")).on_click(cx.listener(Self::opens_picker)))
            .child(
                canvas(move |bounds, _, _| place.set(bounds), |_, (), _, _| {})
                    .absolute()
                    .size_full(),
            );
        let last = self.model.trail.len().saturating_sub(1);
        let crumbs = self
            .model
            .trail
            .iter()
            .enumerate()
            .map(|(i, crumb)| self.crumb(i, crumb, i == last, cx));
        let view = |id, label, view| {
            Button::new(id, Kind::Ordinary, label)
                .chosen(self.model.view == view)
                .on_click(cx.listener(move |page, _, _, cx| {
                    let asks = page.model.set_view(view);
                    page.does(asks, cx);
                }))
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(t.space.s2)
            .child(picker)
            .child(
                self.tells("go-up", Kind::Ordinary, "Go up", Model::up, cx)
                    .off(!self.model.can_go_up()),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .flex_wrap()
                    .items_center()
                    .min_w(px(120.0))
                    .gap(t.space.s1)
                    .children(crumbs),
            )
            .child(view("as-rings", "Rings", View::Rings))
            .child(view("as-table", "Table", View::Table))
            .into_any_element()
    }

    fn crumb(&self, step: usize, crumb: &Crumb, last: bool, cx: &Context<Self>) -> AnyElement {
        let name = SharedString::from(crumb.name.clone());
        if last {
            return div().font_weight(FontWeight::SEMIBOLD).child(name).into_any_element();
        }
        let muted = Theme::get(cx).colors.text_muted;
        let goes = Button::new(("crumb", step), Kind::Quiet, name).on_click(cx.listener(move |page, _, _, cx| {
            let asks = page.model.go_to(step);
            page.does(asks, cx);
        }));
        div()
            .flex()
            .items_center()
            .child(goes)
            .child(div().text_color(muted).child("›"))
            .into_any_element()
    }

    /// What the volume is full of, as a bar and in words.
    fn space(&self, cx: &App) -> Option<AnyElement> {
        let t = Theme::get(cx);
        let (c, region) = (&t.colors, Region::get(cx));
        let volume = self.model.volume();
        let space = words::space(volume, self.model.shown())?;
        let size = |bytes| words::size(bytes, region);
        let zone = TimeZone::system();
        let standing = self.standing(cx);
        let when = self.model.volumes_when(&standing, &zone, region);
        // now: the name of the element for the tests, made of the word that the person reads.
        let is_now = when == "Now";
        let line = words::full(self.model.volume_now(), &when, &zone, region);
        let when = self.model.shown().map(|s| words::from_when(s, standing.time(), &zone, region));
        let parts = [
            ("Counted", Some(space.counted), draw::fill(What::Loose(0), t.accent.control, t)),
            (
                space.rest,
                Some(space.pending).filter(|b| *b > 0),
                draw::fill(What::Pending, c.surface_2, t),
            ),
            (
                words::HIDDEN,
                Some(space.hidden).filter(|b| *b > 0),
                draw::fill(What::Hidden, c.surface_2, t),
            ),
            ("Free", space.free, c.surface_1.into()),
        ];
        let parts = parts.into_iter().filter_map(|(name, bytes, fill)| Some((name, bytes?, fill)));
        let bar = parts.clone().map(|(_, bytes, fill)| {
            let part = (bytes as f64 / space.capacity as f64).min(1.0) as f32;
            div().h_full().flex_shrink(1.0).w(relative(part)).bg(fill)
        });
        let legend = parts.map(|(name, bytes, fill)| {
            let square = div()
                .size(px(10.0))
                .rounded(t.radius.tag)
                .border_1()
                .border_color(c.border_control)
                .bg(fill);
            div()
                .flex()
                .items_center()
                .gap(t.space.s1)
                .child(square)
                .child(format!("{name} {}", size(bytes)))
        });
        let whole = div()
            .h(px(10.0))
            .flex()
            .overflow_hidden()
            .rounded(t.radius.pill)
            .border_1()
            .border_color(c.border_control);
        let small = div().text_size(t.text.label.size).text_color(c.text_muted);
        let over = space
            .over
            .then(|| muted_line(t, "More was counted than is used: files that share their space are counted each."));
        Some(
            div()
                .flex()
                .flex_col()
                .gap(t.space.s1)
                .child(
                    div()
                        .debug_selector(move || if is_now { "space" } else { "space-last-known" }.into())
                        .child(line),
                )
                .child(whole.children(bar))
                .child(small.flex().flex_wrap().gap(t.space.s3).children(when).children(legend))
                .children(over)
                .into_any_element(),
        )
    }

    /// What there is to say above the map: each in its own box, with what can be done.
    fn notes(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let (model, region) = (&self.model, Region::get(cx));
        let mut notes = Vec::new();
        let tells = |id, label: &'static str, does| self.tells(id, Kind::Ordinary, label, does, cx);
        if let Some(why) = &model.trouble {
            let dismiss = tells("dismiss", "Dismiss", |model| {
                model.done(None);
                Vec::new()
            });
            notes.push(note(
                "trouble",
                Tone::Danger,
                Said {
                    title: String::new(),
                    more: why.clone(),
                },
                vec![dismiss],
                cx,
            ));
        }
        let Some(shown) = model.shown() else { return notes };
        let stale = self.stale(cx).filter(|_| model.seen.is_some());
        let current = self.is_current(cx);
        // Nobody knows how far a scan is while nothing new comes.
        let runs = stale.is_none();
        if let Some(stale) = &stale {
            let said = words::stale(stale, &TimeZone::system(), region);
            notes.push(note("stale", Tone::Warning, said, vec![self.asks_again(cx)], cx));
        }
        if let Some(rescan) = model.rescan().filter(|_| runs) {
            let title = format!("Scanning {} again", rescan.name);
            let buttons = vec![
                tells("watch", "Show progress", Model::watch_rescan),
                tells("cancel", "Cancel", Model::cancel),
            ];
            let more = Some("The map below stays until this is done.");
            notes.push(progress(rescan, title, more, buttons, cx));
        } else if model.failed_rescan().is_some() {
            let said = Said {
                title: "The new scan stopped.".into(),
                more: "The map below is the earlier one and is unchanged.".into(),
            };
            notes.push(note("rescan-failed", Tone::Danger, said, Vec::new(), cx));
        }
        if shown.state == ScanState::Running && runs {
            let buttons = vec![tells("cancel", "Cancel", Model::cancel)];
            notes.push(progress(shown, format!("Scanning {}", shown.name), None, buttons, cx));
        }
        if let Some(said) = words::ended(shown, region) {
            let tone = if shown.state == ScanState::Cancelled {
                Tone::Info
            } else {
                Tone::Danger
            };
            notes.push(note("ended", tone, said, Vec::new(), cx));
        }
        if let Some(line) = words::saved(shown, region) {
            let forget = vec![tells("forget", "Forget this map", Model::forget).off(!current)];
            notes.push(note(
                "saved",
                Tone::Info,
                Said {
                    title: String::new(),
                    more: line,
                },
                forget,
                cx,
            ));
        }
        if let Some(line) = words::not_saved(shown) {
            notes.push(note(
                "not-saved",
                Tone::Info,
                Said {
                    title: String::new(),
                    more: line.into(),
                },
                Vec::new(),
                cx,
            ));
        }
        if shown.progress.unreadable > 0 && !matches!(model.main(&self.standing(cx)), Main::NoAccess(_)) {
            let mut buttons = Vec::new();
            if shown.needs_full_disk_access {
                buttons.push(self.opens_settings(cx));
            }
            if shown.state != ScanState::Running {
                buttons.push(tells("read-again", "Read again", Model::retry).off(model.starting || !current));
            }
            notes.push(note("unreadable", Tone::Warning, words::could_not_read(shown, region), buttons, cx));
        }
        if shown.truncated {
            let more = "The scan came to its limit and left some folders out. They can be larger than is shown.".into();
            notes.push(note(
                "truncated",
                Tone::Warning,
                Said {
                    title: String::new(),
                    more,
                },
                Vec::new(),
                cx,
            ));
        }
        notes
    }

    fn stale(&self, cx: &App) -> Option<Stale> {
        self.model.stale(&self.standing(cx))
    }

    fn is_current(&self, cx: &App) -> bool {
        self.model.is_current(&self.standing(cx))
    }

    /// Asks the agent for everything once more, over a new connection when it doesn't answer.
    fn asks_again(&self, cx: &Context<Self>) -> Button {
        Button::new("again", Kind::Ordinary, "Try again").on_click(cx.listener(|page, _, _, cx| {
            if page.standing(cx).away().is_some() {
                data::again(cx);
            } else {
                let asks = page.model.begins();
                page.does(asks, cx);
            }
        }))
    }

    fn opens_settings(&self, cx: &Context<Self>) -> Button {
        Button::new("full-disk-access", Kind::Ordinary, "Open Full Disk Access").on_click(cx.listener(|page, _, _, cx| {
            page.waits(data::act(Request::OpenFullDiskAccessSettings, done, cx), only_said, cx);
        }))
    }

    fn main(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let main = self.model.main(&self.standing(cx));
        let name = self.model.volume().map(|v| v.name.as_str());
        let Some(Said { title, more }) = words::instead(&main, name) else {
            return match main {
                Main::Folder(seen) if self.model.view == View::Rings => self.with_rings(seen, window, cx),
                Main::Folder(seen) => self.as_table(seen, cx),
                _ => Instead::waiting("map-waits").into_any_element(),
            };
        };
        let instead = match main {
            Main::Unknown(_) => {
                let button = if self.stale(cx).is_none() {
                    self.tells("again", Kind::Ordinary, "Try again", Model::reads_again, cx)
                } else {
                    self.asks_again(cx)
                };
                Instead::failed("no-map", title, more).button(button)
            }
            Main::NotScanned => {
                let volume = self.model.volume();
                let (label, off) = match volume {
                    Some(v) => (format!("Scan {}", v.name), !v.reachable),
                    None => ("Choose a folder…".into(), false),
                };
                let does: Does = if volume.is_some() {
                    Model::scan_volume
                } else {
                    Model::choose_folder
                };
                let button = self.tells("scan", Kind::Main, label, does, cx);
                let why = volume.and_then(words::no_answer);
                let why = why.map(|why| {
                    note(
                        "not-answering",
                        Tone::Warning,
                        Said {
                            title: String::new(),
                            more: why,
                        },
                        Vec::new(),
                        cx,
                    )
                });
                let folder = volume.map(|_| {
                    let button = self.tells("scan-folder", Kind::Ordinary, "Choose a folder…", Model::choose_folder, cx);
                    div().flex().justify_center().child(button.off(self.model.starting))
                });
                return div()
                    .flex()
                    .flex_col()
                    .gap(t.space.s3)
                    .children(why)
                    .child(Instead::nothing("no-map", title, more).button(button.off(off || self.model.starting)))
                    .children(folder)
                    .into_any_element();
            }
            Main::NoAccess(_) => {
                let settings = self.opens_settings(cx);
                let again = self
                    .tells("read-again", Kind::Ordinary, "Read again", Model::retry, cx)
                    .off(self.model.starting);
                return div()
                    .flex()
                    .flex_col()
                    .child(Instead::away("no-map", title, more).button(settings))
                    .child(div().flex().justify_center().child(again))
                    .into_any_element();
            }
            Main::Empty | Main::Waiting | Main::Folder(_) => Instead::nothing("no-map", title, more),
        };
        instead.into_any_element()
    }

    fn with_rings(&self, seen: &Seen, window: &Window, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let rings = match &self.rings {
            Some(rings) => self.draw_rings(rings, seen, window, cx),
            None => Instead::failed(
                "no-rings",
                "The rings could not be read",
                self.model.no_rings.clone().unwrap_or_default(),
            )
            .button(self.tells("again", Kind::Ordinary, "Try again", Model::reads_again, cx))
            .into_any_element(),
        };
        // On the way to another folder the path above names that one already.
        let (node, off) = (seen.level.node.id, !self.is_current(cx) || self.model.is_going());
        let does = |id, label: &'static str, does: fn(&mut Self, What, &mut Context<Self>)| {
            Button::new(id, Kind::Quiet, label).on_click(cx.listener(move |page, _, _, cx| does(page, What::Node(node), cx)))
        };
        let foot = div()
            .flex()
            .flex_wrap()
            .justify_center()
            .gap(t.space.s1)
            .child(does("reveal", words::REVEAL, Self::reveals).off(off))
            .child(does("copy-path", "Copy path", Self::copies_path).off(off));
        // Two lines high, so that the rings stay where they are when it gets longer.
        let line = div().min_h(t.text.body.line * 2.0).text_center().text_color(t.colors.text_muted);
        let left = card(cx).flex_1().min_w(px(320.0)).gap(t.space.s2);
        let says = SharedString::from(self.says(seen, cx));
        let name = says.clone();
        let line = line.debug_selector(move || name.to_string()).child(says);
        let left = left.child(rings).child(line).child(foot);
        let right = card(cx)
            .flex_1()
            .min_w(px(280.0))
            .child(div().flex_1().min_h(px(0.0)).relative().child(filling(self.list.clone())))
            .children(self.more(seen, cx));
        let both = div().size_full().flex().gap(t.density.card_gap);
        both.child(left).child(right).into_any_element()
    }

    fn draw_rings(&self, rings: &Rc<Rings>, seen: &Seen, window: &Window, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let marked = self.pointed.or(self.chosen).and_then(|what| rings.find(what));
        let (measured, area, drawn) = (self.area.clone(), self.area.clone(), rings.clone());
        let picture = canvas(
            move |bounds, _, _| measured.set(bounds),
            move |_, (), window, cx| draw::rings(&drawn, marked, area.get(), window, cx),
        );
        let name = seen.trail.last().map(|c| c.name.clone()).unwrap_or_default();
        let whole = words::size(rings.whole, Region::get(cx));
        let small = t.text.caption;
        let middle = div()
            .absolute()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(div().max_w(relative(0.26)).truncate().font_weight(FontWeight::SEMIBOLD).child(name))
            .child(div().text_color(t.colors.text_muted).child(whole))
            .when(self.model.can_go_up(), |d| {
                d.child(div().text_size(small.size).text_color(t.colors.text_muted).child("Click to go up"))
            });
        div()
            .id("rings")
            .debug_selector(|| "rings".into())
            .role(Role::Image)
            .aria_label(SharedString::from(self.says(seen, cx)))
            .track_focus(&self.rings_focus)
            .tab_index(0)
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .on_mouse_move(cx.listener(Self::moves))
            .on_hover(cx.listener(|page, on: &bool, _, cx| {
                if !on {
                    page.pointed = None;
                    page.marks(cx);
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::clicks))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::clicks_other))
            .child(picture.absolute().size_full())
            .child(middle)
            .children(focus_ring(&self.rings_focus, px(-2.0), window, cx))
            .into_any_element()
    }

    /// The part that is marked, in words; else the whole folder.
    fn says(&self, seen: &Seen, cx: &App) -> String {
        let region = Region::get(cx);
        let marked = self.pointed.or(self.chosen);
        let part = self.rings.as_ref().and_then(|r| Some((r, &r.parts[r.find(marked?)?])));
        match part {
            Some((rings, part)) => {
                let top = || seen.trail.last().map_or("", |c| c.name.as_str());
                let inside = part.inside.map_or_else(top, |i| rings.parts[i].name.as_str());
                words::part_line(part, inside, region)
            }
            None => words::folder_line(&seen.level.node, &TimeZone::system(), region),
        }
    }

    fn as_table(&self, seen: &Seen, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let only = (!self.model.leaves_out.is_empty()).then(|| {
            let all = Button::new("show-all", Kind::Ordinary, "Show all").on_click(cx.listener(|page, _, _, cx| {
                page.model.all_of_them();
                page.sees(cx);
            }));
            let said = Said {
                title: String::new(),
                more: "Only what is too small for the rings is shown.".into(),
            };
            note("only-small", Tone::Info, said, vec![all], cx)
        });
        let region = Region::get(cx);
        let rows = self.table.read(cx).rows();
        let (shown, read) = (rows.count(), rows.read());
        let unread = u64::from(seen.level.shown).saturating_sub(seen.level.children.len() as u64);
        let all = read + unread;
        let table = if shown == 0 && read > 0 {
            let Said { title, more } = words::not_found(read, all, region);
            Instead::nothing("not-found", title, more).into_any_element()
        } else {
            self.table.clone().into_any_element()
        };
        let head = div()
            .flex()
            .items_center()
            .gap(t.space.s3)
            .child(div().w(px(320.0)).child(Field::text("search", "Name", &self.search, cx)))
            .child(parts::said(t.text.body, words::rows(shown, all, region)).text_color(t.colors.text_muted));
        card(cx)
            .size_full()
            .gap(t.space.s2)
            .child(head)
            .children(only)
            .child(div().flex_1().min_h(px(0.0)).relative().child(filling(table)))
            .children(self.more(seen, cx))
            .child(muted_line(t, words::UP))
            .into_any_element()
    }

    fn more(&self, seen: &Seen, cx: &Context<Self>) -> Option<AnyElement> {
        seen.level.next_offset?;
        let button = self.tells("more", Kind::Ordinary, "Show more", Model::more, cx);
        let space = Theme::get(cx).space.s2;
        Some(div().flex().justify_center().pt(space).child(button).into_any_element())
    }
}

/// Fills its `relative` parent, also where that one got its height by growing: a part of such a height counts as no height.
fn filling(part: impl IntoElement) -> impl IntoElement {
    div().absolute().size_full().child(part)
}

fn muted_line(t: &Theme, text: &'static str) -> gpui::Div {
    div().text_size(t.text.label.size).text_color(t.colors.text_muted).child(text)
}

/// With what can be done about it.
fn note(id: &'static str, tone: Tone, said: Said, buttons: Vec<Button>, cx: &App) -> AnyElement {
    let words = [said.title, said.more].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>();
    parts::note(id, tone, words.join(" "), cx).children(buttons).into_any_element()
}

/// How far a scan is: the phase, a bar where its end is known, and the numbers.
fn progress(status: &DiskScanStatus, title: String, more: Option<&'static str>, buttons: Vec<Button>, cx: &App) -> AnyElement {
    let t = Theme::get(cx);
    let (c, region) = (&t.colors, Region::get(cx));
    let bar = words::part(&status.progress).map(|part| {
        let full = div().h_full().w(relative(part)).rounded(t.radius.pill).bg(t.accent.control);
        div().h(px(6.0)).rounded(t.radius.pill).bg(c.surface_2).child(full)
    });
    let head = div()
        .flex()
        .items_center()
        .gap(t.space.s2)
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_color(c.text_muted).child(match more {
                    Some(more) => format!("{}. {more}", words::phase(status)),
                    None => words::phase(status).into(),
                })),
        )
        .children(buttons);
    card(cx)
        .debug_selector(|| "progress".into())
        .gap(t.space.s2)
        .child(head)
        .children(bar)
        .child(div().text_color(c.text_muted).child(words::counted(status, region)))
        .into_any_element()
}

impl Render for DiskMap {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let going = self.model.is_going();
        let page = div()
            .track_focus(&self.focus)
            .min_h_full()
            .flex()
            .flex_col()
            .gap(t.space.s4)
            .p(t.space.s6)
            .child(self.head(cx))
            .child(self.toolbar(cx))
            .children(self.space(cx))
            .children(self.notes(cx))
            .child(
                div()
                    .flex_1()
                    .h(px(LEAST_HEIGHT))
                    .min_h(px(LEAST_HEIGHT))
                    .relative()
                    .when(going, |d| d.opacity(0.6).debug_selector(|| "going".into()))
                    .child(filling(self.main(window, cx))),
            );
        div()
            .relative()
            .size_full()
            .child(div().size_full().overflow_y_scrollbar().id("disk-map-page").child(page))
            .children(self.copied.as_ref().map(|(says, _)| {
                let line = div().absolute().bottom(t.space.s4).w_full().flex().justify_center();
                line.child(parts::note("copied", Tone::Good, *says, cx).bg(t.colors.surface_1))
            }))
            .children(menu::shown(&self.menu))
    }
}
