use gpui::component::theme::Theme as KitTheme;
use gpui::test_support::start;
use gpui::theme::{Accent, Colors, Contrast, Density, Look, Scheme, Theme, apply};
use gpui::{Hsla, TestAppContext, px, rgb};

fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

#[gpui::test]
fn a_look_reaches_our_views_and_the_parts_of_gpui_kit(cx: &mut TestAppContext) {
    let look = Look::new(Accent::GRAPHITE);
    let cx = start(cx, look, |_| {});
    let seen = |cx: &TestAppContext| cx.read(|cx| (Theme::get(cx).colors.bg, KitTheme::global(cx).colors.background));
    assert_eq!(seen(&cx), (color(0x0e0f12), color(0x15171b)));
    cx.update(|cx| {
        let light = Look {
            scheme: Scheme::Light,
            ..look
        };
        apply(light, cx);
    });
    assert_eq!(seen(&cx), (color(0xf4f5f7), color(0xffffff)));
}

/// In dark the fill of this accent is too dark for a switch, though it is right under a button's text.
#[gpui::test]
fn a_switch_and_a_button_have_their_own_accent(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::VIOLET), |_| {});
    let of = |cx: &TestAppContext| cx.read(|cx| (KitTheme::global(cx).colors.primary, KitTheme::global(cx).colors.button_primary));
    assert_eq!(of(&cx), (color(0xa58bfa), color(0x7546e0)));
    let light = Look {
        scheme: Scheme::Light,
        ..Look::new(Accent::VIOLET)
    };
    cx.clone().update(|cx| apply(light, cx));
    assert_eq!(of(&cx), (color(0x7546e0), color(0x7546e0)));
}

#[test]
fn the_density_changes_rows_and_controls_and_nothing_else() {
    let of = |density| {
        Theme::of(Look {
            density,
            ..Look::new(Accent::GRAPHITE)
        })
    };
    let rows = [Density::Comfortable, Density::Standard, Density::Compact].map(|d| of(d).density.row_height);
    assert_eq!(rows, [px(36.0), px(32.0), px(24.0)]);
    let (standard, compact) = (of(Density::Standard), of(Density::Compact));
    assert_eq!(
        (standard.colors, standard.text, standard.layout),
        (compact.colors, compact.text, compact.layout)
    );
}

#[test]
fn the_accent_follows_the_scheme() {
    let of = |scheme| {
        let a = Theme::of(Look {
            scheme,
            ..Look::new(Accent::GRAPHITE)
        });
        (a.accent.text, a.accent.fill, a.accent.on_fill)
    };
    assert_eq!(of(Scheme::Dark), (color(0xa6a8ad), color(0xa6a8ad), color(0x16181c)));
    assert_eq!(of(Scheme::Light), (color(0x4f5764), color(0x4f5764), color(0xffffff)));
}

/// Edges get stronger and nothing shines through, as the design guide has it for a system that asks for more contrast.
#[test]
fn more_contrast_makes_edges_and_quiet_text_stronger() {
    for scheme in [Scheme::Dark, Scheme::Light] {
        let of = |contrast| {
            Theme::of(Look {
                scheme,
                contrast,
                ..Look::new(Accent::GRAPHITE)
            })
        };
        let (usual, more) = (of(Contrast::Standard).colors, of(Contrast::More).colors);
        let want = Colors {
            hairline: usual.border_control,
            border_strong: usual.border_control,
            surface_3: usual.surface_1,
            text_subtle: usual.text_muted,
            scrim: gpui::black().opacity(0.78),
            ..usual
        };
        assert_eq!(more, want, "{scheme:?}");
    }
}
