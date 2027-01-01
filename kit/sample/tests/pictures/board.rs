//! The board: as it is, while the person arranges it, in a narrow window, and with a menu.

use super::is_as_stored;
use gpui::test_support::pictures::{Meant, NotMeasured, Studio};
use gpui::theme::{Accent, Contrast, Look, Scheme};
use gpui::{AppContext, px, size};
use jiff::tz::TimeZone;
use paddock_sample::Overview;

pub fn the_board_looks_as_stored() -> Result<(), NotMeasured> {
    let dark = Look::new(Accent::GRAPHITE);
    let of = |scheme, contrast| Look { scheme, contrast, ..dark };
    let looks = [
        ("", dark),
        ("-light", of(Scheme::Light, Contrast::Standard)),
        ("-contrast", of(Scheme::Dark, Contrast::More)),
    ];
    for (end, look) in looks {
        let mut studio = Studio::new(look, gpui::assets::Assets);
        studio.update(|cx| cx.set_reduce_motion(true));
        let window = studio.open(1200.0, 760.0, |window, cx| cx.new(|cx| Overview::new(TimeZone::UTC, window, cx)));
        is_as_stored(&mut studio, window, &format!("board{end}"), Meant::Part("board-edit"))?;
        studio.click(window, "board-edit");
        studio.picture(window)?;
        studio.press(window, "right");
        is_as_stored(&mut studio, window, &format!("board-editing{end}"), Meant::Part("board-done"))?;
        studio
            .update(|cx| window.update(cx, |_, w, _| w.resize(size(px(420.0), px(700.0)))))
            .unwrap();
        is_as_stored(&mut studio, window, &format!("board-narrow{end}"), Meant::Part("board-edit"))?;
    }
    Ok(())
}
