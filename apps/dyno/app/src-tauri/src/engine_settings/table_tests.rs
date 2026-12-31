use super::*;
use paddock_desktop::settings::store::validate_field;

/// Settings that have no row, and why.
const WITHOUT: &[(&str, &str)] = &[
    ("version", "the program's own number"),
    ("revision", "the agent counts the changes"),
    ("dashboardGrid", "the Dashboard changes it"),
    ("dashboard", "the Dashboard of Dyno 1.0, kept as it was"),
    ("menuBar", "the editor of the menu bar"),
    ("popover", "the editor of the popup"),
    ("launchAtLogin", "the kit's own section"),
    ("customAlerts", "the page Alarms"),
    ("alarms.quiet", "the page Alarms"),
    ("notifications", "the page Alarms"),
    ("networkAlerts", "the page Alarms"),
    ("alarms.chatterTransitions", "only in the file, as before"),
    ("alarms.chatterWindowMinutes", "only in the file, as before"),
    ("alarms.maxAlarms", "only in the file, as before"),
    ("alarms.keepClearedDays", "only in the file, as before"),
    ("counters", "the page Counters"),
    ("maintenance", "the page Extras"),
    ("flightRecorder", "the page Recorder"),
    ("power.idle", "the page Power"),
    ("power.timed", "the page Power"),
];

fn rows() -> impl Iterator<Item = (&'static str, &'static Row)> {
    SECTIONS.iter().flat_map(|s| s.rows.iter().map(|row| (s.id, row)))
}

fn field(settings: &Settings, key: &str) -> (SettingField, Value) {
    let found = sections(settings).unwrap().into_iter().find_map(|s| {
        let field = s.section.find(key)?.clone();
        Some((field, s.values[key].clone()))
    });
    found.unwrap_or_else(|| panic!("{key} has a row"))
}

fn set(settings: &Settings, key: &str, value: impl Into<Value>) -> Result<Settings, String> {
    let (section, _) = rows().find(|(_, row)| row.key == key).unwrap();
    let mut new = settings.clone();
    let value = value.into();
    change(&mut new, section, &[(key.to_owned(), value)].into_iter().collect())?;
    Ok(new)
}

/// A settings text that names a button names the one that is on the page.
#[test]
fn a_text_names_the_button_as_the_page_does() {
    let help = |id| SECTIONS.iter().find(|s| s.id == id).unwrap().help;
    assert!(help("ip-lookup").contains(crate::pages::network::LOOK_UP));
    let (_, row) = rows().find(|(_, r)| r.key == "disk.savedMaps.refreshOnOpen").unwrap();
    let OneOf(choices) = row.shape else { panic!("it is a choice") };
    assert!(choices[0].1.contains(crate::pages::disk_map::SCAN_AGAIN), "{choices:?}");
}

/// The keys of all settings, down to those that hold a value.
fn keys(at: &Value, within: &str, found: &mut Vec<String>) {
    match at {
        Value::Object(more) if WITHOUT.iter().all(|(key, _)| *key != within) && !more.is_empty() => {
            for (key, value) in more {
                keys(value, &format!("{within}{}{key}", if within.is_empty() { "" } else { "." }), found);
            }
        }
        _ => found.push(within.to_owned()),
    }
}

#[test]
fn every_setting_of_the_engine_has_a_row_or_a_reason() {
    let mut all = Vec::new();
    keys(&serde_json::to_value(Settings::default()).unwrap(), "", &mut all);
    assert!(all.len() > 60, "{} settings", all.len());
    for key in &all {
        let (row, reason) = (rows().any(|(_, r)| r.key == key), WITHOUT.iter().any(|(k, _)| k == key));
        assert!(row != reason, "{key}: a row {row}, a reason {reason}");
    }
    // And the other way round: no row and no reason for what is no setting.
    let known = rows().map(|(_, r)| r.key).chain(WITHOUT.iter().map(|(key, _)| *key));
    for key in known.filter(|key| *key != SITE) {
        assert!(all.iter().any(|k| k == key), "{key} is no setting");
    }
}

#[test]
fn the_window_can_show_every_section() {
    let all = sections(&Settings::default()).unwrap();
    for section in &all {
        section.section.check().unwrap();
        for field in &section.section.fields {
            let now = &section.values[&field.key];
            assert_eq!(validate_field(field, now).as_ref(), Ok(now), "{}", field.key);
            assert_eq!(*now, field.default, "{}", field.key);
        }
    }
    // Other parts of Dyno open these.
    for id in ["measuring", "new-programs", "wake", "keep-awake", "energy", "disk-map", "ip-lookup"] {
        assert!(all.iter().any(|s| s.section.id == id), "{id}");
    }
}

