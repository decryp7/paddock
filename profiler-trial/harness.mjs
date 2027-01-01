// Trial: does our in-process .NET profiler count calls and objects right? Runs the sample programs under the profiler and compares with planted numbers.
// Plain Node, no packages. Made for the Windows runner; runs on a Mac too, to test the harness itself.
//
// Three results, never two: PASS, FAIL, NOT MEASURED (the harness could not look: no report, a stopped program, no runtime).
// Each group of checks runs again with the counting broken on purpose (a control). Every single check has to go red in at least one control;
// a check that never did, and a control that could not look, are problems of their own.
// Exit: 0 all pass and every control was red; 1 something failed or a control was not red; 6 nothing failed, but something was not measured.
// Starts only its own samples, ends only those, and writes only into its own folder below RUNNER_TEMP, which it removes at the end.
// What Windows itself may write elsewhere because of the samples stands in README.md, "What it touches on the machine".
import { spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const A = Object.fromEntries(process.argv.slice(2).map((a) => { const m = a.match(/^--([^=]+)(?:=(.*))?$/); if (!m) throw new Error("unknown argument " + a); return [m[1], m[2] ?? "1"]; }));
const HERE = path.dirname(fileURLToPath(import.meta.url));
const WIN = process.platform === "win32";
const TEMP = path.resolve(A.work || process.env.RUNNER_TEMP || os.tmpdir());
const OUT = path.resolve(A.out || path.join(TEMP, "profiler-out"));
const LIB = path.resolve(A.lib || path.join(HERE, "built", "trialprof.dll"));
const SAMPLE = path.resolve(A.sample || path.join(HERE, "built", "release", "Sample.dll"));
const SAMPLE_UNOPTIMISED = path.resolve(A["sample-unoptimised"] || path.join(HERE, "built", "unoptimised", "Sample.dll"));
// Which runtime: "all", or the name of one (net10-x64, framework-x64).
const ONLY = A.only ?? process.env.TRIAL_ONLY ?? "all";
const CLSID = "{11111111-2222-3333-4444-555555555555}";
const FILTER_NOTHING = { PROF_FILTER_MODULE: "NoSuchModule" };
// The job ends after 15 minutes. Past this point nothing new starts, and what is left says "not measured".
const DEADLINE = Date.now() + 11 * 60_000;
// The .NET 10 runtime, only when the machine has none: pinned by version and SHA-512 (Microsoft's releases.json for 10.0, read on 22 December 2026).
const RUNTIME = { version: "10.0.16", url: "https://builds.dotnet.microsoft.com/dotnet/Runtime/10.0.16/dotnet-runtime-10.0.16-win-x64.zip",
  sha512: "49d59abed15d08c1369a9b8b4441dc472ef95a915d38c0c1090d0b2d6b5fa9e430cf4e6a410629afeab54dac4b3b0d102ebcdc07ae3930f5954dcf8fe0c30858" };

fs.mkdirSync(TEMP, { recursive: true });
fs.mkdirSync(OUT, { recursive: true });
const WORK = fs.mkdtempSync(path.join(TEMP, "profwin-"));

// ---------------------------------------------------------------- no private names in the log or the results
// The names of built-in accounts are ordinary words ("system" would hit System.String), so they are not masked.
const ORDINARY = new Set(["system", "runner", "administrator", "user", "root", "localhost", "admin"]);
const NAMES = [os.hostname(), os.userInfo().username, process.env.USERNAME, process.env.COMPUTERNAME, process.env.RUNNER_NAME].filter((x) => x && x.length > 2 && !ORDINARY.has(x.toLowerCase()));
const FOLDERS = [WORK, OUT, HERE, TEMP, os.tmpdir(), os.homedir()].flatMap((f) => [f, f.replaceAll("\\", "/")]).sort((a, b) => b.length - a.length);
const PRIVATE = [...FOLDERS, ...NAMES].map((x) => new RegExp(x.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "gi"));
const ANY_HOME = /(?:[a-z]:)?[\\/]+(?:Users|home)[\\/]+[^\\/"'\s]+/gi;
const mask = (text) => PRIVATE.reduce((t, re) => t.replace(re, "<hidden>"), String(text)).replace(ANY_HOME, "<hidden>");
const log = (...x) => console.log(mask(x.join(" ")));

// The library needs Microsoft's Visual C++ runtime. Without it Windows doesn't load the library, and no report says why.
const NO_VCRUNTIME = WIN && !fs.existsSync(path.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "vcruntime140.dll"));

const result = { started: new Date().toISOString(), library_sha256: "", env: {}, cells: {}, problems: [], cleaned_up: null };
const problem = (text) => { result.problems.push(mask(text)); log("PROBLEM " + text); };

// ---------------------------------------------------------------- running a sample
/** The harness could not look. `crash`: the program itself ended badly under the profiler, which is an answer, and a bad one. */
class NotMeasured extends Error { constructor(why, crash = false) { super(why); this.crash = crash; } }

const NOTHING_DROPPED = "the profiler dropped no call and no method";
/** The library says itself that its counts are not whole: a wrong count, not a missing look. */
class Dropped extends NotMeasured { constructor(why) { super(why, true); } }

function sh(cmd, args, opt = {}) {
  const left = DEADLINE - Date.now();
  if (left <= 0) throw new NotMeasured("the time of the whole run is used up");
  const r = spawnSync(cmd, args, { encoding: "utf8", timeout: Math.min(opt.timeout ?? 120_000, left), env: opt.env ?? process.env, cwd: WORK, maxBuffer: 64 << 20, windowsHide: true });
  return { rc: r.status, out: r.stdout ?? "", err: r.stderr ?? "", error: r.error ? (r.error.code ?? r.error.message) : "", signal: r.signal };
}
function cleanEnv() {
  const e = { ...process.env, DOTNET_CLI_HOME: WORK, DOTNET_CLI_TELEMETRY_OPTOUT: "1", DOTNET_NOLOGO: "1" };
  for (const k of Object.keys(e)) if (/^(CORECLR_|COR_|PROF_|COMPlus_)/i.test(k) || /^DOTNET_(gc|Tiered|TC_|Jit|Dbg|CreateDump|EnableCrashReport)/i.test(k)) delete e[k];
  return e;
}
function profEnv(cell, lib, out, extra) {
  const p = cell.core ? "CORECLR_" : "COR_";
  cell.record.starts_with_profiler += 1;
  return { ...cleanEnv(), [p + "ENABLE_PROFILING"]: "1", [p + "PROFILER"]: CLSID, [p + "PROFILER_PATH"]: lib, [p + "PROFILER_PATH_64"]: lib, PROF_MODE: "enterleave", PROF_OUT: out, ...cell.env, ...extra };
}
function plain(cell, scenario, args = []) {
  const r = sh(cell.cmd[0], [...cell.cmd.slice(1), scenario, ...args.map(String)], { env: { ...cleanEnv() } });
  if (r.error || r.rc !== 0 || !r.out.includes("sample done")) throw new NotMeasured(`the sample does not run without the profiler either (exit ${r.rc} ${r.error})`);
  return r.out;
}
let counter = 0;
/** One run under the profiler, with its report read. Throws NotMeasured when there is nothing to judge. */
function run(cell, scenario, args = [], env = {}, cmd = cell.cmd, timeout = 120_000) {
  const out = path.join(WORK, `o${++counter}.txt`);
  const r = sh(cmd[0], [...cmd.slice(1), scenario, ...args.map(String)], { env: profEnv(cell, LIB, out, env), timeout });
  if (r.error === "ETIMEDOUT") throw new NotMeasured(`the sample "${scenario}" was ended after the longest wait`);
  if (r.error) throw new NotMeasured(`the sample "${scenario}" could not start: ${r.error}`);
  if (r.rc !== 0) cell.record.ended_badly += 1;
  if (r.rc !== 0 || !r.out.includes("sample done")) throw new NotMeasured(`the sample "${scenario}" ended with exit ${r.rc} ${r.signal ?? ""}: ${r.err.trim().split(/\r?\n/).slice(0, 2).join(" ").slice(0, 300)}`, true);
  if (!fs.existsSync(out)) throw new NotMeasured(`the profiler wrote no report for "${scenario}"${NO_VCRUNTIME ? "; the library needs vcruntime140.dll, and the machine has none in System32" : ""}`);
  const text = fs.readFileSync(out, "utf8"), head = {}, fns = {};
  for (const l of text.split(/\r?\n/)) {
    if (l.startsWith("PROF ")) for (const kv of l.split(" ").slice(1)) { const i = kv.indexOf("="); head[kv.slice(0, i)] = kv.slice(i + 1); }
    const m = l.match(/^FN (.*) id=\d+ enter=(\d+) leave=(\d+) tail=(\d+) unwound=(\d+) incl_ns=(\d+) excl_ns=(\d+) children_calls=\d+ active=(\d+)/);
    if (!m) continue;
    const f = (fns[m[1]] ??= { enter: 0, leave: 0, tail: 0, unwound: 0, incl: 0, excl: 0, active: 0 });
    ["enter", "leave", "tail", "unwound", "incl", "excl", "active"].forEach((k, i) => { f[k] += +m[i + 2]; });
  }
  if (head.final !== "1") throw new NotMeasured(`the report of "${scenario}" is not the final one`);
  const dropped = ["functions", "thread_calls", "depth_calls", "edge_calls"].map((k) => [k, Number(head["dropped_" + k] ?? NaN)]).filter(([, v]) => v !== 0);
  if (dropped.length) throw new Dropped(`the profiler itself says that it dropped something in "${scenario}": ${dropped.map(([k, v]) => `${v} ${k}`).join(", ")}`);
  const snaps = fs.existsSync(out + ".snapshots") ? fs.readFileSync(out + ".snapshots", "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l)) : [];
  for (const x of [out, out + ".snapshots"]) fs.rmSync(x, { force: true });
  return { stdout: r.out, text, head, fns, snaps };
}
const n = (r, name, key) => r.fns["Workload::" + name]?.[key] ?? 0;
const unbalanced = (r) => Object.entries(r.fns).filter(([, v]) => v.enter !== v.leave + v.tail + v.unwound + v.active).map(([k]) => k);
const balanceRow = (r) => { const b = unbalanced(r), all = Object.keys(r.fns).length; return ["entered = left + tail call + unwound + still open, for every method", "none off, of more than 0", `${b.length} off of ${all}`, b.length === 0 && all > 0]; };

// ---------------------------------------------------------------- groups of checks and their controls
/** Runs `rows` for real and once for each control. A row is [name, expected, measured, ok]. */
function group(c, name, rows, controls) {
  let real;
  try { real = rows(); } catch (e) {
    if (!(e instanceof NotMeasured)) throw e;
    c.checks.push({ group: name, name: "the whole group", expected: "a report", measured: mask(e.message), state: e.crash ? "FAIL" : "NOT MEASURED" });
    log(`${e.crash ? "FAIL" : "NOT MEASURED"} ${name}: ${e.message}`);
    return false;
  }
  const red = new Set();
  for (const [what, broken] of controls) {
    let state, went = [];
    try { went = broken().filter((x) => !x[3]).map((x) => x[0]); state = went.length ? "RED" : "NOT RED"; } catch (e) {
      if (!(e instanceof NotMeasured)) throw e;
      [state, went] = e instanceof Dropped ? ["RED", [NOTHING_DROPPED]] : ["NOT MEASURED", [mask(e.message)]];
    }
    if (state === "RED") went.forEach((x) => red.add(x));
    c.controls.push({ group: name, broken: what, state, went_red: went });
    log(`  control "${what}": ${state}${state === "NOT MEASURED" ? ", " + went[0] : ` (${went.length} of ${real.length} checks)`}`);
  }
  for (const [what, expected, measured, ok] of real) {
    const proved = red.has(what);
    c.checks.push({ group: name, name: what, expected: String(expected), measured: mask(measured), state: ok ? "PASS" : "FAIL", control_was_red: proved });
    log(`${ok ? "PASS" : "FAIL"} ${name}: ${what}: expected ${expected}, measured ${measured}${proved ? "" : "  [NO CONTROL WENT RED]"}`);
  }
  return true;
}

function callGroups(cell, c) {
  const N = 1_000_000;
  const basic = (env) => { const r = run(cell, "basic", [N], env); return [
    ["A entered and left", `${N} / ${N}`, `${n(r, "A", "enter")} / ${n(r, "A", "leave")}`, n(r, "A", "enter") === N && n(r, "A", "leave") === N],
    ["B entered", 1000, n(r, "B", "enter"), n(r, "B", "enter") === 1000], balanceRow(r),
    // `run` refuses every report that says it dropped something, so whoever gets here has seen none.
    [NOTHING_DROPPED, "nothing", "nothing", true]]; };
  // Without a first report nothing else can be seen either, and the memory samples would each wait minutes for an answer.
  if (!group(c, "calls", () => basic({}), [["no module matches the filter", () => basic(FILTER_NOTHING)], ["no room for callers", () => basic({ PROF_EDGE_CAP: "0" })]])) throw new NotMeasured("the first group gave nothing to judge, so the others were not started");

  const exc = (env) => { const r = run(cell, "exceptions", [], env); const t = (m) => ["enter", "leave", "unwound"].map((k) => n(r, m, k)).join(", "); return [
    ["ExOuter entered, left, unwound", "1000, 1000, 0", t("ExOuter"), t("ExOuter") === "1000, 1000, 0"],
    ["ExMid entered, left, unwound", "1000, 0, 1000", t("ExMid"), t("ExMid") === "1000, 0, 1000"],
    ["ExThrower entered, left, unwound", "1000, 0, 1000", t("ExThrower"), t("ExThrower") === "1000, 0, 1000"], balanceRow(r),
    ["the profiler's own call stack fits", 0, r.head.stack_mismatches, r.head.stack_mismatches === "0"]]; };
  group(c, "exceptions", () => exc({}), [["exceptions are not followed", () => exc({ PROF_NO_UNWIND: "1" })], ["no module matches the filter", () => exc(FILTER_NOTHING)]]);

  const thr = (env) => { const r = run(cell, "threads", [2_000_000], env); return [
    ["8 threads: A entered", 16_000_000, n(r, "A", "enter"), n(r, "A", "enter") === 16_000_000], ["8 threads: B entered", 8000, n(r, "B", "enter"), n(r, "B", "enter") === 8000]]; };
  group(c, "threads", () => thr({}), [["one table for all threads", () => thr({ PROF_SHARED: "1", PROF_LEVEL: "0" })], ["no module matches the filter", () => thr(FILTER_NOTHING)]]);

  if (cell.tail) {
    const tail = (env) => { const r = run(cell, "tail", [], env); const s = (k) => ["Ping", "Pong"].reduce((a, m) => a + (r.fns["DynTail.T::" + m]?.[k] ?? 0), 0); return [
      ["Ping and Pong entered", 100_100, s("enter"), s("enter") === 100_100], ["left by a tail call", 100_000, s("tail"), s("tail") === 100_000], ["left the ordinary way", 100, s("leave"), s("leave") === 100]]; };
    group(c, "tail calls", () => tail({}), [["no module matches the filter", () => tail(FILTER_NOTHING)]]);
  }

  // The sample measures each batch itself: the profiler's time lies between the planted work and that. A busy machine makes both longer.
  const busy = (env) => { const r = run(cell, "busy", [], env), rows = [], incl = (m) => n(r, m, "incl") / 1e6;
    const wall = Object.fromEntries([...r.stdout.matchAll(/RESULT batch (\w+) calls=\d+ wall_ns=(\d+)/g)].map((m) => [m[1], m[2] / 1e6]));
    for (const [m, planted] of [["Busy10ms", 100], ["Busy1ms", 100], ["Busy100us", 100], ["Busy10us", 100], ["Outer", 220]]) {
      if (!wall[m]) throw new NotMeasured(`the sample did not say how long ${m} took`);
      rows.push([`${m}: total time`, `${planted} ms up to what the sample measured itself`, `${incl(m).toFixed(2)} ms (sample: ${wall[m].toFixed(2)} ms)`, incl(m) >= planted * 0.999 && incl(m) <= wall[m] * 1.001]);
    }
    rows.push(["Outer holds its 60 calls of Inner and 100 ms more", "Inner 120 ms or more, Outer 100 ms above it", `${incl("Inner").toFixed(2)} ms, ${incl("Outer").toFixed(2)} ms`, incl("Inner") >= 119.9 && incl("Outer") - incl("Inner") >= 99.9]);
    const own = Object.values(r.fns).reduce((a, x) => a + x.excl, 0) / 1e6;
    rows.push(["the own times of all methods add up to Main", "620 ms or more, at most 0.1 ms apart", `${own.toFixed(2)} ms and ${incl("Main").toFixed(2)} ms`, incl("Main") >= 619.9 && Math.abs(own - incl("Main")) <= 0.1]);
    return rows; };
  group(c, "time", () => busy({ PROF_FILTER_TYPE: "Workload" }), [["the clock stands still", () => busy({ PROF_CLOCK_OFF: "1" })]]);
}

/** Which small methods are missing from the "exact" counts? An answer, not a check; the checks around it prove that the harness could see it. */
function meltedMethods(cell, c) {
  const N = 1_000_000;
  const look = (env, cmd) => { const r = run(cell, "inline", [N], env, cmd); const m = r.stdout.match(/tiny_sum=(\d+) kept_sum=(\d+)/);
    if (!m || +m[1] !== N || +m[2] !== N) throw new NotMeasured("the sample did not run both methods as often as planned"); return r; };
  const rows = (env) => { const rel = look(env), un = look(env, cell.unoptimised); return [
    ["release build: TinyKept (never inline) entered", N, n(rel, "TinyKept", "enter"), n(rel, "TinyKept", "enter") === N],
    ["unoptimised build: Tiny (no mark) entered", N, n(un, "Tiny", "enter"), n(un, "Tiny", "enter") === N]]; };
  const seen = group(c, "melted methods", () => rows({}), [["no module matches the filter", () => rows(FILTER_NOTHING)]]);
  const sure = seen && c.checks.filter((x) => x.group === "melted methods").every((x) => x.state === "PASS" && x.control_was_red);
  c.melted = {};
  for (const [name, env] of cell.core ? [["release build, as .NET starts it", {}], ["release build, optimised from the first call", { DOTNET_TieredCompilation: "0" }]] : [["release build", {}]]) {
    let said;
    try { if (!sure) throw new NotMeasured("the checks around it did not hold"); const k = n(look(env), "Tiny", "enter"); said = { counted: k, of: N, verdict: k === N ? "all counted" : k === 0 ? "ALL MISSING" : "PARTLY MISSING" }; } catch (e) {
      if (!(e instanceof NotMeasured)) throw e;
      said = { verdict: "NOT MEASURED", why: mask(e.message) };
    }
    c.melted[name] = said;
    log(`ANSWER ${cell.label}: small method without "never inline", ${name}: ${said.verdict}${said.why ? ", " + said.why : ` (${said.counted} of ${said.of} calls)`}`);
  }
}

/** Windows x64: which register carries the method's number? All eight candidates run; exactly those that count right are named. */
function findRegister(cell, c) {
  const names = ["rcx", "rdx", "r8", "r9", "r10", "r11", "r14", "r15"];
  const right = (k) => { const r = run(cell, "basic", [1_000_000], { PROF_IDREG: String(k), PROF_FILTER_TYPE: "Workload" }); return n(r, "A", "enter") === 1_000_000 && n(r, "B", "enter") === 1000; };
  const tries = names.map((name, k) => { try { return { name, state: right(k) ? "right" : "wrong" }; } catch (e) { if (!(e instanceof NotMeasured)) throw e; return { name, state: e instanceof Dropped ? "wrong" : e.crash ? "the program ended" : "not measured", why: mask(e.message) }; } });
  let probe = null;
  try { probe = run(cell, "basic", [1000], { PROF_PROBE: "1" }).text.split(/\r?\n/).find((l) => l.startsWith("PROBE\t"))?.split("\t").slice(1) ?? null; } catch (e) { if (!(e instanceof NotMeasured)) throw e; }
  c.register = { tries, probe };
  log(`register: ${tries.map((t) => `${t.name} ${t.state}`).join(", ")}; second witness: ${probe?.join(" ") ?? "not measured"}`);
  for (const t of tries) if (t.why) log(`  ${t.name}: ${t.why}`);
  const good = tries.findIndex((t) => t.state === "right");
  const looked = tries.every((t) => t.state !== "not measured");
  const some = tries.some((t) => t.state === "wrong" || t.state === "the program ended");
  c.checks.push({ group: "register", name: "a register gives the exact counts, and another one does not", expected: "one or more of eight", measured: good >= 0 ? tries.filter((t) => t.state === "right").map((t) => t.name).join(", ") : "none", state: good >= 0 ? "PASS" : looked ? "FAIL" : "NOT MEASURED", control_was_red: good >= 0 && some });
  if (good >= 0) cell.env.PROF_IDREG = String(good);
  return good >= 0;
}

function costAndLoading(cell, c) {
  // A wrong path must be noticed: the program runs on, and no report appears. Not on .NET Framework: it would write an error into the event log of
  // Windows for it. The harness reads a missing report the same way there, and a library that didn't load gives no count at all.
  const wrong = (lib) => { const out = path.join(WORK, `o${++counter}.txt`), r = sh(cell.cmd[0], [...cell.cmd.slice(1), "basic", "1000"], { env: profEnv(cell, lib, out, {}) });
    if (r.error) throw new NotMeasured("the sample could not start: " + r.error);
    return [["a wrong library path is noticed", "exit 0, no report", `exit ${r.rc}, ${fs.existsSync(out) ? "a report" : "no report"}`, r.rc === 0 && /sample done/.test(r.out) && !fs.existsSync(out)]]; };
  if (cell.core) group(c, "loading", () => wrong(path.join(WORK, "no-such-library.dll")), [["the path is right", () => wrong(LIB)]]);

  const N = 20_000_000, wall = (text) => { const m = text.match(/RESULT batch Empty calls=\d+ wall_ns=(\d+)/); if (!m) throw new NotMeasured("no time in the output"); return +m[1]; };
  const median = (a) => [...a].sort((x, y) => x - y)[a.length >> 1];
  try {
    const t = { none: [], counts: [], full: [] }, mine = { PROF_FILTER_MODULE: cell.module };
    for (let i = 0; i < 3; i++) { t.none.push(wall(plain(cell, "empty", [N]))); t.counts.push(wall(run(cell, "empty", [N], { ...mine, PROF_LEVEL: "0" }).stdout)); t.full.push(wall(run(cell, "empty", [N], mine).stdout)); }
    c.cost = { wall_ns: t, counts_only_ns_per_call: (median(t.counts) - median(t.none)) / N, everything_ns_per_call: (median(t.full) - median(t.none)) / N };
    log(`ANSWER ${cell.label}: cost of a call: ${c.cost.counts_only_ns_per_call.toFixed(1)} ns with counts only, ${c.cost.everything_ns_per_call.toFixed(1)} ns with time and callers (the plan's limit is 50)`);
  } catch (e) { if (!(e instanceof NotMeasured)) throw e; c.cost = { not_measured: mask(e.message) }; log(`ANSWER ${cell.label}: cost of a call: NOT MEASURED, ${e.message}`); }
}

// ---------------------------------------------------------------- objects
function memoryGroups(cell, c) {
  const mine = { PROF_MEM: "alloc", PROF_FILTER_MODULE: cell.module, PROF_LEVEL: "1" };
  // Sizes are those of 64-bit .NET, written down by hand. .NET itself may add one string of up to 64 B.
  const PLANTED = [["MakeSmall", "Small", 100_000, 24], ["MakeSmallArrays", "Slot[]", 10_000, 88], ["MakeStrings", "System.String", 5000, 48], ["MakeGenInt", "Gen`1<System.Int32>", 20_000, 24], ["MakeGenStr", "Gen`1<System.String>", 10_000, 24],
    ["MakeLoh", "System.Int64[]", 20, 100_024], ["AllocA", "ByA", 1000, 24], ["AllocB", "ByB", 2000, 32], ["ThreadWork", "ThreadObj", 100_000, 24]];
  const alloc = (env) => { const r = run(cell, "alloc", [], { ...mine, ...env }), t = {};
    for (const l of r.text.split(/\r?\n/)) { const p = l.split("\t"); if (p[0] === "ALLOCBY") t[p[1] + "|" + p[2]] = [+p[3], +p[4]]; }
    return PLANTED.map(([by, type, count, size]) => { const [k, b] = t[`MemScenarios::${by}|${type}`] ?? [0, 0], extra = type === "System.String" ? 1 : 0;
      return [`${type} made by ${by}`, `${count} objects${extra ? " (or one more)" : ""}, ${count * size} B`, `${k} objects, ${b} B`, k >= count && k <= count + extra && b >= count * size && b <= count * size + 64 * (k - count)]; }); };
  group(c, "allocations", () => alloc({}), [["the callback does nothing", () => alloc({ PROF_ALLOC_NOOP: "1" })]]);

  const gc = (env) => { const r = run(cell, "memtime", [], env), line = r.stdout.split(/\r?\n/).find((l) => l.includes("label=final"));
    if (!line) throw new NotMeasured("the sample did not print its own numbers");
    const own = Object.fromEntries([...line.matchAll(/(\w+)=(\S+)/g)].map((m) => [m[1], m[2]])), seen = r.text.split(/\r?\n/).filter((l) => l.startsWith("GC\t")).map((l) => l.split("\t"));
    const rows = [["collections, against GC.CollectionCount", own.count0, seen.length, seen.length === +own.count0 && seen.length > 0]];
    if (own.gc_index) { const g = seen.find((x) => x[1] === own.gc_index), want = [own.g0, own.g1, own.g2, own.loh, own.poh].join(); rows.push(["sizes after the last one, against GC.GetGCMemoryInfo", want, g?.[6] ?? "none", g?.[6] === want]); }
    else { const big = +(seen.at(-1)?.[6].split(",")[3] ?? 0); rows.push(["large objects after the last one (8 arrays planted)", "24000192 B, at most 200000 more", `${big} B`, big >= 24_000_192 && big <= 24_200_192]); }
    return rows; };
  group(c, "collections", () => gc({ PROF_MEM: "gc,suspend" }), [["the events are off", () => gc({ PROF_MEM: "alloc" })]]);

  const pictures = (sc, arg, want, env) => { const r = run(cell, sc, [arg], env, cell.cmd, 60_000);
    // The library writes the 2,000 largest types only; a type that is missing must mean "none", not "cut off".
    if (r.snaps.some((s) => !s.error && !(s.types_total <= 2000))) throw new NotMeasured(`a heap picture holds ${r.snaps.map((s) => s.types_total).join(", ")} types, and only 2000 are written`);
    if (r.snaps.length !== want || r.snaps.some((s) => s.error || s.force_gc_hr < 0 || s.dropped_objects > 0)) throw new NotMeasured(`${r.snaps.length} of ${want} whole heap pictures: ${JSON.stringify(r.snaps.map((s) => s.error ?? s.force_gc_hr))}`); return r.snaps; };
  const LIVE = [["Small", 50_001, 24], ["Slot[]", 1000, 88], ["Gen`1<System.Int32>", 10_000, 24], ["Gen`1<System.String>", 5000, 24], ["System.Int64[]", 20, 100_024]];
  const live = (drop) => { const t = Object.fromEntries(pictures("live", drop, 1, { PROF_MEM: "heap" })[0].types.map((x) => [x.n, x]));
    // The runtime may keep a few small long[] of its own; no other type here exists outside the sample.
    return LIVE.map(([type, count, size]) => { const m = t[type] ?? { c: 0, b: 0 }, more = type === "System.Int64[]" ? [3, 1000] : [0, 0]; return [`${type} alive`, `${count} objects, ${count * size} B`, `${m.c} objects, ${m.b} B`, m.c >= count && m.c <= count + more[0] && m.b >= count * size && m.b <= count * size + more[1]]; }); };
  group(c, "live objects", () => live(0), [["the sample lets them go", () => live(1)]]);

  const track = (env) => { const t = pictures("track", 0, 1, { PROF_MEM: "track,heap", PROF_TRACK_TYPE: "Tracked", ...env })[0].tracked; return [
    ["objects followed through moves", "10000, with moves", `${t.ids}, ${t.remapped} moves, ${t.removed} gone`, t.ids === 10_000 && t.remapped > 0]]; };
  group(c, "identity", () => track({}), [["moves are not followed", () => track({ PROF_NO_REMAP: "1" })]]);

  const leaks = (arg) => pictures("leaks", arg, 12, { PROF_MEM: "heap" });
  const GROW = { StaticLeak: 1000, EventSub: 500, CacheEntry: 300, TimerHolder: 50 };
  const growth = (snaps) => { const last = (type) => { const s = snaps.map((x) => x.types.find((t) => t.n === type)?.c ?? 0); return s.slice(1).map((v, i) => v - s[i]).slice(-5); }; return [
    ...Object.entries(GROW).map(([type, k]) => [`${type} grows`, `+${k} each round`, last(type).join(" "), last(type).every((x) => x === k)]),
    ...["Churn", "BoundedEntry"].map((type) => [`${type} does not grow`, "below +10 in one of 5 rounds", last(type).join(" "), last(type).some((x) => x < 10)])]; };
  group(c, "leaks", () => growth(leaks(1)), [["nothing leaks", () => growth(leaks(1000))], ["twice as much leaks", () => growth(leaks(2))], ["the harmless types leak too", () => growth(leaks(3))]]);

  const HELD = { StaticLeak: ["List`1<StaticLeak>._items"], EventSub: ["System.Action._invocationList", "System.Action._target"], CacheEntry: [`Dictionary\`2<System.Int32,CacheEntry>.${cell.entries}`] };
  const chains = (snaps) => Object.entries(HELD).map(([type, parts]) => { const p = snaps.at(-1).paths.find((x) => x.type === type), s = (p?.chain ?? []).map((x) => x.class + (x.field ? "." + x.field : "")).join(" -> ");
    return [`what holds ${type}`, parts.join(" and "), p?.found ? `${p.root.kind}: ${s}` : "nothing found", !!p?.found && parts.every((x) => s.includes(x))]; });
  group(c, "holders", () => chains(leaks(1)), [["nothing leaks", () => chains(leaks(1000))]]);
}

// ---------------------------------------------------------------- the cells
async function dotnet10() {
  if (A.dotnet) return { exe: path.resolve(A.dotnet), from: "given" };
  for (const exe of ["dotnet", "C:\\Program Files\\dotnet\\dotnet.exe"]) {
    const r = sh(exe, ["--list-runtimes"], { env: cleanEnv(), timeout: 30_000 });
    if (!r.error && /^Microsoft\.NETCore\.App 10\./m.test(r.out) && /RID:\s+win-x64/.test(sh(exe, ["--info"], { env: cleanEnv(), timeout: 30_000 }).out)) return { exe, from: "already on the machine" };
  }
  let zip;
  try {
    const answer = await fetch(RUNTIME.url, { signal: AbortSignal.timeout(180_000) });
    if (!answer.ok) throw new Error(`HTTP ${answer.status}`);
    zip = Buffer.from(await answer.arrayBuffer());
  } catch (e) { throw new NotMeasured(`the .NET ${RUNTIME.version} runtime could not be fetched: ${e.message}${e.cause ? ` (${e.cause.code ?? e.cause.message})` : ""}`); }
  if (crypto.createHash("sha512").update(zip).digest("hex") !== RUNTIME.sha512) throw new NotMeasured("the fetched .NET runtime has another SHA-512 than the pinned one; it was not unpacked");
  const dir = path.join(WORK, "dotnet10"), file = path.join(WORK, "runtime.zip");
  fs.mkdirSync(dir); fs.writeFileSync(file, zip);
  // Windows' own tar reads zip files; the one of Git, which may stand first on PATH, does not.
  const t = sh(path.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe"), ["-xf", file, "-C", dir]);
  if (t.rc !== 0) throw new NotMeasured(`the .NET runtime could not be unpacked: ${t.error} ${t.err.trim().slice(0, 200)}`);
  return { exe: path.join(dir, "dotnet.exe"), from: "fetched for this run, SHA-512 as pinned, removed at the end" };
}
const MODERN = { core: true, tail: true, entries: "_entries", module: "Sample" };

async function cells() {
  const wanted = [];
  wanted.push(["net10-x64", ".NET 10, 64-bit", async () => {
    const d = await dotnet10(), v = sh(d.exe, ["--list-runtimes"], { env: cleanEnv() }).out.match(/^Microsoft\.NETCore\.App 10\.\S+/gm);
    if (!v) throw new NotMeasured("no .NET 10 runtime answered");
    result.env.dotnet = { from: d.from, runtimes: v };
    return { ...MODERN, cmd: [d.exe, SAMPLE], unoptimised: [d.exe, SAMPLE_UNOPTIMISED] };
  }]);
  if (A["framework-sample"]) wanted.push(["framework-sample", "the Framework sample on modern .NET (only a test of the harness)", async () => ({ ...MODERN, tail: false, module: "win48", cmd: [path.resolve(A.dotnet), path.resolve(A["framework-sample"])], unoptimised: [path.resolve(A.dotnet), path.resolve(A["framework-sample-unoptimised"])] })]);
  if (WIN) wanted.push(["framework-x64", ".NET Framework, 64-bit", async () => {
    const q = sh("reg", ["query", "HKLM\\SOFTWARE\\Microsoft\\NET Framework Setup\\NDP\\v4\\Full", "/v", "Release"]).out.match(/Release\s+REG_DWORD\s+0x([0-9a-f]+)/i);
    const release = q ? parseInt(q[1], 16) : null;
    result.env.framework = { release, name: release === null ? "not known" : release >= 533320 ? "4.8.1" : release >= 528040 ? "4.8" : "older than 4.8" };
    const csc = path.join(process.env.SystemRoot ?? "C:\\Windows", "Microsoft.NET", "Framework64", "v4.0.30319", "csc.exe");
    if (!fs.existsSync(csc)) throw new NotMeasured("the machine has no 64-bit .NET Framework 4 compiler");
    const build = (dir, flags) => { const exe = path.join(WORK, dir, "win48.exe"); fs.mkdirSync(path.dirname(exe));
      const r = sh(csc, ["/nologo", "/platform:x64", ...flags, "/out:" + exe, path.join(HERE, "framework", "Win.cs"), path.join(HERE, "framework", "WinMem.cs")]);
      if (r.rc !== 0) throw new NotMeasured("the Framework sample did not compile: " + (r.error + r.out + r.err).slice(0, 400)); return [exe]; };
    return { core: false, tail: false, entries: "entries", module: "win48", cmd: build("release", ["/optimize+"]), unoptimised: build("unoptimised", ["/optimize-", "/debug+"]) };
  }]);
  if (ONLY !== "all" && !wanted.some(([name]) => name === ONLY)) throw new Error(`no runtime "${ONLY}" here; known: all, ${wanted.map(([name]) => name).join(", ")}`);
  // The calls of every runtime first, then the objects: a heap picture that never comes may use up the time, and must not cost the other runtime its turn.
  const ready = [];
  const step = async (name, c, what) => {
    try { await what(); } catch (e) {
      if (!(e instanceof NotMeasured)) problem(`${name}: ${e.stack ?? e}`);
      c.checks.push({ group: "cell", name: "the rest of this runtime", expected: "measured", measured: mask(e.message), state: "NOT MEASURED" });
      log(`NOT MEASURED ${name}: ${e.message}`);
    }
  };
  for (const [name, label, make] of wanted) {
    if (ONLY !== "all" && ONLY !== name) continue;
    log(`\n=== ${name}: ${label}: calls`);
    const c = (result.cells[name] = { label, checks: [], controls: [], starts_with_profiler: 0, ended_badly: 0 });
    await step(name, c, async () => {
      const cell = { ...(await make()), label, env: {}, record: c };
      c.core = cell.core; c.tail = cell.tail;
      c.clr = plain(cell, "basic", [1]).match(/clr=(\S+)/)?.[1] ?? null;
      if (WIN && !findRegister(cell, c)) throw new NotMeasured("no register gives the exact counts, so nothing else can be judged");
      callGroups(cell, c); meltedMethods(cell, c); costAndLoading(cell, c);
      ready.push([name, c, cell]);
    });
  }
  for (const [name, c, cell] of ready) {
    log(`\n=== ${name}: ${c.label}: objects`);
    await step(name, c, async () => memoryGroups(cell, c));
  }
}

/**
 * One verdict for several groups. RIGHT needs every check to pass and every control of these groups to have gone red: a control that stayed green,
 * or that could not look, proves nothing, whatever another control showed.
 */
function judge(c, groups) {
  const checks = c.checks.filter((x) => groups.includes(x.group) || x.group === "cell");
  if (checks.some((x) => x.state === "FAIL")) return "WRONG";
  if (!checks.length || checks.some((x) => x.state === "NOT MEASURED")) return "NOT MEASURED";
  const open = [...c.controls.filter((x) => groups.includes(x.group) && x.state !== "RED").map((x) => `control "${x.broken}" of ${x.group}: ${x.state}`),
    ...checks.filter((x) => x.control_was_red === false).map((x) => `no control of ${x.group} turned "${x.name}" red`)];
  return open.length ? `NOT PROVED (${open.join("; ")})` : "RIGHT";
}

function summary() {
  const lines = []; let failed = 0, blind = 0;
  for (const c of Object.values(result.cells)) {
    const count = (state) => c.checks.filter((x) => x.state === state).length;
    const weak = c.checks.filter((x) => x.state !== "NOT MEASURED" && x.control_was_red === false).length + c.controls.filter((x) => x.state === "NOT RED").length;
    const unseen = count("NOT MEASURED") + c.controls.filter((x) => x.state === "NOT MEASURED").length + Object.values(c.melted ?? { none: { verdict: "NOT MEASURED" } }).filter((x) => x.verdict === "NOT MEASURED").length + (c.cost?.wall_ns ? 0 : 1);
    failed += count("FAIL") + weak; blind += unseen;
    const counts = ["register", "calls", "exceptions", "threads", "tail calls", "time", "melted methods", "loading"], objects = ["allocations", "collections", "live objects", "identity", "leaks", "holders"];
    c.verdict = { calls: judge(c, counts), objects: judge(c, objects) };
    lines.push(`${c.label}: calls ${c.verdict.calls}, objects ${c.verdict.objects}. ${count("PASS")} checks pass, ${count("FAIL")} fail, ${unseen} not measured, ${weak} without a red control.`);
    for (const [k, v] of Object.entries(c.melted ?? {})) lines.push(`${c.label}: small methods without "never inline", ${k}: ${v.verdict}${v.of ? ` (${v.counted} of ${v.of} calls counted)` : ""}.`);
    lines.push(c.cost?.wall_ns ? `${c.label}: ${c.cost.everything_ns_per_call.toFixed(1)} ns for each call.` : `${c.label}: cost of a call not measured.`);
    if (c.tail === false) lines.push(`${c.label}: tail calls were NOT TESTED (its sample has none), so "calls" speaks of all the others.`);
    if (WIN && c.core === false) lines.push(`${c.label}: ${c.starts_with_profiler} starts with the profiler. Windows most likely wrote one entry for each into its event log "Application" (source ".NET Runtime"), and one small file win48.exe.log into AppData\\Local\\Microsoft\\CLR_v4.0\\UsageLogs. Both stay; the harness looks at neither.`);
    if (WIN && c.ended_badly) lines.push(`${c.label}: ${c.ended_badly} samples ended badly. Windows may have written an entry and an error report for each.`);
  }
  if (!Object.keys(result.cells).length) { blind += 1; lines.push("No runtime was looked at."); }
  return { lines, code: failed || result.problems.length ? 1 : blind ? 6 : 0 };
}

let code = 1;
try {
  result.library_sha256 = crypto.createHash("sha256").update(fs.readFileSync(LIB)).digest("hex");
  result.env.system = `${os.type()} ${os.release()} ${process.arch}, ${os.availableParallelism()} processors, Node ${process.versions.node}`;
  if (WIN) result.env.vcruntime140 = NO_VCRUNTIME ? "missing in System32" : "there";
  log(`library SHA-256 ${result.library_sha256}\n${result.env.system}${NO_VCRUNTIME ? "\nvcruntime140.dll is missing in System32; the library most likely can't be loaded" : ""}`);
  await cells();
} catch (e) { problem(e.stack ?? String(e)); } finally {
  try { fs.rmSync(WORK, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 }); } catch (e) { problem("the work folder could not be removed: " + e.message); }
  result.cleaned_up = !fs.existsSync(WORK);
  if (!result.cleaned_up) problem("the work folder is still there");
  const s = summary(); code = s.code;
  result.finished = new Date().toISOString(); result.summary = s.lines; result.exit = code;
  const text = JSON.stringify(result, null, 1);
  // The last guard: a file that still holds a private name isn't written at all.
  if (mask(text) !== text) { code = 1; log("::error::the results hold a private name or folder and were not written"); } else fs.writeFileSync(path.join(OUT, "results.json"), text);
  log(`\n${s.lines.join("\n")}\nwork folder removed: ${result.cleaned_up}; exit ${code}`);
  if (process.env.GITHUB_STEP_SUMMARY) fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, mask(s.lines.map((l) => "- " + l).join("\n")) + "\n");
}
process.exitCode = code;
