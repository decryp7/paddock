//! Calls: how often, how they ended, who made them, how long they took. The numbers are those that `tests/samples/Calls.cs` plants.

use crate::judge::{exactly, row, Row};
use crate::runtimes::{group, group_then, Broken, Cell, Runtime};
use debrief_exact::counts::MethodSum;
use debrief_exact::settings::{CALLS, FAULT, MODULES, OUT, PARENT, SMALL, TYPES};

crate::on_each_runtime!(
    basic,
    exceptions,
    threads,
    many_threads,
    tail_calls,
    names,
    recursion,
    async_methods,
    precompiled,
    values,
    time,
    small_methods,
    refusals,
    hard_end,
    cost
);

const NOTHING: &[(&str, &str)] = &[(MODULES, "NoSuchModule.dll")];
/// What calls the sample's methods. `Main` only catches.
const CHOSEN: &str = "Workload.Chosen(System.String[])";

/// Entered, returned, ended by a tail call, unwound.
fn ends(m: MethodSum) -> [u64; 4] {
    [m.entered, m.left, m.tail, m.unwound]
}

fn basic(cell: &Cell) {
    let look = |n, broken: &[(&str, &str)]| {
        let r = cell.run("basic", n, broken).whole()?;
        Ok(vec![
            exactly(
                "A was called a million times",
                [1_000_000, 1_000_000, 0, 0],
                ends(r.method("Workload.A()")),
            ),
            exactly("B was called a thousand times", [1000, 1000, 0, 0], ends(r.method("Workload.B()"))),
            exactly("all calls of A came from Chosen", 1_000_000, r.calls(CHOSEN, "Workload.A()")),
            r.balanced(),
            r.whole(),
            exactly(
                "the process is the one that we started, and ours to count",
                true,
                r.start.process != std::process::id() && r.end.last && !r.methods.is_empty(),
            ),
        ])
    };
    group(
        "basic",
        1_000_000,
        look,
        &[
            ("no module fits", 1_000_000, NOTHING),
            ("no room for callers", 1_000_000, &[(FAULT, "no-callers")]),
            ("the hook hands over a wrong number", 1_000_000, &[(FAULT, "register")]),
        ],
    );
}

fn exceptions(cell: &Cell) {
    let look = |_, broken: &[(&str, &str)]| {
        let r = cell.run("exceptions", 0, broken).whole()?;
        let m = |name: &str| ends(r.method(name));
        Ok(vec![
            exactly("the outer method catches and returns", [1000, 1000, 0, 0], m("Workload.ExOuter()")),
            exactly(
                "the exception goes through the middle one",
                [1000, 0, 0, 1000],
                m("Workload.ExMid()"),
            ),
            exactly("and through the one that throws", [1000, 0, 0, 1000], m("Workload.ExThrower()")),
            exactly(
                "and through ten methods inside each other",
                [1100, 0, 0, 1100],
                m("Workload.Deep(System.Int32)"),
            ),
            exactly(
                "the library counts the exceptions themselves",
                true,
                r.end.exceptions >= 1100 && r.method("Workload.DeepTop()").left == 100,
            ),
            r.balanced(),
            r.whole(),
        ])
    };
    group(
        "exceptions",
        0,
        look,
        &[
            ("exceptions are not followed", 0, &[(FAULT, "exceptions")]),
            ("no module fits", 0, NOTHING),
        ],
    );
}

fn threads(cell: &Cell) {
    let look = |n, broken: &[(&str, &str)]| {
        let r = cell.run("threads", n, broken).whole()?;
        Ok(vec![
            exactly("eight threads call A", 16_000_000, r.method("Workload.A()").entered),
            exactly("eight threads call B", 8000, r.method("Workload.B()").entered),
        ])
    };
    let broken: &[Broken<'_>] = &[
        ("one table for all threads", 2_000_000, &[(FAULT, "one-table"), (CALLS, "count")]),
        ("no module fits", 2_000_000, NOTHING),
    ];
    group("threads", 2_000_000, look, broken);
}

