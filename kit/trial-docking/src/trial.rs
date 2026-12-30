//! The windows of the trial and the drag between them.

use crate::desk::{self, Raw};
use crate::journal::Journal;
use crate::place::{Board, Drag, End, Outcome, P, Panel, Plain, R, Side, Step, corner_for, guide_at, guides, local, p, r};
use gpui::{
    AnyWindowHandle, App, AppContext, AsyncApp, Bounds, Context, DispatchPhase, Div, Entity, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render, Styled, Subscription, TitlebarOptions, WeakEntity, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, canvas, div, point, px, rgb, rgba, size,
};
use std::rc::Rc;
use std::time::Duration;

/// The height of a panel's title.
const TITLE: f64 = 34.0;
/// The size of a panel's own window.
const OWN: (f64, f64) = (340.0, 240.0);
/// How often the drag is looked at without an event.
const LOOK: Duration = Duration::from_millis(100);

/// The windows of the trial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Win {
    Plain(Plain),
    Own(Panel),
    Guides,
}

/// An open window.
struct Open {
    win: Win,
    window: AnyWindowHandle,
    raw: Raw,
}

/// The running drag.
struct Live {
    number: u32,
    panel: Panel,
    source: Win,
    drag: Drag,
    /// Where the pointer took the title, in GPUI's units from the panel's corner.
    grab: P,
    before: Board,
    /// Where the panel's own window stood, when it had one.
    stood: Option<R>,
    /// A move waits for its turn.
    waiting: bool,
    over: Option<(Plain, Side)>,
    target: Option<Plain>,
    facts: Facts,
}

/// What the last line of a drag says.
#[derive(Default)]
struct Facts {
    moves_heard: u32,
    moves_of_others: u32,
    window_moved: u32,
    /// The longest time between a heard move and the window at its new place.
    slowest: f64,
    /// The longest time in which the pointer moved and nobody heard it.
    longest_silence: f64,
    /// The furthest that the window stood from where it was sent.
    furthest_off: f64,
    /// The first look that saw the pointer move since the last heard move.
    unheard_since: Option<f64>,
    last_pointer: P,
    /// The looks in a row that saw the button up.
    button_up: u32,
}

pub struct Trial {
    board: Board,
    live: Option<Live>,
    windows: Vec<Open>,
    /// The window whose guides are shown or being opened, and the count of such windows: a late one of an earlier count closes.
    guided: Option<Plain>,
    guide_count: u32,
    count: u32,
    journal: Rc<Journal>,
    _keys: Subscription,
    _closed: Subscription,
}

