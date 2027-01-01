//! The memory slots as they are drawn, and the words beside the drawings.

use crate::pages::parts::Tone;
use crate::pages::words::{count, frequency, memory, Short};
use dyno_core::inventory::{CpuInfo, FormFactor, Hint, HintKind, MemoryArray, MemoryKind, MemoryModule};
use dyno_core::metrics::Reading;
use gpui::number::Region;
use std::cmp::Ordering;

/// One slot: what it is called, and what is in it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Slot {
    pub name: String,
    /// "A" for "DIMM_A1" and for "ChannelA-DIMM0".
    pub channel: Option<char>,
    pub module: Option<MemoryModule>,
    /// What the agent says about this slot.
    pub hint: Option<Hint>,
    /// It is half of a pair that works together.
    pub paired: bool,
}

/// The slots in the order in which they are drawn.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Slots(pub Vec<Slot>);

impl Slots {
    pub fn filled(&self) -> usize {
        self.0.iter().filter(|s| s.module.is_some()).count()
    }

    pub fn free(&self) -> usize {
        self.0.len() - self.filled()
    }

    /// The slots that stand below each other and belong to one channel.
    pub fn groups(&self) -> impl Iterator<Item = &[Slot]> {
        self.0.chunk_by(|a, b| a.channel == b.channel)
    }
}

/// The letter from A to H that this text is, as a capital one.
fn letter(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let first = chars.next()?.to_ascii_uppercase();
    (chars.next().is_none() && ('A'..='H').contains(&first)).then_some(first)
}

