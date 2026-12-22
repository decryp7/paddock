// Harness for the in-process profiler trial. Runs the same checks on every runtime cell it is given and writes <out>/results-<platform>.json.
// Plain Node (no packages). Works on macOS (to test the harness) and on the Windows runner. Starts only children of its own.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import crypto from "node:crypto";
import { fileURLToPath } from "node:url";

const A = Object.fromEntries(process.argv.slice(2).map((a) => { const m = a.match(/^--([^=]+)(?:=(.*))?$/); return m ? [m[1], m[2] ?? "1"] : [a, "1"]; }));
const HERE = path.dirname(fileURLToPath(import.meta.url));
const OUT = path.resolve(A.out || path.join(HERE, "out"));
const WIN = process.platform === "win32";
const PLATFORM = WIN ? "windows" : process.platform === "darwin" ? "macos" : "linux";
const LIB = path.resolve(A.lib || path.join(HERE, WIN ? "trialprof.dll" : "libtrialprof.dylib"));
const SAMPLE = path.resolve(A.sample || path.join(HERE, "sample", "Sample.dll"));
const CLSID = "{11111111-2222-3333-4444-555555555555}";
const WORK = fs.mkdtempSync(path.join(A.work ? path.resolve(A.work) : os.tmpdir(), "profwin-"));
fs.mkdirSync(OUT, { recursive: true });
const log = (...x) => console.log(...x);
const result = { platform: PLATFORM, arch: process.arch, started: new Date().toISOString(), run: { id: A["run-id"] || "", commit: A.commit || "", job: A.job || "" },
  library_sha256: crypto.createHash("sha256").update(fs.readFileSync(LIB)).digest("hex"), env: {}, cells: {}, notes: [], errors: [] };

function sh(cmd, args, opt = {}) {
  const r = spawnSync(cmd, args, { encoding: "utf8", timeout: opt.timeout || 120000, env: opt.env || process.env, cwd: opt.cwd, maxBuffer: 64 << 20, windowsHide: true });
  return { rc: r.status, out: r.stdout || "", err: r.stderr || "", signal: r.signal, error: r.error ? String(r.error.message || r.error) : "" };
}
const ver = (cmd, args) => { const r = sh(cmd, args, { timeout: 20000 }); return r.error ? "not found" : (r.out + r.err).trim().split(/\r?\n/)[0]; };

// Runner facts only: no machine name, user name or paths.
function gatherEnv() {
  const e = result.env;
  e.os = `${os.type()} ${os.release()} ${os.arch()}`;
  if (WIN) e.windows_version = sh("cmd", ["/c", "ver"]).out.trim();
  e.node = process.version;
  e.python = ver(WIN ? "python" : "python3", ["--version"]);
  e.cpu_count = os.cpus().length; e.ram_gb = Math.round(os.totalmem() / 2 ** 30);
  if (WIN) {
    const r = sh("reg", ["query", "HKLM\\SOFTWARE\\Microsoft\\NET Framework Setup\\NDP\\v4\\Full", "/v", "Release"]);
    const m = r.out.match(/Release\s+REG_DWORD\s+0x([0-9a-f]+)/i);
    e.framework_release = m ? parseInt(m[1], 16) : null;
    e.framework_name = e.framework_release >= 528040 ? ".NET Framework 4.8 or later" : e.framework_release >= 461808 ? ".NET Framework 4.7.2" : e.framework_release ? ".NET Framework 4.x (release " + e.framework_release + ")" : "not found";
  }
  e.load_at_start = os.loadavg();
}

