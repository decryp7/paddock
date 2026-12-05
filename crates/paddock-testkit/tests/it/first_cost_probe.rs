//! EXPERIMENT (exp/testcommand-first-cost, never merged): the first `TestCommand` of an `it` test process, as the lib probes do. Lines
//! start with `PROBE`.
use paddock_testkit::TestCommand;
use std::time::Instant;

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

#[test]
fn probe_it_new_first() {
    let t = Instant::now();
    let c = TestCommand::new("git");
    println!("PROBE it-new-first first_new {:.1}", ms(t));
    drop(c);
    let t = Instant::now();
    let c = TestCommand::new("git");
    println!("PROBE it-new-first second_new {:.1}", ms(t));
    drop(c);
    let program = if cfg!(windows) { "cmd" } else { "true" };
    let args: &[&str] = if cfg!(windows) {
        &["/d", "/c", "exit 0"]
    } else {
        &[]
    };
    let t = Instant::now();
    let out = TestCommand::new(program).args(args).output();
    println!(
        "PROBE it-new-first testcommand_start {:.1} ({:?})",
        ms(t),
        out.map(|o| o.status.success())
    );
}

#[test]
fn probe_it_envlock_first() {
    let t = Instant::now();
    let env = paddock_testkit::env_lock();
    println!("PROBE it-envlock-first env_lock {:.1}", ms(t));
    drop(env);
    let t = Instant::now();
    let c = TestCommand::new("git");
    println!("PROBE it-envlock-first first_new {:.1}", ms(t));
    drop(c);
}
