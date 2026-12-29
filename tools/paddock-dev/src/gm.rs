//! A trial's switch (roadmap 1709): one change at a time, chosen by GM_ACTIVE of this process or of one above it. This branch never lands.
#![allow(missing_docs, dead_code, clippy::all)]
use std::io::Write;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

static SEEN: [AtomicBool; 12000] = [const { AtomicBool::new(false) }; 12000];

/// `(change, forced value, test)`, read once: a child may have been started with a cleared environment.
fn asked() -> &'static (usize, bool, String) {
    static ASKED: OnceLock<(usize, bool, String)> = OnceLock::new();
    ASKED.get_or_init(|| {
        let (mut active, mut test) = (None, None);
        let mut pid = "self".to_string();
        for _ in 0..40 {
            let Ok(env) = std::fs::read(format!("/proc/{pid}/environ")) else {
                break;
            };
            for v in env.split(|b| *b == 0) {
                let v = String::from_utf8_lossy(v);
                if let Some(x) = v.strip_prefix("GM_ACTIVE=") {
                    active.get_or_insert(x.to_string());
                }
                if let Some(x) = v.strip_prefix("NEXTEST_TEST_NAME=") {
                    test.get_or_insert(x.to_string());
                }
            }
            if active.is_some() && test.is_some() {
                break;
            }
            let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
                break;
            };
            let Some(up) = stat.rsplit(')').next().and_then(|r| r.split_whitespace().nth(1)) else {
                break;
            };
            if up == "0" {
                break;
            }
            pid = up.to_string();
        }
        let active = active.unwrap_or_default();
        let (id, value) = active.split_once('=').unwrap_or(("0", ""));
        (id.parse().unwrap_or(0), value == "T", test.unwrap_or_else(|| "?".into()))
    })
}

pub fn hit(id: usize) {
    if SEEN[id].swap(true, Ordering::Relaxed) || !std::path::Path::new("/tmp/gm-reach/on").exists() {
        return;
    }
    let file = format!("/tmp/gm-reach/{}", std::process::id());
    if let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(file) {
        let _ = f.write_all(format!("{id}\t{}\n", asked().2).as_bytes());
    }
}

/// A condition: itself, or what is asked for.
pub fn c(id: usize, value: bool) -> bool {
    hit(id);
    let a = asked();
    if a.0 == id { a.1 } else { value }
}

/// Whether the thing behind it is still there.
pub fn on(id: usize) -> bool {
    hit(id);
    asked().0 != id
}
