#!/usr/bin/env bash
# PROBE (measurement only, never lands): nightly 12570's damaged coverage file. Which program left it, and what damages one.
set -uo pipefail
cd "$(dirname "$0")" || exit 1
T=$(mktemp -d); export T
tool=$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin/llvm-profdata; export tool
say() { echo "COV $*"; }
say "versions: $(cargo llvm-cov --version) | $(rustc --version) | $("$tool" --version | grep -i version) | $(nproc) cores"
df -h . | tail -1 | sed 's/^/COV disk /'

# What the merge tool says about one file.
judge() {
  local s; s=$(stat -c %s "$1")
  if [ "$s" = 0 ]; then echo empty; return; fi
  if "$tool" merge -sparse "$1" -o "$1.out" 2>"$1.err"; then echo good; else sed -n 's/.*(\(.*\)).*/damaged: \1/p;' "$1.err" | sed -n '1,1p'; fi
  rm -f "$1.out" "$1.err"
}
export -f judge

say "=== 1. the stand-in"
mkdir -p "$T/s"
python3 - "$T/s/main.rs" <<'P'
import sys
o=["use std::io::Write;"]
for i in range(6000):
    o.append(f"#[inline(never)] pub fn some_function_with_a_longer_name_{i}(x: u64) -> u64 {{ if x % {i+2} == 0 {{ x + {i} }} else {{ x ^ {i} }} }}")
o.append("fn main() { let mut s = std::env::args().count() as u64;")
o += [f"s = some_function_with_a_longer_name_{i}(s);" for i in range(6000)]
o.append('println!("{s}"); std::io::stdout().flush().unwrap(); if std::env::var_os("STAY").is_some() { std::thread::sleep(std::time::Duration::from_secs(60)); } }')
open(sys.argv[1],"w").write("\n".join(o))
P
rustc -C instrument-coverage -C opt-level=0 "$T/s/main.rs" -o "$T/s/main" || exit 1
cat > "$T/kill.py" <<'P'
# Starts the program n times; "none": nobody ends it; "exit": SIGKILL at a random moment after its last line; "early": SIGKILL while it stays.
import os, random, subprocess, sys, time
prog, folder, arm, n = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
os.makedirs(folder)
random.seed(12570)
for i in range(n):
    env = dict(os.environ, LLVM_PROFILE_FILE=f"{folder}/s-{i}-%p-%30m.profraw")
    if arm == "early": env["STAY"] = "1"
    p = subprocess.Popen([prog], stdout=subprocess.PIPE, env=env)
    p.stdout.readline()
    if arm != "none":
        end = time.perf_counter() + random.uniform(0, 0.004)
        while time.perf_counter() < end: pass
        p.kill()
    p.wait()
P
for arm in none early exit; do
  python3 "$T/kill.py" "$T/s/main" "$T/$arm" $arm 300
  find "$T/$arm" -name '*.profraw' | while read -r f; do judge "$f"; done | sort | uniq -c > "$T/$arm.sum"
  say "stand-in, $arm: 300 starts, $(find "$T/$arm" -name '*.profraw' | wc -l) files: $(tr '\n' ';' < "$T/$arm.sum")"
done
find "$T/none" -name '*.profraw' | sed -n '1,1p' | xargs stat -c 'COV a whole file has %s bytes'
find "$T/exit" -name '*.profraw' | while read -r f; do echo "$(judge "$f") at $(stat -c %s "$f") bytes"; done | grep damaged | sort | uniq -c | sort -rn | sed -n '1,12p' | sed 's/^/COV /'
find "$T/exit" -name '*.profraw' > "$T/list"
for m in any all; do "$tool" merge -sparse --failure-mode=$m -f "$T/list" -o "$T/m.$m" > "$T/m.log" 2>&1; say "merge --failure-mode=$m: exit $?, $(grep -c '^warning' "$T/m.log") warnings, $(stat -c %s "$T/m.$m" 2>/dev/null || echo no) bytes; last: $(tail -1 "$T/m.log" | cut -c1-160)"; done

say "=== 2. the real test programs"
want=16712472478787033568
export CARGO_TERM_COLOR=never
cargo llvm-cov nextest --profile ci --workspace --all-features --no-report --no-tests=pass -E 'none()' > "$T/build.log" 2>&1 || tail -20 "$T/build.log"
say "the build with the nightly's own command, without running"
target=$PWD/target/llvm-cov-target
[ -d "$target" ] || { say "no $target"; find target -maxdepth 1; exit 1; }
find "$target" -type f -perm -u+x ! -name '*.so' ! -name '*.d' ! -path '*/build/*build-script*' -size +100k > "$T/bins"
say "$(wc -l < "$T/bins") programs"
mkdir -p "$T/sig"
while read -r b; do
  LLVM_PROFILE_FILE="$T/sig/$(basename "$b")@%30m.profraw" timeout 20 "$b" --list > /dev/null 2>&1 < /dev/null
done < "$T/bins"
say "$(find "$T/sig" -name '*.profraw' | wc -l) profiles for their signatures"
find "$T/sig" -name "*@${want}_*" | sed 's/^/COV THE PROGRAM: /'
find "$T/sig" -name '*.profraw' | sed 's/.*\///' | sort | sed 's/^/SIG /' | grep -E 'proc|run|stand|ipc|chromium|slots|testkit|^SIG it|^SIG program' | sed -n '1,60p'

# Every test of a program alone in its own folder, as nextest starts it, many at once: whose profile is missing, empty or damaged.
one() {
  local b=$1 t=$2 r=$3 d; d="$T/t/$(basename "$b")/${t//::/.}"; mkdir -p "$d"
  ( cd "$4" && NEXTEST=1 NEXTEST_EXECUTION_MODE=process-per-test LLVM_PROFILE_FILE="$d/$r-%p-%30m.profraw" timeout 120 "$b" --exact "$t" --nocapture ) > "$d/$r.log" 2>&1 < /dev/null
  echo "$?" >> "$d/exits"
}
export -f one
rounds=${ROUNDS:-10}
while read -r name; do
  b=$(grep -E "/${name}" "$T/bins" | sed -n '1,1p')
  [ -n "$b" ] || { say "no program for $name"; continue; }
  "$b" --list 2>/dev/null | sed -n 's/: test$//p' > "$T/tests"
  # Cargo's build folder names the package: .../build/<package>/<hash>/out/<program>.
  crate=$PWD/$(basename "$(dirname "$(dirname "$(dirname "$b")")")"); [ -d "$crate" ] || crate=$PWD/paddock-proc
  for r in $(seq "$rounds"); do sed "s|$| $r|" "$T/tests"; done | while read -r t r; do printf '%s\0%s\0%s\0%s\0' "$b" "$t" "$r" "$crate"; done | xargs -0 -n 4 -P "$(( $(nproc) * 2 ))" bash -c 'one "$@"' _
  say "$name in $crate: $(wc -l < "$T/tests") tests x $rounds"
done < <(find "$T/sig" -name "*@${want}_*" | sed 's/.*\///; s/@.*//' | sort -u)
find "$T/t" -name '*.profraw' > "$T/all" 2>/dev/null
say "$(wc -l < "$T/all") files of real tests"
while read -r f; do j=$(judge "$f"); [ "$j" = good ] || echo "$j | $(basename "$(dirname "$f")")"; done < "$T/all" > "$T/bad"
say "not good: $(wc -l < "$T/bad")"
sort "$T/bad" | uniq -c | sort -rn | sed -n '1,60p' | sed 's/^/COV /'
exit 0