/// The channel that the name of a slot tells.
pub(super) fn channel(name: &str) -> Option<char> {
    let small = name.to_ascii_lowercase();
    if let Some((_, after)) = small.split_once("channel") {
        let after = after.trim_start_matches([' ', '_', '-']);
        let word = after.split(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or_default();
        if let Some(found) = letter(word) {
            return Some(found);
        }
    }
    let body = small.trim_end_matches(|c: char| c.is_ascii_digit());
    let last = body.char_indices().next_back()?.0;
    let (before, end) = body.split_at(last);
    // The letter doesn't end a word, such as "bank".
    let alone = !before.ends_with(|c: char| c.is_ascii_alphabetic());
    letter(end).filter(|_| alone)
}

/// "DIMM_A1" is ("DIMM_", 'A', 1).
fn numbered(name: &str) -> Option<(&str, char, usize)> {
    let body = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let number = name[body.len()..].parse().ok()?;
    let last = body.char_indices().next_back()?.0;
    let (before, end) = body.split_at(last);
    letter(end)?;
    Some((before, end.chars().next()?, number))
}

/// "SODIMM A" is ("SODIMM ", 'A').
fn lettered(name: &str) -> Option<(&str, char)> {
    let last = name.char_indices().next_back()?.0;
    let (before, end) = name.split_at(last);
    letter(end)?;
    before.ends_with([' ', '\t', '_', '-']).then_some((before, end.chars().next()?))
}

/// Names for the slots that the system didn't list, because it lists only those with a module: beside "DIMM_A1" and "DIMM_A2" on a board
/// with four slots, the others are "DIMM_B1" and "DIMM_B2". None when the names have no such order.
pub(super) fn others(names: &[&str], total: usize) -> Vec<String> {
    let missing = total.saturating_sub(names.len());
    let taken = |name: &String| names.iter().any(|n| n.eq_ignore_ascii_case(name));
    let same = |prefix: &str, first: &str| prefix.eq_ignore_ascii_case(first);
    if let Some(all) = names.iter().map(|n| numbered(n)).collect::<Option<Vec<_>>>() {
        let Some(&(prefix, first, _)) = all.first() else {
            return Vec::new();
        };
        if all.iter().all(|(p, ..)| same(p, prefix)) {
            let numbers = || all.iter().map(|(_, _, n)| *n);
            let base = usize::from(numbers().min() != Some(0));
            let most = numbers().max().unwrap_or(0).min(total);
            let each = (most + 1).saturating_sub(base).max(if total >= 4 { 2 } else { 1 });
            let letters = ('A'..='H').take(total.div_ceil(each));
            let name = |c: char, n: usize| {
                let c = if first.is_ascii_uppercase() { c } else { c.to_ascii_lowercase() };
                format!("{prefix}{c}{}", base + n)
            };
            let names = letters.flat_map(|c| (0..each).map(move |n| (c, n))).map(|(c, n)| name(c, n));
            return names.filter(|n| !taken(n)).take(missing).collect();
        }
    }
    if let Some(all) = names.iter().map(|n| lettered(n)).collect::<Option<Vec<_>>>() {
        if let Some(&(prefix, _)) = all.first() {
            if all.iter().all(|(p, _)| same(p, prefix)) {
                let names = ('A'..='H').take(total).map(|c| format!("{prefix}{c}"));
                return names.filter(|n| !taken(n)).take(missing).collect();
            }
        }
    }
    Vec::new()
}

/// "DIMM_A2" stands before "DIMM_A10".
pub(super) fn by_name(a: &str, b: &str) -> Ordering {
    let parts = |name: &str| -> Vec<(u64, String)> {
        name.to_lowercase()
            .as_bytes()
            .chunk_by(|a, b| a.is_ascii_digit() == b.is_ascii_digit())
            .map(|part| {
                let part = String::from_utf8_lossy(part).into_owned();
                // A text, and a number beyond all counting, stands behind the numbers.
                (part.parse().unwrap_or(u64::MAX), part)
            })
            .collect()
    };
    parts(a).cmp(&parts(b))
}

fn alike(a: &Slot, b: &Slot) -> bool {
    match (&a.module, &b.module) {
        (Some(a), Some(b)) => a.capacity_bytes == b.capacity_bytes && a.kind == b.kind,
        _ => false,
    }
}

/// Two channels work together: the first slot of A with the first one of B. Without channels it is the neighbours.
fn pair(slots: &mut [Slot]) {
    let mut pairs = Vec::new();
    if slots.iter().all(|s| s.channel.is_some()) {
        let mut at = 0;
        let lanes: Vec<_> = slots
            .chunk_by(|a, b| a.channel == b.channel)
            .map(|lane| {
                at += lane.len();
                at - lane.len()..at
            })
            .collect();
        for two in lanes.as_chunks::<2>().0 {
            let both = two[0].clone().zip(two[1].clone());
            pairs.extend(both.filter(|(a, b)| alike(&slots[*a], &slots[*b])));
        }
    }
    if pairs.is_empty() {
        let mut n = 0;
        while n + 1 < slots.len() {
            let found = alike(&slots[n], &slots[n + 1]);
            if found {
                pairs.push((n, n + 1));
            }
            n += if found { 2 } else { 1 };
        }
    }
    for n in pairs.into_iter().flat_map(|(a, b)| [a, b]) {
        slots[n].paired = true;
    }
}

/// The modules in their slots, and the free slots up to what the board has. A free slot takes the name that a hint of the agent gives, else
/// one that continues the others, else "Slot 1".
pub(super) fn slots(array: &MemoryArray, hints: &[Hint]) -> Slots {
    let total = array.modules.len().max(array.slots as usize);
    let names: Vec<&str> = array.modules.iter().map(|m| m.slot.as_str()).collect();
    let mut guesses = others(&names, total).into_iter();
    let mut draft: Vec<(String, Option<&MemoryModule>)> = array.modules.iter().map(|m| (m.slot.clone(), Some(m))).collect();
    let mut hinted = hints.iter().filter_map(|h| h.slot.clone());
    let mut plain = (1..).map(|n| format!("Slot {n}"));
    while draft.len() < total {
        let unused = |name: &String| draft.iter().all(|(n, _)| n != name);
        let name = hinted.by_ref().find(unused).or_else(|| guesses.by_ref().find(unused));
        let Some(name) = name.or_else(|| plain.by_ref().find(unused)) else {
            break;
        };
        draft.push((name, None));
    }
    if draft.iter().all(|(name, _)| channel(name).is_some()) {
        draft.sort_by(|a, b| by_name(&a.0, &b.0));
    }
    let slot = |(name, module): (String, Option<&MemoryModule>)| Slot {
        channel: channel(&name),
        module: module.cloned(),
        hint: hints.iter().find(|h| h.slot.as_ref() == Some(&name)).cloned(),
        paired: false,
        name,
    };
    let mut slots: Vec<Slot> = draft.into_iter().map(slot).collect();
    if hints.iter().any(|h| h.kind == HintKind::MultiChannel) {
        pair(&mut slots);
    }
    Slots(slots)
}

/// "3200 → 2666 MT/s" when it runs slower than it could.
pub(super) fn speed(m: &MemoryModule) -> Option<String> {
    let known = |mts: Option<u32>| mts.filter(|n| *n > 0);
    match (known(m.speed_mts), known(m.configured_speed_mts)) {
        (Some(rated), Some(runs)) if rated != runs => Some(format!("{rated} → {runs} MT/s")),
        (rated, runs) => runs.or(rated).map(|n| format!("{n} MT/s")),
    }
}

/// "DDR4-3200", the speed at which it runs.
pub(super) fn kind_and_speed(m: &MemoryModule) -> String {
    let kind = m.kind.label();
    m.running_mts()
        .filter(|n| *n > 0)
        .map_or_else(|| kind.to_owned(), |mts| format!("{kind}-{mts}"))
}

/// A cell of the table of the modules.
pub(super) fn cell(slot: &Slot, column: &str, region: &Region) -> Short {
    let Some(m) = &slot.module else {
        return match column {
            "slot" => Short::Says(slot.name.clone().into()),
            "size" => Short::Says("Empty".into()),
            // Nothing is in this slot, so there is no type, no speed and no maker.
            _ => Short::Nothing,
        };
    };
    match column {
        "slot" => Short::Says(slot.name.clone().into()),
        "size" => Short::Says(memory(m.capacity_bytes, region).into()),
        "type" => Short::or(
            (m.kind != MemoryKind::Unknown).then(|| m.kind.label()),
            "The computer doesn't tell of which type this module is.",
        ),
        "speed" => Short::or(
            m.running_mts().filter(|n| *n > 0).map(|_| kind_and_speed(m)),
            "The computer doesn't tell how fast this module runs.",
        ),
        "maker" => Short::or(m.manufacturer.clone(), "The computer doesn't tell who made this module."),
        _ => Short::or(m.part_number.clone(), "The computer doesn't tell the part number of this module."),
    }
}

/// "Kingston · KVR32N22D8/16".
pub(super) fn maker(m: &MemoryModule) -> String {
    let known: Vec<&str> = [&m.manufacturer, &m.part_number]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect();
    if known.is_empty() {
        "Maker unknown".into()
    } else {
        known.join(" · ")
    }
}

/// The short words on a slot.
pub(super) fn tags(slot: &Slot) -> Vec<(&'static str, Tone)> {
    let hint = slot.hint.as_ref().and_then(|h| match h.kind {
        HintKind::MismatchedSize => Some(("Size mismatch", Tone::Warning)),
        HintKind::MismatchedSpeed => Some(("Speed mismatch", Tone::Warning)),
        HintKind::BelowRated => Some(("Below rated speed", Tone::Warning)),
        // A hint stands on a slot only when the agent names that slot.
        HintKind::SingleChannel | HintKind::FreeSlots => Some(("Suggested slot", Tone::Info)),
        HintKind::MultiChannel | HintKind::MaxCapacity | HintKind::NotUpgradeable | HintKind::Unknown => None,
    });
    hint.into_iter()
        .chain(slot.paired.then_some(("Dual channel", Tone::Good)))
        .collect()
}

/// All that is known about a slot, one fact in each line.
pub(super) fn facts(slot: &Slot, region: &Region) -> String {
    let mut lines = vec![slot.name.clone()];
    match &slot.module {
        Some(m) => {
            let form = if m.form_factor == FormFactor::SoDimm { "SO-DIMM" } else { "DIMM" };
            let mts = |n: Option<u32>| n.filter(|n| *n > 0).map_or_else(|| "Unknown".to_owned(), |n| format!("{n} MT/s"));
            let or = |text: &Option<String>| text.clone().unwrap_or_else(|| "Unknown".into());
            lines.extend([
                format!("Size: {}", memory(m.capacity_bytes, region)),
                format!("Type: {} {form}", m.kind.label()),
                format!("Rated speed: {}", mts(m.speed_mts)),
                format!("Running at: {}", mts(m.configured_speed_mts)),
                format!("Maker: {}", or(&m.manufacturer)),
                format!("Part number: {}", or(&m.part_number)),
            ]);
        }
        None => lines.push("Nothing is installed in this slot.".into()),
    }
    lines.extend(slot.hint.as_ref().map(|h| h.message.clone()));
    lines.join("\n")
}

/// What a hint of the agent is.
pub(super) fn hint_tone(kind: HintKind) -> Tone {
    match kind {
        HintKind::MismatchedSpeed | HintKind::BelowRated | HintKind::MismatchedSize => Tone::Warning,
        HintKind::MultiChannel => Tone::Good,
        HintKind::SingleChannel | HintKind::FreeSlots | HintKind::MaxCapacity | HintKind::NotUpgradeable | HintKind::Unknown => Tone::Info,
    }
}

/// "8 physical, 16 logical cores · 3.42 GHz". What the system doesn't say is left out.
pub(super) fn cores(cpu: &CpuInfo, region: &Region) -> String {
    let cores = match (cpu.physical_cores, cpu.logical_cores) {
        (None, 0) => None,
        (None, n) => Some(count(n.into(), "logical core", "logical cores", region)),
        (Some(n), 0) => Some(count(n.into(), "physical core", "physical cores", region)),
        (Some(physical), logical) => {
            let whole = |n: u32| region.number(n.into(), 0);
            Some(format!("{} physical, {} logical cores", whole(physical), whole(logical)))
        }
    };
    let speed = cpu.frequency_mhz.map(|mhz| frequency(mhz, region));
    [cores, speed].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// The name of the processor and what is known of it, or why it isn't known.
pub(super) fn processor(cpu: &Reading<CpuInfo>, region: &Region) -> (String, String) {
    match cpu {
        Reading::Available(cpu) => (cpu.name.clone(), cores(cpu, region)),
        Reading::Unavailable(why) => ("Not known".into(), why.clone()),
    }
}

/// What a drive looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::pages) enum Drive {
    /// A stick of flash on the board, as in most computers of today.
    Nvme,
    /// A 2.5" drive.
    Sata,
    /// Apple's flash, which is part of the board.
    Soldered,
    Removable,
}

/// From what the system calls it. It is only a picture; no fact stands on it.
pub(super) fn drive(name: &str, removable: bool) -> Drive {
    if removable {
        return Drive::Removable;
    }
    let small = name.to_lowercase();
    let words: Vec<&str> = small.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    if words.contains(&"apple") {
        return Drive::Soldered;
    }
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let series = |word: &str| word.strip_prefix("sn").is_some_and(|n| n.len() == 3 && digits(n));
    let pro = |n: &str| n.len() == 3 && digits(n) && n >= "950";
    let known = ["nvme", "m.2", "pcie"].iter().any(|part| small.contains(part))
        || words
            .iter()
            .any(|w| w.starts_with("pm9") || series(w) || w.strip_suffix("pro").is_some_and(pro))
        || words
            .windows(2)
            .any(|w| (w[1] == "pro" && pro(w[0])) || (w[0] == "pc" && w[1].starts_with("sn")));
    if known {
        Drive::Nvme
    } else {
        Drive::Sata
    }
}
