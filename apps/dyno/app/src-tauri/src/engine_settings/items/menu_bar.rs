//! What the icons in the menu bar, or beside the clock, show.

use super::model::{entry, Face, Field, Shelf, View};
use super::{Editor, Hint, Look};
use crate::data;
use crate::pages::parts::Tone;
use dyno_core::tray_host::TrayAvailability;
use dyno_core::widgets::menu_bar::{MenuBarKind, NumberFormat, MAX_LABEL, MAX_UNIT};
use dyno_core::widgets::{widget_choices, DynoSurface, MenuBarItem, Metric, SurfaceEdit, SurfaceView, TrayPlatform, WidgetChoices};
use gpui::{App, AppContext, Context, Entity, Global, Subscription};
use paddock_widgets::{Edit, Widget};

/// From so many on the system may not show all.
const MANY: usize = 5;

/// Whether the desktop has a place for icons. It is heard as long as the program runs, because it is told only when it changes.
struct Place {
    now: TrayAvailability,
    _hears: Subscription,
}

struct Kept(Entity<Place>);

impl Global for Kept {}

pub(super) fn start(cx: &mut App) {
    let link = data::link(cx).clone();
    let place = cx.new(|cx| {
        let hears = cx.subscribe(&link, |place: &mut Place, _, now: &TrayAvailability, cx| {
            place.now = now.clone();
            cx.notify();
        });
        Place {
            now: TrayAvailability::Shown,
            _hears: hears,
        }
    });
    cx.set_global(Kept(place));
}

pub(super) struct MenuBar {
    /// What this system draws, read when the settings are opened: it depends on the size of the taskbar.
    choices: WidgetChoices,
    _hears: Subscription,
}

impl Shelf for MenuBar {
    type Widget = MenuBarItem;
    type Kind = MenuBarKind;
    const SURFACE: DynoSurface = DynoSurface::MenuBar;
    const SECTION: &'static str = "menu-bar";

    fn view(all: SurfaceView) -> Option<View<Self>> {
        match all {
            SurfaceView::MenuBar(view) => Some(view),
            SurfaceView::Popover(_) | SurfaceView::Dashboard(_) => None,
        }
    }

    fn edit(edit: Edit<MenuBarItem>) -> SurfaceEdit {
        SurfaceEdit::MenuBar(edit)
    }

    fn new_one(kind: MenuBarKind) -> Option<MenuBarItem> {
        let kinds = choices().menu_bar;
        kinds.into_iter().find(|k| k.kind == kind).map(|k| k.default)
    }

    fn set(item: &MenuBarItem, field: &str, value: &str) -> Result<MenuBarItem, String> {
        match field {
            "metric" => {
                let metric = Metric::CHOICES.into_iter().find(|m| m.title() == value);
                Ok(metric.map_or_else(|| item.clone(), |metric| with_metric(item, metric)))
            }
            "style" => Ok(with_style(item, value)),
            "label" => with_text(item, value, MAX_LABEL, |label, _| label),
            "unit" => with_text(item, value, MAX_UNIT, |_, unit| unit),
            _ => Ok(item.clone()),
        }
    }

    fn typed<'a>(item: &'a MenuBarItem, field: &str) -> Option<&'a str> {
        match (item, field) {
            (MenuBarItem::Number { label, .. }, "label") => Some(label),
            (MenuBarItem::Number { unit, .. }, "unit") => Some(unit),
            _ => None,
        }
    }
}

fn choices() -> WidgetChoices {
    widget_choices(TrayPlatform::current(), crate::tray_edge::icon_px())
}

fn with_metric(item: &MenuBarItem, new: Metric) -> MenuBarItem {
    let mut item = item.clone();
    match &mut item {
        MenuBarItem::LineGraph { metric }
        | MenuBarItem::VerticalBars { metric }
        | MenuBarItem::HorizontalMeter { metric }
        | MenuBarItem::Ring { metric }
        | MenuBarItem::Number { metric, .. }
        | MenuBarItem::GraphAndNumber { metric } => *metric = new,
    }
    item
}

/// The same metric in another style. A number keeps its label and unit when only its format changes; a new one has none of its own, because
/// the unit of the default belongs to another metric.
fn with_style(item: &MenuBarItem, style: &str) -> MenuBarItem {
    let Some(style) = choices().styles.styles.into_iter().find(|s| s.label == style) else {
        return item.clone();
    };
    let mut new = match style.kind {
        kind if kind == item.kind() => item.clone(),
        MenuBarKind::Number => MenuBarItem::Number {
            metric: item.metric().clone(),
            unit: String::new(),
            label: String::new(),
            format: NumberFormat::default(),
        },
        kind => match MenuBar::new_one(kind) {
            Some(new) => with_metric(&new, item.metric().clone()),
            None => return item.clone(),
        },
    };
    if let (MenuBarItem::Number { format, .. }, Some(wanted)) = (&mut new, style.format) {
        *format = wanted;
    }
    new
}

