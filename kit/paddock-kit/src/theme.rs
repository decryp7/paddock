//! Paddock's look: colours in dark and light, the program's accent, sizes, and three densities. The values stand in `tokens.toml`; a view
//! asks [`Theme::get`] and never writes a colour or a distance of its own.

use crate::font::{MONO, SANS};
use gpui::{App, Global, Hsla, Pixels, Rgba, px};
use gpui_kit::component::theme::{Theme as KitTheme, ThemeColor, ThemeMode};
use serde::de::Error;
use serde::{Deserialize, Deserializer, Serialize};
use std::sync::LazyLock;
use std::time::Duration;

/// Dark or light.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scheme {
    /// Light text on dark surfaces.
    #[default]
    Dark,
    /// Dark text on light surfaces.
    Light,
}

/// How close rows and controls stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Density {
    /// The most room.
    Comfortable,
    /// The usual one.
    #[default]
    Standard,
    /// The most rows.
    Compact,
}

/// How strong edges and quiet text are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Contrast {
    /// The usual one.
    #[default]
    Standard,
    /// For a person who asks the system for more.
    More,
}

/// A program's accent colour in one scheme, each colour as `0xRRGGBB`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shade {
    /// Text, links and icons on a surface.
    pub text: u32,
    /// The background of the main button.
    pub fill: u32,
    /// Text on that background.
    pub on_fill: u32,
}

/// A program's accent colour. The kit knows no program, so each chooses its own among those that `tests/it/contrast.rs` has measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accent {
    /// In the dark scheme.
    pub dark: Shade,
    /// In the light scheme.
    pub light: Shade,
}

impl Accent {
    /// The neutral accent, of no program.
    pub const GRAPHITE: Accent = Accent {
        dark: Shade {
            text: 0xa6a8ad,
            fill: 0xa6a8ad,
            on_fill: 0x16181c,
        },
        light: Shade {
            text: 0x4f5764,
            fill: 0x4f5764,
            on_fill: 0xffffff,
        },
    };
    /// A calm blue.
    pub const BLUE: Accent = Accent::vivid(0x5b_9bff, 0x1d_5fd1, 0x2f_6fe0);
    /// A red-orange, far enough from the colour of a warning.
    pub const ORANGE: Accent = Accent::vivid(0xff_7a45, 0xbf_3a0c, 0xd2_420f);
    /// A violet.
    pub const VIOLET: Accent = Accent::vivid(0xa5_8bfa, 0x6d_3fd6, 0x75_46e0);
    /// A magenta.
    pub const MAGENTA: Accent = Accent::vivid(0xf0_63a8, 0xb0_1e6e, 0xc2_287c);
    /// A blue-green.
    pub const TEAL: Accent = Accent::vivid(0x2c_c4b0, 0x0b_7a6e, 0x0e_8577);
    /// An olive green.
    pub const OLIVE: Accent = Accent::vivid(0x8d_a74e, 0x57_6d07, 0x65_7c1f);
    /// A plum.
    pub const PLUM: Accent = Accent::vivid(0xc4_88cf, 0x88_4f92, 0x97_5ea2);

    /// One with the same fill in both schemes, under white text.
    const fn vivid(dark: u32, light: u32, fill: u32) -> Self {
        Accent {
            dark: Shade {
                text: dark,
                fill,
                on_fill: 0xffffff,
            },
            light: Shade {
                text: light,
                fill,
                on_fill: 0xffffff,
            },
        }
    }
}

/// What the user and the program choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    /// Dark or light.
    pub scheme: Scheme,
    /// How close rows and controls stand.
    pub density: Density,
    /// How strong edges and quiet text are.
    pub contrast: Contrast,
    /// The program's accent colour.
    pub accent: Accent,
}

impl Look {
    /// The look at the first start: dark, standard density and contrast.
    pub fn new(accent: Accent) -> Self {
        Self {
            scheme: Scheme::default(),
            density: Density::default(),
            contrast: Contrast::default(),
            accent,
        }
    }
}

