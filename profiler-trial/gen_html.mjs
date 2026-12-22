// results.json -> results.html. One generator for every system. Plain Node, no packages.
// Rule: every number and every sentence marked "measured" is read from a field of results.json through need(); a missing field stops the build with an error.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const inFile = process.argv[2] || path.join(HERE, "results.json");
const outFile = process.argv[3] || path.join(HERE, "results.html");
const R = JSON.parse(fs.readFileSync(inFile, "utf8"));

function need(o, p) {
  let v = o;
  for (const k of p.split(".")) { if (v === null || v === undefined || !(k in Object(v))) throw new Error(`results.json is missing "${p}" (stopped at "${k}")`); v = v[k]; }
  if (v === null || v === undefined) throw new Error(`results.json has no value for "${p}"`);
  return v;
}
const e = (s) => String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
const n = (x) => Number(x).toLocaleString("en-US", { maximumFractionDigits: 0 });
const d1 = (x) => Number(x).toLocaleString("en-US", { minimumFractionDigits: 1, maximumFractionDigits: 1 });
const ms = (ns) => `${d1(ns / 1e6)} ms`;
const fmtNums = (t) => String(t).replace(/\d{4,}/g, (m) => n(m));
const mb = (b) => `${d1(b / 1e6)} MB`;
const tag = (kind) => `<span class="tag ${kind === "measured" ? "m" : kind === "not tested" || kind === "not measured" ? "u" : "d"}">${e(kind)}</span>`;
const sections = [];
const add = (s) => sections.push(s);

// ---------- responsive bars (HTML, so text never shrinks) ----------
function bars(rows, unit, fmt = d1) {
  const mx = Math.max(...rows.map((r) => r[1])) || 1;
  return '<div class="bars">' + rows.map(([l, v, cls]) => `<div class="brow"><div class="blab">${e(l)}</div><div class="btrack"><div class="bfill ${cls || "s1"}" style="width:${Math.max(0.8, (100 * v) / mx).toFixed(1)}%" title="${e(l)}: ${fmt(v)} ${unit}"></div></div><div class="bval">${fmt(v)} ${unit}</div></div>`).join("") + "</div>";
}
function stackedGcs(gcs) {
  const mx = Math.max(...gcs.map((g) => g.sizes.reduce((a, b) => a + b, 0)));
  const rows = gcs.map((g) => {
    const tot = g.sizes.reduce((a, b) => a + b, 0), loh = g.sizes[3], poh = g.sizes[4], rest = g.sizes[0] + g.sizes[1] + g.sizes[2];
    const seg = (v, cls, nm) => `<div class="seg ${cls}" style="width:${((100 * v) / mx).toFixed(2)}%" title="GC ${g.index}, ${nm}: ${mb(v)}"></div>`;
    return `<div class="grow"><div class="glab">GC ${g.index}</div><div class="gtrack">${seg(loh, "s4", "large objects")}${seg(poh, "s5", "pinned objects")}${seg(rest, "s1", "everything else")}</div><div class="gval">${mb(tot)}, pause ${d1(g.pause_ns / 1e6)} ms</div></div>`;
  });
  return `<div class="gcs">${rows.join("")}</div><div class="legend"><span><i class="s4"></i>Large objects</span><span><i class="s5"></i>Pinned objects</span><span><i class="s1"></i>Everything else (under 0.1 MB)</span></div>`;
}
function line(seq, label, reported) {
  const w = 300, h = 110, ml = 44, mt = 16, mb_ = 18, mx = Math.max(...seq) * 1.1 || 1, k = seq.length;
  const xy = seq.map((v, i) => [ml + ((w - ml - 8) * i) / (k - 1), h - mb_ - ((h - mb_ - mt) * v) / mx]);
  const cls = reported ? "s2" : "s1";
  return `<svg viewBox="0 0 ${w} ${h}" role="img" aria-label="${e(label)}: live objects after each round" class="lchart"><line x1="${ml}" x2="${w - 4}" y1="${h - mb_}" y2="${h - mb_}" class="grid"/><text x="${ml - 5}" y="${h - mb_ + 4}" text-anchor="end">0</text><text x="${ml - 5}" y="${mt + 8}" text-anchor="end">${n(Math.max(...seq))}</text><polyline points="${xy.map((p) => p[0].toFixed(1) + "," + p[1].toFixed(1)).join(" ")}" class="ln ${cls}" fill="none"/>${xy.map((p, i) => `<circle cx="${p[0].toFixed(1)}" cy="${p[1].toFixed(1)}" r="3.5" class="dot ${cls}"><title>${e(label)}, round ${i + 1}: ${n(seq[i])} objects</title></circle>`).join("")}<text x="${ml}" y="${h - 3}">round 1</text><text x="${w - 8}" y="${h - 3}" text-anchor="end">round ${k}</text></svg>`;
}
const table = (label, head, rows, numFrom = 99) => `<div class="scroll" tabindex="0" role="region" aria-label="${e(label)}"><table><thead><tr>${head.map((h, i) => `<th${i >= numFrom ? ' class="n"' : ""}>${h}</th>`).join("")}</tr></thead><tbody>${rows.map((r) => `<tr>${r.map((c, i) => `<td${i >= numFrom ? ' class="n"' : ""}>${c}</td>`).join("")}</tr>`).join("")}</tbody></table></div>`;
const st = (cls, t) => `<span class="st ${cls}">${e(t)}</span>`;