// The .NET 10 x64 runtime: the installed one, else the pinned zip checked against releases.json, unpacked in the job folder and removed at the end.
async function ensureDotnet() {
  if (A.dotnet) return { exe: path.resolve(A.dotnet), source: "given", runtimes: ver(path.resolve(A.dotnet), ["--list-runtimes"]) };
  for (const c of WIN ? ["dotnet", "C:\\Program Files\\dotnet\\dotnet.exe"] : ["dotnet"]) {
    const r = sh(c, ["--list-runtimes"], { timeout: 30000 }); if (r.error) continue;
    const lines = r.out.split(/\r?\n/).filter((l) => l.startsWith("Microsoft.NETCore.App 10."));
    const x64 = !WIN || /RID:\s+win-x64/.test(sh(c, ["--info"], { timeout: 30000 }).out);
    if (lines.length && x64) return { exe: c, source: "installed on the runner", runtimes: lines.join("; ") };
  }
  if (!WIN || A["no-download"]) return null;
  const v = A["dotnet-version"] || "10.0.16";
  const rel = await (await fetch("https://builds.dotnet.microsoft.com/dotnet/release-metadata/10.0/releases.json")).json();
  const file = rel.releases.find((r) => r["release-version"] === v)?.runtime?.files?.find((f) => f.rid === "win-x64" && f.name.endsWith(".zip"));
  if (!file) throw new Error("releases.json has no win-x64 runtime zip for " + v);
  const buf = Buffer.from(await (await fetch(file.url)).arrayBuffer());
  const h = crypto.createHash("sha512").update(buf).digest("hex");
  if (h !== file.hash) throw new Error("hash mismatch for the runtime zip");
  const dir = path.join(WORK, "dotnet10"); fs.mkdirSync(dir);
  const z = path.join(WORK, "rt.zip"); fs.writeFileSync(z, buf);
  const t = sh("tar", ["-xf", z, "-C", dir]); if (t.rc !== 0) throw new Error("unpack failed: " + t.err);
  fs.rmSync(z);
  result.env.dotnet_download = { bytes: buf.length, sha512_equal_to_releases_json: true, removed_at_end: true };
  const exe = path.join(dir, "dotnet.exe");
  return { exe, source: "downloaded zip (sha512 equal to releases.json), unpacked in the job folder", runtimes: ver(exe, ["--list-runtimes"]) };
}