/// The colours of one scheme.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[expect(missing_docs, reason = "each name is the design guide's, section 4")]
pub struct Colors {
    #[serde(deserialize_with = "color")]
    pub bg: Hsla,
    #[serde(rename = "surface-1", deserialize_with = "color")]
    pub surface_1: Hsla,
    #[serde(rename = "surface-2", deserialize_with = "color")]
    pub surface_2: Hsla,
    #[serde(rename = "surface-3", deserialize_with = "color")]
    pub surface_3: Hsla,
    #[serde(deserialize_with = "color")]
    pub surface_code: Hsla,
    #[serde(deserialize_with = "color")]
    pub hairline: Hsla,
    #[serde(deserialize_with = "color")]
    pub border_strong: Hsla,
    #[serde(deserialize_with = "color")]
    pub border_control: Hsla,
    #[serde(deserialize_with = "color")]
    pub text: Hsla,
    #[serde(deserialize_with = "color")]
    pub text_muted: Hsla,
    #[serde(deserialize_with = "color")]
    pub text_subtle: Hsla,
    #[serde(deserialize_with = "color")]
    pub hover: Hsla,
    #[serde(deserialize_with = "color")]
    pub pressed: Hsla,
    #[serde(deserialize_with = "color")]
    pub scrim: Hsla,
    #[serde(deserialize_with = "color")]
    pub on_danger: Hsla,
    #[serde(deserialize_with = "color")]
    pub danger_fill: Hsla,
    #[serde(deserialize_with = "color")]
    pub success: Hsla,
    #[serde(deserialize_with = "color")]
    pub warning: Hsla,
    #[serde(deserialize_with = "color")]
    pub danger: Hsla,
    #[serde(deserialize_with = "color")]
    pub info: Hsla,
    #[serde(deserialize_with = "color")]
    pub neutral: Hsla,
    #[serde(deserialize_with = "color")]
    pub success_tint: Hsla,
    #[serde(deserialize_with = "color")]
    pub warning_tint: Hsla,
    #[serde(deserialize_with = "color")]
    pub danger_tint: Hsla,
    #[serde(deserialize_with = "color")]
    pub info_tint: Hsla,
    #[serde(deserialize_with = "color")]
    pub neutral_tint: Hsla,
    #[serde(rename = "chart-1", deserialize_with = "color")]
    pub chart_1: Hsla,
    #[serde(rename = "chart-2", deserialize_with = "color")]
    pub chart_2: Hsla,
    #[serde(rename = "chart-3", deserialize_with = "color")]
    pub chart_3: Hsla,
    #[serde(rename = "chart-4", deserialize_with = "color")]
    pub chart_4: Hsla,
    #[serde(rename = "chart-5", deserialize_with = "color")]
    pub chart_5: Hsla,
    #[serde(rename = "chart-6", deserialize_with = "color")]
    pub chart_6: Hsla,
    #[serde(rename = "chart-7", deserialize_with = "color")]
    pub chart_7: Hsla,
    #[serde(rename = "chart-8", deserialize_with = "color")]
    pub chart_8: Hsla,
    #[serde(deserialize_with = "color")]
    pub diverging_mid: Hsla,
    #[serde(deserialize_with = "color")]
    pub chart_neutral_bar: Hsla,
    #[serde(deserialize_with = "color")]
    pub meter_neutral: Hsla,
    #[serde(deserialize_with = "color")]
    pub chart_grid: Hsla,
    #[serde(deserialize_with = "color")]
    pub skeleton: Hsla,
    #[serde(deserialize_with = "color")]
    pub skeleton_shine: Hsla,
    #[serde(deserialize_with = "color")]
    pub skeleton_raised: Hsla,
    #[serde(deserialize_with = "color")]
    pub skeleton_raised_shine: Hsla,
}

impl Colors {
    /// The colours of a chart's series, in their order.
    pub fn chart(&self) -> [Hsla; 8] {
        [
            self.chart_1,
            self.chart_2,
            self.chart_3,
            self.chart_4,
            self.chart_5,
            self.chart_6,
            self.chart_7,
            self.chart_8,
        ]
    }

    /// The same scheme with stronger edges, and with nothing that shines through (design guide, section 4).
    fn with_more_contrast(self) -> Self {
        Self {
            hairline: self.border_control,
            border_strong: self.border_control,
            surface_3: self.surface_1,
            text_subtle: self.text_muted,
            scrim: gpui::black().opacity(0.78),
            ..self
        }
    }
}

/// The accent in the scheme in use.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AccentColors {
    /// Text, links, icons and the mark of the selected item.
    pub text: Hsla,
    /// The background of the main button.
    pub fill: Hsla,
    /// That background under the pointer.
    pub fill_hover: Hsla,
    /// Text on that background.
    pub on_fill: Hsla,
    /// The background of a selected item.
    pub tint: Hsla,
    /// A switch that is on, a ticked box, the part of a bar that is done.
    pub control: Hsla,
    /// The mark on that.
    pub on_control: Hsla,
}