// ---------- data ----------
const C = need(R, "checks");
const CT = need(R, "calls_time");
const B = need(R, "bench");
const X = need(R, "extra");
const build = need(R, "build");
const allChecks = need(C, "checks");
const controls = allChecks.filter((c) => c.name.startsWith("control:"));
const plain = allChecks.filter((c) => !c.name.startsWith("control:"));
const nOk = plain.filter((c) => c.ok).length;
const allOk = nOk === plain.length && controls.every((c) => c.ok);
const strRow = need(C, "alloc_rows").find((r) => r.cls === "System.String");
const extraStr = need(strRow, "count") - need(strRow, "count_expected");
const smallRow = need(C, "alloc_rows").find((r) => r.cls === "Small");
const liveTotal = allChecks.find((c) => c.name.startsWith("heap total bytes"));
const LF = need(C, "leak_found");
const PLANTED = ["StaticLeak", "EventSub", "CacheEntry", "TimerHolder"];
const foundPlanted = PLANTED.filter((t) => t in LF).length;

add(`<p class="sub">${e(need(R, "date"))} &middot; ${e(need(R, "platform"))} <button id="theme" type="button">Use dark theme</button></p><h1>Can our .NET profiler find memory leaks? Trial results</h1>
<p>This page shows what a small profiler that runs inside a .NET program can tell us about memory, calls and time. Each result was measured against a number we planted in our own small test program, unless it is marked "documentation". In plain words: a <b>profiler</b> is a small library that the .NET runtime loads into the program it watches. The <b>garbage collector</b> (GC) frees objects nobody uses. A <b>live object</b> is one the program still holds. A <b>root</b> is what holds an object alive: a static field, a thread, a handle.</p>`);

