use super::art::{flash_chips, module, processor, socket, Art, Rect, COLORS};
use super::chip::{apple, apple_package, cells, is_apple, soldered, split, Apple, Tier};
use super::model::{by_name, cell, channel, cores, drive, facts, kind_and_speed, maker, others, slots, speed, tags, Drive, Slot};
use crate::app::tests::Stage;
use crate::pages::parts::Tone;
use crate::pages::words::Short;
use dyno_core::inventory::{memory_hints, CpuInfo, FormFactor, Hint, HintKind, MemoryArray, MemoryKind, MemoryLayout, MemoryModule};
use dyno_core::metrics::{DiskSample, Reading};
use dyno_core::read_via::{NextStep, ReadVia};
use dyno_core::time::Timestamp;
use dyno_platform::fake::quiet_sample;
use gpui::number::Region;
use gpui::theme::Scheme;
use gpui::TestAppContext;
use std::cmp::Ordering;

const GIB: u64 = 1 << 30;

fn british() -> Region {
    Region::new("en-GB").unwrap()
}

fn stick(slot: &str, gib: u64) -> MemoryModule {
    MemoryModule {
        slot: slot.into(),
        bank: None,
        capacity_bytes: gib * GIB,
        speed_mts: Some(3200),
        configured_speed_mts: Some(3200),
        kind: MemoryKind::Ddr4,
        form_factor: FormFactor::Dimm,
        manufacturer: Some("Example".into()),
        part_number: Some("EX-16".into()),
    }
}

fn board(slots: u32, modules: Vec<MemoryModule>) -> MemoryArray {
    MemoryArray {
        slots,
        max_capacity_bytes: None,
        modules,
    }
}

#[test]
fn the_name_of_a_slot_tells_its_channel() {
    for (name, is) in [
        ("DIMM_A1", Some('A')),
        ("dimm_b2", Some('B')),
        ("ChannelA-DIMM0", Some('A')),
        ("Channel B DIMM 1", Some('B')),
        ("SODIMM A", Some('A')),
        ("DIMM 1", None),
        ("BANK 0", None),
        ("DIMM_Z1", None),
        ("", None),
        ("Steckplatz ö1", None),
    ] {
        assert_eq!(channel(name), is, "{name:?}");
    }
}

#[test]
fn the_slots_that_the_system_leaves_out_get_the_names_that_follow() {
    for (names, total, are) in [
        (&["DIMM_A2"][..], 4, &["DIMM_A1", "DIMM_B1", "DIMM_B2"][..]),
        (&["DIMM_A1", "DIMM_B1"], 4, &["DIMM_A2", "DIMM_B2"]),
        (&["DIMM_A1"], 2, &["DIMM_B1"]),
        (&["dimm_a0"], 2, &["dimm_b0"]),
        (&["SODIMM A"], 2, &["SODIMM B"]),
        (&["DIMM_A1", "SLOT_B1"], 4, &[]),
        (&["P0"], 2, &[]),
        (&["DIMM_A1"], 1, &[]),
        (&[], 4, &[]),
        // A number that no board has.
        (&["DIMM_A4000000000"], 2, &["DIMM_A1"]),
    ] {
        assert_eq!(others(names, total), are, "{names:?} of {total}");
    }
}

#[test]
fn ten_stands_behind_two() {
    assert_eq!(by_name("DIMM_A2", "DIMM_A10"), Ordering::Less);
    assert_eq!(by_name("DIMM_A10", "DIMM_B1"), Ordering::Less);
    assert_eq!(by_name("dimm_a1", "DIMM_A1"), Ordering::Equal);
}