#[expect(
    clippy::disallowed_methods,
    reason = "the trial has a start of its own: no settings, no lock and no folders of a real program"
)]
pub fn run(journal: Rc<Journal>) {
    gpui::application().run(move |cx| {
        journal.line(
            "start",
            format_args!("docking trial on {}, ends after ten minutes", std::env::consts::OS),
        );
        for display in desk::displays() {
            journal.line("display", display);
        }
        let trial = cx.new(|cx| Trial::new(journal.clone(), cx));
        for (plain, x) in [(Plain::A, 60.0), (Plain::B, 660.0)] {
            open_plain(&trial, plain, x, cx);
        }
        cx.activate(true);
        cx.spawn(async move |cx| {
            cx.background_executor().timer(crate::LONGEST).await;
            journal.line("end", "ten minutes are over");
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

fn bounds(place: R) -> Bounds<Pixels> {
    let px = |v: f64| px(v as f32);
    Bounds::new(point(px(place.x), px(place.y)), size(px(place.w), px(place.h)))
}

fn open_plain(trial: &Entity<Trial>, plain: Plain, x: f64, cx: &mut App) {
    let title = match plain {
        Plain::A => "A: closing this window ends the trial",
        Plain::B => "B",
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds(r(x, 120.0, 560.0, 460.0)))),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            ..Default::default()
        }),
        focus: plain == Plain::A,
        ..Default::default()
    };
    open(trial, Win::Plain(plain), options, cx, |_, _, _| ());
}

/// Opens a window; `then` runs when it is there, while nobody holds the `App`.
#[expect(
    clippy::disallowed_methods,
    reason = "the trial opens its windows itself, to see each step in its log"
)]
fn open(
    trial: &Entity<Trial>,
    win: Win,
    options: WindowOptions,
    cx: &mut App,
    then: impl FnOnce(&Raw, WeakEntity<Trial>, &mut AsyncApp) + 'static,
) {
    let journal = trial.read(cx).journal.clone();
    let asked = journal.now();
    let shown = trial.clone();
    let opening = cx.open_window(options, move |window, cx| {
        cx.new(|cx| {
            cx.observe(&shown, |_, _, cx| cx.notify()).detach();
            View {
                trial: shown,
                win,
                raw: Raw::of(window),
            }
        })
    });
    let trial = trial.downgrade();
    cx.spawn(async move |cx| {
        let opened = match opening.await {
            Ok(window) => cx.update(|cx| {
                let raw = window.update(cx, |view, _, _| view.raw.clone()).ok().flatten();
                raw.map(|raw| (AnyWindowHandle::from(window), raw))
            }),
            Err(e) => {
                journal.line("ERROR", format_args!("{win:?} did not open: {e:#}"));
                return;
            }
        };
        let Some((window, raw)) = opened else {
            journal.line("ERROR", format_args!("{win:?} opened, but the system's window is not known"));
            return;
        };
        let took = journal.now() - asked;
        journal.line(
            "opened",
            format_args!(
                "{win:?} number {} after {took:.1} ms, scaling {}, {:?}",
                raw.number(),
                raw.pixels(),
                raw.frame()
            ),
        );
        let kept = raw.clone();
        let known = trial.update(cx, |trial, _| trial.windows.push(Open { win, window, raw: kept }));
        if known.is_ok() {
            then(&raw, trial, cx);
        }
    })
    .detach();
}