fn with_text(
    item: &MenuBarItem,
    typed: &str,
    most: usize,
    which: for<'a> fn(&'a mut String, &'a mut String) -> &'a mut String,
) -> Result<MenuBarItem, String> {
    let typed = typed.trim();
    if typed.chars().count() > most {
        return Err(format!("Use at most {most} characters."));
    }
    let mut item = item.clone();
    if let MenuBarItem::Number { label, unit, .. } = &mut item {
        which(label, unit).replace_range(.., typed);
    }
    Ok(item)
}

/// The name of the style that an item has. Where the system draws one format of a number only, that is the style of each number.
fn style_of(item: &MenuBarItem, choices: &WidgetChoices) -> String {
    let same = |format: Option<NumberFormat>| match item {
        MenuBarItem::Number { format: has, .. } => format.is_none_or(|f| f == *has),
        _ => true,
    };
    let styles = &choices.styles.styles;
    let style = styles.iter().find(|s| s.kind == item.kind() && same(s.format));
    style.map(|s| s.label.clone()).unwrap_or_default()
}

fn fields(item: &MenuBarItem, choices: &WidgetChoices) -> Vec<Field> {
    let field = |id, label, face| Field { id, label, face };
    let now = item.metric().title();
    let mut metrics: Vec<_> = choices.menu_bar_metrics.iter().map(|m| m.title.clone()).collect();
    if !metrics.contains(&now) {
        metrics.insert(0, now.clone());
    }
    let entries = metrics.into_iter().map(|m| entry(m.clone(), m)).collect();
    let mut all = vec![field("metric", "Value", Face::Choice { entries, now })];
    if let Some(fixed) = choices.styles.fixed_for(item.metric()) {
        all.push(field("style", "Style", Face::Fixed(fixed.drawn.clone())));
        return all;
    }
    let styles = choices.styles.styles.iter();
    let entries = styles.map(|s| entry(s.label.clone(), s.label.clone())).collect();
    let now = style_of(item, choices);
    all.push(field("style", "Style", Face::Choice { entries, now }));
    if let MenuBarItem::Number { label, unit, .. } = item {
        all.push(field("label", "Label", Face::Text(label.clone())));
        all.push(field("unit", "Unit", Face::Text(unit.clone())));
    }
    all
}

/// What the person should know when they have many icons.
const fn many(platform: TrayPlatform) -> &'static str {
    match platform {
        TrayPlatform::Mac => {
            "More than four items may not all fit. The menu bar hides those without room and doesn't say so, for example when the menus of \
             the app in front are long. The stacked number is the narrowest style."
        }
        TrayPlatform::Windows => {
            "More than four items may not all fit. Windows puts icons that you haven't pinned to the taskbar behind the arrow (^)."
        }
        TrayPlatform::Linux => "More than four items may not all fit in every panel.",
    }
}

impl Look for MenuBar {
    const ABOUT: &'static str = "Each item is an icon of its own, with values that change by themselves. Every change shows at once.";
    const SEARCH: &'static str = "tray icon, menu bar items, notification area, label, unit, style";

    fn new(cx: &mut Context<Editor<Self>>) -> Self {
        let place = cx.global::<Kept>().0.clone();
        Self {
            choices: choices(),
            _hears: cx.observe(&place, |_, _, cx| cx.notify()),
        }
    }

    fn fields(&self, item: &MenuBarItem, _: &App) -> Vec<Field> {
        fields(item, &self.choices)
    }

    fn named(&self, item: &MenuBarItem) -> Option<(String, String)> {
        let fixed = self.choices.styles.fixed_for(item.metric());
        fixed.map(|f| (f.title.clone(), f.summary.clone()))
    }

    fn which(&self, item: &MenuBarItem) -> Option<String> {
        Some(item.metric().title())
    }

    fn hints(&self, view: &View<Self>, was_added: bool, cx: &App) -> Vec<Hint> {
        let place = &cx.global::<Kept>().0.read(cx).now;
        hints(&self.choices, place, view, was_added)
    }
}

