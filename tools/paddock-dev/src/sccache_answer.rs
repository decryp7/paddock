//! What an sccache client says about its server: numbers, no server, or not known. The one reader of its statistics.
//!
//! Without a server, `--show-stats` and `--show-adv-stats` end with 0, print every counter as 0 with the asker's own cache folder, and start
//! nothing (measured 2026-12-27 with 0.19.0, 0.20.1, 0.22.0 and 0.23.0). Read as numbers, that is a compile cache without one hit. What tells
//! the two apart is the mode the server runs in, and only `--show-adv-stats` prints it: `Effective cache mode            ReadWrite`. A text
//! without that line is no proof of the opposite, for another release may word it differently. So the client is asked once more, for JSON, where
//! all four say `"effective_cache_mode":null` when nobody answered.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::ci_tool::{Ran, tail};

/// The question whose answer [`ask`] and [`read`] understand.
pub const QUESTION: &str = "--show-adv-stats";
const AS_JSON: &str = "--stats-format=json";

/// What the client said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// A server answered: its statistics as text.
    Numbers(String),
    /// Nobody answered.
    NoServer,
    /// Neither is proven: why, for a person.
    NotKnown(String),
}

/// What came of asking a server to end (`--stop-server`). Its program ends badly when no server is there, so that alone is no fault; what
/// matters is a client that did not run or that we ended, for then a server may go on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stop {
    /// The client's own words when it did not end well.
    pub said: Option<String>,
    /// Why nobody knows whether the server was asked.
    pub not_known: Option<String>,
}

/// Reads the end of `--stop-server`.
pub fn stopped(ran: Result<Ran, String>) -> Stop {
    let gave_up = !matches!(&ran, Ok(r) if !r.gave_up);
    match said(ran) {
        Ok(_) => Stop::default(),
        Err(why) if gave_up => Stop {
            not_known: Some(why),
            ..Stop::default()
        },
        Err(why) => Stop {
            said: Some(format!("{why} (normal without a server)")),
            ..Stop::default()
        },
    }
}

