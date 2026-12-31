use super::{buttons, close, failed, quiet};
use crate::data::{self, Asked, Counts, From, How, Question, Shows};
use crate::pages::parts::{column, said};
use crate::pages::trouble;

use dyno_core::jobs::{JobOutput, JobSpec};
use dyno_core::process::ProcessRef;
use dyno_core::protocol::Request;
use dyno_core::weblinks::{FileHashInfo, HashSource};
use gpui::button::{Button, Kind};
use gpui::font::MONO;
use gpui::number::{Region, Thousand};
use gpui::select::selectable;
use gpui::theme::Theme;
use gpui::{
    div, px, App, AppContext, ClipboardItem, Context, Entity, FontWeight, IntoElement, ParentElement, Render, SharedString, Styled,
    Subscription, Task, Window,
};

/// Which hash has the program of this process?
#[derive(Debug, Clone, PartialEq)]
struct HashOf(ProcessRef, SharedString);

impl Question for HashOf {
    type Answer = FileHashInfo;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<FileHashInfo> {
        let source = HashSource::Process(self.0);
        How::Job(JobSpec::FileHash { source }, |output| match output {
            JobOutput::FileHash(info) => Some(info),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        self.1.to_string()
    }

    fn from(_: &FileHashInfo) -> From {
        From::Asked
    }
}

pub(super) struct FileHash {
    name: SharedString,
    /// A dialog that goes ends the reading with it: nobody waits for the hash any more.
    hash: Entity<Asked<HashOf>>,
    /// Why the browser didn't open.
    refused: Option<SharedString>,
    opens: Option<Task<()>>,
    /// The hash, and how the agent stands, which decides how it looks.
    _hears: [Subscription; 2],
}

impl FileHash {
    pub fn new(name: SharedString, process: ProcessRef, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let hash = cx.new(Asked::new);
            hash.update(cx, |hash, cx| hash.ask(HashOf(process, name.clone()), cx));
            Self {
                name,
                refused: None,
                opens: None,
                _hears: [
                    cx.observe(&hash, |_, _, cx| cx.notify()),
                    cx.observe(&data::link(cx).clone(), |_, _, cx| cx.notify()),
                ],
                hash,
            }
        })
    }

    /// The hash that may be opened: that of the agent that answers.
    fn current<'a>(&self, cx: &'a App) -> Option<&'a FileHashInfo> {
        match data::all(self.hash.read(cx)).shows(&data::standing(cx)) {
            Shows::Now(info) | Shows::Then(info, _) => Some(info),
            _ => None,
        }
    }

    fn open(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(sha256) = self.current(cx).map(|info| info.sha256.clone()) else {
            return;
        };
        self.refused = None;
        // The address went to the browser, so it isn't in the answer.
        let opened = data::act(Request::VirusTotalUrl { sha256 }, data::done, cx);
        self.opens = Some(cx.spawn_in(window, async move |view, cx| {
            let opened = opened.await;
            // A dialog that was closed needs no answer.
            gpui::if_there(view.update_in(cx, |view, window, cx| {
                view.opens = None;
                match opened.problem() {
                    None => window.remove_window(),
                    Some(e) => view.refused = Some(trouble::said(e).into()),
                }
                cx.notify();
            }));
        }));
        cx.notify();
    }

    fn known(info: &FileHashInfo, cx: &App) -> impl IntoElement + use<> {
        let t = *Theme::get(cx);
        let line = |name: &'static str, value: String| {
            div()
                .flex()
                .gap(t.space.s3)
                .child(div().w(px(72.0)).flex_none().text_color(t.colors.text_muted).child(name))
                .child(div().flex_1().min_w(px(0.0)).font_family(MONO).child(selectable(name, value)))
        };
        let size = Region::get(cx).size(info.bytes, Thousand::Storage);
        column(t.space.s2)
            .text_size(t.text.label.size)
            .line_height(t.text.label.line)
            .child(line("File", info.path.clone()))
            .child(line("Size", size))
            .child(line("SHA-256", info.sha256.clone()))
    }
}

impl Render for FileHash {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cx = &*cx;
        let t = *Theme::get(cx);
        let mut hash = None;
        let draw = |info: &FileHashInfo| {
            hash = Some(info.sha256.clone());
            Self::known(info, cx)
        };
        let shown = self.hash.read(cx).draw("hash-file", draw, cx);
        let copy = hash.map(|hash| {
            Button::new("hash-copy", Kind::Ordinary, "Copy hash").on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(hash.clone()));
            })
        });
        let go = Button::new("hash-open", Kind::Main, "Open VirusTotal")
            .off(self.current(cx).is_none() || self.opens.is_some())
            .on_click(cx.listener(|view, _, window, cx| view.open(window, cx)));
        let hint =
            "Dyno computes this hash here, on your computer. Nothing is uploaded: the button opens VirusTotal's page for the hash in \
                    your browser.";
        column(t.space.s3)
            .child(said(t.text.body, self.name.clone()).font_weight(FontWeight::SEMIBOLD))
            .child(quiet(hint, cx))
            .child(shown)
            .children(self.refused.clone().map(|why| failed(why, cx)))
            .child(
                buttons(cx)
                    .children(copy)
                    .child(div().flex_1())
                    .child(close("hash-close", "Close"))
                    .child(go),
            )
    }
}