/// Everything that a row offers: each choice, and both ends of a range.
fn offers(kind: &FieldKind) -> Vec<Value> {
    match kind {
        FieldKind::Bool => vec![true.into(), false.into()],
        FieldKind::Int { min, max, .. } => vec![(*min).into(), (*max).into()],
        FieldKind::Float { min, max, .. } => vec![(*min).into(), (*max).into()],
        FieldKind::Enum { options } => options.iter().map(|o| o.value.clone().into()).collect(),
        _ => Vec::new(),
    }
}

#[test]
fn every_value_a_row_offers_is_kept_by_the_engine() {
    for (_, row) in rows() {
        let more: Vec<Value> = match row.shape {
            MaybeNumber(most) => vec!["".into(), "0".into(), "0.31".into(), most.to_string().into()],
            MaybeText(most) => vec!["".into(), "S$".into(), "x".repeat(most).into()],
            Address(has, _) => vec![format!("https://a.example/{{{has}}}").into()],
            _ => Vec::new(),
        };
        let settings = Settings::default();
        let all: Vec<_> = offers(&field(&settings, row.key).0.kind).into_iter().chain(more).collect();
        assert!(!all.is_empty(), "{} offers nothing", row.key);
        for value in all {
            let new = set(&settings, row.key, value.clone()).unwrap_or_else(|e| panic!("{} {value}: {e}", row.key));
            let kept = new.normalised();
            let (field, now) = field(&kept, row.key);
            assert_eq!(validate_field(&field, &now), validate_field(&field, &value), "{}", row.key);
            assert!(validate_field(&field, &value).is_ok(), "{}", row.key);
        }
    }
}

#[test]
fn a_row_changes_only_its_own_setting() {
    let mut settings = Settings::default();
    settings.counters.pinned.push(r"\Memory\Pages/sec".into());
    settings.power.energy.watts_on = Some(12.3);
    let new = set(&settings, "retention.rawHours", 48).unwrap();
    assert_eq!(new.retention.raw_hours, 48);
    let back = Settings {
        retention: settings.retention,
        ..new
    };
    assert_eq!(back, settings);
}

#[test]
fn a_value_that_the_engine_would_change_is_refused() {
    let mut slow = Settings::default();
    slow.sampling.interval_ms = 5000;
    let why = set(&slow, "sampling.processIntervalMs", "1000").unwrap_err();
    assert_eq!(why, "Dyno would make 5000 of it. Choose another value.");
    let why = set(&slow, "retention.rawHours", 100).unwrap_err();
    assert_eq!(why, "Dyno would make 72 of it. Choose another value.");
}

#[test]
fn a_value_comes_back_as_it_was_typed() {
    let usual = Settings::default();
    let typed = [
        ("power.keepAwake.netBytesPerS", json!(500)),
        ("power.keepAwake.diskBytesPerS", json!(7)),
        ("alerts.lowDiskPercent", json!(12.3)),
        ("power.energy.tariffPerKwh", json!("0.31")),
        ("sampling.helperSweepMs", json!("auto")),
        ("sampling.helperSweepMs", json!("10000")),
        ("disk.readThreads", json!("4")),
        ("disk.spaceRefreshSecs", json!("auto")),
        ("jobs.workers", json!("8")),
    ];
    for (key, value) in typed {
        assert_eq!(field(&set(&usual, key, value.clone()).unwrap(), key).1, value, "{key}");
    }
    let new = set(&usual, "power.keepAwake.netBytesPerS", 500).unwrap();
    assert_eq!(new.power.keep_awake.net_bytes_per_s, 512_000);
    let new = set(&usual, "power.keepAwake.diskBytesPerS", 5).unwrap();
    assert_eq!(new.power.keep_awake.disk_bytes_per_s, 5 * 1_048_576);
}

/// Somebody wrote it into the file, or an earlier Dyno offered it.
#[test]
fn a_value_that_is_not_offered_is_shown_all_the_same() {
    let mut odd = Settings::default();
    odd.disk.space_refresh_secs = 45;
    odd.sampling.interval_ms = 1500;
    odd.sampling.process_interval_ms = 3000;
    let labels = |key| match field(&odd, key) {
        (
            SettingField {
                kind: FieldKind::Enum { options },
                ..
            },
            now,
        ) => {
            assert!(options.iter().any(|o| o.value == now), "{key}");
            options.into_iter().map(|o| o.label).collect::<Vec<_>>()
        }
        _ => panic!("{key} is a choice"),
    };
    assert_eq!(
        labels("disk.spaceRefreshSecs"),
        [
            "Auto",
            "10 seconds",
            "30 seconds",
            "45 seconds",
            "2 minutes",
            "5 minutes",
            "10 minutes"
        ]
    );
    assert_eq!(
        labels(INTERVAL),
        [
            "Every half second",
            "Every second",
            "Every 1500 ms",
            "Every 2 seconds",
            "Every 5 seconds"
        ]
    );
    // Never more often than the system is read.
    assert_eq!(
        labels("sampling.processIntervalMs"),
        ["Every 2 seconds", "Every 3 seconds", "Every 5 seconds", "Every 10 seconds"]
    );
}