impl Trial {
    fn new(journal: Rc<Journal>, cx: &mut Context<Self>) -> Self {
        let me = cx.weak_entity();
        // The interceptor hears every window's keys, whatever has the focus.
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if event.keystroke.key == "escape" {
                let heard_by = window.window_handle();
                // The only failure is that the trial is over.
                let _ = me.update(cx, |trial, cx| {
                    trial.journal.line("esc", format_args!("heard by {:?}", trial.name_of(heard_by)));
                    trial.end(End::Esc, cx);
                });
            }
        });
        let me = cx.weak_entity();
        let closed = cx.on_window_closed(move |cx, window| {
            let _ = me.update(cx, |trial, cx| trial.closed(window, cx));
        });
        Self {
            board: Board::default(),
            live: None,
            windows: Vec::new(),
            guided: None,
            guide_count: 0,
            count: 0,
            journal,
            _keys: keys,
            _closed: closed,
        }
    }

    fn name_of(&self, window: AnyWindowHandle) -> Option<Win> {
        self.windows.iter().find(|open| open.window == window).map(|open| open.win)
    }

    fn raw(&self, win: Win) -> Option<Raw> {
        self.windows.iter().find(|open| open.win == win).map(|open| open.raw.clone())
    }

    /// Closes the newest window of this name.
    fn close(&mut self, win: Win, cx: &mut Context<Self>) {
        let Some(at) = self.windows.iter().rposition(|open| open.win == win) else {
            return;
        };
        let gone = self.windows.remove(at);
        self.journal.line("close", format_args!("{win:?}"));
        cx.defer(move |cx| {
            // The only failure is that it is closed already.
            let _ = gone.window.update(cx, |_, window, _| window.remove_window());
        });
    }

    /// The system or a person closed a window; those that we close are no longer in the list.
    fn closed(&mut self, window: gpui::WindowId, cx: &mut Context<Self>) {
        let Some(at) = self.windows.iter().position(|open| open.window.window_id() == window) else {
            return;
        };
        let win = self.windows.remove(at).win;
        self.journal.line("closed", format_args!("{win:?}, not by the trial"));
        if self
            .live
            .as_ref()
            .is_some_and(|live| live.source == win || win == Win::Own(live.panel))
        {
            self.end(End::WindowClosed, cx);
        }
        match win {
            Win::Plain(_) => {
                self.journal.line("end", "a plain window was closed");
                cx.quit();
            }
            Win::Own(panel) => {
                self.board.dock(panel, Plain::A, Side::Middle);
                cx.notify();
            }
            Win::Guides => self.guided = None,
        }
    }

    fn press(&mut self, win: Win, panel: Panel, cx: &mut Context<Self>) {
        let (Some(pointer), Some(raw)) = (desk::pointer(), self.raw(win)) else {
            self.journal
                .line("ERROR", "the pointer or the window is not known, so nothing is dragged");
            return;
        };
        if self.live.is_some() {
            self.end(End::LostButton, cx);
        }
        let (content, scale) = (raw.content(), raw.scale());
        let inside = local(pointer, content, scale);
        let places = match win {
            Win::Plain(plain) => self.board.places(plain, content.w / scale, content.h / scale),
            Win::Own(_) | Win::Guides => Vec::new(),
        };
        let corner = places
            .iter()
            .find(|(known, _)| *known == panel)
            .map_or(p(0.0, 0.0), |(_, at)| at.corner());
        // A title can be wider than the panel's own window.
        let grab = p(
            (inside.x - corner.x).clamp(0.0, OWN.0 - 20.0),
            (inside.y - corner.y).clamp(0.0, TITLE),
        );
        self.count += 1;
        let number = self.count;
        self.journal.line(
            "press",
            format_args!(
                "drag {number}: {panel:?} in {win:?}, pointer {pointer:?}, taken at {grab:?}, scaling {}",
                raw.pixels()
            ),
        );
        self.live = Some(Live {
            number,
            panel,
            source: win,
            drag: Drag::new(pointer, scale),
            grab,
            before: self.board.clone(),
            stood: matches!(win, Win::Own(_)).then_some(content),
            waiting: false,
            over: None,
            target: None,
            facts: Facts {
                last_pointer: pointer,
                ..Default::default()
            },
        });
        Self::look(number, cx);
        cx.notify();
    }

    /// Looks at the drag without an event: says when the pointer moves and nobody hears it, and ends a drag whose button is up.
    fn look(number: u32, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK).await;
                let go_on = this.update(cx, |trial, cx| trial.looked(number, cx));
                if !matches!(go_on, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    fn looked(&mut self, number: u32, cx: &mut Context<Self>) -> bool {
        let Some(live) = self.live.as_mut().filter(|live| live.number == number) else {
            return false;
        };
        let facts = &mut live.facts;
        let pointer = desk::pointer().unwrap_or(facts.last_pointer);
        if pointer != facts.last_pointer {
            let now = self.journal.now();
            // The event of the first unheard move can still be on its way, so only a second look counts.
            let silence = now - *facts.unheard_since.get_or_insert(now);
            if silence > 0.0 {
                facts.longest_silence = facts.longest_silence.max(silence);
                let text = format_args!("the pointer moves, now at {pointer:?}, and nobody has heard it for {silence:.0} ms");
                self.journal.line("SILENCE", text);
            }
        }
        facts.last_pointer = pointer;
        facts.button_up = if desk::button_down() { 0 } else { facts.button_up + 1 };
        // One look can come between the button and its event.
        if facts.button_up < 2 {
            return true;
        }
        self.journal.line("LOST", "the button is up and nobody heard it");
        self.end(End::LostButton, cx);
        false
    }

    fn heard_move(&mut self, win: Win, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let now = self.journal.now();
        let Some(live) = &mut self.live else { return };
        if event.pressed_button.is_none() {
            // Another window than the pressed one can hear the pointer without knowing of the button.
            if win == live.source {
                self.journal.line("LOST", format_args!("{win:?} heard a move without the button"));
                self.end(End::LostButton, cx);
            }
            return;
        }
        let Some(pointer) = desk::pointer() else { return };
        live.facts.moves_heard += 1;
        live.facts.unheard_since = None;
        live.facts.last_pointer = pointer;
        if win != live.source {
            live.facts.moves_of_others += 1;
        }
        self.journal.line(
            "move",
            format_args!("{win:?} heard {:?}, on the desktop {pointer:?}", event.position),
        );
        match live.drag.moved(pointer) {
            Step::Wait => {}
            Step::ComeLoose => self.come_loose(now, cx),
            Step::Follow => self.follow(now, cx),
        }
    }

    fn come_loose(&mut self, heard: f64, cx: &mut Context<Self>) {
        let Some(live) = &self.live else { return };
        let (panel, number, has_window) = (live.panel, live.number, live.stood.is_some());
        self.journal.line("loose", format_args!("drag {number}"));
        if has_window {
            self.follow(heard, cx);
            return;
        }
        self.board.loosen(panel);
        cx.notify();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds(r(0.0, 0.0, OWN.0, OWN.1)))),
            titlebar: Some(TitlebarOptions {
                title: Some(format!("Panel {panel:?}").into()),
                appears_transparent: true,
                ..Default::default()
            }),
            app_owns_titlebar_drag: true,
            focus: false,
            show: false,
            ..Default::default()
        };
        let me = cx.entity();
        cx.defer(move |cx| {
            open(&me, Win::Own(panel), options, cx, move |raw, trial, cx| {
                // The drag can be over before its window is there: docked or put back, the window goes; released outside, it stays.
                let grab = trial.update(cx, |trial, cx| {
                    let wanted = trial.board.is_loose(panel);
                    if !wanted {
                        trial.close(Win::Own(panel), cx);
                    }
                    wanted.then(|| trial.live.as_ref().map_or(p(20.0, 10.0), |live| live.grab))
                });
                let Ok(Some(grab)) = grab else { return };
                if let Some(pointer) = desk::pointer() {
                    // First to its display, then with that display's scaling its size and its exact place.
                    raw.move_content_to(pointer);
                    let scale = raw.scale();
                    let at = corner_for(pointer, grab, scale);
                    raw.cover(r(at.x, at.y, OWN.0 * scale, OWN.1 * scale));
                }
                raw.show();
                let _ = trial.update(cx, |trial, cx| {
                    trial
                        .journal
                        .line("shown", format_args!("{panel:?} {:?}, scaling {}", raw.content(), raw.pixels()));
                    trial.follow(trial.journal.now(), cx);
                });
            });
        });
    }

    /// Moves the window after the event that was heard then, never inside it; moves that come meanwhile count as one.
    fn follow(&mut self, heard: f64, cx: &mut Context<Self>) {
        let Some(own) = self.live.as_ref().filter(|live| !live.waiting).map(|live| Win::Own(live.panel)) else {
            return;
        };
        let (Some(raw), Some(live)) = (self.raw(own), &mut self.live) else {
            return;
        };
        live.waiting = true;
        let (number, grab) = (live.number, live.grab);
        let journal = self.journal.clone();
        cx.spawn(async move |this, cx| {
            let still = this.update(cx, |trial, _| {
                let live = trial.live.as_mut().filter(|live| live.number == number);
                live.map(|live| live.waiting = false).is_some()
            });
            let Some(pointer) = desk::pointer().filter(|_| matches!(still, Ok(true))) else {
                return;
            };
            // From here to the next `update` nobody holds the `App`.
            let scale = raw.scale();
            let wanted = corner_for(pointer, grab, scale);
            raw.move_content_to(wanted);
            let stands = raw.content();
            let off = (stands.x - wanted.x).hypot(stands.y - wanted.y);
            let took = journal.now() - heard;
            let below = raw.below(pointer);
            journal.line(
                "window",
                format_args!(
                    "at {stands:?}, off {off:.1}, {took:.1} ms after the move, scaling {}, below {below:?}",
                    raw.pixels()
                ),
            );
            if raw.scale() != scale {
                journal.line(
                    "scaling",
                    format_args!("changed from {scale} to {} while the window moved", raw.scale()),
                );
            }
            let _ = this.update(cx, |trial, cx| trial.followed(number, pointer, off, took, below, cx));
        })
        .detach();
    }

    fn followed(&mut self, number: u32, pointer: P, off: f64, took: f64, below: Option<isize>, cx: &mut Context<Self>) {
        let target = [Plain::A, Plain::B].into_iter().find(|plain| {
            let raw = self.raw(Win::Plain(*plain));
            raw.is_some_and(|raw| Some(raw.number()) == below && raw.content().holds(pointer))
        });
        let over = self.over(target, pointer);
        let Some(live) = self.live.as_mut().filter(|live| live.number == number) else {
            return;
        };
        live.facts.window_moved += 1;
        live.facts.slowest = live.facts.slowest.max(took);
        live.facts.furthest_off = live.facts.furthest_off.max(off);
        if live.target != target {
            self.journal.line("target", format_args!("{:?} -> {target:?}", live.target));
            live.target = target;
        }
        if live.over != over {
            self.journal.line("guide", format_args!("{:?} -> {over:?}", live.over));
            live.over = over;
            cx.notify();
        }
        self.show_guides(target, cx);
    }

    fn over(&self, target: Option<Plain>, pointer: P) -> Option<(Plain, Side)> {
        let plain = target?;
        let raw = self.raw(Win::Plain(plain))?;
        guide_at(pointer, raw.content(), raw.scale()).map(|side| (plain, side))
    }

    fn show_guides(&mut self, target: Option<Plain>, cx: &mut Context<Self>) {
        if self.guided == target {
            return;
        }
        self.close(Win::Guides, cx);
        self.guided = target;
        self.guide_count += 1;
        let count = self.guide_count;
        let Some((plain, over)) = target.and_then(|plain| Some((plain, self.raw(Win::Plain(plain))?))) else {
            return;
        };
        let (place, scale) = (over.content(), over.scale());
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds(r(0.0, 0.0, place.w / scale, place.h / scale)))),
            titlebar: None,
            focus: false,
            show: false,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let me = cx.entity();
        cx.defer(move |cx| {
            open(&me, Win::Guides, options, cx, move |raw, trial, cx| {
                let wanted = trial.update(cx, |trial, cx| {
                    let wanted = trial.guide_count == count;
                    if !wanted {
                        trial.close(Win::Guides, cx);
                    }
                    wanted
                });
                if !matches!(wanted, Ok(true)) {
                    return;
                }
                raw.let_pointer_through();
                // Twice: the first brings it to the display and its scaling.
                raw.cover(place);
                raw.cover(place);
                raw.show();
                let _ = trial.update(cx, |trial, cx| {
                    trial
                        .journal
                        .line("guides", format_args!("over {plain:?} at {:?}, wanted {place:?}", raw.content()));
                    cx.notify();
                });
            });
        });
    }

    /// The one end of a drag.
    fn end(&mut self, why: End, cx: &mut Context<Self>) {
        let Some(live) = self.live.take() else { return };
        let pointer = desk::pointer();
        // The guide below the pointer now, not at the last move.
        let over = pointer.and_then(|at| self.over(live.target, at));
        let outcome = live.drag.end(why, over);
        let own = Win::Own(live.panel);
        match outcome {
            Outcome::Click | Outcome::Float => {}
            Outcome::Dock(plain, side) => {
                self.board.dock(live.panel, plain, side);
                self.close(own, cx);
            }
            Outcome::Back => {
                self.board = live.before;
                match (live.stood, self.raw(own)) {
                    (Some(stood), Some(raw)) => {
                        let journal = self.journal.clone();
                        cx.spawn(async move |_, _| {
                            // Its display can have another scaling than this one: there first, then with its size.
                            raw.move_content_to(stood.corner());
                            raw.cover(stood);
                            journal.line("back", format_args!("the window stands at {:?}, stood at {stood:?}", raw.content()));
                        })
                        .detach();
                    }
                    _ => self.close(own, cx),
                }
            }
        }
        self.show_guides(None, cx);
        let keyboard = self.windows.iter().find(|open| open.raw.has_keyboard()).map(|open| open.win);
        let facts = &live.facts;
        self.journal.line(
            "result",
            format_args!(
                "drag {} {why:?} -> {outcome:?} at {pointer:?} | loose {} | moves heard {} (by other windows {}) | window moved {} times | slowest {:.1} ms \
                 | furthest off {:.1} | longest silence {:.0} ms | keyboard with {keyboard:?}",
                live.number,
                live.drag.is_loose(),
                facts.moves_heard,
                facts.moves_of_others,
                facts.window_moved,
                facts.slowest,
                facts.furthest_off,
                facts.longest_silence,
            ),
        );
        cx.notify();
    }

    fn heard_up(&mut self, win: Win, cx: &mut Context<Self>) {
        if self.live.is_some() {
            self.journal.line("up", format_args!("heard by {win:?}"));
            self.end(End::Released, cx);
        }
    }
}

