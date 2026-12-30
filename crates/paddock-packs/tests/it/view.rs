use crate::common;
use common::*;
use paddock_packs::view::{KindHandle, PacksView, kind};
use paddock_packs::{Health, Limits, PackLoader, PackStore};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const GOOD: &str = "format = 1\n[[category]]\nid='a'\nname='A'\n";
const WITH_AN_UNKNOWN_KEY: &str = "format = 1\ncolour = 'red'\n";
const BROKEN: &str = "format = 1\n[[category\n";

/// A kind over the packs `files`, not read yet.
fn packs(id: &str, files: &[(&str, &str)]) -> (MemSource, Arc<dyn KindHandle>) {
    let src = MemSource::default();
    for (name, text) in files {
        src.put(name, text);
    }
    let loader = PackLoader::<Cleanup>::new(vec![], Box::new(src.clone()), Limits::default());
    let handle = kind(id, "Cleanup packs", Arc::new(PackStore::new(loader)));
    (src, handle)
}

fn read(id: &str, files: &[(&str, &str)]) -> Arc<dyn KindHandle> {
    let (_, handle) = packs(id, files);
    assert!(handle.reload());
    handle
}

#[test]
fn a_refused_pack_is_listed_with_its_reason_beside_the_ones_in_use() {
    let view = read("cleanup", &[("a.toml", GOOD), ("broken.toml", BROKEN)]).view();
    assert_eq!((&*view.id, &*view.label), ("cleanup", "Cleanup packs"));
    let names: Vec<_> = view.packs.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["a.toml"]);
    assert_eq!(view.problems.len(), 1);
    assert_eq!(view.problems[0].file, "broken.toml");
    assert!(view.problems[0].message.contains("not valid TOML"));
    assert!(matches!(view.health, Health::Degraded { .. }));
}

#[test]
fn the_worst_kind_speaks_for_all_and_mere_notes_are_no_fault() {
    let good = || read("good", &[("a.toml", GOOD)]).view();
    let notes = || read("notes", &[("n.toml", WITH_AN_UNKNOWN_KEY)]).view();
    let broken = || read("broken", &[("b.toml", BROKEN)]).view();
    let health = |kinds| PacksView { kinds }.health();
    assert_eq!(health(vec![]), Health::Ok);
    assert_eq!(health(vec![good(), good()]), Health::Ok);
    assert_eq!(notes().warnings.len(), 1);
    assert!(matches!(
        health(vec![good(), notes()]),
        Health::Notes { .. }
    ));
    let worst = health(vec![good(), notes(), broken()]);
    assert!(matches!(worst, Health::Degraded { message } if message.starts_with("b.toml: ")));
}

#[test]
fn whoever_watches_a_kind_hears_of_each_real_change_once() {
    let (src, handle) = packs("cleanup", &[("a.toml", GOOD)]);
    let calls = Arc::new(AtomicUsize::new(0));
    let heard = calls.clone();
    handle.observe(Box::new(move || {
        heard.fetch_add(1, Ordering::SeqCst);
    }));
    let calls = || calls.load(Ordering::SeqCst);
    assert!(handle.reload());
    assert_eq!((calls(), handle.view().revision), (1, 1));
    assert!(!handle.reload(), "the same files are no change");
    assert_eq!(calls(), 1);
    src.put("broken.toml", BROKEN);
    assert!(handle.reload());
    assert_eq!((calls(), handle.view().revision), (2, 2));
}
