//! Paddock's look: the design tokens are read from the exported `_tokens.scss` (the one source), and given to GPUI Kit's theme.

use gpui::{App, Global, Hsla, Rgba, px};
use gpui_kit::component::theme::{Theme, ThemeMode};
use std::collections::HashMap;

const TOKENS: &str = include_str!("../assets/_tokens.scss");
/// The one font, bundled (IBM Plex Sans and JetBrains Mono subsets under the OFL, from Debrief's report fonts).
pub const SANS: &str = "Debrief Report Sans";
pub const MONO: &str = "Debrief Report Mono";
/// Which app's accent: the trial's own windows, or the page that shows Dyno.
const ACCENT: &str = "debrief";
const DYNO_ACCENT: &str = "dyno";

pub const TITLE_BAR: f32 = 36.0;
pub const ACTIVITY_BAR: f32 = 48.0;
pub const STATUS_BAR: f32 = 24.0;
pub const ROW: f32 = 24.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scheme {
    #[default]
    Dark,
    Light,
}

macro_rules! tokens {
    ($($field:ident = $name:literal),* $(,)?) => {
        /// The colours of one scheme, by their `--pd-*` names.
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub struct Pd { $(pub $field: Hsla,)* pub accent: Hsla, pub accent_fill: Hsla }
        impl Pd {
            /// Reads a scheme; an error names the token that is missing or unreadable.
            pub fn read(source: &str, scheme: Scheme, app: &str) -> Result<Pd, String> {
                let block = Block::read(source, scheme)?;
                let (accent, accent_fill) = accent(source, scheme, app)?;
                Ok(Pd { $($field: block.colour($name)?,)* accent, accent_fill })
            }
        }
    };
}

tokens! {
    bg = "bg", surface_1 = "surface-1", surface_2 = "surface-2", surface_3 = "surface-3", hairline = "hairline",
    border_strong = "border-strong", border_control = "border-control", text = "text", text_muted = "text-muted",
    text_subtle = "text-subtle", hover = "hover", pressed = "pressed", scrim = "scrim", on_accent = "on-accent",
    danger_fill = "danger-fill", success = "success", warning = "warning", danger = "danger", info = "info",
    chart_1 = "chart-1", chart_2 = "chart-2", chart_3 = "chart-3", chart_4 = "chart-4", chart_5 = "chart-5",
    chart_6 = "chart-6", chart_7 = "chart-7", chart_8 = "chart-8", chart_grid = "chart-grid", skeleton = "skeleton-raised",
    success_tint = "success-tint", warning_tint = "warning-tint", danger_tint = "danger-tint", info_tint = "info-tint",
}

impl Pd {
    pub fn accent_tint(&self) -> Hsla {
        self.accent.opacity(0.14)
    }
}

impl Global for Pd {}

/// The same tokens with Dyno's accent.
struct DynoPd(Pd);
impl Global for DynoPd {}

struct Block<'a>(HashMap<&'a str, &'a str>);

impl<'a> Block<'a> {
    fn read(source: &'a str, scheme: Scheme) -> Result<Self, String> {
        let head = match scheme {
            Scheme::Dark => "@mixin dark {",
            Scheme::Light => "@mixin light {",
        };
        let body = source.split_once(head).ok_or(format!("{head} not found"))?.1;
        let body = body.split_once("\n}").ok_or("the mixin does not end")?.0;
        let declared = |text: &'a str| {
            text.lines().filter_map(|l| {
                let (name, value) = l.trim().strip_prefix("--pd-")?.split_once(':')?;
                Some((name, value.trim().trim_end_matches(';')))
            })
        };
        // Scheme-independent tokens (the hover alpha) stand first, so the scheme's own value wins.
        Ok(Block(
            declared(source.split_once(head).map_or("", |p| p.0))
                .chain(declared(body))
                .collect(),
        ))
    }

    fn colour(&self, name: &str) -> Result<Hsla, String> {
        let value = self.0.get(name).ok_or(format!("--pd-{name} is missing"))?;
        self.parse(value).ok_or(format!("--pd-{name}: {value} is not a colour"))
    }

    fn parse(&self, value: &str) -> Option<Hsla> {
        if value.starts_with('#') {
            return hex(value);
        }
        let inner = value.strip_prefix("rgb(")?.strip_suffix(')')?;
        let (rgb, alpha) = inner.split_once('/')?;
        let part: Vec<f32> = rgb.split_whitespace().map(|v| v.parse().ok()).collect::<Option<_>>()?;
        let alpha = alpha.trim();
        let alpha = match alpha.strip_prefix("var(--pd-") {
            // The interaction alphas are declared once, in the dark scheme.
            Some(name) => TOKENS
                .split_once(&format!("--pd-{}:", name.trim_end_matches(')')))?
                .1
                .split_once(';')?
                .0
                .trim()
                .parse()
                .ok()?,
            None => alpha.parse().ok()?,
        };
        let [r, g, b] = part.try_into().ok()?;
        Some(
            Rgba {
                r: r / 255.0,
                g: g / 255.0,
                b: b / 255.0,
                a: alpha,
            }
            .into(),
        )
    }
}

fn hex(value: &str) -> Option<Hsla> {
    Rgba::try_from(value).ok().map(Into::into)
}