/// More threads than there are tables, one after the other: each gets the table of one that has ended.
fn many_threads(cell: &Cell) {
    let look = |n, broken: &[(&str, &str)]| {
        let r = cell.run("manythreads", n, broken).whole()?;
        let a = r.method("Workload.A()").entered;
        Ok(vec![
            exactly("600 threads call A once", 600, a),
            row(
                "they share a few tables",
                "1 to 100 for 600 calls",
                r.end.threads,
                (1..=100).contains(&r.end.threads) && a == 600,
            ),
        ])
    };
    group("many threads", 600, look, &[("no module fits", 600, NOTHING)]);
}

fn tail_calls(cell: &Cell) {
    let seen = std::cell::Cell::new(false);
    let look = |_, broken: &[(&str, &str)]| {
        // The two methods stand in a module that the sample makes in memory, so all modules are looked at.
        let all: Vec<_> = [(MODULES, ""), (TYPES, "DynTail")].iter().chain(broken).copied().collect();
        let r = cell.run("tail", 0, &all).whole()?;
        let (entered, left, tail) = (r.sum(|m| m.entered), r.sum(|m| m.left), r.sum(|m| m.tail));
        seen.set(tail > 0);
        // .NET decides itself whether a tail call stays one; .NET Framework does it otherwise. Each call must have an end in any case.
        let ended = if cell.runtime == Runtime::Modern {
            (left, tail) == (100, 100_000)
        } else {
            left + tail == 100_100
        };
        Ok(vec![
            exactly("Ping and Pong were called", 100_100, entered),
            row(
                "100 calls return, and the others end with a tail call",
                "100 and 100000",
                format!("{left} and {tail}"),
                ended,
            ),
            exactly("the open calls fit to the ends", 0, r.lost.mismatches + u64::from(entered == 0)),
        ])
    };
    group_then("tail calls", 0, look, || {
        ways_to_break(
            seen.get(),
            ("tail calls are not followed", 0, &[(FAULT, "tail-calls")]),
            ("no type fits", 0, &[(TYPES, "NoSuchType")]),
        )
    });
}

/// `only_then` breaks what .NET decides itself. Where it didn't happen, nothing would change, so it proves nothing there.
fn ways_to_break<'a>(seen: bool, only_then: Broken<'a>, always: Broken<'a>) -> Vec<Broken<'a>> {
    if seen {
        return vec![only_then, always];
    }
    println!("  \"{}\" is not tried: .NET did nothing of that kind here", only_then.0);
    vec![always]
}

/// Whether the count of a small method shows that .NET melted some of its calls.
fn melted(count: u64, marked: bool, planted: u64) -> bool {
    marked || count < planted
}

#[test]
fn a_fault_is_planted_only_where_it_can_show() {
    let (then, always): (Broken<'_>, Broken<'_>) = (("a", 1, &[]), ("b", 2, &[]));
    for (count, marked, names) in [
        (10, false, vec!["b"]),
        (10, true, vec!["a", "b"]),
        (9, false, vec!["a", "b"]),
        (0, true, vec!["a", "b"]),
    ] {
        let ways = ways_to_break(melted(count, marked, 10), then, always);
        assert_eq!(ways.iter().map(|w| w.0).collect::<Vec<_>>(), names, "{count} {marked}");
    }
}

fn names(cell: &Cell) {
    let look = |_, broken: &[(&str, &str)]| {
        let r = cell.run("names", 0, broken).whole()?;
        let m = |name: &str| r.method(name).entered;
        Ok(vec![
            exactly("one name with a number", 300, m("Workload.Over(System.Int32)")),
            exactly("the same name with a text", 500, m("Workload.Over(System.String)")),
            exactly("a method of a generic type with Int32", 1000, m("Box`1<System.Int32>.Put(!0)")),
            exactly("the same one with Int64", 400, m("Box`1<System.Int64>.Put(!0)")),
        ])
    };
    group("names", 0, look, &[("no module fits", 0, NOTHING)]);
}