/// Asks the server. `run` runs the client with [`QUESTION`] and the argument it is given.
pub fn ask(mut run: impl FnMut(Option<&'static str>) -> Result<Ran, String>) -> Answer {
    let first = run(None);
    read(first, run)
}

/// [`ask`] when the first answer is there already; `again` runs the client once more, only when that one names no server.
pub fn read(first: Result<Ran, String>, again: impl FnOnce(Option<&'static str>) -> Result<Ran, String>) -> Answer {
    let text = match said(first) {
        Ok(text) => text,
        Err(why) => return Answer::NotKnown(why),
    };
    if cache_mode(&text).is_some() {
        return Answer::Numbers(text);
    }
    let json = match said(again(Some(AS_JSON))) {
        Ok(json) => json,
        Err(why) => return Answer::NotKnown(why),
    };
    match serde_json::from_str::<serde_json::Value>(&json).map(|v| v.get("effective_cache_mode").cloned()) {
        Ok(Some(serde_json::Value::Null)) => Answer::NoServer,
        Ok(Some(mode)) => Answer::NotKnown(format!("sccache named the mode of its server only when asked again: {mode}")),
        Ok(None) => Answer::NotKnown("what sccache prints does not say whether a server answered".to_string()),
        Err(e) => Answer::NotKnown(format!("the JSON of sccache's statistics could not be read: {e}")),
    }
}

/// The mode the running server says it runs in; `None` when the text names none, so perhaps nobody answered.
pub fn cache_mode(stats: &str) -> Option<&str> {
    stats.lines().find_map(|l| l.strip_prefix("Effective cache mode")).map(str::trim)
}

fn said(ran: Result<Ran, String>) -> Result<String, String> {
    let ran = ran.map_err(|e| format!("sccache could not be run: {e}"))?;
    if ran.success {
        return ran.stdout.map_err(|cut| format!("sccache's answer is not whole: {cut}"));
    }
    let why: Vec<_> = tail(&ran.stderr, 5)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    // Some releases end badly without a word.
    let words = if why.is_empty() {
        String::new()
    } else {
        format!(": {}", why.join("; "))
    };
    Err(format!("sccache ended with {}{words}", ran.how))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(stdout: &str) -> Result<Ran, String> {
        Ok(Ran {
            success: true,
            code: Some(0),
            how: "exit 0".into(),
            gave_up: false,
            stdout: Ok(stdout.into()),
            stderr: String::new(),
        })
    }

    #[test]
    fn a_stop_is_done_answered_badly_or_not_known() {
        let bad = |gave_up, words: &str| {
            let how = if gave_up { "ended, because it did not get on" } else { "exit 2" };
            Ok(Ran {
                success: false,
                code: None,
                how: how.into(),
                gave_up,
                stdout: Ok(String::new()),
                stderr: words.into(),
            })
        };
        assert_eq!(stopped(ran("")), Stop::default());
        // Without a server this is the usual answer, so nothing is in doubt.
        for (words, want) in [
            (
                "nobody answers\n",
                "sccache ended with exit 2: nobody answers (normal without a server)",
            ),
            ("", "sccache ended with exit 2 (normal without a server)"),
        ] {
            let answered = stopped(bad(false, words));
            assert_eq!((answered.said.as_deref(), answered.not_known), (Some(want), None));
        }
        for unsure in [bad(true, ""), Err("no such file".into())] {
            let stop = stopped(unsure);
            assert!(stop.said.is_none() && stop.not_known.is_some(), "{stop:?}");
        }
    }

    #[test]
    fn numbers_no_server_and_not_known_are_three_answers() {
        // What 0.22.0 prints, shortened: with a server, and without one.
        let real =
            "Compile requests                      0\nCache hits                            0\nEffective cache mode            ReadWrite\n";
        let made_up = "Compile requests                      0\nCache hits                            0\nCache location                  Local disk: \"/c\"\n";
        let nobody = r#"{"stats":{"compile_requests":0},"version":"0.22.0","effective_cache_mode":null}"#;
        let not_known = |what: &str| Answer::NotKnown(what.into());
        for (first, second, want) in [
            (ran(real), None, Answer::Numbers(real.into())),
            (ran(made_up), Some(ran(nobody)), Answer::NoServer),
            // Numbers without the line: a release that words it differently, or a server that came between the two questions.
            (
                ran(made_up),
                Some(ran(r#"{"effective_cache_mode":"ReadWrite"}"#)),
                not_known("sccache named the mode of its server only when asked again: \"ReadWrite\""),
            ),
            (
                ran(made_up),
                Some(ran(r#"{"stats":{}}"#)),
                not_known("what sccache prints does not say whether a server answered"),
            ),
            (
                ran(made_up),
                Some(Err("no such file".into())),
                not_known("sccache could not be run: no such file"),
            ),
            (
                Err("no such file".into()),
                None,
                not_known("sccache could not be run: no such file"),
            ),
            (
                Ok(Ran {
                    success: false,
                    code: Some(2),
                    how: "exit 2".into(),
                    gave_up: false,
                    stdout: Ok(String::new()),
                    stderr: "\nsccache: error: failed to get stats from server\nsccache: caused by: Failed to fill whole buffer\n".into(),
                }),
                None,
                not_known(
                    "sccache ended with exit 2: sccache: error: failed to get stats from server; sccache: caused by: Failed to fill whole buffer",
                ),
            ),
            (
                Ok(Ran {
                    success: true,
                    code: Some(0),
                    how: "exit 0".into(),
                    gave_up: false,
                    stdout: Err("cut off".into()),
                    stderr: String::new(),
                }),
                None,
                not_known("sccache's answer is not whole: cut off"),
            ),
        ] {
            let mut answers = std::iter::once(first).chain(second);
            let mut asked = Vec::new();
            let got = ask(|more| {
                asked.push(more);
                answers.next().expect("one question more than expected")
            });
            assert_eq!(got, want);
            assert!(answers.next().is_none(), "{want:?}: every answer was asked for");
            assert!(asked == [None] || asked == [None, Some(AS_JSON)], "{asked:?}");
        }
        match ask(|_| ran("nothing like it")) {
            Answer::NotKnown(why) => assert!(why.contains("could not be read"), "{why}"),
            other => panic!("{other:?}"),
        }
    }
}
