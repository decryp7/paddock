//! Objects: new ones, live ones, what holds them, what .NET moved, and its collections. The numbers are those that `tests/samples/Memory.cs` plants.
//!
//! The sizes are .NET's own rules, written down by hand. An object has a word in front and a word for its type, and it has at least three words in
//! all; a list and a text also have their length. So `new Slot[8]` takes 3 + 8 words with 64 bits, and 3 + 8 words of half the size with 32.

use crate::judge::{exactly, row};
use crate::runtimes::{group, Cell};
use debrief_exact::settings::{CALLS, FAULT, FOLLOW, MEMORY};

crate::on_each_runtime!(new_objects, live_objects, collections, leaks, holders, fields, followed_objects);

/// A size with 64 and with 32 bits.
fn bytes(cell: &Cell, with_64: u64, with_32: u64) -> u64 {
    if cell.word == 8 {
        with_64
    } else {
        with_32
    }
}

fn new_objects(cell: &Cell) {
    let planted = [
        ("MakeSmall", "Small", 100_000, bytes(cell, 24, 16)),
        ("MakeSmallArrays", "Slot[]", 10_000, bytes(cell, 88, 44)),
        ("MakeStrings", "System.String", 5000, bytes(cell, 48, 36)),
        ("MakeGenInt", "Gen`1<System.Int32>", 20_000, bytes(cell, 24, 12)),
        ("MakeGenStr", "Gen`1<System.String>", 10_000, bytes(cell, 24, 12)),
        ("MakeLoh", "System.Int64[]", 20, bytes(cell, 100_024, 100_012)),
        ("AllocA", "ByA", 1000, bytes(cell, 24, 16)),
        ("AllocB", "ByB", 2000, bytes(cell, 32, 24)),
        ("ThreadWork", "ThreadObj", 100_000, bytes(cell, 24, 16)),
    ];
    let look = |_, broken: &[(&str, &str)]| {
        let all: Vec<_> = [(MEMORY, "allocations"), (CALLS, "stack")].iter().chain(broken).copied().collect();
        let r = cell.run("alloc", 0, &all).whole()?;
        let mut rows: Vec<_> = planted
            .iter()
            .map(|&(by, class, count, size)| {
                let by = format!("Memory.{by}(System.Int32)");
                let sum = r.allocations.get(&(by.clone(), class.to_string())).copied().unwrap_or_default();
                // .NET itself may make one short text there.
                let more = u64::from(class == "System.String");
                let objects = (count..=count + more).contains(&sum.count);
                let ok = objects && (count * size..=count * size + 64 * (sum.count - count)).contains(&sum.amount);
                row(
                    format!("{class} made by {by}"),
                    format!("{count} objects, {} B", count * size),
                    format!("{} objects, {} B", sum.count, sum.amount),
                    ok,
                )
            })
            .collect();
        rows.push(exactly(
            "the library lost nothing and made something",
            (true, true),
            (r.lost.nothing(), !r.allocations.is_empty()),
        ));
        Ok(rows)
    };
    group("new objects", 0, look, &[("nobody takes them down", 0, &[(FAULT, "allocations")])]);
}

const PICTURES: [(&str, &str); 2] = [(MEMORY, "pictures"), (CALLS, "off")];

fn pictures(cell: &Cell, what: &str, n: u64, broken: &[(&str, &str)], count: usize) -> Result<crate::results::Results, String> {
    let all: Vec<_> = PICTURES.iter().chain(broken).copied().collect();
    let r = cell.run(what, n, &all).whole()?;
    let refused = r
        .pictures
        .iter()
        .filter(|p| p.record.answer < 0 || p.summary.missing > 0 || p.summary.types.len() as u64 != p.summary.types_in_all)
        .count();
    if r.pictures.len() == count && refused == 0 {
        Ok(r)
    } else {
        Err(format!("{} of {count} pictures, {refused} of them not whole", r.pictures.len()))
    }
}

fn live_objects(cell: &Cell) {
    // One Small more: the last one of the rubbish is still held. .NET may keep a few short lists of Int64 of its own.
    let planted = [
        ("Small", 50_001, bytes(cell, 24, 16), 0, 0),
        ("Slot[]", 1000, bytes(cell, 88, 44), 0, 0),
        ("Gen`1<System.Int32>", 10_000, bytes(cell, 24, 12), 0, 0),
        ("Gen`1<System.String>", 5000, bytes(cell, 24, 12), 0, 0),
        ("System.Int64[]", 20, bytes(cell, 100_024, 100_012), 3, 1000),
    ];
    let look = |n, broken: &[(&str, &str)]| {
        let r = pictures(cell, "live", n, broken, 1)?;
        let check = |&(class, count, size, more, more_bytes): &(&str, u64, u64, u64, u64)| {
            let (objects, bytes) = r.alive(0, class);
            let ok = (count..=count + more).contains(&objects) && (count * size..=count * size + more_bytes).contains(&bytes);
            row(
                format!("{class} alive"),
                format!("{count} objects, {} B", count * size),
                format!("{objects} objects, {bytes} B"),
                ok,
            )
        };
        Ok(planted.iter().map(check).collect())
    };
    group("live objects", 0, look, &[("the sample lets them go", 1, &[])]);
}