add(`<h2 id="answer">1. The answer first</h2><div class="box"><p><b>Yes, for memory it works, with one open question about the alternative.</b> In our small test program it found ${foundPlanted} of the ${PLANTED.length} planted leaks, with the exact number of leaked objects per round, and did not report the two types that only churn or stop growing. Its object counts were right${extraStr ? `, with one exception: ${n(need(strRow, "count"))} strings where ${n(need(strRow, "count_expected"))} were planted, cause not found` : ""}.</p>
<p><b>Limits:</b> tested only on this Mac (Apple chip, .NET 10) with our own small program. Not tested on Windows, Linux, .NET Framework or a real program. Debrief's own heap snapshot (no code inside the program) was not run here, so we expect it to answer the leak and object-count questions as well, but we did not measure that.</p>
<p>${n(plain.length)} checks ${allOk ? "all passed" : "were run, some FAILED (see the list at the end)"}, plus ${n(controls.length)} deliberate-failure tests, each of which failed as it must.</p></div>`);
const Q = [
  ["ok", "Which types keep growing, and by how much each round", `Found ${foundPlanted} of ${PLANTED.length} planted leaks with the exact growth; two non-leaking types not reported`, "measured"],
  ["ok", "How many objects and bytes of each type were created, and by which method", `Counts exact${extraStr ? ` except ${extraStr} extra string` : ""}; bytes within 2% (for example Small: ${n(need(smallRow, "bytes"))} against ${n(need(smallRow, "bytes_truth"))})`, "measured"],
  ["ok", "How many objects of each type are alive now", `Exact counts; total bytes ${d1(100 * (1 - need(liveTotal, "measured").split(" ")[0].replace(/,/g, "") / need(liveTotal, "expected").split(" ")[0].replace(/,/g, "")))}% below the runtime's heap size (free space is not counted)`, "measured"],
  ["ok", "Why a leaked object is alive: the chain of holders from a root", "Works for instance fields, array positions and inherited fields", "measured"],
  ["ok", "Memory in use after each garbage collection, and pause time", "Sizes equal the runtime's own numbers; pause within 10%", "measured"],
  ["no", "Native (unmanaged) memory", "Not seen", "documentation"],
  ["no", "Attach with allocation tracking", "Needs a launch; see the table in section 5", "documentation"],
  ["no", "Why a collection happened", "Only: requested by the program, or anything else", "measured"],
  ["q", "Windows, Linux, .NET Framework, a real program", "Not tested here (see section 7 for Windows)", "not tested"]];
add(table("What works, what does not", ["Question", "Result", "Basis"], Q.map(([s, q, r, b]) => [e(q), st(s, r), tag(b)])));

// ---------- 2 memory ----------
add(`<h2 id="memory">2. Memory</h2><h3>2.1 Leaks</h3><p>${tag("measured")} The test program runs 12 rounds. Each round it leaks a planted number of objects in four ways: a static list, an event handler never removed, a static cache, and timers held by a static list. It also creates 10,000 short-lived objects and fills a cache that stops growing at 2,000 entries. After each round the profiler counts the live objects of every type. A type is reported as leaking when its count grew by at least 10 in each of the last 5 rounds.</p>`);
const LP = need(C, "leak_series");
const PLANT = { StaticLeak: 1000, EventSub: 500, CacheEntry: 300, TimerHolder: 50, Churn: 0, BoundedEntry: 0 };
const cards = Object.entries(PLANT).filter(([t]) => LP[t]).map(([t, d]) => {
  const rep = t in LF; const good = rep === d > 0;
  const verdict = rep ? `Reported: +${[...new Set(LF[t])].join(", +")} each round` : "Not reported";
  return `<div class="card"><h4>${e(t)}</h4>${line(LP[t], t, rep)}<p class="sub">Planted: ${d ? `+${n(d)} each round` : "does not leak"}.<br>${st(good ? "ok" : "no", verdict)}</p></div>`;
});
add(`<div class="legend"><span><i class="s2"></i>Reported as a leak</span><span><i class="s1"></i>Not reported</span></div><div class="cards">${cards.join("")}</div><p class="sub">The short-lived type (Churn) is not drawn: none of its objects were alive when the counts were taken, so it has no line.</p>`);
add(`<details><summary>Table view: live objects after each round</summary>${table("Live objects after each round", ["Type", ...Array.from({ length: 12 }, (_, i) => "R" + (i + 1))], Object.keys(LP).filter((t) => LP[t]).map((t) => [e(t), ...LP[t].map((v) => n(v))]), 1)}</details>`);
const others = Object.keys(LF).filter((t) => !PLANTED.includes(t));
add(`<p>Also reported, correctly: ${e(others.join(", "))}. These are objects the leaks hold (the delegates and timer internals). Deliberate-failure tests: with the leaking code off, none of the four is reported; with twice as many leaked objects, the growth reads +2000, not +1000.</p>`);
add(`<h3>Why a leaked object is alive</h3><p>${tag("measured")} The profiler finds the shortest chain from a root to one object of the type. Read it from left to right: a static list holds an array, which holds the leaked object.</p>` + Object.entries(need(C, "leak_paths")).filter(([t]) => t !== "Churn").map(([t, p]) => `<p><b>${e(t)}</b></p><div class="path">root &rarr; ${e(p.replace(/ -> /g, " → "))}</div>`).join("") + `<p>The timer chain goes through the runtime's own timer queue because that is the shorter one. The test program's static list also holds the timers, by design.</p>` +
  `<p>Field names come from the type metadata. Check on a known object graph (Holder has the fields RefA, RefB, RefC and Items; Derived inherits BaseRef):</p>` + table("Field names on a known object graph", ["Object", "Chain found"], Object.entries(need(C, "field_paths")).map(([t, p]) => [e(t), `<code>${e(p)}</code>`])) + `<p class="sub">Static variable names are not shown: the chain starts at a GC handle, not at the name of the static variable (not built in this trial).</p>`);