/// The hint names the free slot, both channels stand together, and the pair that works together is marked.
#[test]
fn modules_stand_in_their_slots() {
    let array = board(4, vec![stick("DIMM_B2", 16), stick("DIMM_A2", 16)]);
    let two = slots(&array, &memory_hints(&array));
    let names: Vec<_> = two.0.iter().map(|s| (s.name.as_str(), s.module.is_some(), s.paired)).collect();
    let are = [
        ("DIMM_A1", false, false),
        ("DIMM_A2", true, true),
        ("DIMM_B1", false, false),
        ("DIMM_B2", true, true),
    ];
    assert_eq!(names, are);
    assert_eq!((two.filled(), two.free(), two.groups().count()), (2, 2, 2));

    let array = board(2, vec![stick("DIMM_A1", 16)]);
    let one = slots(&array, &memory_hints(&array));
    assert_eq!(one.0[1].name, "DIMM_B1");
    assert_eq!(
        tags(&one.0[1]),
        [("Suggested slot", Tone::Info)],
        "the slot that the agent suggests"
    );

    // Without letters nothing is moved, and the free ones are numbered.
    let array = board(3, vec![stick("P1", 8)]);
    let plain = slots(&array, &[]);
    let names: Vec<_> = plain.0.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["P1", "Slot 1", "Slot 2"]);
    assert_eq!(slots(&board(0, Vec::new()), &[]).0.len(), 0);

    // The agent says that they work together, but no name tells a channel: then the like neighbours are a pair. A board that doesn't
    // tell its slots has those of its modules.
    let array = board(0, vec![stick("P1", 8), stick("P2", 16), stick("P3", 16)]);
    let together = Hint {
        kind: HintKind::MultiChannel,
        message: String::new(),
        slot: None,
    };
    let pairs: Vec<_> = slots(&array, &[together]).0.iter().map(|s| (s.name.clone(), s.paired)).collect();
    assert_eq!(pairs, [("P1".into(), false), ("P2".into(), true), ("P3".into(), true)]);
}

#[test]
fn the_words_of_a_module() {
    let with = |rated, runs| MemoryModule {
        speed_mts: rated,
        configured_speed_mts: runs,
        ..stick("A", 16)
    };
    for (rated, runs, says, short) in [
        (Some(3200), Some(3200), Some("3200 MT/s"), "DDR4-3200"),
        (Some(3200), Some(2666), Some("3200 → 2666 MT/s"), "DDR4-2666"),
        (Some(3200), None, Some("3200 MT/s"), "DDR4-3200"),
        (None, Some(2666), Some("2666 MT/s"), "DDR4-2666"),
        (Some(0), Some(0), None, "DDR4"),
        (None, None, None, "DDR4"),
    ] {
        let m = with(rated, runs);
        assert_eq!((speed(&m).as_deref(), kind_and_speed(&m).as_str()), (says, short));
    }
    let nameless = MemoryModule {
        manufacturer: None,
        part_number: None,
        ..stick("A", 16)
    };
    assert_eq!(
        (maker(&stick("A", 16)).as_str(), maker(&nameless).as_str()),
        ("Example · EX-16", "Maker unknown")
    );
    let array = board(2, vec![stick("DIMM_A1", 16)]);
    let all = slots(&array, &[]);
    let filled = facts(&all.0[0], &british()).replace('\u{a0}', " ");
    assert_eq!(
        filled,
        "DIMM_A1\nSize: 16 GB\nType: DDR4 DIMM\nRated speed: 3200 MT/s\nRunning at: 3200 MT/s\nMaker: Example\nPart number: EX-16"
    );
    assert_eq!(facts(&all.0[1], &british()), "DIMM_B1\nNothing is installed in this slot.");
}

/// What the system doesn't say is left out, and nothing says "0 cores".
#[test]
fn cores_that_are_not_known_are_left_out() {
    let cpu = |physical_cores, logical_cores, frequency_mhz| CpuInfo {
        name: "Example".into(),
        physical_cores,
        logical_cores,
        frequency_mhz,
    };
    for (cpu, says) in [
        (cpu(Some(8), 16, Some(3420)), "8 physical, 16 logical cores · 3.42 GHz"),
        (cpu(None, 1, None), "1 logical core"),
        (cpu(Some(4), 0, None), "4 physical cores"),
        (cpu(None, 0, None), ""),
    ] {
        assert_eq!(cores(&cpu, &british()).replace('\u{a0}', " "), says);
        let named = super::model::processor(&Reading::Available(cpu), &british());
        assert_eq!((named.0.as_str(), named.1.replace('\u{a0}', " ").as_str()), ("Example", says));
    }
    let unread = super::model::processor(&Reading::unavailable("It was refused."), &british());
    assert_eq!(unread, ("Not known".into(), "It was refused.".into()));
}