impl AccentColors {
    fn of(shade: Shade, scheme: Scheme, ink: Hsla) -> Self {
        let text: Hsla = gpui::rgb(shade.text).into();
        let fill = gpui::rgb(shade.fill);
        // The design system mixes 12 % black into it.
        let part = |v: f32| v * 0.88;
        // On a dark surface the fill of some accents is too dark for a mark as small as a switch.
        let (control, on_control) = match scheme {
            Scheme::Dark => (text, ink),
            Scheme::Light => (fill.into(), gpui::rgb(shade.on_fill).into()),
        };
        Self {
            text,
            fill: fill.into(),
            fill_hover: Rgba {
                r: part(fill.r),
                g: part(fill.g),
                b: part(fill.b),
                a: 1.0,
            }
            .into(),
            on_fill: gpui::rgb(shade.on_fill).into(),
            tint: text.opacity(0.14),
            control,
            on_control,
        }
    }
}

/// The size of a text and the height of its line.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextSize {
    /// The size of the letters.
    #[serde(deserialize_with = "pixels")]
    pub size: Pixels,
    /// The height of a line.
    #[serde(deserialize_with = "pixels")]
    pub line: Pixels,
}

/// The sizes of text.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[expect(missing_docs, reason = "each name is the design guide's, section 3")]
pub struct TypeScale {
    pub caption: TextSize,
    pub label: TextSize,
    pub body: TextSize,
    pub body_lg: TextSize,
    pub subtitle: TextSize,
    pub title: TextSize,
    pub display: TextSize,
    pub hero: TextSize,
}

macro_rules! lengths {
    ($(#[$doc:meta])* $name:ident { $($key:literal $field:ident),* $(,)? }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
        #[serde(deny_unknown_fields)]
        #[expect(missing_docs, reason = "each name is the design guide's, sections 1 and 2")]
        pub struct $name { $(#[serde(rename = $key, deserialize_with = "pixels")] pub $field: Pixels,)* }
    };
}

lengths! {
    /// Distances on the 4 pixel grid: `s3` is 3 steps, 12 pixels; `s0` is half a step.
    Space { "0" s0, "1" s1, "2" s2, "3" s3, "4" s4, "6" s6, "8" s8, "12" s12 }
}
lengths! {
    /// Rounded corners.
    Radius { "tag" tag, "control" control, "input" input, "card" card, "popover" popover, "dialog" dialog, "pill" pill }
}
lengths! {
    /// The sizes of a window's fixed parts.
    Layout {
        "sidebar-width" sidebar_width, "sidebar-collapsed" sidebar_collapsed, "toolbar-height" toolbar_height, "tree-indent" tree_indent,
        "statusbar-height" statusbar_height, "page-footer-safe" page_footer_safe, "notice-width" notice_width, "tray-width" tray_width, "tray-max-height" tray_max_height,
        "content-max" content_max, "form-max" form_max, "chart-lane" chart_lane, "hit-min" hit_min, "widget-row" widget_row,
        "widget-grip-clear" widget_grip_clear, "title-bar-height" title_bar_height, "activity-bar-width" activity_bar_width,
    }
}
lengths! {
    /// The distances that follow the density.
    Distances {
        "row-height" row_height, "card-padding" card_padding, "card-gap" card_gap, "control-height" control_height,
        "button-height" button_height, "field-height" field_height,
    }
}

/// How long a fade takes.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Motion {
    /// A change of state.
    #[serde(deserialize_with = "milliseconds")]
    pub micro: Duration,
    /// Something appears.
    #[serde(deserialize_with = "milliseconds")]
    pub normal: Duration,
    /// Something large appears.
    #[serde(deserialize_with = "milliseconds")]
    pub large: Duration,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Densities {
    comfortable: Distances,
    standard: Distances,
    compact: Distances,
}

/// The whole file `tokens.toml`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tokens {
    dark: Colors,
    light: Colors,
    r#type: TypeScale,
    space: Space,
    radius: Radius,
    layout: Layout,
    density: Densities,
    motion: Motion,
}

#[expect(
    clippy::expect_used,
    reason = "the file is part of the program and the tests read it: a fault in it is a fault in the program"
)]
static TOKENS: LazyLock<Tokens> = LazyLock::new(|| toml::from_str(include_str!("tokens.toml")).expect("tokens.toml is readable"));

