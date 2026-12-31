#!/usr/bin/env bash
# MEASUREMENT, never lands (roadmap 1924): reads the lines of typeperf and prints the totals of each sample and the programs by name.
set -u
raw=$1
awk '
function trim(s) { gsub(/^"|"$|"?\r$/, "", s); return s }
/^"\(PDH-CSV/ { n = split($0, h, /","/); for (i = 2; i <= n; i++) { s = trim(h[i]); sub(/^\\\\[^\\]+\\/, "", s); head[i] = s }; next }
/^"[0-9][0-9]\/[0-9][0-9]\/[0-9]+ / {
  m = split($0, v, /","/); if (m != n) { odd++; next }
  k++; split(trim(v[1]), when, " "); line = substr(when[2], 1, 8)
  for (i = 2; i <= n; i++) {
    x = trim(v[i]) + 0; s = head[i]
    if (s ~ /^Process\(/) {
      name = s; sub(/^Process\(/, "", name); what = name; sub(/^.*\)\\/, "", what); sub(/\)\\.*$/, "", name); sub(/#[0-9]+$/, "", name); sub(/-[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]+$/, "", name)
      if (name == "_Total" || name == "Idle") continue
      if (what ~ /Processor/) { cpu[name] += x / 100; all += x / 100 }
      else if (what ~ /Operations/) { ops[name] += x; allops += x }
      else { by[name] += x / 1048576; allby += x / 1048576 }
    } else { line = line " " sprintf("%.*f", (s ~ /Avg/) ? 4 : 0, x); sum[i] += x; if (x > max[i]) max[i] = x; kind[i] = s }
  }
  print "load: " line; next
}
NF && !/^"/ { other[$0]++ }
END {
  if (!k) { print "::warning::load: NOT MEASURED, typeperf gave no sample"; for (o in other) if (c++ < 5) print "load: said: " substr(o, 1, 200); exit }
  printf "load: %d samples, %d lines not read\n", k, odd
  for (i = 2; i in kind; i++) printf "load: mean %.4f most %.4f  %s\n", sum[i] / k, max[i], kind[i]
  printf "load: seen in programs: %.2f processors busy, %.0f operations/s, %.1f MB/s\n", all / k, allops / k, allby / k
  for (p in cpu) if (cpu[p] / k >= 0.02 || ops[p] / k >= 20) printf "load: program %6.2f processors %8.0f ops/s %8.1f MB/s  %s\n", cpu[p] / k, ops[p] / k, by[p] / k, p | "sort -k3 -rn"
}' "$raw"
