//! Every setting of the agent that has a row in the settings window: its words, what it may be, and where it stands. The kit's window draws
//! the rows, and the agent keeps the values.

use dyno_core::ip_lookup::{Template, MAX_TEMPLATE, PRESETS};
use dyno_core::settings::Settings;
use paddock_desktop::settings::store::{EnumOption, FieldKind, SectionOwner, SectionView, SettingField, SettingsSection};
use paddock_desktop::settings::words;
use serde_json::{json, Map, Value};

const AUTO: &str = "auto";
const CUSTOM: &str = "custom";
/// The row that fills in both addresses of a lookup site.
const SITE: &str = "ipLookup.site";
const IP: &str = "ipLookup.ipTemplate";
const ASN: &str = "ipLookup.asnTemplate";
const INTERVAL: &str = "sampling.intervalMs";

/// How the person sees a setting, and with that how it stands in the settings.
enum Shape {
    Switch,
    /// A whole number of this unit, which is so many of the stored ones.
    Whole {
        least: i64,
        most: i64,
        unit: &'static str,
        holds: i64,
    },
    /// A number with fractions.
    Number {
        least: f64,
        most: f64,
        unit: &'static str,
    },
    /// One of these times in milliseconds. `auto`: nothing is set.
    Every {
        offered: &'static [i64],
        auto: bool,
    },
    /// Seconds; 0 is Auto.
    Pause(&'static [i64]),
    /// Auto, or up to so many at once.
    Threads(u8),
    OneOf(&'static [(&'static str, &'static str)]),
    /// A number that may be left empty: then it is not set, and never 0.
    MaybeNumber(f64),
    MaybeText(usize),
    /// A lookup site, or the person's own.
    Site,
    /// A web address with this word in it where the number goes. `true`: it may be empty.
    Address(&'static str, bool),
}
use Shape::{Address, Every, MaybeNumber, MaybeText, Number, OneOf, Pause, Site, Switch, Threads, Whole};

struct Row {
    key: &'static str,
    title: &'static str,
    help: &'static str,
    shape: Shape,
}

const fn row(key: &'static str, title: &'static str, shape: Shape, help: &'static str) -> Row {
    Row { key, title, help, shape }
}

const fn whole(least: i64, most: i64, unit: &'static str) -> Shape {
    Whole {
        least,
        most,
        unit,
        holds: 1,
    }
}

/// A page of the settings window.
struct Section {
    id: &'static str,
    title: &'static str,
    help: &'static str,
    rows: &'static [Row],
}

/// Where the system shows the icons.
const MENU_BAR: &str = if cfg!(target_os = "macos") {
    "Menu bar"
} else if cfg!(windows) {
    "Taskbar icons"
} else {
    "Panel icons"
};

/// Every section, in the order of the window. One without rows is a part of Dyno's own. Other parts of Dyno open a section by its id.
const SECTIONS: &[Section] = &[
    Section {
        id: "helper",
        title: "Administrator readings",
        help: "A small helper of Dyno reads what the system shows only to administrators. Dyno works without it.",
        rows: &[],
    },
    Section {
        id: "disk-tool",
        title: "Disk health tool",
        help: "For the wear and the health of your drives.",
        rows: &[],
    },
    Section {
        id: "menu-bar",
        title: MENU_BAR,
        help: "What Dyno shows there all the time.",
        rows: &[],
    },
    Section {
        id: super::POPUP,
        title: "Popup",
        help: "What you see when you click the icon.",
        rows: &[],
    },
    Section {
        id: "measuring",
        title: "Measuring and history",
        help: "Dyno watches this computer. Its power actions, such as keep awake, sleep and Wake-on-LAN, run only when you set them up.",
        rows: &[
            row(
                INTERVAL,
                "System sampling",
                Every {
                    offered: &[500, 1000, 2000, 5000],
                    auto: false,
                },
                "How often CPU, memory, disk and network are read. Faster costs a little more. The process list is never read more often than this.",
            ),
            row(
                "sampling.processIntervalMs",
                "Process sampling",
                Every {
                    offered: &[1000, 2000, 5000, 10_000],
                    auto: false,
                },
                "How often the process list is read.",
            ),
            row(
                "sampling.helperSweepMs",
                "Other accounts' processes",
                Every {
                    offered: &[2000, 5000, 10_000, 30_000],
                    auto: true,
                },
                "How often the administrator helper reads every account's processes. Auto is every 5 seconds, or as often as the process list when that is slower.",
            ),
            row(
                "retention.rawHours",
                "Keep raw samples",
                whole(1, 72, "hours"),
                "The history with every single reading. It is stored on this computer.",
            ),
            row(
                "retention.minuteDays",
                "Keep 1-minute averages",
                whole(1, 30, "days"),
                "Older history is averaged into minutes, then quarter-hours, so it stays small.",
            ),
            row(
                "retention.quarterHourDays",
                "Keep 15-minute averages",
                whole(7, 400, "days"),
                "A longer view of how your computer behaves.",
            ),
            row(
                "retention.hourDays",
                "Keep hourly averages",
                whole(30, 1100, "days"),
                "With the minimum and the maximum, for the 30-day view and beyond.",
            ),
        ],
    },
    Section {
        id: "online-data",
        title: "Online data",
        help: "What Dyno fetches from the internet for the connections map, each with a switch of its own.",
        rows: &[],
    },
    Section {
        id: "ip-lookup",
        title: "Address lookup",
        help: "\"Look up address in the browser\" on the Network page opens this address with the remote address filled in. Dyno never fetches it, and only the address goes into it. Private and local addresses are never looked up.",
        rows: &[
            row(SITE, "Lookup site", Site, "Pick one, or type your own address below."),
            row(IP, "Address", Address("ip", false), "It begins with https and has {ip} where the address goes."),
            row(
                ASN,
                "Network owner address",
                Address("asn", true),
                "Used when the number of a network (AS) is known. It has {asn} where the number goes. Empty: the address above is used.",
            ),
        ],
    },
    Section {
        id: "disk-map",
        title: "Disk map",
        help: "How much a scan of the disk map keeps. A larger scan is more complete and uses more memory; a scan that reaches a limit says so.",
        rows: &[
            row(
                "disk.scanFolders",
                "Items kept per scan",
                whole(10_000, 5_000_000, "items"),
                "The most folders and large files that one scan keeps.",
            ),
            row(
                "disk.notableFileMib",
                "Large file size",
                whole(1, 1024, "MB"),
                "Files at least this big get a place of their own in the map; smaller ones count toward their folder.",
            ),
            row(
                "disk.savedMaps.enabled",
                "Keep disk maps",
                Switch,
                "The disk map then opens at once on the last scan, with its age, also after a restart. Off forgets every saved map, and the saved counter list and software list too. They are stored in the system's cache folder and never leave this computer. On macOS Dyno marks them out of Time Machine backups; on Windows and Linux most backup tools leave the cache folder out, but Dyno can't make sure of that.",
            ),
            row(
                "disk.savedMaps.maxMb",
                "Space for saved maps",
                whole(64, 8192, "MB"),
                "All saved maps together; the least recently shown go first.",
            ),
            row(
                "disk.savedMaps.refreshOnOpen",
                "Refresh when opened",
                OneOf(&[
                    ("off", "Never (only when I choose \"Scan again\")"),
                    ("olderThanDay", "When the map is more than a day old"),
                    ("olderThanWeek", "When the map is more than 7 days old"),
                ]),
                "Scanning a volume is the heaviest thing Dyno does, so it never refreshes by itself unless you choose. It starts at the first look at the page, never in the background.",
            ),
        ],
    },
    Section {
        id: "parallelism",
        title: "Parallelism and cost",
        help: "How much of this computer Dyno's long reads may use at once. More threads finish sooner and use more of the disk; Auto picks by the kind of volume.",
        rows: &[
            row(
                "disk.readThreads",
                "Threads reading folders",
                Threads(dyno_core::disk::settings::MAX_READ_THREADS),
                "For the disk map and the file finder. Auto: a few on an SSD, one on a spinning disk, two per server on the network.",
            ),
            row(
                "disk.spaceRefreshSecs",
                "Free space refresh",
                Pause(&[10, 30, 120, 300, 600]),
                "How often Dyno reads the free space of every disk, whether or not a window is open. Auto: every minute.",
            ),
            row(
                "jobs.workers",
                "Jobs at once",
                Threads(dyno_core::jobs::MAX_JOB_WORKERS),
                "Searches, log reads and checks that run side by side; the rest wait their turn. Takes effect the next time Dyno starts.",
            ),
            row(
                "disk.finderFiles",
                "File finder: files looked at",
                whole(1000, 5_000_000, "files"),
                "The search stops after this many files and folders and says so.",
            ),
            row(
                "disk.finderDepth",
                "File finder: folder depth",
                whole(1, 256, "levels"),
                "Folders deeper than this are left out.",
            ),
            row(
                "disk.finderHashGib",
                "File finder: content compared",
                whole(1, 4096, "GB"),
                "The most data read to compare the contents of files that could be duplicates.",
            ),
        ],
    },
    Section {
        id: "alerts",
        title: "Alerts",
        help: "",
        rows: &[
            row(
                "alerts.enabled",
                "Tell me about problems",
                Switch,
                "Low disk space, overheating and long high CPU use. Alerts only inform.",
            ),
            row(
                "alerts.lowDiskPercent",
                "Low disk space",
                Number { least: 1.0, most: 50.0, unit: "% free" },
                "Alert when a drive has less than this much free.",
            ),
            row(
                "alerts.overheatCelsius",
                "Overheating",
                Number { least: 60.0, most: 110.0, unit: "°C" },
                "Alert when a sensor passes this temperature.",
            ),
            row(
                "alerts.longHighCpuMinutes",
                "Long high CPU",
                whole(1, 240, "minutes"),
                "Alert when one app keeps the CPU busy this long.",
            ),
            row(
                "alerts.trayAlertPercent",
                "Menu bar alert level",
                Number { least: 50.0, most: 100.0, unit: "%" },
                "A menu bar item shows an alert at this load when none of your alert rules covers it. Items with a rule follow the rule.",
            ),
        ],
    },
    Section {
        id: "hardware",
        title: "Hardware and what is normal",
        help: "Dyno learns what is normal for this computer at each time of the week, and watches the CPU speed, disks and battery. These only raise alarms when you allow it.",
        rows: &[
            row(
                "baselines.enabled",
                "Learn what is normal",
                Switch,
                "Shows on the dashboard what is unusual for this time of the week. Nothing is highlighted while Dyno is still learning.",
            ),
            row(
                "baselines.learningDays",
                "Learning period",
                whole(1, 30, "days"),
                "Days of history before anything is called unusual.",
            ),
            row(
                "baselines.alarms",
                "Alarm when far above usual",
                Switch,
                "Raises an alarm when something stays far above what is normal for the time of the week.",
            ),
            row(
                "hardwareAlarms.throttling",
                "Alarm for throttling",
                Switch,
                "Raises an alarm when the CPU is slowed down for a while.",
            ),
            row(
                "hardwareAlarms.lifespan",
                "Alarm for worn disks and batteries",
                Switch,
                "Raises an alarm when a disk or battery is near the end of its life.",
            ),
        ],
    },
    Section {
        id: "new-programs",
        title: "New programs",
        help: "Dyno notes which programs run on this computer and lists new ones on the Issues page, with the reasons some may be worth a look. It only watches: it never ends or removes a program, and it says \"unusual because\", never \"malware\".",
        rows: &[
            row(
                "unusual.enabled",
                "Watch for new programs",
                Switch,
                "Keeps a list of the programs it has seen, on this computer only.",
            ),
            row(
                "unusual.learningDays",
                "Learn quietly first",
                whole(0, 60, "days"),
                "For this long after the first look nothing is listed, so a fresh install does not flag everything it already has.",
            ),
        ],
    },
    Section {
        id: "keep-awake",
        title: "Keep awake",
        help: "Dyno can keep your computer awake when you ask, from the Power page or the menu of its icon. It never changes your power settings, and it lets go when it stops.",
        rows: &[
            row(
                "power.keepAwake.enabled",
                "Allow keep awake",
                Switch,
                "Off ends a hold in progress and turns the Power page's options off. Dyno holds only after you ask.",
            ),
            row(
                "power.keepAwake.display",
                "Keep the display on too",
                Switch,
                "What a new hold begins with; you can change it each time.",
            ),
            row(
                "power.keepAwake.cpuPct",
                "Busy means CPU above",
                Number { least: 1.0, most: 100.0, unit: "%" },
                "For holds \"while busy\".",
            ),
            row(
                "power.keepAwake.netBytesPerS",
                "Busy means network above",
                Whole { least: 1, most: 10 * 1024 * 1024, unit: "KB/s", holds: 1024 },
                "Both directions added.",
            ),
            row(
                "power.keepAwake.diskBytesPerS",
                "Busy means disk above",
                Whole { least: 1, most: 10 * 1024, unit: "MB/s", holds: 1024 * 1024 },
                "Reads and writes added.",
            ),
            row(
                "power.keepAwake.graceSecs",
                "Let go after it was quiet for",
                whole(10, 3600, "seconds"),
                "How long the computer must not be busy before a hold \"while busy\" ends.",
            ),
            row(
                "power.keepAwake.trayItem",
                "Show Keep awake in the icon's menu",
                Switch,
                "A submenu with the usual durations and a line saying how long is left.",
            ),
        ],
    },
    Section {
        id: "energy",
        title: "Energy",
        help: "For the Energy tab of the Power page.",
        rows: &[
            row(
                "power.energy.enabled",
                "Note when this computer is on or asleep",
                Switch,
                "Dyno records its own starts, stops, sleeps and wakes. Off stops recording.",
            ),
            row(
                "power.energy.wattsOn",
                "Watts when on",
                MaybeNumber(10_000.0),
                "Look at the power brick or a plug meter. Empty: no energy figures.",
            ),
            row(
                "power.energy.wattsSleep",
                "Watts when asleep",
                MaybeNumber(10_000.0),
                "Empty: not known, and time asleep counts as 0 W.",
            ),
            row(
                "power.energy.tariffPerKwh",
                "Price of one kWh",
                MaybeNumber(1000.0),
                "Shows a cost, for example with 0.31. Empty: no cost.",
            ),
            row(
                "power.energy.currency",
                "Currency",
                MaybeText(8),
                "Shown before the cost, for example S$ or EUR.",
            ),
            row(
                "power.energy.co2GPerKwh",
                "Grams of CO₂ per kWh",
                MaybeNumber(2000.0),
                "Your grid's figure. Empty: no CO₂.",
            ),
        ],
    },
    Section {
        id: "wake",
        title: "Waking computers",
        help: "Dyno can wake other computers on your network (Wake-on-LAN), and this one at the times you choose.",
        rows: &[
            row(
                "power.wol.enabled",
                "Allow Wake-on-LAN",
                Switch,
                "Wake packets go out only when you click Wake or Test wake, or an AI client you allowed asks to. Off hides the list and the icon's Wake menu.",
            ),
            row(
                "power.wol.discovery",
                "Add from network",
                Switch,
                "Lets Dyno read your system's list of neighbours, so you can pick a computer instead of typing its address. Nothing is saved until you choose it.",
            ),
            row(
                "power.wol.directedBroadcast",
                "Also send to each network's own broadcast address",
                Switch,
                "Reaches computers on a network that drops the general broadcast. Turn it off if a router complains.",
            ),
            row(
                "power.wol.testTimeoutSecs",
                "Test wake waits up to",
                whole(10, 600, "seconds"),
                "How long to wait for the computer to answer.",
            ),
            row(
                "power.wake.enabled",
                "Allow scheduled wake",
                Switch,
                "Lets Dyno wake this computer at the times you choose on the Power page's Schedule tab, and act then. It can't wake a computer that is shut down. On macOS and Linux it needs the administrator helper, which the AppImage for Linux doesn't have.",
            ),
        ],
    },
    Section {
        id: "plugins",
        title: "Plugins",
        help: "What others have added to Dyno.",
        rows: &[],
    },
];

/// The settings as the agent stores them, to be reached by a row's key.
struct Stored(Value);

impl Stored {
    fn of(settings: &Settings) -> Result<Self, String> {
        serde_json::to_value(settings)
            .map(Self)
            .map_err(|e| format!("Dyno can't read its own settings: {e}"))
    }

    /// `None`: there is no such setting, which a test makes sure of.
    fn at(&self, key: &str) -> Option<&Value> {
        key.split('.').try_fold(&self.0, |at, part| at.get(part))
    }

    fn put(&mut self, key: &str, value: Value) -> Result<(), String> {
        let place = key.split('.').try_fold(&mut self.0, |at, part| at.get_mut(part));
        *place.ok_or_else(|| format!("Dyno has no setting {key}."))? = value;
        Ok(())
    }

    fn text(&self, key: &str) -> &str {
        self.at(key).and_then(Value::as_str).unwrap_or_default()
    }

    /// The value of a row as the window shows it.
    fn shown(&self, row: &Row) -> Value {
        if matches!(row.shape, Site) {
            let preset = PRESETS.iter().find(|p| p.ip == self.text(IP));
            return preset.map_or(CUSTOM, |p| p.name).into();
        }
        let Some(value) = self.at(row.key) else { return Value::Null };
        match &row.shape {
            Whole { holds, .. } if *holds > 1 => value.as_i64().map_or(Value::Null, |n| ((n + holds / 2) / holds).max(1).into()),
            Number { .. } => short(value).map_or(Value::Null, Value::from),
            Every { .. } | Pause(_) => match value.as_i64() {
                None | Some(0) => AUTO.into(),
                Some(n) => n.to_string().into(),
            },
            Threads(_) => value.get("fixed").map_or(AUTO.into(), |n| n.to_string().into()),
            MaybeNumber(_) => short(value).map_or(String::new(), |n| n.to_string()).into(),
            MaybeText(_) => value.as_str().unwrap_or_default().into(),
            Switch | Whole { .. } | OneOf(_) | Site | Address(..) => value.clone(),
        }
    }

    /// Puts in what the person chose.
    fn takes(&mut self, row: &Row, wanted: &Value) -> Result<(), String> {
        let text = wanted.as_str().unwrap_or_default().trim();
        let number = || text.parse::<i64>().map_err(|_| format!("{text:?} is not one of the choices."));
        let value = match &row.shape {
            Whole { holds, .. } => wanted.as_i64().map(|n| n * holds).into(),
            Every { .. } if text == AUTO => Value::Null,
            Pause(_) if text == AUTO => 0.into(),
            Threads(_) if text == AUTO => AUTO.into(),
            Every { .. } | Pause(_) => number()?.into(),
            Threads(_) => json!({ "fixed": number()? }),
            MaybeNumber(_) | MaybeText(_) if text.is_empty() => Value::Null,
            MaybeNumber(most) => {
                let typed = text.parse::<f64>().ok().filter(|n| (0.0..=*most).contains(n));
                typed
                    .ok_or_else(|| format!("Type a number from 0 to {most}, such as 12.5, or leave it empty."))?
                    .into()
            }
            MaybeText(_) => text.into(),
            Site if text == CUSTOM => return Ok(()),
            Site => {
                let preset = PRESETS.iter().find(|p| p.name == text).ok_or("There is no such site.")?;
                self.put(IP, preset.ip.into())?;
                return self.put(ASN, preset.asn.unwrap_or_default().into());
            }
            Address(_, true) if text.is_empty() => "".into(),
            Address(has, _) => {
                Template::parse(text, has).map_err(|e| e.to_string())?;
                text.into()
            }
            Switch | Number { .. } | OneOf(_) => wanted.clone(),
        };
        self.put(row.key, value)
    }
}

/// The number as it was typed: the settings keep fewer digits, and 0.31 is there as 0.3100000023841858.
fn short(value: &Value) -> Option<f64> {
    #[expect(clippy::cast_possible_truncation, reason = "the settings keep it as an f32")]
    let kept = value.as_f64()? as f32;
    kept.to_string().parse().ok()
}

fn every(ms: i64) -> String {
    match ms {
        500 => "Every half second".into(),
        1000 => "Every second".into(),
        ms if ms % 1000 == 0 => format!("Every {} seconds", ms / 1000),
        ms => format!("Every {ms} ms"),
    }
}

fn pause(secs: i64) -> String {
    match secs {
        120.. if secs % 60 == 0 => format!("{} minutes", secs / 60),
        _ => format!("{secs} seconds"),
    }
}

/// The offered numbers with Auto before them, and the one that is set where it is another.
fn numbers(auto: bool, offered: impl Iterator<Item = i64>, now: &str, words: fn(i64) -> String) -> FieldKind {
    let mut all: Vec<_> = offered.collect();
    if let Some(now) = now.parse().ok().filter(|now| !all.contains(now)) {
        all.push(now);
        all.sort_unstable();
    }
    let auto = auto.then(|| EnumOption::new(AUTO, "Auto"));
    let options = all.into_iter().map(|n| EnumOption::new(n.to_string(), words(n)));
    FieldKind::Enum {
        options: auto.into_iter().chain(options).collect(),
    }
}

fn kind(row: &Row, stored: &Stored) -> FieldKind {
    let now = stored.shown(row);
    let now = now.as_str().unwrap_or_default();
    let options = |all: Vec<(&str, String)>| FieldKind::Enum {
        options: all.into_iter().map(|(value, label)| EnumOption::new(value, label)).collect(),
    };
    match &row.shape {
        Switch => FieldKind::Bool,
        Whole { least, most, unit, .. } => FieldKind::Int {
            min: *least,
            max: *most,
            step: 1,
            unit: Some((*unit).into()),
        },
        Number { least, most, unit } => FieldKind::Float {
            min: *least,
            max: *most,
            step: 1.0,
            unit: Some((*unit).into()),
        },
        Every { offered, auto } => {
            // The agent never reads the processes more often than the system.
            let least = match row.key {
                "sampling.processIntervalMs" => stored.at(INTERVAL).and_then(Value::as_i64).unwrap_or(0),
                _ => 0,
            };
            numbers(*auto, offered.iter().copied().filter(|ms| *ms >= least), now, every)
        }
        Pause(offered) => numbers(true, offered.iter().copied(), now, pause),
        Threads(most) => numbers(true, 1..=i64::from(*most), now, |n| n.to_string()),
        OneOf(all) => options(all.iter().map(|(value, label)| (*value, (*label).to_owned())).collect()),
        MaybeNumber(_) => FieldKind::Text {
            max_len: 12,
            pattern: None,
        },
        MaybeText(most) => FieldKind::Text {
            max_len: *most,
            pattern: None,
        },
        Site => {
            let sites = PRESETS.iter().map(|p| (p.name, format!("{}: {}", p.name, p.about.to_lowercase())));
            let own = (now == CUSTOM).then(|| (CUSTOM, "My own address".to_owned()));
            options(sites.chain(own).collect())
        }
        Address(..) => FieldKind::Text {
            max_len: MAX_TEMPLATE,
            pattern: None,
        },
    }
}

/// What the window shows of these settings.
///
/// # Errors
/// The settings can't be read, and why.
pub(super) fn sections(settings: &Settings) -> Result<Vec<SectionView>, String> {
    let (now, usual) = (Stored::of(settings)?, Stored::of(&Settings::default())?);
    let section = |s: &Section| {
        let mut section = SettingsSection::new(s.id, s.title, SectionOwner::App).describe(s.help);
        let mut values = Map::new();
        for row in s.rows {
            let field = SettingField::new(row.key, row.title, kind(row, &now), usual.shown(row)).describe(row.help);
            section = section.field(field);
            values.insert(row.key.into(), now.shown(row));
        }
        SectionView {
            section,
            values: values.into(),
        }
    };
    Ok(SECTIONS.iter().map(section).collect())
}

fn row_of(section: &str, key: &str) -> Option<&'static Row> {
    SECTIONS.iter().find(|s| s.id == section)?.rows.iter().find(|row| row.key == key)
}

/// Whether somebody else changed a value since the person `seen` it, in words for the person. `now` in words comes from `words`. What is as
/// it was wanted already is no reason to stop.
pub(super) fn is_another<V: PartialEq + ?Sized>(
    now: &V,
    seen: Option<&V>,
    is_so_already: bool,
    words: impl FnOnce() -> String,
) -> Option<String> {
    (seen != Some(now) && !is_so_already).then(|| format!("Another program changed this to {} meanwhile, so yours was not saved.", words()))
}

/// Whether somebody else changed one of these settings since the window showed `seen`, in words for the person. One that has the wanted value
/// already is no reason to stop.
pub(super) fn changed_elsewhere(now: &Settings, section: &str, seen: &Map<String, Value>, wanted: &Map<String, Value>) -> Option<String> {
    let now = Stored::of(now).ok()?;
    wanted.iter().find_map(|(key, value)| {
        let row = row_of(section, key)?;
        let holds = now.shown(row);
        let mut after = Stored(now.0.clone());
        let is_so_already = after.takes(row, value).is_ok() && after.shown(row) == holds;
        is_another(&holds, seen.get(key), is_so_already, || words(&kind(row, &now), &holds).to_string())
    })
}

/// What is asked before history is kept for a shorter time: a title and a message. What is deleted then can't be brought back.
pub(super) fn loses(section: &str, seen: &Map<String, Value>, wanted: &Map<String, Value>) -> Option<(String, String)> {
    wanted.iter().find_map(|(key, value)| {
        let row = row_of(section, key).filter(|_| key.starts_with("retention."))?;
        let Whole { unit, .. } = row.shape else { return None };
        let (before, after) = (seen.get(key)?.as_i64()?, value.as_i64()?);
        let time = |n: i64| format!("{n} {}", if n == 1 { unit.trim_end_matches('s') } else { unit });
        (after < before).then(|| {
            let gone = time(before - after);
            (
                format!("{} for {}?", row.title, time(after)),
                format!("Older ones are deleted for good, up to {gone} of them."),
            )
        })
    })
}

/// Puts these values of a section into the settings.
///
/// # Errors
/// A value that the agent would not keep, in words for the person. Then the settings may hold a part of the values.
pub(super) fn change(settings: &mut Settings, section: &str, values: &Map<String, Value>) -> Result<(), String> {
    let mut stored = Stored::of(settings)?;
    let mut wanted = Vec::new();
    for (key, value) in values {
        let row = row_of(section, key).ok_or_else(|| format!("Dyno has no setting {key}."))?;
        stored.takes(row, value)?;
        wanted.push(row);
    }
    let new: Settings = serde_json::from_value(stored.0.clone()).map_err(|e| format!("Dyno can't keep this value: {e}"))?;
    // What the agent makes of it. It would not say that it changed a value.
    let kept = Stored::of(&new.clone().normalised())?;
    if let Some(row) = wanted.into_iter().find(|row| kept.shown(row) != stored.shown(row)) {
        let kept = kept.shown(row);
        let kept = kept.as_str().map_or_else(|| kept.to_string(), Into::into);
        return Err(format!("Dyno would make {kept} of it. Choose another value."));
    }
    // The three arrangements have editors of their own, and are not made anew from their text.
    *settings = Settings {
        dashboard: settings.dashboard.clone(),
        dashboard_v1: settings.dashboard_v1.clone(),
        menu_bar: settings.menu_bar.clone(),
        popover: settings.popover.clone(),
        ..new
    };
    Ok(())
}

#[cfg(test)]
#[path = "table_tests.rs"]
mod tests;
