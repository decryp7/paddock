# Trial: our .NET profiler on Windows

This folder never lands on main. It answers one question (roadmap 1051): does our in-process .NET profiler count calls and objects right on 64-bit
Windows, on .NET 10 and on .NET Framework?

The workflow `dotnet-profiler-win.yml` starts `harness.mjs` on the Windows runner. The harness runs small sample programs with planted numbers,
for example "method A is called 1,000,000 times", and compares them with what the profiler reports.

## Files

| File | What it is |
|---|---|
| `harness.mjs` | Runs the samples, compares, cleans up. Plain Node |
| `sample/` | The sample for .NET 10 |
| `framework/` | The sample for .NET Framework. The runner's own `csc.exe` compiles it, into the job's folder |
| `built/release`, `built/unoptimised` | `sample/`, built with and without optimisation |
| `built/trialprof.dll` | The profiler, 64-bit Windows |

## How to read the result

- `PASS` and `FAIL`: the harness looked. `NOT MEASURED`: it could not look, and says why. That is never a pass.
- Each group runs again with the counting broken on purpose. Every check must go red in one of these controls, else the run is red.
- `ANSWER` lines are measured facts without right or wrong: what a call costs, and how many calls of small methods are missing. .NET melts
  small methods into their callers in a release build, and then the profiler can't see them.
- A runtime is `RIGHT` only if every check passed and every control went red. Otherwise the line says `NOT PROVED` and names the control.
- Tail calls are tested on .NET 10 only; the sample for .NET Framework has none.
- Exit 0: all right. 1: something is wrong, or a control was not red. 6: nothing wrong, but something was not measured.

## What it touches on the machine

The harness writes only into its own folder in the job's temp folder, and it removes that. It needs no administrator rights and writes nothing to the
registry. It fetches the .NET 10 runtime (37 MB, pinned by SHA-512) only when the machine has none, into the same folder.

**Windows itself may write something outside that folder, because of the samples.** It stays there, because these places belong to Windows and hold the
entries of other programs too. The harness doesn't look at them.

| When | What | Where |
|---|---|---|
| .NET Framework only, at each start with the profiler (several dozen; the summary gives the number) | one information entry, "The profiler was loaded successfully", source ".NET Runtime" | event log "Application" |
| .NET Framework only, if the profiler can't be loaded | one error entry at each start, same source | event log "Application" |
| .NET Framework only, once | most likely a small file `win48.exe.log` | `AppData\Local\Microsoft\CLR_v4.0\UsageLogs` of the runner's account |
| Both, only if a sample crashes | an error entry, perhaps an error report | event log "Application", Windows' error reports |

None of it was seen on the runner yet. .NET 10 writes no entry for loading a profiler. The workflow's input `only=net10-x64` leaves the
.NET Framework part out.

The check with a wrong library path runs on .NET 10 only, because .NET Framework would write an error entry for it. Nothing is lost by that: when the
library doesn't load, no report appears, and then the harness says "not measured" for the whole runtime.

## The profiler library

`built/trialprof.dll` was built on 1 January 2027 on a Mac from the kept source of 22 December 2026 (`lib.rs`, SHA-256
`b2420c405ce8376776d724679118962051064d01d1f608854da7d2a0c90edc24`), unchanged, with Rust 1.100.0:

```sh
cargo xwin build --release --locked --offline --target x86_64-pc-windows-msvc
```

`RUSTFLAGS` held `--remap-path-prefix` for the source folder and the toolchain, `-Clink-arg=/Brepro` and `-Clink-arg=/PDBALTPATH:trialprof.pdb`, so that no
folder of the Mac stands in the file. Its SHA-256 is `73d2e0f838024b4a57c44188dd69883efa6c8d8a47e83e9d3bcef4b9083d91e1`;
the harness prints the SHA-256 of the file it used. A build without these flags has the same machine code, byte for byte, as the library of 22 December.
