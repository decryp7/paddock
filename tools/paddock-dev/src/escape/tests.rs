#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::testutil::rec;
use super::*;
use std::cell::RefCell;
use std::collections::BTreeMap;

#[derive(Default)]
struct Mem(RefCell<BTreeMap<String, Load>>);

impl Sink for Mem {
    fn put(&self, r: &Record) -> Result<(), String> {
        self.0.borrow_mut().insert(r.commit.clone(), Load::Ok(Box::new(r.clone())));
        Ok(())
    }
}
impl Store for Mem {
    fn get(&self, c: &str) -> Load {
        self.0.borrow().get(c).cloned().unwrap_or(Load::Missing)
    }
}

#[test]
fn a_record_round_trips_and_a_bad_one_is_refused_with_why() {
    let r = rec(3, false);
    assert_eq!(Record::parse(&serde_json::to_string(&r.to_json()).unwrap()).unwrap(), r);
    assert!(Record::parse("{").unwrap_err().contains("not JSON"));
    assert!(Record::parse(r#"{"version":2}"#).unwrap_err().contains("version"));
    let mut v = r.to_json();
    v["commit"] = "../x".into();
    assert!(Record::parse(&v.to_string()).unwrap_err().contains("commit"));
    assert!(
        save(
            &Mem::default(),
            &Record {
                commit: "--force".into(),
                ..r
            }
        )
        .is_err()
    );
}