fn recursion(cell: &Cell) {
    let look = |_, broken: &[(&str, &str)]| {
        let r = cell.run("recursion", 0, broken).whole()?;
        // Main and Chosen are open around them, so 4,094 calls of Down have a place, and 10,001 - 4,094 have none.
        Ok(vec![
            exactly(
                "Fib(20) calls itself",
                [21_891, 21_891, 0, 0],
                ends(r.method("Workload.Fib(System.Int32)")),
            ),
            exactly(
                "Down(3000) and Down(10000) are counted whole",
                13_002,
                r.method("Workload.Down(System.Int32)").entered,
            ),
            exactly("the library says which calls were too deep for a time", 5907, r.lost.calls_too_deep),
        ])
    };
    group("recursion", 0, look, &[("no module fits", 0, NOTHING)]);
}

fn async_methods(cell: &Cell) {
    let look = |_, broken: &[(&str, &str)]| {
        let r = cell.run("async", 0, broken).whole()?;
        Ok(vec![
            exactly("work behind 1000 awaits", 1000, r.method("Workload.AsyncWork()").entered),
            r.balanced(),
        ])
    };
    group("async", 0, look, &[("no module fits", 0, NOTHING)]);
}

/// Code that was compiled ahead has no hooks. As soon as somebody asks for hooks, .NET uses none of it and compiles every method itself
/// (`COR_PRF_REQUIRE_PROFILE_IMAGE` in corprof.idl), so these methods are counted too.
fn precompiled(cell: &Cell) {
    let look = |_, broken: &[(&str, &str)]| {
        let all: Vec<_> = [(MODULES, "System.Private.Uri.dll;System.dll"), (TYPES, "System.Uri")]
            .iter()
            .chain(broken)
            .copied()
            .collect();
        let r = cell.run("precompiled", 0, &all).whole()?;
        Ok(vec![exactly(
            "a method of .NET's own",
            1000,
            r.method("System.Uri.CheckHostName(System.String)").entered,
        )])
    };
    group("compiled ahead", 0, look, &[("no type fits", 0, &[(TYPES, "NoSuchType")])]);
}

/// The hooks stand in the middle of the program's methods. What these have in their registers must be there afterwards.
fn values(cell: &Cell) {
    let look = |n, broken: &[(&str, &str)]| {
        let ran = cell.run("values", n, broken);
        // A program that a damaged value ends is as wrong as one that prints a wrong number.
        let wrong = if ran.well {
            ran.said("wrong").unwrap_or("nothing").to_string()
        } else {
            ran.how.clone()
        };
        let called = ran.results.as_ref().map_or(0, |r| r.sum(|m| m.entered));
        Ok(vec![
            exactly("wrong results of methods with many arguments", "0".to_string(), wrong),
            row("the hooks ran in them", "at least 160000 calls", called, called >= 160_000),
        ])
    };
    // An exception that nobody catches ends the sample as a crash, and Windows keeps a report of it. Without the library, so no start counts.
    let thrown = cell
        .plain("throws", 0)
        .expect_err("a sample that threw must not say that all is well");
    let caught =
        (thrown.starts_with("exit code: 4:") || thrown.starts_with("exit status: 4:")) && thrown.contains("InvalidOperationException");
    assert!(caught, "an exception ends the sample with 4, by name, and with no crash: {thrown}");
    group(
        "values",
        20_000,
        look,
        &[
            // Only the methods of `Values`, which give back no object: a damaged one could end the program.
            ("the hook damages results", 20_000, &[(FAULT, "damage"), (TYPES, "Values")]),
            ("no module fits", 20_000, NOTHING),
        ],
    );
}

