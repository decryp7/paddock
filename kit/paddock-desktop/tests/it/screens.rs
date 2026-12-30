use gpui::TestAppContext;
use paddock_desktop::screens::{Saved, saved};

#[gpui::test]
fn a_saved_display_is_told_from_the_main_one(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let uuid = cx.primary_display().unwrap().uuid().unwrap().to_string();
        assert!(matches!(saved(&uuid, cx), Some(Saved::Same(_))));
        assert!(matches!(saved("a display that is gone", cx), Some(Saved::Main(_))));
    });
}