/// What one window shows.
struct View {
    trial: Entity<Trial>,
    win: Win,
    raw: Option<Raw>,
}

impl View {
    /// Hears the pointer in this window for as long as something is dragged.
    fn ears(&self) -> impl IntoElement + use<> {
        let (trial, win) = (self.trial.clone(), self.win);
        let hear = canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                let moved = trial.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        moved.update(cx, |trial, cx| trial.heard_move(win, event, cx));
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        trial.update(cx, |trial, cx| trial.heard_up(win, cx));
                    }
                });
            },
        );
        div().absolute().inset_0().child(hear)
    }

    fn panel(&self, panel: Panel) -> Div {
        let (trial, win) = (self.trial.clone(), self.win);
        let (name, color) = match panel {
            Panel::One => ("Panel One", rgb(0x2f_5d_50)),
            Panel::Two => ("Panel Two", rgb(0x6b_4a_2f)),
        };
        // On a Mac the window's own buttons stand before the title.
        let before = if matches!(win, Win::Own(_)) && cfg!(target_os = "macos") {
            80.0
        } else {
            12.0
        };
        let title = div()
            .h(px(TITLE as f32))
            .pl(px(before))
            .flex()
            .items_center()
            .bg(color)
            .child(format!("{name}: drag me here"))
            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                trial.update(cx, |trial, cx| trial.press(win, panel, cx));
            });
        let inside = div().p(px(12.0)).child("The coloured strip is the title.");
        div().flex().flex_col().border_1().border_color(color).child(title).child(inside)
    }

    fn plain(&self, plain: Plain, window: &Window, cx: &App) -> Div {
        let size = window.viewport_size();
        let trial = self.trial.read(cx);
        let places = trial
            .board
            .places(plain, f64::from(size.width.as_f32()), f64::from(size.height.as_f32()));
        let panels = places
            .into_iter()
            .map(|(panel, at)| placed(self.panel(panel), at).bg(rgb(0x2b_2b_2b)));
        let hint = div()
            .p(px(16.0))
            .child("Release a panel on a blue arrow to dock it here. The trial ends ten minutes after its start.")
            .child(format!("Its log: {}", trial.journal.path.display()));
        div().child(hint).children(panels)
    }

    fn guides(&self, window: &Window, cx: &App) -> Div {
        let size = window.viewport_size();
        let (w, h) = (f64::from(size.width.as_f32()), f64::from(size.height.as_f32()));
        let trial = self.trial.read(cx);
        let over = trial.live.as_ref().and_then(|live| live.over);
        let shade = over.map(|(plain, side)| {
            let place = trial.board.preview(plain, side, w, h);
            placed(div(), place)
                .bg(rgba(0x3b_82_f6_55))
                .border_2()
                .border_color(rgb(0x3b_82_f6))
        });
        let arrows = guides(w, h).into_iter().map(|(side, at)| {
            let sign = match side {
                Side::Left => "\u{2190}",
                Side::Right => "\u{2192}",
                Side::Top => "\u{2191}",
                Side::Bottom => "\u{2193}",
                Side::Middle => "\u{25a3}",
            };
            let lit = over.is_some_and(|(_, known)| known == side);
            placed(div(), at)
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .border_1()
                .border_color(rgb(0xff_ff_ff))
                .bg(if lit { rgb(0x1d_4e_d8) } else { rgb(0x3b_82_f6) })
                .child(sign)
        });
        div().children(shade).children(arrows)
    }
}

fn placed(what: Div, at: R) -> Div {
    let at = bounds(at);
    what.absolute()
        .left(at.origin.x)
        .top(at.origin.y)
        .w(at.size.width)
        .h(at.size.height)
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let inside = match self.win {
            Win::Plain(plain) => self.plain(plain, window, cx).bg(rgb(0x1f_1f_1f)),
            Win::Own(panel) => self.panel(panel).bg(rgb(0x2b_2b_2b)),
            Win::Guides => self.guides(window, cx),
        };
        inside.size_full().relative().text_color(rgb(0xf0_f0_f0)).child(self.ears())
    }
}
