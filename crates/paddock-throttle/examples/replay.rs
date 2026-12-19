//! `cargo run -p paddock-throttle --example replay -- <throttle log>`: what the slot rule of user decision 420 would have done to the
//! waits recorded in a throttle log (the library's `replay` module does the work; this only reads the file and prints).

use paddock_throttle::replay::{runs_of, totals};

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("::error::replay: no log given. Next: replay <throttle.YYYY-MM-DD.log>");
        std::process::exit(2);
    };
    let log = match std::fs::read_to_string(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!(
                "::error::replay: cannot read {path}: {e}. Next: give the path of a throttle log"
            );
            std::process::exit(2);
        }
    };
    let runs = runs_of(&log);
    println!(
        "{} runs admitted to a full slot, {} of them with head-of-queue wait lines",
        runs.len(),
        runs.iter().filter(|r| !r.looks.is_empty()).count()
    );
    for (name, cores) in [
        ("CORES_PER_SLOT 2.0", 2.0),
        ("a share of cpus/2 (7.0 on 14)", 7.0),
    ] {
        let t = totals(&runs, cores);
        println!(
            "{name}: {} runs waited >= 60 s; recorded {} s, predicted {} s ({} runs earlier); longest {} s -> {} s",
            t.runs, t.recorded, t.predicted, t.earlier, t.longest.0, t.longest.1
        );
    }
}