function profEnv(cell, out, extra) {
  const e = { ...process.env };
  for (const k of Object.keys(e)) if (/^(CORECLR_|COR_|PROF_|DOTNET_gc)/.test(k)) delete e[k];
  const pre = cell.core ? "CORECLR_" : "COR_";
  e[pre + "ENABLE_PROFILING"] = "1"; e[pre + "PROFILER"] = CLSID; e[pre + "PROFILER_PATH"] = LIB; e[pre + "PROFILER_PATH_64"] = LIB;
  e.PROF_MODE = "enterleave"; e.PROF_OUT = out; e.DOTNET_TieredPGO = "1"; e.DOTNET_CLI_TELEMETRY_OPTOUT = "1"; e.DOTNET_NOLOGO = "1";
  return Object.assign(e, extra || {});
}
let counter = 0;
function run(cell, scenario, args = [], env = null, opt = {}) {
  const out = path.join(WORK, `o${++counter}.txt`);
  const cmd = cell.cmd.concat([scenario], args.map(String));
  const e = env === "none" ? { ...process.env } : profEnv(cell, out, env);
  const r = sh(cmd[0], cmd.slice(1), { env: e, timeout: opt.timeout || 180000 });
  const rep = fs.existsSync(out) ? fs.readFileSync(out, "utf8") : "";
  const snaps = fs.existsSync(out + ".snapshots") ? fs.readFileSync(out + ".snapshots", "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l)) : [];
  for (const x of [out, out + ".snapshots", out + ".heap"]) if (fs.existsSync(x)) fs.rmSync(x);
  const fns = {}, hdr = {}; let probe = null;
  for (const l of rep.split(/\r?\n/)) {
    if (l.startsWith("PROF ")) for (const kv of l.split(" ").slice(1)) { const [k, v] = kv.split("="); hdr[k] = v; }
    else if (l.startsWith("FN ")) {
      const m = l.match(/^FN (.*) id=(\d+) enter=(\d+) leave=(\d+) tail=(\d+) unwound=(\d+) incl_ns=(\d+) excl_ns=(\d+) children_calls=(\d+) active=(\d+)/);
      if (!m) continue;
      const v = { enter: +m[3], leave: +m[4], tail: +m[5], unwound: +m[6], incl: +m[7], excl: +m[8], children: +m[9], active: +m[10] };
      const d = (fns[m[1]] ||= { enter: 0, leave: 0, tail: 0, unwound: 0, incl: 0, excl: 0, children: 0, active: 0 });
      for (const k in v) d[k] += v[k];
    } else if (l.startsWith("PROBE\t")) probe = l.split("\t").slice(1);
  }
  return { rc: r.rc, error: r.error, stdout: r.out, stderr: r.err, report: rep, hdr, fns, probe, snaps };
}
const f = (r, n, k) => (r.fns[n] ? r.fns[n][k] : 0);
const bad = (r) => Object.entries(r.fns).filter(([, v]) => v.enter !== v.leave + v.tail + v.unwound + v.active).map(([n]) => n);
const kv = (line) => Object.fromEntries([...line.matchAll(/(\w+)=(\S+)/g)].map((m) => [m[1], m[2]]));

function check(c, group, name, expected, measured, ok) { c.checks.push({ group, name, expected: String(expected), measured: String(measured), ok: !!ok }); log((ok ? "PASS " : "FAIL ") + `${group}: ${name}: expected ${expected} measured ${measured}`); }
function control(c, group, name, redCount) { c.controls.push({ group, name, red: redCount > 0, failing: redCount }); log(`  control ${name}: ${redCount > 0 ? "RED as required (" + redCount + " fail)" : "NOT RED"}`); }
const emit = (c, group, ctl, res) => { if (!ctl) res.forEach((x) => check(c, group, ...x)); return res.filter((x) => !x[3]).length; };

function basicChecks(cell, c, env, ctl) {
  const n = 1000000; const r = run(cell, "basic", [n], env); const W = "Workload::";
  return emit(c, "calls", ctl, [
    ["A enter and leave", n, `${f(r, W + "A", "enter")} / ${f(r, W + "A", "leave")}`, f(r, W + "A", "enter") === n && f(r, W + "A", "leave") === n],
    ["B enter", 1000, f(r, W + "B", "enter"), f(r, W + "B", "enter") === 1000],
    ["enter = leave + tail + unwound + active for every function", "none off", bad(r).length ? "off: " + bad(r).slice(0, 3).join(",") : "none off", bad(r).length === 0 && Object.keys(r.fns).length > 0]]);
}
function excChecks(cell, c, env, ctl) {
  const r = run(cell, "exceptions", [], env); const W = "Workload::"; const res = [];
  res.push(["ExOuter enter / leave", "1000 / 1000", `${f(r, W + "ExOuter", "enter")} / ${f(r, W + "ExOuter", "leave")}`, f(r, W + "ExOuter", "enter") === 1000 && f(r, W + "ExOuter", "leave") === 1000]);
  for (const nme of ["ExMid", "ExThrower"]) { const t = [f(r, W + nme, "enter"), f(r, W + nme, "leave"), f(r, W + nme, "unwound")]; res.push([`${nme} enter, leave, unwound`, "1000, 0, 1000", t.join(", "), t.join() === "1000,0,1000"]); }
  res.push(["enter = leave + tail + unwound + active for every function", "none off", bad(r).length ? "off: " + bad(r).slice(0, 3).join(",") : "none off", bad(r).length === 0 && Object.keys(r.fns).length > 0]);
  res.push(["shadow stack balanced", "stack_mismatches=0", "stack_mismatches=" + r.hdr.stack_mismatches, r.hdr.stack_mismatches === "0"]);
  return emit(c, "exceptions", ctl, res);
}
function threadChecks(cell, c, env, ctl) {
  const r = run(cell, "threads", [2000000], env);
  return emit(c, "threads", ctl, [["8 threads: A enter", 16000000, f(r, "Workload::A", "enter"), f(r, "Workload::A", "enter") === 16000000], ["8 threads: B enter", 8000, f(r, "Workload::B", "enter"), f(r, "Workload::B", "enter") === 8000]]);
}
function busyChecks(cell, c, env, ctl) {
  const r = run(cell, "busy", [], env); const W = "Workload::"; const ms = (n) => f(r, W + n, "incl") / 1e6; const res = [];
  for (const n of ["Busy10ms", "Busy1ms", "Busy100us", "Busy10us"]) res.push([`${n}: total time (always 100 ms of planted busy work)`, "100.0 to 103.0 ms", ms(n).toFixed(2) + " ms", ms(n) >= 100 && ms(n) <= 103]);
  const outer = ms("Outer"), inner = ms("Inner");
  res.push(["Outer x20 (each: 5 ms own work plus three 2 ms calls): total time", "220.0 to 226.0 ms", outer.toFixed(2) + " ms", outer >= 220 && outer <= 226]);
  res.push(["Inner x60 (2 ms each): total time", "120.0 to 124.0 ms", inner.toFixed(2) + " ms", inner >= 120 && inner <= 124]);
  return emit(c, "time", ctl, res);
}

// Windows x64: which register carries the client id is found by trying each candidate on the basic scenario; the probe line is a second witness.
function pickRegister(cell, c) {
  const names = ["rcx", "rdx", "r8", "r9", "r10", "r11", "r14", "r15"];
  const p = run(cell, "basic", [1000], { PROF_PROBE: "1" });
  c.probe = p.probe ? Object.fromEntries(p.probe.map((s) => s.split("="))) : null;
  log("probe line:", JSON.stringify(c.probe), "rc", p.rc);
  const tries = [];
  for (let k = 0; k < 8; k++) {
    const r = run(cell, "basic", [1000000], { PROF_IDREG: String(k) });
    const ok = f(r, "Workload::A", "enter") === 1000000 && f(r, "Workload::B", "enter") === 1000;
    tries.push({ reg: names[k], A_enter: f(r, "Workload::A", "enter"), B_enter: f(r, "Workload::B", "enter"), rc: r.rc, ok });
    if (ok) { c.register = { name: names[k], tries }; return k; }
  }
  c.register = { name: null, tries }; return null;
}

function cellSuite(name, cell) {
  log(`\n=== cell ${name}: ${cell.label}`);
  const c = { label: cell.label, runtime: cell.runtime, checks: [], controls: [] }; result.cells[name] = c;
  const base = {};
  if (WIN) { const k = pickRegister(cell, c); if (k === null) { result.errors.push(`${name}: no register candidate gave exact counts`); return c; } base.PROF_IDREG = String(k); }
  const E = (x) => ({ ...base, ...(x || {}) });
  basicChecks(cell, c, E(), false); control(c, "calls", "no module matches the filter", basicChecks(cell, c, E({ PROF_FILTER_MODULE: "NoSuchModule" }), true));
  excChecks(cell, c, E(), false); control(c, "exceptions", "exception unwinding switched off", excChecks(cell, c, E({ PROF_NO_UNWIND: "1" }), true));
  threadChecks(cell, c, E(), false); control(c, "threads", "one shared table instead of one per thread", threadChecks(cell, c, E({ PROF_SHARED: "1", PROF_LEVEL: "0" }), true));
  busyChecks(cell, c, E(), false); control(c, "time", "clock switched off", busyChecks(cell, c, E({ PROF_CLOCK_OFF: "1" }), true));
  const N = 20000000; const med = (a) => a.slice().sort((x, y) => x - y)[Math.floor(a.length / 2)];
  const wall = (env) => { const r = run(cell, "empty", [N], env); const m = r.stdout.match(/wall_ns=(\d+)/); return m ? +m[1] : null; };
  const none = [], l0 = [], l3 = [];
  for (let i = 0; i < 3; i++) { none.push(wall("none")); l0.push(wall(E({ PROF_LEVEL: "0", PROF_FILTER_MODULE: cell.module }))); l3.push(wall(E({ PROF_FILTER_MODULE: cell.module }))); }
  c.overhead = { calls: N, none_ns: none, counts_only_ns: l0, counts_time_edges_ns: l3, extra_ns_per_call_counts_only: (med(l0) - med(none)) / N, extra_ns_per_call_counts_time_edges: (med(l3) - med(none)) / N, load_at_measurement: os.loadavg() };
  log("overhead", JSON.stringify(c.overhead));
  const r = run(cell, "basic", [1000], E()); const goodSeen = r.report.length > 0;
  const bw = profEnv(cell, path.join(WORK, "bad.txt"), E());
  for (const k of ["PROFILER_PATH", "PROFILER_PATH_64"]) bw[(cell.core ? "CORECLR_" : "COR_") + k] = path.join(WORK, "no-such-profiler.dll");
  const rb = sh(cell.cmd[0], cell.cmd.slice(1).concat(["basic", "1000"]), { env: bw }); const badSeen = fs.existsSync(path.join(WORK, "bad.txt"));
  check(c, "failed load", "a wrong profiler path is noticed", "program runs on and exits 0; a report appears with the right path and none with the wrong one", `right path: report ${goodSeen ? "yes" : "no"}; wrong path: report ${badSeen ? "yes" : "no"}, program exit code ${rb.rc}`, goodSeen && !badSeen && rb.rc === 0 && /sample done/.test(rb.out));
  return c;
}

function allocTables(rep) {
  const bym = {};
  for (const l of rep.split(/\r?\n/)) { const p = l.split("\t"); if (p[0] === "ALLOCBY") bym[p[1] + "|" + p[2]] = [+p[3], +p[4]]; }
  return bym;
}
function memoryChecks(cell, c) {
  log("\n--- memory");
  const TR = [["MakeSmall", "Small", 100000], ["MakeSmallArrays", "Slot[]", 10000], ["MakeStrings", "System.String", 5000], ["MakeGenInt", "Gen`1<System.Int32>", 20000], ["MakeGenStr", "Gen`1<System.String>", 10000], ["MakeLoh", "System.Int64[]", 20], ["AllocA", "ByA", 1000], ["AllocB", "ByB", 2000], ["ThreadWork", "ThreadObj", 100000]];
  c.alloc_rows = [];
  const alloc = (env, ctl) => {
    const r = run(cell, "alloc", [], { PROF_MEM: "alloc", PROF_FILTER_MODULE: "Sample", PROF_LEVEL: "1", ...env });
    const truth = {}; for (const m of r.stdout.matchAll(/phase name=(\w+) count=\d+ bytes_truth=(\d+)/g)) truth[m[1]] = +m[2];
    const bym = allocTables(r.report); let fails = 0;
    for (const [ph, cls, cnt] of TR) {
      const [cc, bb] = bym["MemScenarios::" + ph + "|" + cls] || [0, 0]; const bt = truth[ph] || 0;
      const okc = cc === cnt || (!ctl && cls === "System.String" && cc === cnt + 1), okb = bt > 0 && Math.abs(bb - bt) <= 0.02 * bt;
      if (!ctl) { c.alloc_rows.push({ phase: ph, cls, count_expected: cnt, count: cc, bytes_truth: bt, bytes: bb, ok: okc && okb }); check(c, "alloc", `${cls} by ${ph}`, `${cnt} objects (one extra string allowed), ${bt} B (+-2%)`, `${cc} objects, ${bb} B`, okc && okb); }
      fails += !(okc && okb);
    }
    return fails;
  };
  alloc({}, false); control(c, "alloc", "callback does nothing", alloc({ PROF_ALLOC_NOOP: "1" }, true));
  const gcr = run(cell, "memtime", [], { PROF_MEM: "gc,suspend" });
  const pts = gcr.stdout.split(/\r?\n/).filter((l) => l.includes("RESULT mem ")).map(kv); const fin = pts.find((p) => p.label === "final");
  const gcs = gcr.report.split(/\r?\n/).filter((l) => l.startsWith("GC\t")).map((l) => l.split("\t"));
  if (fin) {
    const g = gcs.find((x) => +x[1] === +fin.gc_index); const sz = g ? g[6].split(",").map(Number) : []; const tr = [fin.g0, fin.g1, fin.g2, fin.loh, fin.poh].map(Number);
    check(c, "gc", "GC records equal GC.CollectionCount(0)", fin.count0, gcs.length, gcs.length === +fin.count0);
    check(c, "gc", "sizes by age group at the last GC equal GC.GetGCMemoryInfo", tr.join(","), sz.join(","), sz.join() === tr.join());
    const pp = g ? +g[5] : 0, tp = +fin.gc_pause_ns; check(c, "gc", "last GC pause against GCMemoryInfo (+-10% or 0.3 ms)", tp + " ns", pp + " ns", Math.abs(pp - tp) <= Math.max(0.1 * tp, 300000));
    c.memtime = { points: pts, gcs: gcs.map((x) => ({ index: +x[1], reason: +x[2], gens: +x[3], span_ns: +x[4], pause_ns: +x[5], sizes: x[6].split(",").map(Number) })) };
  } else check(c, "gc", "memtime sample produced its result lines", "yes", "no", false);
  const gcoff = run(cell, "memtime", [], { PROF_MEM: "alloc" }); control(c, "gc", "GC events off", gcoff.report.split(/\r?\n/).some((l) => l.startsWith("GC\t")) ? 0 : 1);
  const live = (drop) => { const r = run(cell, "live", [drop], { PROF_MEM: "heap" }); const s = r.snaps[0]; const t = {}; if (s) for (const x of s.types) t[x.n] = x; return t; };
  const L = live(0); const TL = { Small: [50001, 24 * 50001], "Slot[]": [1000, 88000], "Gen`1<System.Int32>": [10000, 240000], "Gen`1<System.String>": [5000, 120000], "System.Int64[]": [20, 2000480] };
  c.live_rows = [];
  for (const [n, [cn, bn]] of Object.entries(TL)) { const m = L[n] || { c: 0, b: 0 }; c.live_rows.push({ type: n, count_expected: cn, count: m.c, bytes_expected: bn, bytes: m.b }); check(c, "live", `live ${n} after full GC`, `${cn} objects, about ${bn} B`, `${m.c} objects, ${m.b} B`, m.c === cn && Math.abs(m.b - bn) <= 0.02 * bn + 64); }
  const L2 = live(1); control(c, "live", "sample drops them", (L2.Small ? L2.Small.c : 0) <= 1 ? 1 : 0);
  const trk = (env) => { const r = run(cell, "track", [], { PROF_MEM: "track,heap", PROF_TRACK_TYPE: "Tracked", ...env }); return r.snaps[0] ? r.snaps[0].tracked : { ids: -1 }; };
  const t1 = trk({}); check(c, "identity", "objects still tracked after 100,000 allocated, 10,000 kept, several compacting GCs", "10000", `${t1.ids} (${t1.remapped} moves followed, ${t1.removed} freed)`, t1.ids === 10000 && t1.remapped > 0);
  const t2 = trk({ PROF_NO_REMAP: "1" }); control(c, "identity", "moves not followed", t2.ids !== 10000 ? 1 : 0); c.tracked = t1; c.tracked_control = t2;
  const leaks = (arg) => run(cell, "leaks", [arg], { PROF_MEM: "heap" }).snaps;
  const detect = (snaps, k = 5, noise = 10) => { const rounds = snaps.length, series = {}; snaps.forEach((s, i) => { for (const t of s.types) (series[t.n] ||= new Array(rounds).fill(0))[i] = t.c; }); const found = {}; for (const [n, seq] of Object.entries(series)) { const d = seq.slice(1).map((v, i) => v - seq[i]).slice(-k); if (d.every((x) => x >= noise)) found[n] = d; } return { found, series }; };
  const s1 = leaks(1); const d1 = detect(s1); const EXP = { StaticLeak: 1000, EventSub: 500, CacheEntry: 300, TimerHolder: 50 };
  for (const [t, nn] of Object.entries(EXP)) { const d = d1.found[t] || []; check(c, "leak", `leaking type ${t} reported with its exact growth`, `+${nn} each round`, d.length ? "+" + [...new Set(d)].join(",") : "not reported", d.length > 0 && d.every((x) => x === nn)); }
  for (const t of ["Churn", "BoundedEntry"]) check(c, "leak", `non-leaking type ${t} not reported`, "not reported", d1.found[t] ? "reported" : "not reported", !d1.found[t]);
  const s0 = leaks(1000); const d0 = detect(s0); control(c, "leak", "leaking code off", Object.keys(EXP).some((t) => d0.found[t]) ? 0 : 1);
  const s2 = leaks(2); const d2 = detect(s2).found.StaticLeak || []; control(c, "leak", "doubled number of leaked objects", d2.length && d2.every((x) => x === 1000) ? 0 : 1);
  c.leak_series = Object.fromEntries([...Object.keys(EXP), "Churn", "BoundedEntry", "System.Action"].map((t) => [t, d1.series[t] || null])); c.leak_found = d1.found;
  const paths = Object.fromEntries((s1[s1.length - 1]?.paths || []).map((p) => [p.type, p])); c.leak_paths = {};
  const chain = (t) => (paths[t]?.chain || []).map((x) => x.class + (x.field ? "." + x.field : "")).join(" -> ");
  const PE = { StaticLeak: ["List`1<StaticLeak>._items"], EventSub: ["System.Action._invocationList", "System.Action._target"], CacheEntry: ["Dictionary`2<System.Int32,CacheEntry>._entries"] };
  for (const [t, parts] of Object.entries(PE)) { const ch = paths[t]?.found ? chain(t) : ""; c.leak_paths[t] = ch; check(c, "path", `root path of ${t}`, "chain contains " + parts.join(", "), (paths[t]?.root?.kind || "none") + ": " + ch, ch && parts.every((p) => ch.includes(p))); }
}

(async () => {
  gatherEnv();
  log("env", JSON.stringify(result.env));
  const cells = [];
  const dn = A["skip-net10"] ? null : await ensureDotnet().catch((e) => { result.errors.push("dotnet: " + e.message); return null; });
  if (dn) { result.env.dotnet = dn; cells.push(["net10-x64", { cmd: [dn.exe, SAMPLE], core: true, label: ".NET 10, x64", runtime: dn.runtimes, module: "Sample", memory: true }]); }
  else if (!A["skip-net10"]) result.notes.push("no .NET 10 x64 runtime could be used");
  if (WIN && !A["skip-fw"]) {
    const csc = path.join(process.env.WINDIR || "C:\\Windows", "Microsoft.NET", "Framework64", "v4.0.30319", "csc.exe");
    const exe = path.join(WORK, "win48.exe");
    const cr = fs.existsSync(csc) ? sh(csc, ["/nologo", "/optimize+", "/platform:x64", "/out:" + exe, path.join(HERE, "win", "Win.cs")]) : { rc: -1, out: "", err: "csc.exe not found" };
    result.env.fw_compile = { rc: cr.rc, out: (cr.out + cr.err).slice(0, 400) };
    if (cr.rc === 0) { const v = sh(exe, ["basic", "1"]); cells.push(["fw-x64", { cmd: [exe], core: false, label: ".NET Framework, x64 (sample built by the runner's own csc.exe)", runtime: result.env.framework_name + "; CLR " + ((v.out.match(/clr=(\S+)/) || [])[1] || "?"), module: "win48" }]); }
    else result.errors.push("Framework sample did not compile: " + (cr.out + cr.err).slice(0, 300));
  }
  for (const [name, cell] of cells) {
    try { const c = cellSuite(name, cell); if (c && cell.memory && !A["no-memory"] && !result.errors.length) memoryChecks(cell, c); } catch (e) { result.errors.push(`${name}: ${e.stack || e}`); log("ERROR", e.stack || e); }
  }
  result.finished = new Date().toISOString();
  let nfail = 0, nctl = 0;
  for (const c of Object.values(result.cells)) { nfail += c.checks.filter((x) => !x.ok).length; nctl += c.controls.filter((x) => !x.red).length; }
  result.summary = { cells: Object.keys(result.cells), checks: Object.values(result.cells).reduce((a, c) => a + c.checks.length, 0), failed: nfail, controls_not_red: nctl, errors: result.errors.length };
  fs.writeFileSync(path.join(OUT, `results-${PLATFORM}.json`), JSON.stringify(result, null, 1));
  try { fs.rmSync(WORK, { recursive: true, force: true }); } catch (e) { log("cleanup:", e.message); }
  log("\nSUMMARY", JSON.stringify(result.summary));
  process.exit(nfail || nctl || result.errors.length ? 1 : 0);
})();