/// The look in use.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    /// What was chosen.
    pub look: Look,
    /// The colours.
    pub colors: Colors,
    /// The program's accent.
    pub accent: AccentColors,
    /// The sizes of text.
    pub text: TypeScale,
    /// Distances.
    pub space: Space,
    /// Rounded corners.
    pub radius: Radius,
    /// The sizes of a window's fixed parts.
    pub layout: Layout,
    /// Rows, cards and controls in the density in use.
    pub density: Distances,
    /// How long a fade takes.
    pub motion: Motion,
}

impl Global for Theme {}

impl Theme {
    /// The look in use. [`crate::init`] sets the first one.
    pub fn get(cx: &App) -> &Theme {
        cx.global()
    }

    /// The values of a look.
    pub fn of(look: Look) -> Theme {
        let t = &*TOKENS;
        let (colors, shade) = match look.scheme {
            Scheme::Dark => (t.dark, look.accent.dark),
            Scheme::Light => (t.light, look.accent.light),
        };
        Theme {
            look,
            colors: match look.contrast {
                Contrast::Standard => colors,
                Contrast::More => colors.with_more_contrast(),
            },
            accent: AccentColors::of(shade, look.scheme, t.dark.bg),
            text: t.r#type,
            space: t.space,
            radius: t.radius,
            layout: t.layout,
            density: match look.density {
                Density::Comfortable => t.density.comfortable,
                Density::Standard => t.density.standard,
                Density::Compact => t.density.compact,
            },
            motion: t.motion,
        }
    }

    /// The fill of a menu. In more contrast it differs from the card under it, because the edge that GPUI Kit draws is faint; it still lets
    /// every text on it be read.
    pub fn menu_fill(&self) -> Hsla {
        match self.look.contrast {
            Contrast::Standard => self.colors.surface_3,
            Contrast::More => self.colors.surface_1.blend(self.colors.border_control.opacity(0.16)),
        }
    }

    /// The track of a switch that is off. One that is on has the accent.
    pub fn switch_off(&self) -> Hsla {
        self.colors.border_control
    }

    /// The knob of a switch, on or off.
    pub fn switch_knob(&self) -> Hsla {
        self.colors.surface_1
    }

    /// The row of a menu under the pointer.
    pub(crate) fn menu_hover(&self) -> Hsla {
        match self.look.contrast {
            Contrast::Standard => self.colors.surface_2,
            Contrast::More => self.colors.surface_1,
        }
    }
}

/// Puts a look into use, in every open window: for our own views and for GPUI Kit's parts.
pub fn apply(look: Look, cx: &mut App) {
    let t = Theme::of(look);
    cx.set_global(t);
    let mode = match look.scheme {
        Scheme::Dark => ThemeMode::Dark,
        Scheme::Light => ThemeMode::Light,
    };
    KitTheme::change(mode, None, cx);
    KitTheme::update(cx, |k| {
        k.font_family = SANS.into();
        k.mono_font_family = MONO.into();
        k.font_size = t.text.body.size;
        k.mono_font_size = t.text.label.size;
        k.radius = t.radius.control;
        k.radius_lg = t.radius.card;
        k.shadow = false;
        paint(&t, &mut k.colors);
        crate::editor::surface(&t, k);
    });
    cx.refresh_windows();
}

