#!/usr/bin/env bash
# MEASUREMENT, never lands (roadmap 1924): reads the lines of typeperf and prints the totals of each sample and the programs by name.
set -u
awk '
function trim(s) { gsub(/^"|"$|"?,?\r?$/, "", s); return s }
/^"\(PDH-CSV/ { n = split($0, h, /","/); hl = length($0); delete head; for (i = 2; i <= n; i++) { s = trim(h[i]); sub(/^\\\\[^\\]+\\/, "", s); head[i] = s }; next }
/^"[0-9][0-9]\/[0-9][0-9]\/[0-9]+ / {
  m = split($0, v, /","/); proc = (head[2] ~ /^Process\(/); io = (head[2] ~ /Operations/)
  if (m != n) { odd[proc + io]++; if (shown++ < 4) print "load: a line with " m " fields under a head with " n " (" hl " characters), first counter " (proc ? (io ? "operations" : "processor") : "totals"); if (proc && m < n) next; if (!proc) next }
  k[proc + io]++; split(trim(v[1]), when, " "); line = substr(when[2], 1, 8)
  for (i = 2; i <= n; i++) {
    x = trim(v[i]) + 0; s = head[i]
    if (proc) {
      if (x < 0) { dead++; continue }
      name = s; sub(/^Process\(/, "", name); sub(/\)\\.*$/, "", name); sub(/#[0-9]+$/, "", name); sub(/-[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]+$/, "", name)
      if (name == "_Total" || name == "Idle") continue
      if (io) { ops[name] += x; allops += x } else { cpu[name] += x / 100; all += x / 100 }
    } else { line = line " " sprintf("%.*f", (s ~ /Avg/) ? 4 : 0, x); sum[i] += x; if (x > max[i]) max[i] = x; kind[i] = s }
  }
  if (!proc) print "load: " line; next
}
NF && !/^"/ { other[$0]++ }
END {
  printf "load: samples: totals %d (%d not read), processor by program %d (%d not read), operations by program %d (%d not read), values of ended programs %d\n", k[0], odd[0], k[1], odd[1], k[2], odd[2], dead
  if (!k[0]) print "::warning::load: NOT MEASURED, no totals"
  if (!k[1]) { print "::warning::load: NOT MEASURED, no programs"; for (o in other) if (c++ < 5) print "load: said: " substr(o, 1, 200); exit }
  for (i = 2; i in kind; i++) printf "load: mean %.4f most %.4f  %s\n", sum[i] / k[0], max[i], kind[i]
  printf "load: seen in programs: %.2f processors busy, %.0f operations/s\n", all / k[1], k[2] ? allops / k[2] : -1
  for (p in cpu) if (cpu[p] / k[1] >= 0.02 || (k[2] && ops[p] / k[2] >= 20)) printf "load: program %6.2f processors %8.0f ops/s  %s\n", cpu[p] / k[1], k[2] ? ops[p] / k[2] : -1, p | "sort -k3 -rn"
}' "$1"