/// `'debrief': (dark: #5b9bff, light: #1d5fd1, fill: #2f6fe0)`: the text accent of the scheme and the button fill.
fn accent(source: &str, scheme: Scheme, app: &str) -> Result<(Hsla, Hsla), String> {
    let row = source.split_once(&format!("'{app}': (")).ok_or("the accent is missing")?.1;
    let row = row.split_once(['(', ')']).ok_or("the accent does not end")?.0;
    let get = |key: &str| {
        row.split(',')
            .find_map(|p| p.trim().strip_prefix(key)?.strip_prefix(": "))
            .and_then(hex)
            .ok_or(format!("the accent has no {key}"))
    };
    Ok((get(if scheme == Scheme::Dark { "dark" } else { "light" })?, get("fill")?))
}

/// The tokens in use.
pub fn pd(cx: &App) -> Pd {
    *cx.global::<Pd>()
}

/// The tokens of the page that shows Dyno.
pub fn dyno(cx: &App) -> Pd {
    cx.global::<DynoPd>().0
}

/// Loads the bundled fonts; once, before the first window.
pub fn load_fonts(cx: &App) -> anyhow::Result<()> {
    cx.text_system().add_fonts(vec![
        include_bytes!("../assets/DebriefReportSans-Regular.ttf").as_slice().into(),
        include_bytes!("../assets/DebriefReportSans-Bold.ttf").as_slice().into(),
        include_bytes!("../assets/DebriefReportMono-Regular.ttf").as_slice().into(),
    ])
}

/// Applies a scheme to GPUI Kit and to our own views, in every open window.
pub fn apply(scheme: Scheme, cx: &mut App) -> Result<(), String> {
    let t = Pd::read(TOKENS, scheme, ACCENT)?;
    cx.set_global(t);
    cx.set_global(DynoPd(Pd::read(TOKENS, scheme, DYNO_ACCENT)?));
    let mode = if scheme == Scheme::Dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, None, cx);
    Theme::update(cx, |k| {
        k.font_family = SANS.into();
        k.mono_font_family = MONO.into();
        k.font_size = px(13.0);
        k.mono_font_size = px(12.0);
        k.radius = px(6.0);
        k.radius_lg = px(10.0);
        k.shadow = false;
        let c = &mut k.colors;
        (c.background, c.foreground, c.border, c.ring) = (t.surface_1, t.text, t.hairline, t.accent);
        (c.muted, c.muted_foreground, c.input, c.caret) = (t.surface_2, t.text_muted, t.border_control, t.text);
        (c.primary, c.primary_hover, c.primary_active) = (t.accent_fill, t.accent_fill.opacity(0.9), t.accent_fill.opacity(0.8));
        c.primary_foreground = t.on_accent;
        (c.button_primary, c.button_primary_hover) = (c.primary, c.primary_hover);
        (c.button_primary_active, c.button_primary_foreground) = (c.primary_active, t.on_accent);
        (c.button, c.button_hover, c.button_active, c.button_foreground) = (t.surface_2, t.surface_3, t.surface_3, t.text);
        (c.secondary, c.secondary_hover, c.secondary_active) = (t.surface_2, t.surface_3, t.surface_3);
        c.secondary_foreground = t.text;
        (c.button_secondary, c.button_secondary_hover) = (t.surface_2, t.surface_3);
        (c.button_secondary_active, c.button_secondary_foreground) = (t.surface_3, t.text);
        (c.popover, c.popover_foreground, c.accent, c.accent_foreground) = (t.surface_3, t.text, t.surface_2, t.text);
        (c.title_bar, c.title_bar_border, c.status_bar, c.status_bar_border) = (t.surface_1, t.hairline, t.surface_1, t.hairline);
        (c.tab_bar, c.tab, c.tab_active) = (t.surface_1, t.surface_1, t.surface_2);
        (c.tab_foreground, c.tab_active_foreground) = (t.text_muted, t.text);
        (c.danger, c.danger_foreground, c.link) = (t.danger_fill, t.on_accent, t.accent);
        (c.drag_border, c.drop_target, c.overlay) = (t.accent, t.accent.opacity(0.18), t.scrim);
        (c.scrollbar_thumb, c.scrollbar_thumb_hover) = (t.text_subtle.opacity(0.45), t.text_subtle);
        c.selection = t.accent.opacity(0.3);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_schemes_read_every_token_from_the_paddock_file() {
        let dark = Pd::read(TOKENS, Scheme::Dark, ACCENT).unwrap();
        let light = Pd::read(TOKENS, Scheme::Light, ACCENT).unwrap();
        assert_eq!(dark.surface_1, hex("#15171b").unwrap());
        assert_eq!(light.surface_1, hex("#ffffff").unwrap());
        assert_eq!(dark.accent, hex("#5b9bff").unwrap());
        assert_eq!(
            Pd::read(TOKENS, Scheme::Light, DYNO_ACCENT).unwrap().accent,
            hex("#b01e6e").unwrap()
        );
        assert!((dark.hover.a - 0.05).abs() < 1e-6 && (light.hover.a - 0.05).abs() < 1e-6);
    }

    #[test]
    fn a_missing_token_is_named() {
        let broken = TOKENS.replace("--pd-surface-2:", "--pd-gone:");
        assert_eq!(Pd::read(&broken, Scheme::Dark, ACCENT).unwrap_err(), "--pd-surface-2 is missing");
    }
}