/// Gives every colour of GPUI Kit a value of ours. One that is left out shows a colour that belongs to no look of ours.
fn paint(t: &Theme, c: &mut ThemeColor) {
    let (p, a) = (&t.colors, &t.accent);
    (c.background, c.foreground, c.border, c.ring) = (p.surface_1, p.text, p.hairline, a.text);
    (c.muted, c.muted_foreground, c.input, c.caret) = (p.surface_2, p.text_muted, p.border_control, p.text);
    // GPUI Kit's switches, boxes and bars take this one; its main button has the next.
    (c.primary, c.primary_hover, c.primary_active, c.primary_foreground) = (a.control, a.control, a.control, a.on_control);
    (c.button_primary, c.button_primary_hover) = (a.fill, a.fill_hover);
    (c.button_primary_active, c.button_primary_foreground) = (a.fill_hover, a.on_fill);
    (c.button, c.button_hover, c.button_active, c.button_foreground) = (p.surface_2, p.surface_3, p.surface_3, p.text);
    (c.secondary, c.secondary_hover) = (p.surface_2, p.surface_3);
    (c.secondary_active, c.secondary_foreground) = (p.surface_3, p.text);
    (c.button_secondary, c.button_secondary_hover) = (p.surface_2, p.surface_3);
    (c.button_secondary_active, c.button_secondary_foreground) = (p.surface_3, p.text);
    (c.popover, c.popover_foreground, c.accent, c.accent_foreground) = (t.menu_fill(), p.text, t.menu_hover(), p.text);
    (c.title_bar, c.title_bar_border, c.status_bar, c.status_bar_border) = (p.surface_1, p.hairline, p.surface_1, p.hairline);
    (c.tab_bar, c.tab, c.tab_active) = (p.surface_1, p.surface_1, p.surface_2);
    (c.tab_foreground, c.tab_active_foreground) = (p.text_muted, p.text);
    (c.danger, c.danger_foreground, c.link) = (p.danger_fill, p.on_danger, a.text);
    (c.button_danger, c.button_danger_foreground) = (p.danger_tint, p.danger);
    (c.button_danger_hover, c.button_danger_active) = (p.danger_tint.opacity(1.4), p.danger_tint.opacity(1.4));
    (c.drag_border, c.drop_target, c.overlay) = (a.text.opacity(0.7), a.text.opacity(0.18), p.scrim);
    (c.scrollbar_thumb, c.scrollbar_thumb_hover) = (p.text_subtle.opacity(0.45), p.text_subtle);
    (c.scrollbar, c.selection) = (gpui::transparent_black(), a.text.opacity(0.3));
    (c.switch, c.switch_thumb) = (t.switch_off(), t.switch_knob());
    (c.slider_bar, c.slider_thumb, c.progress_bar, c.skeleton) = (a.control, t.switch_knob(), a.control, p.skeleton);
    (c.danger_hover, c.danger_active, c.link_hover, c.link_active) = (p.danger_fill, p.danger_fill, a.text, a.text);
    (c.info, c.info_hover, c.info_active, c.info_foreground) = (p.info, p.info, p.info, p.surface_1);
    (c.success, c.success_hover, c.success_active, c.success_foreground) = (p.success, p.success, p.success, p.surface_1);
    (c.warning, c.warning_hover, c.warning_active, c.warning_foreground) = (p.warning, p.warning, p.warning, p.surface_1);
    (c.button_info, c.button_info_foreground) = (p.info_tint, p.info);
    (c.button_info_hover, c.button_info_active) = (p.info_tint.opacity(1.4), p.info_tint.opacity(1.4));
    (c.button_success, c.button_success_foreground) = (p.success_tint, p.success);
    (c.button_success_hover, c.button_success_active) = (p.success_tint.opacity(1.4), p.success_tint.opacity(1.4));
    (c.button_warning, c.button_warning_foreground) = (p.warning_tint, p.warning);
    (c.button_warning_hover, c.button_warning_active) = (p.warning_tint.opacity(1.4), p.warning_tint.opacity(1.4));
    (c.accordion, c.group_box, c.group_box_foreground, c.tab_bar_segmented) = (p.surface_1, p.surface_2, p.text, p.surface_2);
    (c.description_list_label, c.description_list_label_foreground) = (p.surface_2, p.text_muted);
    // A list stands in a menu most of the time.
    (c.list, c.list_even, c.list_head, c.list_hover) = (p.surface_1, p.surface_1, p.surface_2, t.menu_hover());
    (c.list_active, c.list_active_border, c.list_highlight_foreground) = (a.text.opacity(0.14), a.text, a.text);
    (c.table, c.table_even, c.table_hover, c.table_row_border) = (p.surface_1, p.surface_1, p.hover, p.hairline);
    (c.table_active, c.table_active_border) = (a.text.opacity(0.14), a.text);
    (c.table_head, c.table_head_foreground) = (p.surface_2, p.text_muted);
    (c.table_foot, c.table_foot_foreground) = (p.surface_2, p.text_muted);
    (c.sidebar, c.sidebar_foreground, c.sidebar_border) = (p.surface_1, p.text, p.hairline);
    (c.sidebar_accent, c.sidebar_accent_foreground) = (p.surface_3, p.text);
    (c.sidebar_primary, c.sidebar_primary_foreground) = (a.fill, a.on_fill);
    (c.chart_1, c.chart_2, c.chart_3, c.chart_4, c.chart_5) = (p.chart_1, p.chart_2, p.chart_3, p.chart_4, p.chart_5);
    (c.chart_bullish, c.chart_bearish, c.chart_grid) = (p.success, p.danger, p.chart_grid);
    (c.window_border, c.red, c.red_light) = (p.border_strong, p.danger, p.danger_tint);
    (c.green, c.green_light, c.yellow, c.yellow_light) = (p.success, p.success_tint, p.warning, p.warning_tint);
    (c.blue, c.blue_light, c.cyan, c.cyan_light) = (p.info, p.info_tint, p.info, p.info_tint);
    (c.magenta, c.magenta_light) = (p.chart_5, p.chart_5.opacity(0.14));
}

