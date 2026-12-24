//! What the machine says of itself.
use paddock_run::machine::{LoadSource, SysLoad};

#[test]
fn the_first_cpu_reading_is_primed_and_later_ones_are_percentages() {
    let l = SysLoad::default();
    if cfg!(windows) {
        assert!(LoadSource::idle_percent(&l).is_none());
        return;
    }
    let mut got = None;
    paddock_testkit::wait::wait_until("a reading after the sampling interval", || {
        got = LoadSource::idle_percent(&l);
        got.is_some()
    });
    let idle = got.expect("the wait ends with a reading");
    assert!((0.0..=100.0).contains(&idle), "{idle}");
}
