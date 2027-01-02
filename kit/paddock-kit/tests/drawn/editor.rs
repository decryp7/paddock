//! What GPUI Kit's editor really draws: it can know a mark and draw nothing of it.

use gpui::editor::{Code, Mark, Part, PartKind, Severity};
use gpui::test_support::image::RgbaImage;
use gpui::test_support::pictures::{NotMeasured, Studio};
use gpui::theme::{Accent, Look, Scheme, Theme, apply};
use gpui::{AppContext, Hsla, Rgba};
use std::cell::OnceCell;
use std::rc::Rc;

/// How many pixels have this colour.
fn count(picture: &RgbaImage, color: Hsla) -> usize {
    let c = Rgba::from(color);
    let near = |is: u8, wanted: f32| (f32::from(is) - wanted * 255.0).abs() < 6.0;
    let same = |p: &&gpui::test_support::image::Rgba<u8>| near(p[0], c.r) && near(p[1], c.g) && near(p[2], c.b);
    picture.pixels().filter(same).count()
}

pub fn a_mark_and_a_part_are_drawn_in_each_look() -> Result<(), NotMeasured> {
    const TEXT: &str = "MMMMMMMM MMMMMMMM MMMMMMMM";
    let dark = Look::new(Accent::GRAPHITE);
    let light = Look {
        scheme: Scheme::Light,
        ..dark
    };
    let mut studio = Studio::new(dark, gpui::assets::Assets);
    let code = Rc::new(OnceCell::new());
    let made = code.clone();
    let window = studio.open(400.0, 20.0, move |window, cx| {
        let code = cx.new(|cx| Code::line("query", TEXT, window, cx));
        made.get_or_init(|| code).clone()
    });
    let code = code.get().unwrap().clone();
    // Danger and warning as a line, info as text.
    let colors = |t: &Theme| [t.colors.danger, t.colors.warning, t.colors.info];
    let plain = studio.picture(window)?;
    assert_eq!(colors(&Theme::of(dark)).map(|c| count(&plain, c)), [0, 0, 0]);
    studio.update(|cx| {
        code.update(cx, |code, cx| {
            let mark = |at, severity| Mark {
                at,
                severity,
                text: "It is wrong.".into(),
            };
            assert!(code.mark(TEXT, vec![mark(0..8, Severity::Error), mark(9..17, Severity::Warning)], cx));
            let name = Part {
                at: 18..26,
                kind: PartKind::Name,
            };
            assert!(code.paint(TEXT, &[name], cx));
        });
    });
    for look in [dark, light] {
        studio.update(|cx| apply(look, cx));
        let picture = studio.picture(window)?;
        let seen = colors(&Theme::of(look)).map(|c| count(&picture, c));
        assert!(seen.iter().all(|n| *n > 20), "{:?}: {seen:?}", look.scheme);
    }
    // The person types on, and nobody has read the new text yet. The colour of a part stays.
    studio.click(window, "query-text");
    studio.press(window, "end x");
    let typed = studio.picture(window)?;
    let [danger, warning, name] = colors(&Theme::of(light)).map(|c| count(&typed, c));
    assert!(danger == 0 && warning == 0 && name > 20, "{danger}, {warning}, {name}");
    the_line_with_the_cursor_has_one_grey(&mut studio, &Theme::of(light))
}

/// From its number to the end: GPUI Kit draws the grey twice under the number.
fn the_line_with_the_cursor_has_one_grey(studio: &mut Studio, t: &Theme) -> Result<(), NotMeasured> {
    let window = studio.open(400.0, 100.0, |window, cx| cx.new(|cx| Code::lines("config", "a\nb\n", window, cx)));
    let grey = t.colors.surface_code.blend(t.colors.hover);
    let before = count(&studio.picture(window)?, grey);
    assert!(before < 100, "only the edges of letters, not {before}");
    studio.click(window, "config-text");
    let picture = studio.picture(window)?;
    // One line is nearly as wide as the window.
    let line = picture.width() as usize * 20 * picture.width() as usize / 400;
    let seen = count(&picture, grey);
    assert!(seen > line * 9 / 10, "{seen} of {line}");
    Ok(())
}
