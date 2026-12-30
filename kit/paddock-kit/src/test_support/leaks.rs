//! Whether something stays in memory that should have gone. Only with the feature `leak-detection`: without it GPUI counts nothing.

use gpui::TestAppContext;

/// Does `round` once, so that what stays on purpose is made (caches), and then `rounds` times more. Fails when those leave something behind.
pub fn assert_nothing_stays(cx: &TestAppContext, rounds: usize, mut round: impl FnMut()) {
    round();
    cx.run_until_parked();
    let before = cx.update(|cx| cx.leak_detector_snapshot());
    for _ in 0..rounds {
        round();
    }
    cx.run_until_parked();
    cx.update(|cx| cx.assert_no_new_leaks(&before));
}