#[test]
fn a_drive_looks_like_what_its_name_says() {
    for (name, removable, is) in [
        ("APPLE SSD AP1024Z", false, Drive::Soldered),
        ("Samsung SSD 990 PRO 2TB", false, Drive::Nvme),
        ("Samsung SSD 980PRO", false, Drive::Nvme),
        ("WDC PC SN730", false, Drive::Nvme),
        ("WD_BLACK SN850X", false, Drive::Sata),
        ("KINGSTON NVMe", false, Drive::Nvme),
        ("Samsung SSD 860 PRO", false, Drive::Sata),
        ("Pineapple Disk", false, Drive::Sata),
        ("Samsung SSD 990 PRO 2TB", true, Drive::Removable),
        ("", false, Drive::Sata),
    ] {
        assert_eq!(drive(name, removable), is, "{name:?}");
    }
}

/// The key of a module stands where the real one has it, and nothing is drawn over it.
#[test]
fn a_module_is_drawn_after_its_kind() {
    for (kind, small, notch, pmic) in [
        (MemoryKind::Ddr3, false, 160.0, false),
        (MemoryKind::Ddr4, false, 184.0, false),
        (MemoryKind::Ddr5, false, 140.0, true),
        (MemoryKind::Ddr4, true, 75.0, false),
        (MemoryKind::Ddr5, true, 61.0, true),
        (MemoryKind::Unknown, false, 184.0, false),
    ] {
        let m = module(kind, small, 16 * GIB);
        assert_eq!((m.notch.x, m.pmic.is_some()), (notch, pmic), "{kind:?}");
        assert_eq!(m.chips.len(), if small { 4 } else { 8 }, "{kind:?}");
        assert!(
            m.chips.iter().all(|c| c.w > 8.0 && c.x > 0.0 && c.x + c.w < m.width),
            "{:?}",
            m.chips
        );
        assert!(m.chips.windows(2).all(|c| c[0].x + c[0].w < c[1].x), "no chip stands on another");
        assert!(m.passives.iter().all(|x| (x - m.notch.x).abs() > m.notch.w));
    }
    assert_eq!(module(MemoryKind::Ddr4, true, 32 * GIB).chips.len(), 8);
    let wide = |small| module(MemoryKind::Ddr4, small, 16 * GIB).width;
    assert_eq!((wide(true), wide(false)), (204.0, 400.0), "a laptop's module is about half as wide");
    assert_eq!([256 * GIB, 1000 * GIB, 4000 * GIB].map(flash_chips), [1, 2, 3]);
}

#[test]
fn an_apple_chip_is_known_by_its_name() {
    let is = |generation, tier| Some(Apple { generation, tier });
    for (name, chip, cores, are) in [
        ("Apple M1", is(1, Tier::Base), 8, Some((4, 4))),
        ("Apple M4", is(4, Tier::Base), 10, Some((4, 6))),
        ("Apple M3 Pro", is(3, Tier::Pro), 12, Some((6, 6))),
        ("Apple M1 Max", is(1, Tier::Max), 10, Some((8, 2))),
        ("Apple M2 Ultra", is(2, Tier::Ultra), 24, Some((16, 8))),
        // A newer one than these rules, with cores that don't fit.
        ("Apple M9", is(9, Tier::Base), 4, None),
        ("Apple", None, 8, None),
        ("Apple Mx", None, 8, None),
        ("Example Core 7", None, 8, None),
    ] {
        assert_eq!((apple(name), split(apple(name), cores)), (chip, are), "{name}");
        assert_eq!(is_apple(name), name.starts_with("Apple"));
    }
}