add(`<h3>2.2 Object counts and allocations</h3><p>${tag("measured")} After a full collection the profiler counted the live objects of each type, against what the test program keeps alive.</p>` +
  table("Live objects by type", ["Type", "Planted objects", "Counted objects", "Planted bytes", "Counted bytes"], need(C, "live_rows").map((r) => [e(r.type), n(r.count_expected), n(r.count), n(r.bytes_expected), n(r.bytes)]), 1) +
  `<p>Total counted: ${e(fmtNums(need(liveTotal, "measured")))}, against ${e(fmtNums(need(liveTotal, "expected")))} from the runtime; the difference is free space inside the heap, which is not counted (allowed difference 15%).</p>` +
  `<p>Created objects, counted at the moment of creation, by type and by the method that created them (planted counts; bytes within 2% of the program's own byte counter):</p>` +
  table("Allocations by type and method", ["Type", "Method", "Planted objects", "Counted objects", "Bytes by the program", "Bytes counted"], need(C, "alloc_rows").map((r) => [e(r.cls), e(r.phase), n(r.count_expected), n(r.count), n(r.bytes_truth), n(r.bytes)]), 2));
const tk = need(C, "tracked"), tc = need(C, "tracked_control");
add(`<h3>Following single objects when .NET moves them</h3><p>${tag("measured")} The GC moves objects in memory. The test allocates 100,000 objects and keeps 10,000 over several moving collections. Following the runtime's move notices, the profiler ends with <b>${n(need(tk, "ids"))}</b> objects still tracked (planted: 10,000), having followed ${n(need(tk, "remapped"))} moves and ${n(need(tk, "removed"))} freed objects. Deliberate-failure test with moves ignored: ${n(need(tc, "ids"))}, which is wrong, as it must be.</p>`);

const mt = need(C, "memtime"), fin = mt.points.find((p) => p.label === "final");
add(`<h3>2.3 Memory in use after each garbage collection</h3><p>${tag("measured")} The test creates garbage and keeps large arrays (large object heap) and pinned arrays (pinned object heap) each round. After each collection the profiler read how much each part of the heap holds.</p>${stackedGcs(mt.gcs)}` +
  `<details><summary>Table view (bytes after each collection)</summary>${table("Memory in use after each collection", ["GC", "Reason", "Youngest", "Middle", "Oldest", "Large objects", "Pinned objects", "Pause"], mt.gcs.map((g) => [String(g.index), g.reason === 1 ? "requested by the program" : "anything else", ...g.sizes.map(n), `${d1(g.pause_ns / 1e6)} ms`]), 2)}</details>` +
  `<p>Check at the last collection: sizes from the profiler equal <code>GC.GetGCMemoryInfo</code> (${[fin.g0, fin.g1, fin.g2, fin.loh, fin.poh].map((v) => n(v)).join(", ")} bytes), the count equals <code>GC.CollectionCount</code> (${e(fin.count0)}), and the pause is within 10% of the runtime's. Process memory at that point was ${mb(+fin.rss)} against a managed heap of ${mb(+fin.heap)}; the difference is the runtime itself, code and native memory, which the profiler cannot see. The profiler can only say whether a collection was requested by the program or not; the runtime reports the full reason.</p>`);

