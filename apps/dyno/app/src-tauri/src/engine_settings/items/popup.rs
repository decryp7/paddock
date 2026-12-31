//! What the popup of the icon shows.

use super::model::{entry, Face, Field, Shelf, View};
use super::{Editor, Hint, Look};
use crate::data::{self, all, Asked, Came, Counts, From, How, Question};
use crate::engine_settings::doing::looks_each;
use crate::pages::parts::{column, said, Tone};
use crate::popover::view::WIDTH;
use crate::popover::widgets::{widgets, Drawing};
use dyno_core::disk::volume::Volume;
use dyno_core::process::ListOrReason;
use dyno_core::protocol::{Reply, Request};
use dyno_core::widgets::popover::{PopoverKind, PopoverWidget, VolumeChoice};
use dyno_core::widgets::popover_values::{PopoverSurface, PopoverSurfaceValues};
use dyno_core::widgets::{widget_choices, DynoSurface, SurfaceEdit, SurfaceView, TrayPlatform};
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{px, App, Context, Div, Entity, InteractiveElement, ParentElement, SharedString, Styled, Task};
use jiff::tz::TimeZone;
use paddock_desktop::state::Reading;
use paddock_widgets::Edit;
use std::time::Duration;

/// A volume can come and go while the settings are open.
const EACH: Duration = Duration::from_secs(30);

const ALL: &str = "all";
const SYSTEM: &str = "system";
/// Stands before the id of one volume.
const ONE: &str = "volume:";

#[derive(Debug, Clone, PartialEq)]
struct Volumes;

impl Question for Volumes {
    type Answer = ListOrReason<Volume>;
    const COUNTS: Counts = Counts::each(EACH);

