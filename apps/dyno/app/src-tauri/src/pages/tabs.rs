//! A page whose parts stand behind tabs.

use super::parts::row;
use gpui::button::{Button, Kind};
use gpui::theme::Theme;
use gpui::{AnyView, App, AppContext, Context, Div, Entity, Global, ParentElement, Styled, Window};
use std::marker::PhantomData;

/// One tab.
pub(crate) struct Tab {
    /// Its name in the program.
    pub id: &'static str,
    /// Its name for people.
    pub name: &'static str,
    /// Makes it when it is opened for the first time.
    pub opens: fn(&mut Window, &mut App) -> AnyView,
}

/// The tab that was open when the person left the page `P`.
struct Left<P>(usize, PhantomData<P>);

impl<P> Default for Left<P> {
    fn default() -> Self {
        Self(0, PhantomData)
    }
}

/// The tabs of the page `P`.
pub(crate) struct Tabs<P> {
    all: &'static [Tab],
    now: usize,
    /// Those that were opened. They stay as they are while the person looks at another one.
    open: Vec<Option<AnyView>>,
    page: PhantomData<P>,
}

impl<P: 'static> Tabs<P> {
    /// The tabs as the page was left.
    pub fn new(all: &'static [Tab], window: &mut Window, cx: &mut Context<P>) -> Self {
        let mut tabs = Self {
            all,
            now: 0,
            open: all.iter().map(|_| None).collect(),
            page: PhantomData,
        };
        let left = kept::<Left<P>>(cx).read(cx).0;
        tabs.opens(left, window, cx);
        tabs
    }

    /// The tab that is open.
    pub fn now(&self) -> usize {
        self.now
    }

    /// The view of the open tab.
    pub fn view(&self) -> Option<AnyView> {
        self.open[self.now].clone()
    }

    /// Opens a tab.
    pub fn opens(&mut self, tab: usize, window: &mut Window, cx: &mut Context<P>) {
        self.now = tab;
        kept::<Left<P>>(cx).update(cx, |left, _| left.0 = tab);
        if self.open[tab].is_none() {
            self.open[tab] = Some((self.all[tab].opens)(window, cx));
        }
        cx.notify();
    }

    /// The buttons, one for each tab. `tabs` finds them in the page.
    pub fn buttons(&self, tabs: fn(&mut P) -> &mut Tabs<P>, cx: &Context<P>) -> Div {
        let buttons = self.all.iter().enumerate().map(|(i, tab)| {
            Button::new(tab.id, Kind::Quiet, tab.name)
                .chosen(i == self.now)
                .on_click(cx.listener(move |page, _, window, cx| tabs(page).opens(i, window, cx)))
        });
        row(Theme::get(cx).space.s1).flex_none().flex_wrap().children(buttons)
    }
}

/// The page `P` with these tabs shows the one with this id when it is opened next.
pub(crate) fn turns_to<P: 'static>(tabs: &[Tab], id: &str, cx: &mut App) {
    if let Some(tab) = tabs.iter().position(|tab| tab.id == id) {
        kept::<Left<P>>(cx).update(cx, |left, _| left.0 = tab);
    }
}

struct Kept<T>(Entity<T>);

impl<T: 'static> Global for Kept<T> {}

/// The one `T` of this program, made when somebody first wants it. It outlives the page: whoever comes back finds it as it was.
pub(crate) fn kept<T: Default + 'static>(cx: &mut App) -> Entity<T> {
    if let Some(kept) = cx.try_global::<Kept<T>>() {
        return kept.0.clone();
    }
    let new = cx.new(|_| T::default());
    cx.set_global(Kept(new.clone()));
    new
}