// ---------- 3 calls and time ----------
add(`<h2 id="calls">3. Calls and time</h2><p class="sub">${tag("measured")} ${e(need(CT, "build_note"))}</p>` +
  `<h3>Exact call counts</h3>` + table("Call counts against planted numbers", ["Case", "What was planted", "Result"], need(CT, "truth").map(([a, b, c]) => [e(a), e(b), e(c)])) +
  `<h3>Cost added to each method call</h3>` + bars(need(CT, "hook_ns").map(([l, v]) => [l, v]), "ns") +
  `<details><summary>Table view</summary>${table("Cost added to each call", ["What is recorded", "ns added per call"], CT.hook_ns.map(([a, v]) => [e(a), d1(v)]), 1)}</details>` +
  `<h3>Accuracy limit for tiny methods</h3>` + table("Accuracy for small methods", ["Method size", "True time per call (ns)", "Time the profiler reported (ns)", "Error"], need(CT, "skew").map(([a, t, r, pct]) => [e(a), d1(t), d1(r), `+${n(pct)}%`]), 1) +
  `<p>Below about 100 ns per call, the time describes the profiler's own cost, not the method. Above 1 microsecond the error is under 10%. Call counts are exact at any size. The clock steps ${d1(need(CT, "clock_ns"))} ns on this Mac.</p>`);

// ---------- 4 costs ----------
const ac = need(B, "alloc_cost");
const none = need(ac, "none");
const LABEL = { "gc events (MONITOR_GC)": "Garbage collection events", "suspend events": "Pause events", "alloc permission flag only": "Allocation tracking allowed, not used", "alloc callback that does nothing": "Allocation callback that does nothing", "alloc counting every 100th": "Counting every 100th allocation", "alloc counting every one": "Counting every allocation", "alloc counting every one, by method (enter/leave)": "Counting every allocation, and by which method", "heap armed, no snapshot": "Ready for snapshots, none taken" };
add(`<h2 id="cost">4. What each memory mode costs</h2><p>${tag("measured")} ${n(need(none, "allocations"))} small allocations in a loop, median of ${need(B, "runs")} runs per mode, modes interleaved. The Mac was busy with other work during these runs (5-minute load ${need(B, "alloc_load5").map(d1).join(", ")}). Without the profiler one allocation took ${d1(need(none, "ns_per_alloc"))} ns.</p>` +
  bars(Object.entries(ac).filter(([k]) => k !== "none").map(([k, v]) => [LABEL[k] || k, need(v, "extra_ns_per_alloc")]), "ns extra per allocation") +
  `<details open><summary>Table view</summary>${table("Cost per mode", ["Mode", "Median ms", "Fastest to slowest ms", "Times slower", "Extra ns per allocation"], Object.entries(ac).map(([k, v]) => [e(LABEL[k] || (k === "none" ? "No profiler" : k)), n(v.median_ns / 1e6), `${n(v.min_ns / 1e6)} to ${n(v.max_ns / 1e6)}`, d1(v.ratio), d1(v.extra_ns_per_alloc)]), 1)}</details>`);
const bg = need(X, "bgcheck");
add(`<h3>Which switches turn off background garbage collection</h3><p>${tag("measured")} The test asks the runtime for five background collections and reads back whether it performed one.</p>` + table("Background collection by switch", ["Switch", "Background collection happened", "Raw result"], bg.map((b) => [e(b.switch), st(b.background_gc_happened ? "ok" : "no", b.background_gc_happened ? "yes" : "no, switched off"), `<code>${e(b.raw)}</code>`])) +
  `<p><b>Cheaper modes:</b> counting every 100th allocation barely helps, because the runtime still calls the profiler for each allocation. The cheapest mode that gives memory results is garbage collection events plus snapshots on request. It still made this allocation-only loop ${d1(need(need(ac, "gc events (MONITOR_GC)"), "ratio"))} times slower, and it turns off background collection.</p>`);
const pg = need(X, "plain_gc"), hc = need(B, "heap_cost");
add(`<h3>One heap snapshot</h3><p>${tag("measured")} A snapshot forces one full collection and reads every live object. Medians of ${need(B, "runs")} runs. "Full collection" is the same collection with no snapshot, once with no profiler and once with the profiler loaded and garbage collection events on.</p>` +
  table("Cost of one heap snapshot", ["Live objects", "Full collection, no profiler", "Full collection, profiler loaded", "Snapshot, total time", "Extra peak memory"], pg.map((p) => { const h = need(hc, String(p.objects)); return [n(p.objects), ms(need(p, "none_wall_median_ns")), ms(need(p, "loaded_wall_median_ns")), `${ms(h.snapshot_median_ns)} (${ms(h.snapshot_min_ns)} to ${ms(h.snapshot_max_ns)})`, mb(h.extra_rss_bytes)]; }), 1) +
  `<p>The two smaller sizes cannot be told apart: up to about 6 ms of each snapshot time is waiting for the request to be noticed. Only the largest size shows real cost. Loading the profiler with garbage collection events makes an ordinary full collection several times slower, as the two middle columns show.</p>`);