/// Not known is "?" with its reason; in a free slot there is no maker, and that is another sign.
#[test]
fn a_cell_tells_not_known_from_there_is_none() {
    let of = |module| Slot {
        name: "DIMM_A1".into(),
        channel: None,
        module,
        hint: None,
        paired: false,
    };
    let untold = MemoryModule {
        kind: MemoryKind::Unknown,
        speed_mts: None,
        configured_speed_mts: None,
        manufacturer: None,
        part_number: None,
        ..stick("DIMM_A1", 16)
    };
    for (column, told, unknown, free) in [
        ("slot", "DIMM_A1", None, Some("DIMM_A1")),
        ("size", "16 GB", None, Some("Empty")),
        (
            "type",
            "DDR4",
            Some("The computer doesn't tell of which type this module is."),
            None,
        ),
        (
            "speed",
            "DDR4-3200",
            Some("The computer doesn't tell how fast this module runs."),
            None,
        ),
        ("maker", "Example", Some("The computer doesn't tell who made this module."), None),
        (
            "part",
            "EX-16",
            Some("The computer doesn't tell the part number of this module."),
            None,
        ),
    ] {
        let cell = |module| cell(&of(module), column, &british());
        assert_eq!(cell(Some(stick("DIMM_A1", 16))).text().replace('\u{a0}', " "), told);
        match unknown {
            Some(why) => assert_eq!(cell(Some(untold.clone())), Short::NotKnown(why.into())),
            None => assert!(matches!(cell(Some(untold.clone())), Short::Says(_)), "{column}"),
        }
        assert_eq!(
            cell(None),
            free.map_or(Short::Nothing, |words| Short::Says(words.into())),
            "{column}"
        );
    }
}

#[test]
fn cells_stay_in_their_part() {
    let part = Rect::new(10.0, 10.0, 80.0, 30.0);
    for count in [0, 1, 7, 32, 128] {
        let all = cells(part, count);
        assert_eq!(all.len(), count as usize);
        let inside = |c: &Rect| c.x >= part.x && c.y >= part.y && c.x + c.w <= part.x + part.w && c.y + c.h <= part.y + part.h;
        assert!(all.iter().all(inside), "{count}: {all:?}");
    }
    assert_eq!(cells(Rect::new(0.0, 0.0, 4.0, 4.0), 5), [], "no room");
}

fn legend(package: &super::chip::Package) -> Vec<String> {
    package.legend.iter().map(|(_, name, about)| format!("{name}: {about}")).collect()
}

#[test]
fn the_legend_says_what_the_drawing_shows() {
    let package = apple_package("Apple M4 Pro", Some(14), "48 GB", MemoryKind::Lpddr5);
    assert_eq!(
        legend(&package),
        [
            "CPU: 14 cores: 10 performance, 4 efficiency",
            "GPU: Graphics, on the same die",
            "Neural Engine: Machine-learning accelerator",
            "Unified memory: 48 GB LPDDR5 in 2 packages",
        ]
    );
    let untold = apple_package("Apple M4 Pro", None, "48 GB", MemoryKind::Lpddr5);
    assert_eq!(legend(&untold)[0], "CPU: The number of cores is not known");
    for (gib, packages) in [(4, 2), (16, 4), (32, 8), (256, 8)] {
        let says = legend(&soldered(gib * GIB, "x", MemoryKind::Lpddr5));
        assert_eq!(says[1], format!("Memory: x LPDDR5 in {packages} packages, soldered"));
    }
}

/// Every drawing is an SVG that the renderer reads, with a colour for each name in its style, and it isn't empty.
#[test]
fn every_drawing_can_be_shown() {
    let of = |name: &str, cores| apple_package(name, Some(cores), "1", MemoryKind::Lpddr5).art;
    let mut all: Vec<Art> = vec![processor(), soldered(16 * GIB, "1", MemoryKind::Lpddr5).art];
    all.extend(["Apple M4", "Apple M4 Pro", "Apple M4 Max", "Apple M3 Ultra", "Apple"].map(|name| of(name, 12)));
    all.extend([Drive::Nvme, Drive::Sata, Drive::Soldered, Drive::Removable].map(|kind| super::art::drive(kind, 4000 * GIB)));
    for (kind, small) in [(MemoryKind::Ddr5, false), (MemoryKind::Ddr4, true)] {
        let m = module(kind, small, 16 * GIB);
        all.extend([socket(&m, true), socket(&m, false)]);
    }
    for art in &all {
        for scheme in [Scheme::Dark, Scheme::Light] {
            let svg = art.svg(scheme, 1.0);
            assert!(!svg.contains('$'), "a colour without a value: {svg}");
            assert!(!svg.contains("NaN") && !svg.contains("inf"), "{svg}");
            let (open, shut) = (svg.matches("<g ").count(), svg.matches("</g>").count());
            assert_eq!(open, shut);
        }
        assert!(art.inside.len() > 200);
    }
    assert!(COLORS.iter().all(|(_, light, dark)| light.len() == 7 && dark.len() == 7));
}

