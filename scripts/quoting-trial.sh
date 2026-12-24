#!/usr/bin/env bash
# Throwaway: each command once bare and once through `ci step`, recorded and not. Output, errors and exit code must be the same.
set -u
cd "${PADDOCK_WORKSPACE:-$GITHUB_WORKSPACE}" || exit 1
dev=$PWD/dev
t=$PWD/target-quoting; rm -rf "$t"; mkdir -p "$t"; bad=0; n=0
mkdir -p "$t/pkg dir"
"$dev" --print-binary
cat > "$t/pkg dir/args.cjs" <<'JS'
console.log(JSON.stringify(process.argv.slice(2))); console.error('to stderr'); if (process.env.WANT) process.exit(Number(process.env.WANT));
JS
echo '{"name":"q","version":"1.0.0","private":true,"scripts":{"args":"node args.cjs"}}' > "$t/pkg dir/package.json"
cd "$t/pkg dir" || exit 1
same() {
  local name=$1; shift
  printf 'line one\nline two\n' > "$t/in"
  "$@" < "$t/in" > "$t/o0" 2> "$t/e0"; local want=$?
  for rec in 1 ''; do
    n=$((n+1))
    DEVKIT_RECORD=$rec "$dev" ci step --name "$name" --kind test -- "$@" < "$t/in" > "$t/o1" 2> "$t/e1"; local got=$?
    if [ $got = $want ] && cmp -s "$t/o0" "$t/o1" && cmp -s "$t/e0" "$t/e1"; then echo "same  [$name] record='$rec' exit=$got out=$(head -c 160 "$t/o1" | tr '\n' ' ')"
    else bad=$((bad+1)); echo "DIFFERENT [$name] record='$rec' exit $want -> $got"; diff "$t/o0" "$t/o1"; diff "$t/e0" "$t/e1"; fi
  done
}
same "plain words" node args.cjs a "b c" "it's" 'd"e' '$HOME' '%PATH%' 'x&y|z<>^' '' 'end\' 'a\"b' 'ünï'
same "nextest filter" node args.cjs -E 'test(=a::b) & !package(/^x-\d+$/) | (test(c))'
same "msys path" node args.cjs /c/Users --root=/tmp/x "//FI"
same "stdin" node -e 'process.stdin.pipe(process.stdout)'
same "exit 7" bash -c 'exit 7'
WANT=3 same "exit 3 from node" node args.cjs
same "npm --version" npm --version
same "npx --version" npx --version
same "npm run with words" npm run --silent args -- "b c" 'x-y' 'd"e'
WANT=4 same "npm run fails" npm run --silent args
same "cargo --version" cargo --version
same "no such cargo command" cargo no-such-command
"$dev" ci step --name "a program that is not there" --kind test -- no-such-program-here 2> "$t/e"; rc=$?
echo "a program that is not there: exit=$rc said=$(cat "$t/e")"; [ $rc = 127 ] || bad=$((bad+1))
same "quiet after pipe" bash -c 'echo out; echo err >&2; exit 5'
tool=$("$dev" --print-binary); cd "${RUNNER_TEMP:-/tmp}" || exit 1
DEVKIT_RECORD=1 "$tool" ci step --name "outside the repository" --kind test -- node -e 'console.log(1+1)' > "$t/o" 2> "$t/e"; rc=$?
echo "outside the repository: exit=$rc out=$(cat "$t/o") said=$(cat "$t/e")"; [ $rc = 0 ] || bad=$((bad+1))
cd "$t/pkg dir" || exit 1
# A fault in the recording: the record folder is a file, so nothing can be written.
export RUNNER_TEMP="$t/broken"; mkdir -p "$RUNNER_TEMP"; echo x > "$RUNNER_TEMP/job-record"
DEVKIT_RECORD=1 "$dev" ci step --name "record is broken" --kind test -- node args.cjs ok > "$t/o" 2> "$t/e"; rc=$?
echo "broken record: exit=$rc out=$(cat "$t/o") said=$(cat "$t/e")"; [ $rc = 0 ] || bad=$((bad+1))
DEVKIT_RECORD=1 "$dev" ci step --name "record is broken" --kind test -- bash -c 'exit 9' > "$t/o" 2> "$t/e"; rc=$?
echo "broken record, red command: exit=$rc"; [ $rc = 9 ] || bad=$((bad+1))
echo "::notice::quoting trial on $RUNNER_OS: $n comparisons, $bad different"
[ $bad = 0 ]
