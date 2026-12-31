#!/usr/bin/env bash
# MEASUREMENT, never lands (roadmap 1924): how many programs the tests started, by test. Prints counts and names of programs and tests only.
set -u
cd "$1" || exit 1
echo "count: files of git $(find git -type f | wc -l), of ours $(find ours -type f | wc -l)"
{ find ours -type f -exec cat {} + | sed 's/$/\tours/'
  # One file per git process: the test (def_param), the way (cmd_name) and whether another git started it (its sid has a slash).
  find git -type f -exec awk 'FNR==1 { if (seen) out(); seen=1; t="no test"; c="?"; sub_=0; d=0; if ($0 ~ /"sid":"[^"]*\//) sub_=1 }
    /"event":"def_param"/ && /"param":"NEXTEST_TEST_NAME"/ { t=$0; sub(/.*"value":"/,"",t); sub(/".*/,"",t) }
    /"event":"cmd_name"/ && c=="?" { c=$0; sub(/.*"name":"/,"",c); sub(/".*/,"",c) }
    /"event":"child_start"/ && !/"argv":\["(git|[^"]*git\.exe)"/ { x=$0; sub(/.*"argv":\["/,"",x); sub(/".*/,"",x); sub(/.*[\/\\]/,"",x); print t "\t" x "\tchild" }
    function out() { print t "\t" c "\t" (sub_ ? "gitsub" : "git") }
    END { if (seen) out() }' {} +
} | awk -F'\t' '
{ kind=$3; test=$1; what=$2; n[kind]++; k[kind "\t" what]++; if (kind=="ours" && what!="git") o[test]++; if (kind=="git"||kind=="gitsub"||kind=="child") g[test]++; if (kind=="ours" && what=="git") og++; all[test]=1
  m=test; if (split(test,p,"::")>1) m=p[1] "::" p[2]; else m=test; if (kind!="ours" || what!="git") { grp[m]++; grpg[m]+=(kind!="ours") } }
END {
  printf "count: git processes %d (started by our code or a test) + %d (started by another git), other programs of git %d; starts through our constructors %d, of them git %d\n", n["git"], n["gitsub"], n["child"], n["ours"], og
  for (x in k) if (k[x]>=20) printf "count: kind %6d %s\n", k[x], x | "sort -k3 -rn"
  close("sort -k3 -rn")
  for (t in all) printf "count: test %6d git %5d other %5d %s\n", g[t]+o[t], g[t], o[t], t | "sort -k3 -rn | head -60"
  close("sort -k3 -rn | head -60")
  for (m in grp) printf "count: group %6d git %5d %s\n", grp[m], grpg[m], m | "sort -k3 -rn | head -40"
}'