fn time(cell: &Cell) {
    let look = |_, broken: &[(&str, &str)]| {
        let ran = cell.run("busy", 0, broken);
        let wall = |m: &str| -> Result<f64, String> {
            let text = ran.stdout.lines().find_map(|l| l.strip_prefix(&format!("batch {m} ")));
            text.and_then(|t| t.parse::<f64>().ok())
                .map(|ns| ns / 1e6)
                .ok_or(format!("the sample doesn't say how long {m} took: {}", ran.how))
        };
        let r = ran.results.as_ref().map_err(String::clone)?;
        let total = |m: &str| r.ms(r.method(&format!("Workload.{m}")).total);
        let mut rows: Vec<Row> = Vec::new();
        // The sample measures each batch itself. The library's time lies between the planted work and that; a busy machine makes both longer.
        for (m, planted) in [
            ("Busy10ms", 100.0),
            ("Busy1ms", 100.0),
            ("Busy100us", 100.0),
            ("Busy10us", 100.0),
            ("Outer", 220.0),
        ] {
            let (most, t) = (wall(m)?, total(&format!("{m}()")));
            let between = format!("{planted} ms up to what the sample measured");
            rows.push(row(
                format!("time of {m}"),
                between,
                format!("{t:.3} ms of {most:.3} ms"),
                t >= planted * 0.999 && t <= most * 1.001,
            ));
        }
        let (inner, outer) = (total("Inner()"), total("Outer()"));
        rows.push(row(
            "Outer holds its calls of Inner and 100 ms more",
            "120 ms or more, and 100 ms above it",
            format!("{inner:.3} and {outer:.3} ms"),
            inner >= 119.9 && outer - inner >= 99.9,
        ));
        let (own, main) = (r.ms(r.sum(|m| m.own)), total("Main(System.String[])"));
        rows.push(row(
            "the own times of all methods add up to Main",
            "620 ms or more, at most 0.1 ms apart",
            format!("{own:.3} and {main:.3} ms"),
            main >= 619.9 && (own - main).abs() <= 0.1,
        ));
        Ok(rows)
    };
    group("time", 0, look, &[("the clock stands still", 0, &[(FAULT, "clock")])]);
}

/// .NET melts small methods into their callers. The counts say so, and each of the two other choices gives whole counts.
fn small_methods(cell: &Cell) {
    // Before the first start with the library.
    let unoptimised = match cell.unoptimised() {
        Ok(sample) => sample,
        Err(why) => paddock_testkit::not_measured!(&why),
    };
    const N: u64 = 1_000_000;
    const TINY: &str = "Workload.Tiny(System.Int32)";
    const KEPT: &str = "Workload.TinyKept(System.Int32)";
    let seen = std::cell::Cell::new(false);
    let look = |n, broken: &[(&str, &str)]| {
        let run = |small: &str, optimised: bool| -> Result<_, String> {
            let all: Vec<_> = [(SMALL, small)].iter().chain(broken).copied().collect();
            let ran = if optimised {
                cell.run("small", n, &all)
            } else {
                cell.run_other(&unoptimised, "small", n, &all)
            };
            if ran.well && ran.said("ran") != Some(&format!("{N} {N}")) {
                return Err("the sample did not run both methods as often as planned".to_string());
            }
            ran.whole()
        };
        let as_always = run("as-always", true)?;
        let (tiny, marked) = (as_always.method(TINY).entered, as_always.at_least(TINY));
        seen.set(melted(tiny, marked, N));
        let count = |small, optimised| Ok::<_, String>(run(small, optimised)?.method(TINY).entered);
        Ok(vec![
            row(
                "as always: the count is whole, or it says \"at least\"",
                format!("{N}, or fewer with the mark"),
                format!("{tiny}, mark: {marked}"),
                tiny == N || (marked && tiny < N),
            ),
            exactly(
                "as always: its twin that never melts is whole and has no mark",
                (N, false),
                (as_always.method(KEPT).entered, as_always.at_least(KEPT)),
            ),
            exactly("without optimising nothing melts", N, count("as-always", false)?),
            exactly("\"keep the counted ones\"", N, count("keep-counted", true)?),
            exactly("\"keep all\"", N, count("keep-all", true)?),
        ])
    };
    group_then("small methods", N, look, || {
        ways_to_break(
            seen.get(),
            ("nobody writes down what melts", N, &[(FAULT, "small")]),
            ("no module fits", N, NOTHING),
        )
    });
}