    fn how(&self) -> How<ListOrReason<Volume>> {
        How::Ask(Request::DiskVolumes, |reply| match reply {
            Reply::DiskVolumes(all) => Some(all),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the volumes".into()
    }

    fn from(_: &ListOrReason<Volume>) -> From {
        From::Asked
    }
}

/// So often the preview is renewed. A change of the list shows in it at once.
const SHOWS: Duration = Duration::from_secs(2);

pub(super) struct Popup {
    /// What the popup would show now.
    values: PopoverSurfaceValues,
    zone: TimeZone,
    _shows: Task<()>,
    volumes: Entity<Asked<Volumes>>,
    /// Why the last question brought none.
    missing: Option<SharedString>,
    _looks: Task<()>,
}

fn value(volume: &VolumeChoice) -> String {
    match volume {
        VolumeChoice::All => ALL.into(),
        VolumeChoice::System => SYSTEM.into(),
        VolumeChoice::Mount(id) => format!("{ONE}{id}"),
    }
}

impl Shelf for Popup {
    type Widget = PopoverWidget;
    type Kind = PopoverKind;
    const SURFACE: DynoSurface = DynoSurface::Popover;
    const SECTION: &'static str = super::super::POPUP;

    fn view(all: SurfaceView) -> Option<View<Self>> {
        match all {
            SurfaceView::Popover(view) => Some(view),
            SurfaceView::MenuBar(_) | SurfaceView::Dashboard(_) => None,
        }
    }

    fn edit(edit: Edit<PopoverWidget>) -> SurfaceEdit {
        SurfaceEdit::Popover(edit)
    }

    fn new_one(kind: PopoverKind) -> Option<PopoverWidget> {
        let kinds = widget_choices(TrayPlatform::current(), 0).popover;
        kinds.into_iter().find(|k| k.kind == kind).map(|k| k.default)
    }

    fn set(widget: &PopoverWidget, field: &str, value: &str) -> Result<PopoverWidget, String> {
        let volume = match (widget, field, value) {
            (PopoverWidget::DiskSpace { .. }, "volume", ALL) => VolumeChoice::All,
            (PopoverWidget::DiskSpace { .. }, "volume", SYSTEM) => VolumeChoice::System,
            (PopoverWidget::DiskSpace { .. }, "volume", value) => match value.strip_prefix(ONE) {
                Some(id) => VolumeChoice::Mount(id.into()),
                None => return Ok(widget.clone()),
            },
            _ => return Ok(widget.clone()),
        };
        Ok(PopoverWidget::disk(volume))
    }
}

/// `volumes`: those that are there, when that is known.
fn fields(widget: &PopoverWidget, volumes: Option<&[Volume]>) -> Vec<Field> {
    let PopoverWidget::DiskSpace { volume } = widget else {
        return Vec::new();
    };
    let mut entries = vec![entry(ALL, "All volumes"), entry(SYSTEM, "System volume")];
    let there = volumes.unwrap_or_default().iter();
    entries.extend(there.map(|v| entry(format!("{ONE}{}", v.id), v.name.clone())));
    let now = value(volume);
    if let (VolumeChoice::Mount(id), true) = (volume, entries.iter().all(|e| e.value != now)) {
        let label = match volumes {
            Some(_) => format!("{id} (not there)"),
            None => id.clone(),
        };
        entries.push(entry(now.clone(), label));
    }
    vec![Field {
        id: "volume",
        label: "Volume",
        face: Face::Choice { entries, now },
    }]
}

impl Popup {
    fn volumes(&self, cx: &App) -> Reading<ListOrReason<Volume>> {
        all(self.volumes.read(cx)).reading(Clone::clone, cx)
    }
}

impl Look for Popup {
    const ABOUT: &'static str =
        "The popup opens when you click Dyno's icon. It shows these from top to bottom. Every change shows at once.";
    const SEARCH: &'static str = "popup widgets, popover, disk space, volume, alarms, processor, network";

    fn new(cx: &mut Context<Editor<Self>>) -> Self {
        let volumes = Asked::<Volumes>::kept(cx);
        volumes.update(cx, |asked, cx| asked.ask(Volumes, cx));
        let came = |editor: &mut Editor<Self>, volumes: Entity<Asked<Volumes>>, _: &Came, cx: &mut Context<Editor<Self>>| {
            editor.look.missing = match volumes.read(cx).current(cx) {
                Ok(ListOrReason::Items { .. }) => None,
                Ok(ListOrReason::Unavailable(why)) => Some(why.clone().into()),
                Err(why) => Some(why),
            };
            cx.notify();
        };
        cx.subscribe(&volumes, came).detach();
        Self {
            // Until the first answer each widget waits.
            values: PopoverSurfaceValues {
                notice_kind: None,
                surface: PopoverSurface {
                    notice: None,
                    placements: Vec::new(),
                },
            },
            zone: TimeZone::system(),
            _shows: cx.spawn(async move |editor, cx| loop {
                let asked = cx.update(|cx| data::command(cx, |commands| Ok(commands.popover_preview())));
                // at once: the next one comes in two seconds, and each widget holds from when its value is.
                let came = asked.await.into_result();
                let shown = editor.update(cx, |editor, cx| {
                    // Without an answer the agent is away, and the page says that itself.
                    if let Ok(values) = came {
                        editor.look.values = values;
                        cx.notify();
                    }
                });
                if shown.is_err() {
                    return;
                }
                cx.background_executor().timer(SHOWS).await;
            }),
            _looks: looks_each(EACH, &volumes, cx),
            missing: None,
            volumes,
        }
    }

    fn fields(&self, widget: &PopoverWidget, cx: &App) -> Vec<Field> {
        fields(widget, self.volumes(cx).last().and_then(ListOrReason::items))
    }

    /// Drawn as in the popup itself. Its buttons do nothing.
    fn preview(&self, view: &View<Self>, cx: &App) -> Option<Div> {
        let t = Theme::get(cx);
        let drawing = Drawing {
            values: &self.values,
            now: data::standing(cx).time(),
            zone: &self.zone,
            does: None,
        };
        let popup = widgets(&view.layout.placements, &drawing, cx)
            .debug_selector(|| "popup-preview".into())
            .p(t.space.s3)
            .rounded(t.radius.card)
            .border_1()
            .border_color(t.colors.hairline)
            .bg(t.colors.bg);
        let title = said(t.text.label, "Preview").text_color(t.colors.text_muted);
        Some(column(t.space.s1).w(px(WIDTH as f32)).flex_none().child(title).child(popup))
    }

    fn again(kind: PopoverKind) -> &'static str {
        match kind {
            PopoverKind::DiskSpace => "Add volume",
            _ => "Add another",
        }
    }

    fn hints(&self, view: &View<Self>, _: bool, _: &App) -> Vec<Hint> {
        let has_disk = view
            .layout
            .placements
            .iter()
            .any(|p| matches!(p.widget, PopoverWidget::DiskSpace { .. }));
        let why = self.missing.as_ref().filter(|_| has_disk);
        let hint = why.map(|why| Hint {
            id: "volumes-unknown",
            tone: Tone::Warning,
            words: format!("The list of volumes could not be read, so some may be missing here: {why}"),
        });
        hint.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::Stage;
    use crate::dto::CommandError;
    use crate::engine_settings::tests::page;
    use gpui::TestAppContext;

    fn offered(volume: VolumeChoice, volumes: Option<&[Volume]>) -> Vec<String> {
        match &fields(&PopoverWidget::disk(volume), volumes)[0].face {
            Face::Choice { entries, .. } => entries.iter().map(|e| e.label.to_string()).collect(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_volume_that_is_set_is_offered_when_the_volumes_cant_be_read() {
        let backup = || VolumeChoice::Mount("/Volumes/Backup".into());
        assert_eq!(offered(backup(), None), ["All volumes", "System volume", "/Volumes/Backup"]);
        assert_eq!(offered(backup(), Some(&[]))[2], "/Volumes/Backup (not there)");
        assert_eq!(offered(VolumeChoice::System, None), ["All volumes", "System volume"]);
        assert!(fields(&PopoverWidget::Network, None).is_empty());
    }

    #[gpui::test]
    fn volumes_that_cant_be_read_are_said(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let page = page(&stage, Popup::SECTION);
        page.resize(900.0, 3000.0);
        stage.until("the list is there", || page.shows("volume-disk-space"));
        let asked = stage.cx.update(Asked::<Volumes>::kept);
        stage.until("the volumes are there", || !stage.cx.read(|cx| asked.read(cx).is_asking()));
        assert!(!page.shows("volumes-unknown"));
        let failed = Err(CommandError::internal("The disk service gave no answer."));
        stage.cx.update(|cx| asked.update(cx, |asked, cx| asked.answer(failed, cx)));
        stage.cx.run_until_parked();
        assert!(page.shows("volumes-unknown") && page.shows("volume-disk-space"));
        let said = |answer| {
            stage.cx.update(|cx| asked.update(cx, |asked, cx| asked.answer(Ok(answer), cx)));
            stage.cx.run_until_parked();
            page.shows("volumes-unknown")
        };
        assert!(!said(ListOrReason::capped(Vec::new())));
        // The agent answers, but the system gives it no list.
        assert!(said(ListOrReason::Unavailable("Access denied.".into())));
    }
}