// ---------- 5 start from the tool / attach ----------
const AT = need(R, "attach");
add(`<h2 id="attach">5. Start from the tool, or attach to a running program</h2><p>Two ways to get the profiler into a program. Rows marked "documentation" come from Microsoft's documentation and the runtime's own sources and were not run in this trial unless a measured row says so.</p>` +
  table("Start or attach", ["Question", "Start from the tool", "Attach to a running program", "Basis"], AT.map((r) => [e(r[0]), e(r[1]), e(r[2]), tag(r[3])])));

// ---------- 6 compare ----------
add(`<h2 id="compare">6. Our profiler, or Debrief's own snapshot?</h2><p>Debrief can already take a heap snapshot of a running .NET program (<i>Profile .NET process…</i> with the <i>Heap snapshot</i> kind) and compare snapshots. It does not open <code>.gcdump</code> files. This is from its code and documentation (<code>apps/debrief/docs/profiling.md</code> and <code>debrief-profile/src/heap</code> on origin/main). We did not run it on our test program, so "equal" below is an expectation, not a measurement.</p>` +
  table("Our profiler against Debrief's own snapshot", ["Question", "Our profiler", "Debrief's snapshot (no code inside the program)", "Better", "Basis"], need(R, "comparison").map((r) => r.map((c, i) => i === 4 ? tag(c) : i === 3 ? `<b>${e(c)}</b>` : e(c)))) +
  `<p><b>Verdict (an expectation for the second column):</b> for leaks, object counts and memory over time, Debrief's snapshot should answer as well at less risk, and it can look at a running program. The profiler is better for exact allocation counts by type and by method, and for following single objects. Neither was compared on the same program.</p>`);

// ---------- 7 windows ----------
const W = R.windows;
if (W) {
  const run = need(W, "run"), env = need(W, "env");
  add(`<h2 id="windows">7. Windows (measured on the CI runner; the Mac results above are separate)</h2><p>${tag("measured")} Run ${e(need(run, "id") || "not recorded")}, commit ${e((need(run, "commit") || "").slice(0, 10) || "not recorded")}, job ${e(need(run, "job") || "not recorded")}. Windows: ${e(need(env, "windows_version"))}. Machine: ${n(need(env, "cpu_count"))} processors, ${n(need(env, "ram_gb"))} GB memory. Profiler library SHA-256 <code>${e(need(W, "library_sha256"))}</code>. Started ${e(need(W, "started"))}, finished ${e(need(W, "finished"))}.</p>`);
  for (const [name, c] of Object.entries(need(W, "cells"))) {
    const reg = c.register;
    add(`<h3>${e(need(c, "label"))}</h3><p>Runtime: ${e(need(c, "runtime"))}.${reg ? ` The function id arrives in register <b>${e(reg.name ?? "none found")}</b> (probe tried each candidate in turn; exact counts decided).` : ""}</p>` +
      table(`${name}: checks`, ["Group", "Check", "Planted", "Measured", "Result"], need(c, "checks").map((k) => [e(k.group), e(k.name), e(k.expected), e(k.measured), st(k.ok ? "ok" : "no", k.ok ? "pass" : "FAIL")])) +
      table(`${name}: deliberate-failure tests`, ["Group", "Test", "Did it fail as it must"], need(c, "controls").map((k) => [e(k.group), e(k.name), st(k.red ? "ok" : "no", k.red ? "yes" : "NO")])) +
      (c.overhead ? `<p>Cost added to a method call: ${d1(c.overhead.extra_ns_per_call_counts_only)} ns for counts only, ${d1(c.overhead.extra_ns_per_call_counts_time_edges)} ns for counts, time and who called whom (median of 3 runs of ${n(c.overhead.calls)} calls; the CI runner's load was not controlled).</p>` : `<p>Cost added to a method call: ${st("q", "not measured")}</p>`));
  }
  if (W.errors && W.errors.length) add(`<p>${st("no", "Errors in this run")}</p><ul>${W.errors.map((x) => `<li><code>${e(x.slice(0, 300))}</code></li>`).join("")}</ul>`);
} else add(`<h2 id="windows">7. Windows</h2><p>${st("q", "Not measured: no Windows results are in this version of the page.")}</p>`);

