use super::*;

fn whole(text: &str) -> Whole {
    Whole::parse(text).unwrap()
}

/// What a person already has in the file, with a hook of their own for the same event.
const THEIRS: &str = r#"{
  "permissions": {
    "allow": [
      "Bash(ls *)"
    ]
  },
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "say done"
          }
        ]
      }
    ],
    "PreToolUse": []
  },
  "aNewKey": 18446744073709551615
}
"#;

#[test]
fn on_and_off_again_leaves_every_byte_as_it_was() {
    for text in [
        THEIRS,
        "{}\n",
        "{\n  \"hooks\": {}\n}\n",
        "{\n  \"hooks\": {\n    \"Stop\": []\n  }\n}\n",
    ] {
        let on = whole(text).with().unwrap();
        assert_eq!(on.stands(), Stands::All);
        assert_eq!(on.clone().with().unwrap().text(), on.text(), "twice is as once");
        let off = on.without().unwrap();
        assert_eq!(off.stands(), Stands::Nothing);
        // An empty list or object that only we would have filled goes with our entries.
        let empty = text.contains("{}\n}") || text.contains("[]\n  }\n}");
        assert_eq!(off.text(), if empty { "{}\n" } else { text });
    }
    let on = whole(THEIRS).with().unwrap().text();
    let value: Value = serde_json::from_str(&on).unwrap();
    assert_eq!(value["hooks"]["Stop"][0]["hooks"][0]["command"], "say done");
    assert_eq!(value["aNewKey"], u64::MAX);
}

/// The form that Claude Code reads. Only `Stop` can wake, and only for a day.
#[test]
fn the_entries_have_the_form_that_claude_code_knows() {
    let value: Value = serde_json::from_str(&Whole::empty().with().unwrap().text()).unwrap();
    let hook = |event: &str| value["hooks"][event][0]["hooks"][0].clone();
    assert_eq!(
        hook("Stop"),
        json!({"type": "command", "command": LINE, "asyncRewake": true, "timeout": 86_400})
    );
    assert_eq!(
        hook("StopFailure"),
        json!({"type": "command", "command": LINE, "async": true, "timeout": 7_200})
    );
    assert_eq!(hook("Interrupt"), json!({"type": "command", "command": LINE, "timeout": 7_200}));
    assert!(LINE.contains(OURS));
}

/// An entry of an older version goes, also from a group that holds one of the person's too, and one event alone is not all.
#[test]
fn an_older_entry_is_replaced_and_nothing_else() {
    let old = r#"{"hooks": {"Stop": [{"hooks": [{"command": "x/dev next hook"}, {"command": "say done"}]}]}}"#;
    let old = whole(old);
    assert_eq!(old.stands(), Stands::Older);
    let new = old.with().unwrap();
    assert_eq!(new.stands(), Stands::All);
    assert!(new.text().contains("say done") && !new.text().contains("x/dev next hook"));
}

#[test]
fn what_is_not_understood_stops_it_without_a_word_of_it() {
    for text in [
        "",
        "[]",
        "{\"s3cret\"",
        r#"{"hooks": "s3cret"}"#,
        r#"{"hooks": {"Interrupt": {"s3cret": 1}}}"#,
    ] {
        let why = Whole::parse(text).and_then(Whole::with).unwrap_err();
        assert!(!why.is_empty() && !why.contains("s3cret"), "{text}: {why}");
    }
}

/// Each row: the person's file, the shared one, and what `./dev next` says; nothing when it is on.
#[test]
fn next_says_how_to_switch_it_on_until_it_is_on() {
    let on = Whole::empty().with().unwrap().text();
    let older = on.replace("93:", "94:");
    let rows: [(Option<&str>, Option<&str>, Option<&str>); 8] = [
        (None, None, Some("not switched on")),
        (Some("{}"), None, Some("not switched on")),
        (Some(&on), None, None),
        (None, Some(&on), None),
        (Some(&older), None, Some("another version")),
        (Some("{"), Some(&on), Some("not known")),
        (Some(&on), Some("{"), Some("not known")),
        (Some(r#"{"disableAllHooks": true}"#), Some(&on), Some("every hook is switched off")),
    ];
    for (own, shared, expected) in rows {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".claude")).unwrap();
        for (name, text) in [(FILE, own), (SHARED, shared)] {
            if let Some(text) = text {
                std::fs::write(dir.path().join(name), text).unwrap();
            }
        }
        let said = line(dir.path());
        match expected {
            None => assert_eq!(said, None, "{own:?} {shared:?}"),
            Some(words) => assert!(said.as_ref().is_some_and(|s| s.contains(words)), "{own:?} {shared:?}: {said:?}"),
        }
    }
}

/// The hook is not ended before it wrote its line: `./dev` waits for the build of another run, then builds itself for 20 minutes at most.
#[test]
fn the_time_of_the_short_hooks_holds_every_wait_before_their_line() {
    let dev = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../dev")).unwrap();
    let waits = dev.lines().filter(|l| l.contains("under_lock ")).flat_map(|l| l.split_whitespace());
    let longest = waits.filter_map(|word| word.parse::<u64>().ok()).max().unwrap();
    assert!(
        longest + crate::next::folder::HOOK_WAITS.as_secs() + 1_200 <= u64::from(TWO_HOURS),
        "{longest}"
    );
}