fn pixels<'de, D: Deserializer<'de>>(d: D) -> Result<Pixels, D::Error> {
    Ok(px(f32::from(u16::deserialize(d)?)))
}

fn milliseconds<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
    Ok(Duration::from_millis(u16::deserialize(d)?.into()))
}

fn color<'de, D: Deserializer<'de>>(d: D) -> Result<Hsla, D::Error> {
    let text = String::deserialize(d)?;
    parse(&text).ok_or_else(|| D::Error::custom(format!("{text} is not a colour: write #rrggbb or rgb(r g b / alpha)")))
}

/// `#rrggbb`, or `rgb(r g b / alpha)` with parts from 0 to 255 and an alpha from 0 to 1.
fn parse(text: &str) -> Option<Hsla> {
    if let Some(hex) = text.strip_prefix('#') {
        let digits = hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit());
        return digits
            .then(|| u32::from_str_radix(hex, 16).ok())
            .flatten()
            .map(|v| gpui::rgb(v).into());
    }
    let (parts, alpha) = text.strip_prefix("rgb(")?.strip_suffix(')')?.split_once(" / ")?;
    let parts: Vec<u8> = parts.split(' ').map(|v| v.parse().ok()).collect::<Option<_>>()?;
    let [r, g, b] = parts.try_into().ok()?;
    let a: f32 = alpha.parse().ok()?;
    let part = |v: u8| f32::from(v) / 255.0;
    (0.0..=1.0).contains(&a).then(|| {
        Rgba {
            r: part(r),
            g: part(g),
            b: part(b),
            a,
        }
        .into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[expect(clippy::unwrap_used, reason = "a test ends at its first fault")]
    fn every_color_of_the_parts_from_outside_is_ours() {
        let nobodys: Hsla = gpui::rgb(0x12_3456).into();
        let mut fields = serde_json::to_value(ThemeColor::default()).unwrap();
        let fields = fields.as_object_mut().unwrap();
        fields.values_mut().for_each(|v| *v = serde_json::to_value(nobodys).unwrap());
        let mut colors: ThemeColor = serde_json::from_value(fields.clone().into()).unwrap();
        paint(&Theme::of(Look::new(Accent::GRAPHITE)), &mut colors);
        let painted = serde_json::to_value(colors).unwrap();
        let left: Vec<_> = fields
            .iter()
            .filter(|(name, v)| painted[*name] == **v)
            .map(|(name, _)| name)
            .collect();
        assert!(
            fields.len() > 100 && left.is_empty(),
            "{} of {} are not ours: {left:?}",
            left.len(),
            fields.len()
        );
    }

    #[test]
    fn a_color_is_read_in_two_forms_and_in_no_other() {
        let white: Hsla = gpui::rgb(0xffffff).into();
        assert_eq!(parse("#ffffff"), Some(white));
        assert_eq!(parse("rgb(255 255 255 / 0.08)"), Some(white.opacity(0.08)));
        for wrong in [
            "",
            "#",
            "#fff",
            "#+fffff",
            "#ffffff80",
            "red",
            "rgb(1 2 3)",
            "rgb(256 0 0 / 1)",
            "rgb(1 2 / 1)",
            "rgb(1 2 3 / 1.1)",
            "rgb(1 2 3 / NaN)",
        ] {
            assert_eq!(parse(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_name_that_is_missing_or_unknown_is_named() {
        let file = include_str!("tokens.toml");
        let why = |text: String| toml::from_str::<Tokens>(&text).err().map(|e| e.to_string()).unwrap_or_default();
        assert_eq!(why(file.into()), "");
        assert!(why(file.replacen("surface-2 = \"#1b1e23\"\n", "", 1)).contains("surface-2"));
        assert!(why(file.replacen("[light]\n", "[light]\nmauve = \"#ffffff\"\n", 1)).contains("mauve"));
    }
}