#[test]
fn an_empty_watt_field_is_not_set_and_never_zero() {
    let key = "power.energy.wattsOn";
    let usual = Settings::default();
    assert_eq!(field(&usual, key).1, "");
    let zero = set(&usual, key, "0").unwrap();
    assert_eq!(zero.power.energy.watts_on, Some(0.0));
    assert_eq!(field(&zero, key).1, "0");
    assert_eq!(set(&zero, key, "  ").unwrap().power.energy.watts_on, None);
    for wrong in ["-1", "10001", "1,5", "NaN", "inf", "ten"] {
        assert_eq!(
            set(&zero, key, wrong).unwrap_err(),
            "Type a number from 0 to 10000, such as 12.5, or leave it empty."
        );
    }
}

#[test]
fn a_lookup_site_fills_in_both_addresses() {
    let usual = Settings::default();
    assert_eq!(field(&usual, SITE).1, "ipinfo.io");
    let routing = set(&usual, SITE, "bgp.he.net").unwrap();
    assert_eq!(routing.ip_lookup.ip_template, "https://bgp.he.net/ip/{ip}");
    assert_eq!(routing.ip_lookup.asn_template, "https://bgp.he.net/{asn}");
    // A site without an address for networks takes the other site's away.
    assert_eq!(set(&routing, SITE, "AbuseIPDB").unwrap().ip_lookup.asn_template, "");
    let own = set(&routing, IP, " https://a.example/{ip} ").unwrap();
    assert_eq!(
        (own.ip_lookup.ip_template.as_str(), field(&own, SITE).1),
        ("https://a.example/{ip}", CUSTOM.into())
    );
    assert_eq!(set(&own, SITE, CUSTOM).unwrap(), own);
    assert_eq!(
        set(&usual, IP, "http://a.example/{ip}").unwrap_err(),
        "The lookup address must start with https://."
    );
    assert!(set(&usual, IP, "").is_err() && set(&routing, ASN, "").is_ok());
}

fn object(key: &str, value: Value) -> Map<String, Value> {
    Map::from_iter([(key.to_owned(), value)])
}

#[test]
fn what_somebody_else_changed_is_named_in_words() {
    let mut now = Settings::default();
    now.alerts.low_disk_percent = 20.0;
    now.alerts.enabled = false;
    let says = |key: &str, seen: Value, wanted: Value| changed_elsewhere(&now, "alerts", &object(key, seen), &object(key, wanted));
    let disk = "alerts.lowDiskPercent";
    assert_eq!(
        says(disk, json!(10.0), json!(15)).as_deref(),
        Some("Another program changed this to 20 % free meanwhile, so yours was not saved.")
    );
    assert_eq!(says(disk, json!(20.0), json!(15)), None, "the window had it");
    assert_eq!(says(disk, json!(10.0), json!(20)), None, "it is as wanted already");
    // A switch has two places, so whoever turns it finds it so already.
    assert_eq!(says("alerts.enabled", json!(true), json!(false)), None);
    assert!(says("alerts.enabled", json!(true), json!(true)).unwrap().contains("to Off "));
    // What the window never showed can't be compared.
    assert!(changed_elsewhere(&now, "alerts", &Map::new(), &object(disk, json!(15))).is_some());
}

#[test]
fn a_shorter_history_says_what_goes() {
    let asks = |key: &str, before: i64, after: i64| loses("measuring", &object(key, before.into()), &object(key, after.into()));
    let question = |title: &str, message: &str| Some((title.to_owned(), message.to_owned()));
    assert_eq!(
        asks("retention.minuteDays", 30, 3),
        question(
            "Keep 1-minute averages for 3 days?",
            "Older ones are deleted for good, up to 27 days of them."
        )
    );
    assert_eq!(
        asks("retention.rawHours", 2, 1),
        question(
            "Keep raw samples for 1 hour?",
            "Older ones are deleted for good, up to 1 hour of them."
        )
    );
    for key in ["retention.quarterHourDays", "retention.hourDays"] {
        assert!(asks(key, 90, 89).is_some(), "{key}");
        assert_eq!([asks(key, 90, 90), asks(key, 90, 91)], [None, None], "{key}");
    }
    assert_eq!(asks("sampling.intervalMs", 5000, 500), None);
}
