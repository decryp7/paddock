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
    if arm != "start": p.stdout.readline()
    if arm != "none":
        end = time.perf_counter() + random.uniform(0, 0.004)
        while time.perf_counter() < end: pass
        p.kill()
    p.wait()
P
rustc -C instrument-coverage -C opt-level=0 -C llvm-args=--runtime-counter-relocation "$T/s/main.rs" -o "$T/s/main-c" || exit 1
for arm in none start early exit; do
  sed 's|/s-{i}|/%cs-{i}|' "$T/kill.py" > "$T/kill-c.py"
  python3 "$T/kill-c.py" "$T/s/main-c" "$T/c-$arm" $arm 300
  find "$T/c-$arm" -name '*.profraw' | while read -r f; do judge "$f"; done | sort | uniq -c > "$T/$arm.sum"
  say "stand-in, continuous mode, $arm: 300 starts, $(find "$T/c-$arm" -name '*.profraw' | wc -l) files: $(tr '\n' ';' < "$T/$arm.sum")"
done
for arm in none start early exit; do
  python3 "$T/kill.py" "$T/s/main" "$T/$arm" $arm 300
  find "$T/$arm" -name '*.profraw' | while read -r f; do judge "$f"; done | sort | uniq -c > "$T/$arm.sum"
  say "stand-in, $arm: 300 starts, $(find "$T/$arm" -name '*.profraw' | wc -l) files: $(tr '\n' ';' < "$T/$arm.sum")"
done
find "$T/none" -name '*.profraw' | sed -n '1,1p' | xargs stat -c 'COV a whole file has %s bytes'
find "$T/exit" -name '*.profraw' | while read -r f; do echo "$(judge "$f") at $(stat -c %s "$f") bytes"; done | grep damaged | sort | uniq -c | sort -rn | sed -n '1,12p' | sed 's/^/COV /'
find "$T/exit" -name '*.profraw' > "$T/list"
for m in any all; do "$tool" merge -sparse --failure-mode=$m -f "$T/list" -o "$T/m.$m" > "$T/m.log" 2>&1; say "merge --failure-mode=$m: exit $?, $(grep -c '^warning' "$T/m.log") warnings, $(stat -c %s "$T/m.$m" 2>/dev/null || echo no) bytes; last: $(tail -1 "$T/m.log" | cut -c1-160)"; done

say "=== 2. the chain test"
export CARGO_TERM_COLOR=never PADDOCK_REQUIRE_TEST_BROWSER=1
cov() { cargo llvm-cov nextest --profile ci --workspace --all-features --no-report "$@"; }
cov --no-tests=pass -E 'none()' > "$T/build.log" 2>&1 || tail -20 "$T/build.log"
target=$PWD/target/llvm-cov-target
find "$target" -type f -perm -u+x ! -name '*.so' ! -name '*.d' ! -path '*/build/*build-script*' -size +100k > "$T/bins"
mkdir -p "$T/sig"
while read -r b; do
  LLVM_PROFILE_FILE="$T/sig/$(basename "$(dirname "$(dirname "$(dirname "$b")")")").$(basename "$b")@%30m.profraw" timeout 20 "$b" --list > /dev/null 2>&1 < /dev/null
done < "$T/bins"
b=$(grep -E '/paddock_proc-[0-9a-f]+$' "$T/bins" | sed -n 1p); export b
chain() {
  local d="$T/$1/$2"; mkdir -p "$d"
  ( cd paddock-proc && NEXTEST=1 NEXTEST_EXECUTION_MODE=process-per-test LLVM_PROFILE_FILE="$d/%p-%30m.profraw" timeout 200 "$b" --exact supervised::tests::a_chain_of_programs_ends_with_the_step_that_started_it --nocapture ) > "$d.log" 2>&1 < /dev/null
  echo $? > "$d.exit"
}
export -f chain
sum() {
  local runs=0 hit=0 bad=0 empty=0 all=0 n d
  for d in "$T/$1"/*/; do
    runs=$((runs+1)); find "$d" -name '*.profraw' > "$T/l"; all=$((all+$(wc -l < "$T/l")))
    empty=$((empty+$(find "$d" -name '*.profraw' -size 0 | wc -l)))
    "$tool" merge -sparse --failure-mode=all -f "$T/l" -o "$T/o" > "$T/o.log" 2>&1
    n=$(grep -c 'invalid instrumentation' "$T/o.log"); bad=$((bad+n)); [ "$n" = 0 ] || hit=$((hit+1))
  done
  say "$1: $runs runs, exits $(cat "$T/$1"/*.exit | sort | uniq -c | tr '\n' ';') $hit runs with a damaged file; files $all, damaged $bad, empty $empty"
}
seq 60 | xargs -P 30 -I{} bash -c 'chain chain-as-it-is {}'; sum chain-as-it-is
export PADDOCK_PROBE_NO_PROFILE=1
seq 60 | xargs -P 30 -I{} bash -c 'chain chain-without-profiles {}'; sum chain-without-profiles
unset PADDOCK_PROBE_NO_PROFILE

say "=== 3. continuous mode with the real tests"
export RUSTFLAGS="-C llvm-args=--runtime-counter-relocation" LLVM_PROFILE_FILE_NAME="crates-%c%p-%30m.profraw"
cov --no-tests=pass -E 'none()' > "$T/build.log" 2>&1 || tail -20 "$T/build.log"
b=$(find "$target" -type f -perm -u+x -name 'paddock_proc-*' ! -name '*.d' -newer "$T/sig" -size +100k | sed -n 1p); export b
say "program $b"
sed 's|d/%p-|d/%c%p-|' <(declare -f chain) > "$T/c.sh"
# shellcheck source=/dev/null
source "$T/c.sh"; export -f chain
seq 60 | xargs -P 30 -I{} bash -c 'chain chain-continuous {}'; sum chain-continuous
for r in 1 2; do
  find "$target" -maxdepth 1 -name '*.profraw' -delete
  cov --no-fail-fast > "$T/suite.log" 2>&1; e=$?
  find "$target" -maxdepth 1 -name '*.profraw' > "$T/l"
  "$tool" merge -sparse --failure-mode=all -f "$T/l" -o "$T/o" > "$T/o.log" 2>&1
  say "continuous suite $r: exit $e, $(grep Summary "$T/suite.log" | tail -1 | tr -s ' '); files $(wc -l < "$T/l"), damaged $(grep -c 'invalid instrumentation' "$T/o.log"), empty $(find "$target" -maxdepth 1 -name '*.profraw' -size 0 | wc -l)"
  sed -n 's/.*(\(.*\)).*/\1/p' "$T/o.log" | sort | uniq -c | sed -n '1,4p' | sed 's/^/COV /'
  grep -E '^ *(FAIL|TIMEOUT|SIGNAL)' "$T/suite.log" | sed 's/.*) //' | sort -u | sed -n '1,14p' | sed 's/^/COV fail /'
  rm -f lcov.info
  cargo llvm-cov report --failure-mode any --lcov --output-path lcov.info > "$T/rep.log" 2>&1; say "report --failure-mode any: exit $?; $(../dev coverage-gate lcov.info 90 2>&1 | grep -E '^lines|error' | sed -n 1p)"
done
grep -m3 -A12 'panicked at' "$T/suite.log" | cut -c1-220 | sed 's/^/COV /'
exit 0