fn collections(cell: &Cell) {
    let look = |_, broken: &[(&str, &str)]| {
        let all: Vec<_> = [(MEMORY, "collections"), (CALLS, "off")].iter().chain(broken).copied().collect();
        let ran = cell.run("collections", 0, &all);
        let (count, own) = (
            ran.said("collections").unwrap_or("?").to_string(),
            ran.said("own").unwrap_or("?").to_string(),
        );
        let r = ran.whole()?;
        // The sample makes none after it has asked .NET.
        let last = r.collections.last().copied().unwrap_or_default();
        let sizes = last.sizes.map(|s| s.to_string()).join(" ");
        let mut rows = vec![
            exactly("as many as .NET counts itself", count, r.collections.len().to_string()),
            row(
                "the last one was asked for, looked at everything and stopped the program",
                "reason 1, 3 generations, a pause",
                format!("{last:?}"),
                last.reason == 1 && last.generations & 7 == 7 && last.pause >= last.took && last.took > 0,
            ),
        ];
        if own == "none" {
            // .NET Framework doesn't say sizes. Eight lists of 3,000,000 bytes are planted, and .NET has a few large objects of its own.
            let (planted, large) = (8 * bytes(cell, 3_000_024, 3_000_012), last.sizes[3]);
            rows.push(row(
                "large objects after the last one",
                format!("{planted} B, at most 200000 more"),
                large,
                (planted..=planted + 200_000).contains(&large),
            ));
        } else {
            rows.push(exactly(
                "number and sizes of the last one, as .NET says them itself",
                own,
                format!("{} {sizes}", last.number),
            ));
        }
        Ok(rows)
    };
    group("collections", 0, look, &[("nobody asked for them", 0, &[(MEMORY, "allocations")])]);
}

fn leaks(cell: &Cell) {
    let look = |n, broken: &[(&str, &str)]| {
        let r = pictures(cell, "leaks", n, broken, 12)?;
        let show = |steps: &[Option<i64>]| {
            steps
                .iter()
                .map(|s| s.map_or("?".to_string(), |s| s.to_string()))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let mut rows = Vec::new();
        for (class, each) in [("StaticLeak", 1000), ("EventSub", 500), ("CacheEntry", 300), ("TimerHolder", 50)] {
            let steps = r.growth(class, 5);
            rows.push(row(
                format!("{class} grows"),
                format!("{each} each round"),
                show(&steps),
                steps.len() == 5 && steps.iter().all(|s| *s == Some(each)),
            ));
        }
        for class in ["Churn", "BoundedEntry"] {
            let steps = r.growth(class, 5);
            rows.push(row(
                format!("{class} doesn't grow"),
                "below 10 in one of 5 rounds",
                show(&steps),
                steps.iter().any(|s| s.is_some_and(|s| s < 10)),
            ));
        }
        Ok(rows)
    };
    group(
        "leaks",
        1,
        look,
        &[
            ("nothing leaks", 0, &[]),
            ("twice as much leaks", 2, &[]),
            ("the harmless types leak too", 3, &[]),
        ],
    );
}

fn held(holder: &str, parts: &[&str]) -> bool {
    parts.iter().all(|p| holder.contains(p))
}

fn holders(cell: &Cell) {
    let entries = if cell.runtime == crate::runtimes::Runtime::Modern {
        "_entries"
    } else {
        "entries"
    };
    let in_dictionary = format!("Dictionary`2<System.Int32,CacheEntry>.{entries}");
    let planted: [(&str, Vec<&str>); 3] = [
        ("StaticLeak", vec!["List`1<StaticLeak>._items"]),
        ("EventSub", vec!["System.Action._invocationList", "System.Action._target"]),
        ("CacheEntry", vec![&in_dictionary]),
    ];
    let look = |n, broken: &[(&str, &str)]| {
        let r = pictures(cell, "leaks", n, broken, 12)?;
        let check = |(class, parts): &(&str, Vec<&str>)| {
            let holder = r.holder(class);
            row(format!("what holds {class}"), parts.join(" and "), &holder, held(&holder, parts))
        };
        Ok(planted.iter().map(check).collect())
    };
    group("holders", 1, look, &[("nothing leaks", 0, &[])]);
}

/// A field of the class itself, one of its base class, and a place in a list.
fn fields(cell: &Cell) {
    let look = |n, broken: &[(&str, &str)]| {
        let r = pictures(cell, "fields", n, broken, 1)?;
        let check = |(class, part): (&str, &str)| {
            let holder = r.holder(class);
            row(format!("what holds {class}"), part, &holder, held(&holder, &[part]))
        };
        Ok([
            ("InField", "Holder.Second"),
            ("InBase", "Holder.OfBase"),
            ("InList", "InList[].[2]"),
        ]
        .map(check)
        .to_vec())
    };
    group("fields", 0, look, &[("nothing is held", 1, &[])]);
}

fn followed_objects(cell: &Cell) {
    let look = |n, broken: &[(&str, &str)]| {
        let all: Vec<_> = [(FOLLOW, "Tracked")].iter().chain(broken).copied().collect();
        let r = pictures(cell, "follow", n, &all, 1)?;
        let f = r.pictures[0].record.followed;
        let measured = format!("{} made, {} alive, {} moves, {} not followed", f.made, f.alive, f.moves, f.missing);
        Ok(vec![row(
            "objects are followed while .NET moves them",
            "100000 made, 10000 alive, with moves",
            measured,
            f.made == 100_000 && f.alive == 10_000 && f.moves > 0 && f.missing == 0,
        )])
    };
    group("followed objects", 0, look, &[("moves are not followed", 0, &[(FAULT, "moves")])]);
}