/// The stand-in computer tells only how much memory it has: the page says that, and why there is no more.
#[gpui::test]
fn the_page_tells_what_the_agent_found(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let main = stage.main();
    main.click("inventory");
    stage.until("the inventory came", || main.shows("Processor and storage"));
    let why = "Dyno could not read the individual modules: The fake machine has no memory slot table.";
    assert!(main.shows(why), "the reason of the agent");
    assert!(!main.shows("Free slots: 0"), "nothing is said of slots that nobody could read");
}

/// A drive that is pulled out is not installed any more when the page is opened again.
#[gpui::test]
fn the_drives_are_those_of_now(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let with = |names: &[&str]| {
        let mut sample = quiet_sample(Timestamp(jiff::Timestamp::now().as_millisecond()));
        let at = sample.at;
        let drive = |name: &&str| DiskSample {
            read_at: at,
            id: format!("/Volumes/{name}"),
            name: (*name).into(),
            mount: format!("/Volumes/{name}"),
            total: 64 * GIB,
            free: GIB,
            removable: true,
        };
        sample.disks = names.iter().map(drive).collect();
        stage.agent.fake.push_sample(sample);
        let shared = stage.agent.shared();
        stage.until("the agent sees them", || {
            let core = dyno_agent::agent::lock(&shared.core);
            core.recent
                .back()
                .is_some_and(|s| s.disks.iter().map(|d| d.name.as_str()).eq(names.iter().copied()))
        });
    };
    let main = stage.main();
    with(&["Made-up stick"]);
    main.click("inventory");
    stage.until("it is there", || main.shows("Made-up stick"));
    with(&["Made-up card"]);
    main.click("lifespan").click("inventory");
    stage.until("the other is there", || main.shows("Made-up card"));
    assert!(!main.shows("Made-up stick"));
}

fn a_cpu(name: &str) -> CpuInfo {
    CpuInfo {
        name: name.into(),
        physical_cores: Some(14),
        logical_cores: 14,
        frequency_mhz: None,
    }
}

/// The board is shown as a drawing or as a table, with its numbers, and the page says who read it.
#[gpui::test]
fn a_board_is_shown_as_slots_or_as_a_table(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let shared = stage.agent.shared();
    let has = |array: MemoryArray, via: ReadVia| dyno_agent::inventory::has(&shared, a_cpu("Example"), MemoryLayout::Slots(array), via);
    let main = stage.main();
    has(board(4, vec![stick("DIMM_A2", 16), stick("DIMM_B2", 16)]), ReadVia::Helper);
    main.click("inventory");
    stage.until("the slots came", || main.shows("Slots in use: 2 of 4"));
    assert!(main.shows("inventory-source-helper") && main.shows("Free slots: 2") && main.shows("slot DIMM_A2"));
    main.click("inventory-table");
    assert!(main.shows("row-0") && !main.shows("slot DIMM_A2"));
    main.click("inventory-slots");
    assert!(main.shows("slot DIMM_A2"));

    // Without the helper the page says what is missing, and the button leads to the place where it is turned on.
    let why = "The made-up slots need the helper.";
    let next = NextStep::OpenSettings("helper".into());
    has(
        board(0, vec![stick("DIMM_A2", 16)]),
        ReadVia::NeedsHelper { reason: why.into(), next },
    );
    main.click("lifespan").click("inventory");
    stage.until("the reason came", || main.shows(why));
    assert!(main.shows("Slots in use: 1 of 1") && main.shows("inventory-source-step"));
}

/// Soldered memory has no slots and no table, and an agent that is gone leaves a reason and a way to ask again.
#[gpui::test]
fn soldered_memory_is_part_of_the_chip(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let shared = stage.agent.shared();
    let layout = MemoryLayout::unified(48 * GIB, MemoryKind::Lpddr5, None);
    let hint = layout.hints()[0].message.clone();
    dyno_agent::inventory::has(&shared, a_cpu("Apple M4 Pro"), layout, ReadVia::Local);
    let main = stage.main();
    main.click("inventory");
    stage.until("the chip came", || main.shows("Unified memory"));
    assert!(main.shows(&hint) && !main.shows("inventory-table"));
    stage.link().quit();
    main.click("lifespan").click("inventory");
    stage.until("it can be asked again", || main.shows("inventory-again"));
}