/// What the library doesn't count runs on as if nothing were there, and the reason stands beside the results.
fn refusals(cell: &Cell) {
    let on = |ran: &crate::runtimes::Ran, what: &str| {
        let how = if ran.well { "ran on" } else { ran.how.as_str() };
        exactly(format!("{what}: the program runs on"), "ran on".to_string(), how.to_string())
    };
    let look = |_, broken: &[(&str, &str)]| {
        // The last value of a variable holds, so the broken ways take the cause of each refusal away. Then all four are the same, and one start
        // stands for them.
        let ran: Vec<crate::runtimes::Ran> = match broken {
            [] => [(PARENT, "1"), (CALLS, "many"), (FAULT, "fail"), (FAULT, "panic")]
                .iter()
                .map(|cause| cell.run("basic", 5, &[*cause]))
                .collect(),
            same => vec![cell.run("basic", 5, same)],
        };
        let of = |i: usize| ran.get(i).or(ran.first()).expect("there is at least one");
        let (stranger, unknown, failed, panicked) = (of(0), of(1), of(2), of(3));
        let silent = |r: &crate::runtimes::Ran| r.results.is_err();
        let says = |r: &crate::runtimes::Ran, word: &str| r.refused.as_deref().is_some_and(|t| t.contains(word));
        Ok(vec![
            on(stranger, "a program that the counted one started"),
            exactly(
                "and the library writes nothing there",
                (true, None),
                (silent(stranger), stranger.refused.clone()),
            ),
            on(unknown, "a setting that nobody knows"),
            exactly(
                "and the reason names it",
                true,
                silent(unknown) && says(unknown, CALLS) && says(unknown, "many"),
            ),
            on(failed, "a start that fails"),
            exactly("and the reason says what", true, silent(failed) && says(failed, "planted fault")),
            on(panicked, "a fault of our own at the start"),
            exactly("and there are no results", true, silent(panicked)),
        ])
    };
    let me = std::process::id().to_string();
    group(
        "refusals",
        0,
        look,
        &[
            ("nothing is refused", 0, &[(PARENT, &me), (CALLS, "times"), (FAULT, "clock")]),
            (
                "a fault of our own ends the program",
                0,
                &[(PARENT, &me), (CALLS, "times"), (FAULT, "ends")],
            ),
        ],
    );
    // No place for the results. Nothing planted can turn this red: the library refuses before it comes to a fault.
    let ran = cell.run("basic", 5, &[(OUT, "no-such-folder/run.nettrace")]);
    assert!(
        ran.well && ran.results.is_err(),
        "results that can't be written anywhere: {}",
        ran.how
    );
    // A wrong path: .NET runs on and nobody writes anything. Not on .NET Framework, which puts an error into the event log of Windows for it.
    if cell.runtime == Runtime::Modern {
        let ran = cell.run_without_file("basic", 5);
        assert!(
            ran.well && ran.results.is_err() && ran.refused.is_none(),
            "a library that isn't there: {}",
            ran.how
        );
    }
}

/// A program that is ended hard leaves the results of the last second.
fn hard_end(cell: &Cell) {
    let look = |n, broken: &[(&str, &str)]| {
        let ran = cell.run("crash", n, broken);
        if ran.well {
            return Err("the sample did not end hard".to_string());
        }
        let r = ran.results?;
        Ok(vec![
            exactly("the calls before the end are there", 1_000_000, r.method("Workload.A()").entered),
            exactly("and Chosen is still open", 1, r.method(CHOSEN).open),
            exactly(
                "the file says that it isn't the last one",
                (false, true),
                (r.end.last, !r.methods.is_empty()),
            ),
        ])
    };
    group("hard end", 1_000_000, look, &[("no module fits", 1_000_000, NOTHING)]);
}

/// What one call costs. An answer, not a check: a busy machine may not turn it red.
fn cost(cell: &Cell) {
    const N: u64 = 20_000_000;
    let wall = |text: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix("batch Empty ")?.parse::<f64>().ok())
            .expect("the sample says how long it took")
    };
    let median = |mut all: Vec<f64>| {
        all.sort_by(f64::total_cmp);
        all[all.len() / 2]
    };
    let with = |calls: &str| median((0..3).map(|_| wall(&cell.run("empty", N, &[(CALLS, calls)]).stdout)).collect());
    let without = median(
        (0..3)
            .map(|_| wall(&cell.plain("empty", N).expect("it runs without the library")))
            .collect(),
    );
    let each = |with: f64| (with - without) / N as f64;
    let built = if cfg!(debug_assertions) {
        "a debug build, so this says nothing about the product"
    } else {
        "an optimised build"
    };
    println!(
        "ANSWER {:?}: {:.1} ns for a call with \"count\", {:.1} ns with \"times\" ({built})",
        cell.runtime,
        each(with("count")),
        each(with("times"))
    );
}