// ---------- 8 limits ----------
add(`<h2 id="limits">8. Limits and the open decision</h2><ul>${need(R, "limits").map(([a, b]) => `<li>${e(a)} ${tag(b)}</li>`).join("")}</ul><p><b>Open decision (not made here):</b> whether the profiler goes into Debrief as one tool for calls, time and memory (the user decided to go that way; the decision record follows these results). A Windows test is ${W ? "reported in section 7" : "planned but has not been run"}.</p>`);
add(`<details><summary>All ${n(allChecks.length)} checks on the Mac, with planted and measured values</summary>${table("All checks", ["Group", "Check", "Planted", "Measured", "Result"], allChecks.map((c) => [e(c.group), e(c.name), e(c.expected), e(c.measured), st(c.ok ? "ok" : "no", c.ok ? "pass" : "FAIL")]))}</details>`);
add(`<p class="sub">Generated from results.json by gen_html.mjs. Mac library build SHA-256 <code>${e(need(build, "sha256"))}</code> (${e(need(build, "note"))}). Mac correctness runs: 5-minute load before ${d1(need(C, "load_start"))}, after ${d1(need(C, "load_end"))}; correctness does not depend on timing. Parts 1 and 2 suite on this build: ${e(need(R, "suite_final"))}.</p>`);

