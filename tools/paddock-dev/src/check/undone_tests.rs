//! The decisions of [`super`] without a repository; `tests/it/check_undone.rs` runs them on real ones.
#![allow(clippy::unwrap_used)]
use super::*;

fn state(words: &[(&str, usize)]) -> State {
    words.iter().map(|(w, n)| (w.to_string(), *n)).collect()
}

fn step(before: &[(&str, usize)], after: &[(&str, usize)], undoes: Option<&str>) -> Step {
    Step {
        commit: "c".into(),
        before: state(before),
        after: state(after),
        undoes: undoes.map(String::from),
    }
}

#[test]
fn an_entry_comes_back_only_by_exact_undos_of_which_one_brings_it_as_it_is_now() {
    let one = [("why", 1)];
    let two = [("why", 2)];
    let ok = |steps: &[Step], now: &[(&str, usize)]| judged(&state(now), steps).is_ok();
    assert!(ok(&[step(&[], &one, Some("u"))], &one), "it is brought by an undo");
    assert!(
        ok(&[step(&one, &two, Some("u")), step(&[], &one, Some("v"))], &two),
        "its count comes back in two steps"
    );
    assert!(
        ok(&[step(&[], &one, Some("u")), step(&one, &one, Some("v"))], &one),
        "its file comes back in a commit of its own"
    );
    let reworded = [("other words", 1)];
    assert!(
        ok(&[step(&reworded, &one, Some("u")), step(&[], &reworded, Some("v"))], &one),
        "the landing gave it other words before it took it out"
    );
    assert!(
        !ok(&[step(&reworded, &one, None), step(&[], &reworded, Some("v"))], &one),
        "the other words were changed by hand"
    );
    assert!(!ok(&[], &one), "nothing brought it");
    assert!(!ok(&[step(&[], &one, None)], &one), "it was written by hand");
    assert!(
        !ok(&[step(&one, &one, None), step(&[], &one, Some("u"))], &one),
        "its file was changed by hand"
    );
    assert!(!ok(&[step(&one, &one, Some("u"))], &one), "an undo that only touches its file");
    assert!(!ok(&[step(&[], &one, Some("u"))], &two), "it says now what no undo brought");
    assert!(!ok(&[step(&two, &one, Some("u"))], &one), "an undo that lowers it");
}

#[test]
fn main_before_a_merge_is_the_parent_that_was_main() {
    let ids = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let known = Main::Known(ids(&["m1", "m2"]));
    assert_eq!(parents_before(&ids(&["b", "m1"]), &known), ["m1"], "land took main in");
    assert_eq!(parents_before(&ids(&["b", "s"]), &known), ["b"], "a side branch was taken in");
    assert_eq!(parents_before(&ids(&["b", "m1"]), &Main::LeftToTheLanding), ["m1", "b"]);
    assert_eq!(parents_before(&ids(&["b"]), &known), ["b"], "an ordinary commit");
    assert!(parents_before(&ids(&["a", "b", "c"]), &known).is_empty());
    assert!(parents_before(&[], &known).is_empty());
}

#[test]
fn a_merge_is_read_with_what_it_changed_against_each_parent() {
    let text = "\u{1}m p1 p2\0\n:100644 100644 aa bb M\0f\0\u{1}m p1 p2\0\n:000000 100644 00 cc A\0g h\0\u{1}x p\0\u{1}y p\0\n:100644 000000 dd 00 D\0f\0";
    let all = parse_history(text).unwrap();
    assert_eq!(
        all.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        ["m", "y"],
        "x changed nothing"
    );
    assert_eq!(all[0].parents, ["p1", "p2"]);
    assert_eq!(all[0].changes.len(), 2);
    assert!(!all[0].changes_itself("f"), "f is the second parent's");
    assert!(all[0].covers(&["g h".into()]) && !all[0].covers(&["f".into(), "g h".into()]));
    assert!(all[1].changes_itself("f"));
    let back = BTreeMap::from([("f".to_string(), ("00".to_string(), "dd".to_string()))]);
    assert!(all[1].reversed(&back) && !all[0].reversed(&back));
    assert!(parse_history(":100644 100644 aa bb M\0f\0").is_err(), "a change without its commit");
    assert!(parse_history("\u{1}m p\0warning: x\0").is_err(), "a line that is neither");
}
