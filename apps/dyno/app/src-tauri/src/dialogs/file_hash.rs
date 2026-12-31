use super::{buttons, close, failed, quiet};
use crate::data::{self, job, Asker, Live};
use crate::dto::CommandError;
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
use paddock_desktop::jobs::One;

/// The file's hash, as far as it came.
enum Stands {
    /// The agent was asked to read the file.
    Asked,
    /// It reads the file.
    Reads(Entity<One>),
    /// The hash of the file as it was then.
    Known(Live<FileHashInfo>),
    /// Why there is none.
    Failed(SharedString),
}

pub(super) struct FileHash {
    name: SharedString,
    process: ProcessRef,
    stands: Stands,
    /// A dialog that goes ends the reading with it: nobody waits for the hash any more.
    reads: Option<Task<()>>,
    /// Why the browser didn't open.
    refused: Option<SharedString>,
    opens: Option<Task<()>>,
    /// How the agent stands decides how the hash looks.
    _stands: Subscription,
    /// A new connection reads the file when there is no hash yet.
    _anew: Asker,
}

impl FileHash {
    pub fn new(name: SharedString, process: ProcessRef, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let mut view = Self {
                name,
                process,
                stands: Stands::Asked,
                reads: None,
                refused: None,
                opens: None,
                _stands: cx.observe(&data::link(cx).clone(), |_, _, cx| cx.notify()),
                _anew: Asker::new(cx, Self::anew),
            };
            view.read(cx);
            view
        })
    }

    fn anew(&mut self, cx: &mut Context<Self>) {
        if matches!(self.stands, Stands::Failed(_)) {
            self.read(cx);
        }
    }

    /// Reads the file once more.
    fn again(&mut self, cx: &mut Context<Self>) {
        // A new connection reads it.
        if data::standing(cx).away().is_some() {
            return data::again(cx);
        }
        self.read(cx);
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        self.refused = None;
        self.stands(Stands::Asked, cx);
        let spec = JobSpec::FileHash {
            source: HashSource::Process(self.process),
        };
        let read = |output| match output {
            JobOutput::FileHash(info) => Some(info),
            _ => None,
        };
        let begun = job::run(spec, read, cx);
        self.reads = Some(cx.spawn(async move |view, cx| {
            let hash = async {
                let begun = begun.await?;
                // A dialog that was closed needs no answer.
                gpui::if_there(view.update(cx, |view, cx| {
                    let jobs = crate::app::jobs(cx);
                    let one = cx.new(|cx| One::new(&jobs, begun.id, cx));
                    view.stands(Stands::Reads(one), cx);
                }));
                Ok::<_, CommandError>(begun.ends.await)
            };
            let stands = match hash.await {
                Ok(Some(answer)) => match answer.problem() {
                    Some(e) => Stands::Failed(trouble::said(e).into()),
                    None => {
                        let mut hash = Live::default();
                        hash.came(answer);
                        Stands::Known(hash)
                    }
                },
                Ok(None) => Stands::Failed("Reading the file was cancelled.".into()),
                Err(e) => Stands::Failed(trouble::said(&e).into()),
            };
            // As above.
            gpui::if_there(view.update(cx, |view, cx| view.stands(stands, cx)));
        }));
    }

    fn stands(&mut self, stands: Stands, cx: &mut Context<Self>) {
        self.stands = stands;
        cx.notify();
    }

    fn open(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Stands::Known(hash) = &self.stands else { return };
        let Ok(info) = hash.current(&data::standing(cx)) else { return };
        let sha256 = info.sha256.clone();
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
        let standing = data::standing(cx);
        let mut hash = None;
        let mut can_open = false;
        let shown = match &self.stands {
            Stands::Asked => quiet("Reading the file...", cx).into_any_element(),
            Stands::Reads(one) => one.clone().into_any_element(),
            Stands::Known(live) => {
                can_open = live.current(&standing).is_ok();
                let away = standing.away().is_some();
                let again = cx.listener(move |view, _, _, cx| if away { data::again(cx) } else { view.read(cx) });
                live.draw_or(
                    "hash-file",
                    again,
                    |info| {
                        hash = Some(info.sha256.clone());
                        Self::known(info, cx)
                    },
                    cx,
                )
            }
            Stands::Failed(why) => failed(why.clone(), cx),
        };
        let copy = hash.map(|hash| {
            Button::new("hash-copy", Kind::Ordinary, "Copy hash").on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(hash.clone()));
            })
        });
        let go = if matches!(self.stands, Stands::Failed(_)) {
            Button::new("hash-again", Kind::Main, "Try again").on_click(cx.listener(|view, _, _, cx| view.again(cx)))
        } else {
            Button::new("hash-open", Kind::Main, "Open VirusTotal")
                .off(!can_open || self.opens.is_some())
                .on_click(cx.listener(|view, _, window, cx| view.open(window, cx)))
        };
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
