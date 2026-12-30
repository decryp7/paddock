//! The board: as it is, while the person arranges it, in a narrow window, and with a menu.

use super::is_as_stored;
use gpui::test_support::pictures::{NotMeasured, Studio};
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
        studio.picture(window)?;
        is_as_stored(&format!("board{end}"), &studio.picture(window)?)?;
        studio.click(window, 1120.0, 40.0);
        studio.picture(window)?;
        studio.press(window, "right");
        studio.picture(window)?;
        is_as_stored(&format!("board-editing{end}"), &studio.picture(window)?)?;
        studio
            .update(|cx| window.update(cx, |_, w, _| w.resize(size(px(420.0), px(700.0)))))
            .unwrap();
        studio.picture(window)?;
        is_as_stored(&format!("board-narrow{end}"), &studio.picture(window)?)?;
        studio.update(|cx| paddock_desktop::windows::close_window(window, cx));
    }
    Ok(())
}
