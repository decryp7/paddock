#!/bin/bash
# Runs every .claude/hooks/*.test.sh (ci.yml's tools job, `./dev ci run tools hooks`; report-only until its first green run, docs/gates.toml).
# Every failing test prints one ::error:: line with the next step; the exit code is the number of failed test files, capped at 1.
here=$(cd "$(dirname "$0")" && pwd)
fail=0 ran=0
for t in "$here"/*.test.sh; do
  ran=$((ran + 1))
  start=$SECONDS
  if bash "$t"; then echo "passed: ${t##*/} ($((SECONDS - start)) s)"
  else
    echo "::error::${t##*/} failed (output above). Fix: run 'bash .claude/hooks/${t##*/}' in the repository; a FAIL line names the case."
    fail=1
  fi
done
[ "$ran" -gt 0 ] || { echo "::error::no .claude/hooks/*.test.sh found in $here. Fix: the hooks folder moved; update .claude/hooks/run-tests.sh and ci.yml's hooks step."; exit 1; }
echo "hooks tests: $ran files, $([ $fail = 0 ] && echo all passed || echo some failed)"
exit $fail
