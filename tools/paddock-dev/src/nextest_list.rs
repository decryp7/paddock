//! The one reader of `cargo nextest list --message-format json`: which tests a system built, which of them the filter takes, and which are
//! ignored. The rerun check ([`crate::plan_since`]) and `ci run-test --new` ask it.
//!
//! nextest starts only the programs that the filter can reach. It lists another one as skipped, without its tests: what such a program holds is
//! not known, which is not the same as nothing. A listing that is cut, lacks a field, or counts other than it lists, is an error.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use serde_json::Value;
use std::collections::BTreeMap;

/// One test of a listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Case {
    /// The test has `#[ignore]`, so a run leaves it out.
    pub ignored: bool,
    /// The filter takes it.
    pub taken: bool,
}

/// What a listing says about one test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// It was built.
    Built(Case),
    /// Its program was asked and doesn't hold it, or there is no such program.
    NotBuilt,
    /// nextest didn't ask its program.
    NotAsked,
}

/// A listing: each program's binary id with its tests, `None` for one that wasn't asked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing(BTreeMap<String, Option<BTreeMap<String, Case>>>);

impl Listing {
    /// Reads a listing.
    ///
    /// # Errors
    /// It is not a whole listing of nextest.
    pub fn parse(text: &str) -> Result<Listing, String> {
        let listing: Value = serde_json::from_str(text).map_err(|e| format!("the list of tests is no whole JSON: {e}"))?;
        Listing::of(&listing)
    }

    /// [`Listing::parse`] of a listing that is parsed already.
    ///
    /// # Errors
    /// It is not a whole listing of nextest.
    pub fn of(listing: &Value) -> Result<Listing, String> {
        let suites = listing["rust-suites"]
            .as_object()
            .ok_or("the listing has no `rust-suites`: it is not `cargo nextest list --message-format json` output")?;
        let mut out = BTreeMap::new();
        let mut listed = 0;
        for (id, suite) in suites {
            let tests = match suite["status"].as_str() {
                Some("listed") => {
                    let cases = suite["testcases"]
                        .as_object()
                        .ok_or_else(|| format!("the listing names no tests for {id}"))?;
                    listed += cases.len() as u64;
                    let cases: Result<BTreeMap<_, _>, String> = cases
                        .iter()
                        .map(|(name, c)| {
                            Ok((
                                name.clone(),
                                case(c).ok_or_else(|| format!("{id} {name}: a test of no known shape"))?,
                            ))
                        })
                        .collect();
                    Some(cases?)
                }
                Some("skipped" | "skipped-default-filter") => None,
                other => return Err(format!("the listing says {other:?} of {id}, which is no known answer")),
            };
            out.insert(suite["binary-id"].as_str().unwrap_or(id).to_string(), tests);
        }
        match listing["test-count"].as_u64() {
            Some(n) if n == listed => Ok(Listing(out)),
            n => Err(format!("the listing counts {n:?} tests and holds {listed}")),
        }
    }

    /// What it says about the test `test` of the program `binary`.
    pub fn place(&self, binary: &str, test: &str) -> Place {
        match self.0.get(binary) {
            Some(None) => Place::NotAsked,
            Some(Some(tests)) => tests.get(test).map_or(Place::NotBuilt, |c| Place::Built(*c)),
            None => Place::NotBuilt,
        }
    }

    /// The tests of the program `binary`; `None` when nextest didn't ask it or doesn't know it.
    pub fn tests_of(&self, binary: &str) -> Option<&BTreeMap<String, Case>> {
        self.0.get(binary)?.as_ref()
    }

    /// The tests that the filter takes, as `(binary id, test)`.
    pub fn taken(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().flat_map(|(binary, tests)| {
            let tests = tests.iter().flatten().filter(|(_, c)| c.taken);
            tests.map(move |(test, _)| (binary.as_str(), test.as_str()))
        })
    }
}

impl Listing {
    /// The tests that the filter takes and that a run starts: not the ignored ones.
    pub fn to_run(&self) -> impl Iterator<Item = (&str, &str)> {
        self.taken()
            .filter(|(b, t)| matches!(self.place(b, t), Place::Built(c) if !c.ignored))
    }
}

fn case(c: &Value) -> Option<Case> {
    Some(Case {
        ignored: c["ignored"].as_bool()?,
        taken: match c["filter-match"]["status"].as_str()? {
            "matches" => true,
            "mismatch" => false,
            _ => return None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn listing() -> Value {
        let case = |ignored: bool, status: &str| json!({"kind": "test", "ignored": ignored, "filter-match": {"status": status}});
        json!({"test-count": 3, "rust-suites": {
            "a": {"binary-id": "a", "status": "listed", "testcases": {
                "t::x": case(false, "matches"), "t::y": case(false, "mismatch"), "t::z": case(true, "mismatch")}},
            "a::it": {"binary-id": "a::it", "status": "skipped", "testcases": {}},
        }})
    }

    #[test]
    fn a_program_that_was_not_asked_is_not_one_without_the_test() {
        let l = Listing::parse(&listing().to_string()).unwrap();
        let built = |ignored, taken| Place::Built(Case { ignored, taken });
        for (binary, test, place) in [
            ("a", "t::x", built(false, true)),
            ("a", "t::y", built(false, false)),
            ("a", "t::z", built(true, false)),
            ("a", "t::gone", Place::NotBuilt),
            ("b", "t::x", Place::NotBuilt),
            ("a::it", "t::x", Place::NotAsked),
        ] {
            assert_eq!(l.place(binary, test), place, "{binary} {test}");
        }
        assert_eq!(l.taken().collect::<Vec<_>>(), [("a", "t::x")]);
    }

    /// Each field that the answer is read from: without it, or with a word nobody knows, there is no answer.
    #[test]
    fn a_listing_that_is_cut_or_lacks_a_field_is_an_error() {
        let whole = listing().to_string();
        assert!(Listing::parse(&whole[..whole.len() - 1]).is_err());
        assert!(Listing::parse("").is_err());
        let breaks: [(&str, Value); 8] = [
            ("/rust-suites", json!(null)),
            ("/test-count", json!(null)),
            ("/test-count", json!(4)),
            ("/rust-suites/a/status", json!("half")),
            ("/rust-suites/a/testcases", json!(null)),
            ("/rust-suites/a/testcases/t::x/ignored", json!(null)),
            ("/rust-suites/a/testcases/t::x/filter-match", json!(null)),
            ("/rust-suites/a/testcases/t::x/filter-match/status", json!("perhaps")),
        ];
        for (at, value) in breaks {
            let mut broken = listing();
            *broken.pointer_mut(at).unwrap() = value.clone();
            assert!(Listing::of(&broken).is_err(), "{at} = {value}");
        }
        assert!(Listing::of(&listing()).is_ok(), "the control");
    }
}