fn hints(choices: &WidgetChoices, place: &TrayAvailability, view: &View<MenuBar>, was_added: bool) -> Vec<Hint> {
    let mut hints = Vec::new();
    if let TrayAvailability::NoHost { hint: words } = place {
        hints.push(Hint::new("no-place", Tone::Warning, words.clone()));
    }
    if let Some(words) = choices.styles.added_note.clone().filter(|_| was_added) {
        hints.push(Hint::new("was-added", Tone::Info, words));
    }
    let has_numbers = view.layout.placements.iter().any(|p| p.widget.kind() == MenuBarKind::Number);
    if let Some(words) = choices.number.note.clone().filter(|_| has_numbers) {
        hints.push(Hint::new("number-note", Tone::Info, words));
    }
    if view.layout.placements.len() >= MANY {
        hints.push(Hint::new("many-items", Tone::Info, many(TrayPlatform::current()).into()));
    }
    hints
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::widgets::layout_view;

    fn number(metric: Metric) -> MenuBarItem {
        MenuBarItem::Number {
            metric,
            unit: "%".into(),
            label: "Chip".into(),
            format: NumberFormat::Stacked,
        }
    }

    fn of(platform: TrayPlatform, item: &MenuBarItem) -> Vec<Field> {
        fields(item, &widget_choices(platform, 16))
    }

    fn labels(fields: &[Field], id: &str) -> Vec<String> {
        match fields.iter().find(|f| f.id == id).map(|f| &f.face) {
            Some(Face::Choice { entries, .. }) => entries.iter().map(|e| e.label.to_string()).collect(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_row_offers_what_the_system_draws() {
        let item = number(Metric::CpuTotal);
        let mac = of(TrayPlatform::Mac, &item);
        assert_eq!(mac.iter().map(|f| f.id).collect::<Vec<_>>(), ["metric", "style", "label", "unit"]);
        assert!(labels(&mac, "style").contains(&"Number, one line".to_owned()));
        for platform in [TrayPlatform::Windows, TrayPlatform::Linux] {
            assert!(!labels(&of(platform, &item), "style").contains(&"Number, one line".to_owned()));
        }
        // A ring has no text of its own.
        let ring = MenuBarItem::Ring { metric: Metric::Memory };
        assert_eq!(of(TrayPlatform::Mac, &ring).len(), 2);
    }

    #[test]
    fn each_system_says_above_the_list_what_it_draws_and_where_a_new_icon_is() {
        let view = MenuBar::view(layout_view(&Default::default(), DynoSurface::MenuBar)).unwrap();
        let said = |platform, px, was_added| {
            let hints = hints(&widget_choices(platform, px), &TrayAvailability::Shown, &view, was_added);
            hints.into_iter().map(|h| (h.id, h.words)).collect::<Vec<_>>()
        };
        assert_eq!(said(TrayPlatform::Mac, 16, true), [], "a Mac draws both formats and hides nothing");
        let small = said(TrayPlatform::Windows, 16, false);
        assert!(small.len() == 1 && small[0].1.contains("16 px, too small for a label"), "{small:?}");
        let large = said(TrayPlatform::Windows, 24, true);
        assert_eq!(large.iter().map(|h| h.0).collect::<Vec<_>>(), ["was-added", "number-note"]);
        assert!(
            large[0].1.contains("Show hidden icons") && large[1].1.contains("one number layout"),
            "{large:?}"
        );
    }

    #[test]
    fn a_metric_with_one_picture_has_no_style_to_choose() {
        let fields = of(TrayPlatform::Mac, &number(Metric::Temperature));
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[1].face, Face::Fixed("Degrees".into()));
    }

    #[test]
    fn a_metric_that_is_not_in_the_list_stays_offered() {
        let app = Metric::Process("busy".into());
        let fields = of(TrayPlatform::Mac, &MenuBarItem::Ring { metric: app.clone() });
        assert_eq!(labels(&fields, "metric")[0], app.title());
    }

    #[test]
    fn a_new_style_keeps_the_metric_and_brings_no_unit_of_another() {
        let ring = MenuBarItem::Ring { metric: Metric::Memory };
        let number = MenuBar::set(&ring, "style", "Number").unwrap();
        let MenuBarItem::Number { metric, unit, .. } = &number else {
            panic!("{number:?}")
        };
        assert_eq!((metric, unit.as_str()), (&Metric::Memory, ""));
        assert_eq!(MenuBar::set(&number, "style", "Ring").unwrap(), ring);
        // A style that isn't there changes nothing.
        assert_eq!(MenuBar::set(&ring, "style", "Clock").unwrap(), ring);
    }

    #[test]
    fn a_label_that_is_too_long_is_refused_and_not_cut() {
        let item = number(Metric::CpuTotal);
        let refused = MenuBar::set(&item, "label", &"L".repeat(MAX_LABEL + 1)).unwrap_err();
        assert_eq!(refused, "Use at most 16 characters.");
        assert!(MenuBar::set(&item, "unit", &"u".repeat(MAX_UNIT + 1)).is_err());
        let MenuBarItem::Number { label, unit, .. } = MenuBar::set(&item, "label", " Heat ").unwrap() else {
            panic!("a number")
        };
        assert_eq!((label.as_str(), unit.as_str()), ("Heat", "%"));
    }

    #[test]
    fn every_style_and_metric_can_be_set_by_its_name() {
        let now = choices();
        let item = MenuBarItem::Ring { metric: Metric::Memory };
        for style in &now.styles.styles {
            assert_eq!(style_of(&with_style(&item, &style.label), &now), style.label);
        }
        for metric in Metric::CHOICES {
            let set = MenuBar::set(&item, "metric", &metric.title()).unwrap();
            assert_eq!(*set.metric(), metric);
        }
        assert_eq!(super::super::model::name(MenuBarKind::VerticalBars), "verticalBars");
    }
}
