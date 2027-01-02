# 73. Debrief counts calls and objects exactly in a .NET program that it starts

> **What this proposes:** when the person chooses "exact", Debrief starts the .NET program with a small library of ours inside it.
> **What it gives:** how often each method was called, how long it took, which objects it made and what keeps them alive.
> **The risk:** the program runs slower, and a fault of ours can end or disturb it. Programs that already run are never touched.

- Status: **Proposed.** Only the user sets another status; no agent does.
- Date: 2027-01-02
- Would change [ADR 0019](0019-dotnet-profiling.md), **decision 1** ("Nothing is ever loaded into the target process"), only for programs started
  this way. Decision 3 stays: every capture is a NetTrace file. Until this record is accepted, ADR 0019 holds unchanged.
- **What is there today:** two crates, `debrief-exact` (the library and the reader of its results) and `debrief-nettrace-writer`. No product code
  uses `debrief-exact`, so Debrief loads nothing into any program.
- Numbers: [performance.md](../performance.md), "one counted call of the exact .NET profiler". Work: roadmap 1051, 1599, 1988.

## Context

Debrief looks at a .NET program from outside. That shows where the time goes, but never "called 4,812 times". Exact numbers need code inside the
program. ADR 0019 refused that: it changes the program, can crash it, and is often forbidden in production.

The library was tried inside real .NET programs of ours with planted numbers: on a Mac with .NET 10, and on 64-bit Windows with .NET 10 and with
.NET Framework 4.8.1, 64 and 32 bits (CI runs 15658 and 15701). Calls, exceptions, threads, times, objects, leaks and what holds them came out
right on all of them. Each check was also seen red with the counting broken on purpose.

## Options

- **A. Only look from outside, as today.** Costs nothing, never exact.
- **B. Our own small library in Rust, for programs that Debrief starts. Proposed.** 75 to 137 hours in all (estimate; cost by source line is extra).
- **C. Rewrite chosen methods in memory, as Visual Studio does.** Exact, but "for a smaller part of the program"
  ([Microsoft](https://learn.microsoft.com/en-us/visualstudio/profiling/instrumentation-overview)). 120 to 200 hours more (guess).
- **D. Use PerfView.** It sees each call and each object in the same way as B. But it runs on Windows only, is a program of its own, and its option
  for calls reports only the entry of a method, so no exact time. Its guide warns: "5X or more" slower, "really only meant for small isolated
  tests" ([guide](https://raw.githubusercontent.com/microsoft/perfview/main/src/PerfView/SupportFiles/UsersGuide.htm)).

B, because it gives time and memory in one window, on three systems.

## Decision

1. **Only a program that Debrief starts, and only when the person chose "exact".** Nothing is set for the account or the computer, and nothing in the
   registry. Not possible, and the window says so: programs that need an administrator, **Windows services and web sites in IIS** (Windows starts
   those), Windows on ARM, 32-bit .NET 10.
2. **Not the programs that it starts itself.** They inherit the setting. So the library first checks whether Debrief started this program. If not, it
   refuses, and .NET removes it: it was loaded for a moment and counted nothing.
3. **Looking from outside stays complete and is offered first,** above all for production.
4. **The window warns before the start:** "The program will run slower. A fault in the profiler can end it or disturb its results. Don't use it with
   data you can't lose."
5. **The worst fault is a silent one.** A wrong step in our machine code can damage a value, and the program calculates wrongly without a word.
   Against it: very little such code, no library of others inside, **a check of the library's hash before each start,** and a test in which a program
   calculates known results with and without the library.
6. **Silence is never success.** "The profiler hasn't reported yet" while the program runs; "it did not load" when it ends without a report, also when
   a virus scanner blocked the library. If another profiler is set already, Debrief refuses and names it.
7. **Results are a NetTrace file, as ADR 0019 wants,** with our sums as events of Debrief's own. So there is one reader, with its limits and tests. The
   library writes a small new file each second and replaces the old one whole, so results survive a hard end. Only this user can read the folder.
8. **Each number says how good it is.** .NET melts small methods into their callers, and those calls are not seen: 999,009 of 1,000,000 on .NET 10 on
   Windows, 0 on .NET Framework. Such a method says "at least N calls". "Count everything (slower)" stops the melting, and then the count is exact.
   "At least 0" alone helps nobody, so the window says in words that the calls of this method could not be seen, and offers to count it.
9. **Calls are normally counted in the program's own modules only,** not in those of .NET. Packages of others that come with the program count too and
   can be left out. What is over a limit is shown as "not recorded".
10. **First the lint that ADR 0019 promised** (roadmap 1371): nothing else in Debrief may load code into another program. It doesn't exist yet, so no
    product code may use the library yet.

"Exact" is offered only on a system where the tests are green with the real .NET.

**Left out:** exact counts in programs that already run. They were part of the user's decision 874 of 22 December 2026. .NET refuses them after the
start, and what it still allows on .NET Framework, Debrief mostly has from outside.

## Consequences

One more file to build and test for each system. "No target is ever modified" then holds only for the way from outside. **Way back:** remove the choice
"exact" and the library; nothing else depends on them.

**Where the tests run.** A test starts a real .NET only in a run that was begun for it; everywhere else it says "not measured"
(`tests/it/guard.rs`). Who may begin one:

| System | May it run? | Why |
|---|---|---|
| Linux, with a .NET of its own in the job's folder | yes, nobody has to be asked | it touches nothing outside the job. This run is not built yet |
| Windows | only with the user's yes, each time, with a limit | each start of .NET Framework leaves an entry in the event log |
| Mac | not at all, unless the user asks for it | the CI computer is the user's own, and so is its .NET |

**What that costs:** no landing and no nightly ever counts inside a real .NET. They still test the modules that decide, the file and its reader.
Whoever changes `debrief-exact` starts such a run by hand and names it in the hand-over. If that is forgotten, nothing turns red; the log only says
"not measured" for the tests that were left out. So **a changed library is not offered on Windows before a run that the user agreed to was green on
exactly that code.** Debrief's release has to ask for that run.

**The price per call** is below the plan's limit of 50 ns, with one exception: with times, 32-bit .NET Framework needs 84 ns.

**Tests, in `crates/debrief-exact`.** There: known counts with the real .NET, each also seen red (1, 9); a program that says it was started by another
one runs on and isn't counted (2); known results of methods with many arguments while they are counted (5); a cut or damaged file, and a hard end (7);
small methods in each mode (8). **Still missing:** the lint (10); a real second program (2); a library with another hash is refused (5); "did not
load" and another profiler, as Debrief shows them (6). The record counts as built
when all of them are there, those that need no .NET block on main, and the others were green in a run with the real .NET for the library's last change.

**Not known:** Linux, where the hooks are assembled but never ran inside .NET; a real or large program; .NET Framework before 4.8.1; the price on a quiet
Windows PC and with 8 threads there.