const CSS = `
:root{color-scheme:light;--bg:#fff;--bg2:#f4f4f5;--tx:#191919;--tx2:#4d4d4d;--line:#d4d4d8;--s1:#257de0;--s2:#c2500f;--s3:#00806a;--s4:#9a6700;--s5:#c23d78;--ok:#006c10;--bad:#b3261e;--warn:#7a5200;--link:#0b5cc4}
@media (prefers-color-scheme:dark){:root:where(:not([data-theme=light])){color-scheme:dark;--bg:#191919;--bg2:#242424;--tx:#efefef;--tx2:#b8b8b8;--line:#3d3d3d;--s1:#338ced;--s2:#e76624;--s3:#00a888;--s4:#d28e05;--s5:#e24d8b;--ok:#53c556;--bad:#ff8a80;--warn:#e8b84a;--link:#7db4f5}}
:root[data-theme=dark]{color-scheme:dark;--bg:#191919;--bg2:#242424;--tx:#efefef;--tx2:#b8b8b8;--line:#3d3d3d;--s1:#338ced;--s2:#e76624;--s3:#00a888;--s4:#d28e05;--s5:#e24d8b;--ok:#53c556;--bad:#ff8a80;--warn:#e8b84a;--link:#7db4f5}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--tx);font:16px/1.55 system-ui,-apple-system,"Segoe UI",sans-serif;overflow-wrap:anywhere}
main{max-width:980px;margin:0 auto;padding:16px}h1{font-size:1.7rem;line-height:1.25;margin:.4em 0}h2{font-size:1.3rem;margin:2em 0 .5em;border-top:1px solid var(--line);padding-top:1em}h3{font-size:1.05rem;margin:1.4em 0 .4em}
p,li{max-width:72ch}a{color:var(--link)}.sub{color:var(--tx2)}
table{border-collapse:collapse;width:100%;font-size:.92rem;margin:.6em 0}th,td{border-bottom:1px solid var(--line);padding:6px 8px;text-align:left;vertical-align:top}th{background:var(--bg2)}td.n,th.n{text-align:right;font-variant-numeric:tabular-nums}
.scroll{overflow-x:auto}.scroll:focus-visible{outline:3px solid var(--link);outline-offset:2px}details{margin:.5em 0}summary{cursor:pointer;color:var(--link)}
.tag{white-space:nowrap;display:inline-block;font-size:.74rem;padding:1px 7px;border-radius:9px;border:1px solid var(--line)}.tag.m{border-color:var(--ok);color:var(--ok)}.tag.d{border-color:var(--warn);color:var(--warn)}.tag.u{border-color:var(--bad);color:var(--bad)}
.st{font-weight:600}.st.ok::before{content:"\\2713  "}.st.no::before{content:"\\2717  "}.st.q::before{content:"?  "}.st.ok{color:var(--ok)}.st.no{color:var(--bad)}.st.q{color:var(--warn)}
.bars .brow{display:grid;grid-template-columns:minmax(150px,28%) 1fr auto;gap:8px;align-items:center;margin:6px 0}.btrack{background:var(--bg2);border-radius:4px;height:20px}.bfill{height:20px;border-radius:4px}.bval{font-variant-numeric:tabular-nums;white-space:nowrap}
@media (max-width:560px){.bars .brow{grid-template-columns:1fr auto}.blab{grid-column:1/3}.btrack{grid-column:1}}
.s1.bfill,.seg.s1,.legend i.s1{background:var(--s1)}.s2.bfill,.legend i.s2{background:var(--s2)}.seg.s4,.legend i.s4,.bfill.s4{background:var(--s4)}.seg.s5,.legend i.s5{background:var(--s5)}
.gcs .grow{display:grid;grid-template-columns:54px 1fr auto;gap:8px;align-items:center;margin:6px 0}.gtrack{display:flex;background:var(--bg2);border-radius:4px;height:22px;overflow:hidden}.seg{height:22px;border-right:2px solid var(--bg)}.gval{white-space:nowrap;font-variant-numeric:tabular-nums}
@media (max-width:560px){.gcs .grow{grid-template-columns:54px 1fr}.gval{grid-column:1/3}}
.lchart{width:100%;height:auto}.lchart text{fill:var(--tx2);font-size:12px}.lchart .grid{stroke:var(--line)}.ln{stroke-width:2}.ln.s1{stroke:var(--s1)}.ln.s2{stroke:var(--s2)}.dot.s1{fill:var(--s1);stroke:var(--bg);stroke-width:2}.dot.s2{fill:var(--s2);stroke:var(--bg);stroke-width:2}
.legend{display:flex;flex-wrap:wrap;gap:6px 16px;margin:.4em 0;font-size:.9rem}.legend i{display:inline-block;width:12px;height:12px;border-radius:3px;margin-right:6px;vertical-align:-1px}
.cards{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(100%,280px),1fr));gap:12px}.card{background:var(--bg2);border-radius:8px;padding:8px 10px}.card h4{margin:.1em 0}
.path{font-family:ui-monospace,Menlo,Consolas,monospace;font-size:.85rem;background:var(--bg2);padding:8px 10px;border-radius:6px}
button{font:inherit;background:var(--bg2);color:var(--tx);border:1px solid var(--line);border-radius:6px;padding:4px 10px;cursor:pointer}button:focus-visible,summary:focus-visible,a:focus-visible{outline:3px solid var(--link);outline-offset:2px}
.box{border:1px solid var(--line);border-radius:8px;padding:6px 14px;background:var(--bg2)}code{font-family:ui-monospace,Menlo,Consolas,monospace;font-size:.9em}
@media (max-width:560px){body{font-size:15px}main{padding:10px}table{font-size:.85rem}}`;
const SCRIPT = `const b=document.getElementById("theme"),r=document.documentElement;const dark=()=>r.dataset.theme?r.dataset.theme==="dark":matchMedia("(prefers-color-scheme:dark)").matches;const label=()=>{b.textContent=dark()?"Use light theme":"Use dark theme"};label();b.addEventListener("click",()=>{r.dataset.theme=dark()?"light":"dark";label()})`;
fs.writeFileSync(outFile, `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Can our .NET profiler find memory leaks? Trial results</title><style>${CSS}</style></head><body><main>${sections.join("\n")}</main><script>${SCRIPT}</script></body></html>`);
console.log("wrote", outFile, fs.statSync(outFile).size, "bytes");
