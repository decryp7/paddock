//! What the machine says of itself.
use paddock_throttle::machine::{LoadSource, SysLoad};

#[test]
fn the_first_cpu_reading_is_primed_and_later_ones_are_percentages() {
    let l = SysLoad::default();
    if cfg!(windows) {
        assert!(LoadSource::idle_percent(&l).is_none());
        return;
    }
    let t = std::time::Instant::now();
    let mut got = None;
    while got.is_none() && t.elapsed() < std::time::Duration::from_secs(10) {
        got = LoadSource::idle_percent(&l);
        std::thread::yield_now();
    }
    let idle = got.expect("a reading after the sampling interval");
    assert!((0.0..=100.0).contains(&idle), "{idle}");
}
