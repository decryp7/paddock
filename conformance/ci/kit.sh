#!/bin/sh
# The CI kit's bootstrap shim (docs/plans/ci-in-rust.md, WP-1 and section 5): runs a kit step in Rust (`./dev ci <step>`) or, on the
# release path, through the shell script that step had until the release-path lane deletes it. This is the one place that picks the
# implementation (setup-rust's Implementation step asks `kit.sh which`), so a workflow or action says
# `bash conformance/ci/kit.sh <step> ...` and nothing else.
#
#   kit.sh which                     prints dev or shell (the reason goes to stderr)
#   kit.sh release-path              prints true on a release or tag run, else false (the trigger goes to stderr): the compile
#                                    cache never reads the shared S3 store on one
#   kit.sh isolation <args>          `./dev ci isolation <args>` (or job-isolation.sh <args>)
#   kit.sh build-jobs [<split>]      `./dev ci build-jobs [<split>]` (or build-jobs.sh [<split>])
#   kit.sh build-env                 `./dev ci build-env` (or node build-env.mjs): PADDOCK_BUILD_COMMIT and PADDOCK_BUILD_DATE
#   kit.sh host <step> <args>        a host-runner step (WP-4), in Rust or in the shell it had:
#     stable-workspace <name>                     ci stable-workspace --name | host/stable-workspace.sh (NAME)
#     node-caches <angular-dir> <name>            ci node-caches --angular-dir --name | host/node-caches.sh (ANGULAR_DIR, NAME)
#     host-tools | sccache-stats                  ci host-tools | ci sccache-stats | host/<step>.sh
#     build-folder <workspace> <name>             ci build-folder | build-folder.sh
#     prune-build-folder <max-gb|none> [drop-bundles]  ci prune-build-folder --max-gb|--no-cap [--drop-bundles] | tools/prune-ci-build-folder.sh
#     health                                      health check (warnings only, never fails) | skipped
#     prune-folder <folder> <max-gb>              ci prune-folder | tools/prune-build-folders.sh
#     host-cleanup <host-cleanup options>         ci host-cleanup | tools/host-cleanup.sh
#     kept-clone <name> <profile> [<fresh>]       ci kept-clone --name --profile [--fresh] | kept-clone.sh (NAME, PROFILE, FRESH)
#     guardian-as-user                            ci guardian-as-user | guardian-as-user.sh (the Linux crates job, from crates/)
#   (`ci boot-volume external|temp` has no shim route: job-tmpdir.sh sources boot-volume.sh, and paddock_testkit and Dyno's
#   check-bundle.sh run it; the Rust copy is job-tmpdir's rule in process. WP-5, docs/plans/ci-in-rust.md.)
#
# The shell is used for: PADDOCK_CI_KIT=shell (the fallback switch: one variable away, plan section 7), a tag run, a run that never
# downloads the tool (PADDOCK_DEV_DOWNLOAD=0: a tag's jobs and the publish jobs), a checkout without tools/paddock-dev (another repository
# using the actions) and a machine without rustc (./dev hashes and builds itself with it). Every call prints one `kit:` line on
# standard error naming the choice and why (ER-27). The scripts stay until WP-11 deletes them with this shim; both implementations are
# held equal by tools/paddock-dev/tests/it/build_jobs.rs, tools/paddock-dev/tests/it/host_steps.rs and
# conformance/test/job-isolation.test.mjs (ISOLATION_CMD).
#
# One tool per job: on a host runner the tool is fetched or built in the CI home's shared `tools` folder, never in the runner's own
# home (a Windows job folder must stay deletable while the slot's holder runs). The folder is asked of job-isolation.sh in shell, so
# no tool is needed to find where the tool goes. `isolation acquire` pins the tool as PADDOCK_DEV for the later steps and for
# release, which must not build it after the job's temp folder is gone. A Linux container takes no slot: acquire and release do
# nothing there, and the wrapper keeps the tool on the /sccache mount.
#
# The job's compiler wrapper is unset before every ./dev call: ./dev builds the tool when its binary is missing, and at release the
# job's sccache server is stopped and its temp folder removed (runs 7773 to 7775).
#
# build-jobs: sets no job, thread or worker number (user decisions 605 to 607, 652); the tool's own first build uses cargo's default too,
# and a CARGO_BUILD_JOBS the caller set reaches it as it is. The step only logs the load at the start of the job.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)

# kit.sh portable <what> <path>: the one place the shell kit tells GNU tools from BSD ones. The flavour is probed once from the tool
# itself (`stat -c` and `find -printf` exist only in GNU), never from the exit status of the real call: `stat -c ... || stat -f ...`
# ran BSD's form on GNU whenever the first call failed (a vanished file, an unreadable folder), and GNU `stat -f` prints the file
# system's lines, which a sum read as a size of about 1.2e10 (review of fix/c125-and-arm64-tests, P1-1; the old
# `du -A || du --apparent-size` was the same shape). Answered before anything else here runs: no toolchain, no kit choice.
#   portable volume-of <path>    the device number of the volume that holds <path> (fails, printing nothing, when it cannot be read)
#   portable file-bytes <dir>    the length in bytes of the regular files below <dir>, hard links once; what cannot be read counts 0
#   portable file-allocated <dir>  the bytes allocated to those files, the same way: folders are not files, and ext4 gives each
#                                folder 4 KiB, so `du` called a folder of empty folders 20 KiB (CI run 8138). GNU find's %b and
#                                BSD stat's %b (st_blocks) count 512-byte blocks; GNU stat's %b counts blocks of %B bytes
#   portable file-sizes <dir>    both, from one pass: `<bytes> <allocated>` (a pass is a find and a stat of every file)
if [ "${1:-}" = portable ]; then
  gnu_stat() { stat -c %s / >/dev/null 2>&1; }
  case "${2:-}" in
    volume-of)
      if gnu_stat; then exec stat -c %d "${3:?volume-of needs a path}" 2>/dev/null; fi
      exec stat -f %d "${3:?volume-of needs a path}" 2>/dev/null
      ;;
    file-bytes | file-allocated | file-sizes)
      d="${3:?$2 needs a folder}"
      {
        if find / -maxdepth 0 -printf '' >/dev/null 2>&1; then find "$d" -type f -printf '%D:%i %s %b\n'
        elif gnu_stat; then find "$d" -type f -exec stat -c '%d:%i %s %b %B' {} +
        else find "$d" -type f -exec stat -f '%d:%i %z %b' {} +
        fi
      # probe-quiet: the listing is a best-effort size measure of a folder the caller then checks for an empty answer
      } 2>/dev/null | grep -E '^[0-9]+:[0-9]+ [0-9]+ [0-9]+( [0-9]+)?$' | sort -u |
        awk -v what="$2" '{ b += $2; a += $3 * ($4 == "" ? 512 : $4) }
          END { if (what == "file-bytes") printf "%.0f\n", b; else if (what == "file-allocated") printf "%.0f\n", a; else printf "%.0f %.0f\n", b, a }'
      exit 0
      ;;
    *)
      echo "usage: kit.sh portable volume-of <path> | file-bytes <dir> | file-allocated <dir> | file-sizes <dir>" >&2
      exit 2
      ;;
  esac
fi

# release_reason: the one definition of "this is a release or tag run" (it prints the reason and succeeds; prints nothing and fails
# otherwise). The kit choice below and the compile cache's S3 guard (`kit.sh release-path`, setup-rust) both ask it, so the two never
# disagree. PADDOCK_DEV_DOWNLOAD=0 counts here because the release WORKFLOWS set it, on a tag only (and in the publish jobs, which run only
# for a tag or its rehearsal); setup-rust's own export of it for a job with no read token comes later and is not asked. A rule-54 run is
# not a release (decision 383): it is a branch run of the release workflows, sets no 0, and takes the prebuilt tool and the shared cache.
release_reason() {
  case "${GITHUB_REF:-}" in refs/tags/*) echo "a tag run"; return 0 ;; esac
  # The tag rehearsal takes the tag's path (is-tag-run.mjs; a rehearsal on a real tag never gets here: the build step refuses it first).
  if [ "${PADDOCK_TAG_REHEARSAL:-}" = 1 ]; then echo "a tag rehearsal"; return 0; fi
  # `local` is not a release (ADR 0022 amendment "local"); 0 and every value this script does not know are: the strict side.
  case "${PADDOCK_DEV_DOWNLOAD:-}" in
    '' | 1 | local) ;;
    0) echo "PADDOCK_DEV_DOWNLOAD=0 (a release run)"; return 0 ;;
    *) echo "PADDOCK_DEV_DOWNLOAD=${PADDOCK_DEV_DOWNLOAD} (an unknown value counts as 0: a release run)"; return 0 ;;
  esac
  return 1
}

# tool_missing: prints why `./dev` cannot run in this checkout and succeeds, or prints nothing and fails when it can. The kit choice below
# is the only asker now (the shell build-jobs route starts no tool).
tool_missing() {
  # ./dev runs the tool of the checkout it is started in (as setup-rust does): another repository using these actions, or a
  # sparse checkout without tools/, has none.
  top=$(git rev-parse --show-toplevel 2>/dev/null || true)
  if [ -z "$top" ] || [ ! -f "$top/tools/paddock-dev/Cargo.toml" ]; then echo "no tools/paddock-dev in this checkout"; return 0; fi
  if [ ! -f "$root/dev" ]; then echo "no ./dev wrapper beside this script"; return 0; fi
  if ! command -v rustc >/dev/null 2>&1; then echo "no rustc on PATH"; return 0; fi
  # A rustup shim passes `command -v` and still cannot run when the pinned toolchain is missing: the steps that must always work
  # (host-cleanup, prune, release) then use the shell kit instead of exiting 2 and hiding it behind `|| true`.
  if [ "${PADDOCK_TOOLCHAIN_FAILED:-}" = 1 ] || ! (cd "$top/tools/paddock-dev" && rustc -vV >/dev/null 2>&1); then
    echo "rustc does not run in this checkout (the pinned toolchain is not installed)"
    return 0
  fi
  return 1
}

# pinned: whether the job has its tool already. Then no toolchain is looked for: that took seconds for each kit step on Windows.
pinned() { [ -n "${PADDOCK_DEV:-}" ] && [ -x "$PADDOCK_DEV" ]; }

# kit_choice: prints "<dev|shell> <reason>".
kit_choice() {
  if [ "${PADDOCK_CI_KIT:-}" = shell ]; then echo "shell PADDOCK_CI_KIT=shell"; return; fi
  if why=$(release_reason); then echo "shell $why"; return; fi
  if pinned; then echo "dev the tool this job pinned"; return; fi
  if why=$(tool_missing); then echo "shell $why"; return; fi
  echo "dev ./dev ci steps are available"
}

# The toolchain the repository pins is installed before the first ./dev or rustc call of the job (run 8034: on Windows build-jobs ran
# before setup-rust, the pinned version was not there yet, `rustc` could not run and the wrapper fell back). `./dev --ensure-toolchain`
# installs it with rustup when rustc does not run (bounded, logged); a machine without rustup is left to the choice below.
if [ "${GITHUB_ACTIONS:-}" = true ] && ! pinned && [ "${PADDOCK_TOOLCHAIN_FAILED:-}" != 1 ] && command -v rustup >/dev/null 2>&1 && [ -f "$root/dev" ] && [ -f "$root/tools/paddock-dev/Cargo.toml" ]; then
  if ! bash "$root/dev" --ensure-toolchain; then
    # Remembered for the rest of the job: later steps do not try again (900 s each) and use the shell kit, which needs no Rust.
    PADDOCK_TOOLCHAIN_FAILED=1
    PADDOCK_CI_KIT=shell
    export PADDOCK_TOOLCHAIN_FAILED PADDOCK_CI_KIT
    if [ -n "${GITHUB_ENV:-}" ]; then printf 'PADDOCK_TOOLCHAIN_FAILED=1\nPADDOCK_CI_KIT=shell\n' >> "$GITHUB_ENV" || true; fi
    echo "::warning::kit.sh: the pinned Rust toolchain could not be installed (see above); the rest of this job uses the shell kit, and steps that need Rust will fail with their own message." >&2
  fi
fi

choice=$(kit_choice)
kit=${choice%% *}
echo "kit: $kit (${choice#* })" >&2

# Without the read credential ./dev builds itself from source and never takes a binary from the store (ADR 0022 section 3.3). Whether
# this job has it is the job's answer, made once by dev-tool-cache.sh no-download (the one lookup): a step of its own without the token
# (an action step) must not decide again, or the wrapper looks in bin-source/ and builds the tool the job restored into bin/ (runs 10412
# to 10452, 172 to 225 s).
dev_env() {
  # 1 is "may download"; 0 and anything else (the script missing or broken) build from source: fail closed.
  rc=0
  bash "$here/dev-tool-cache.sh" no-download || rc=$?
  if [ "$rc" -ne 1 ]; then PADDOCK_DEV_DOWNLOAD=0; export PADDOCK_DEV_DOWNLOAD; fi
  unset RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_BUILD_RUSTC_WRAPPER CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER
}

# tools_home: in a CI job on a host runner, PADDOCK_DEV_HOME and PADDOCK_DEV_TARGET_DIR under the CI home's tools folder (unless the caller
# chose them), found without the tool, for this step and, through GITHUB_ENV, every later step of the job.
tools_home() {
  # Only a CI job has a CI home: a person's machine keeps the tool where ./dev puts it (a RUNNER_OS in a shell profile must not move it).
  [ "${GITHUB_ACTIONS:-}" = true ] || return 0
  [ "${RUNNER_OS:-}" != Linux ] || return 0
  [ -z "${PADDOCK_DEV_HOME:-}" ] || return 0
  tools="$(bash "$here/job-isolation.sh" path tools)"
  PADDOCK_DEV_HOME="$tools/paddock-dev"
  PADDOCK_DEV_TARGET_DIR="$tools/paddock-dev-target"
  export PADDOCK_DEV_HOME PADDOCK_DEV_TARGET_DIR
  # The job's later steps get the same folder (the first kit step writes it; later ones find it set and return above), so a plain
  # `./dev` in a workflow step runs the binary kept there by its hash instead of building it again in the checkout (run 9054: the
  # Windows paddock-dev job built the same hash twice, 153 s and 137 s). Windows gets C:/ paths, which bash and Rust both read.
  if [ -n "${GITHUB_ENV:-}" ]; then
    h="$PADDOCK_DEV_HOME" t="$PADDOCK_DEV_TARGET_DIR"
    if command -v cygpath >/dev/null 2>&1; then h="$(cygpath -m "$h")" t="$(cygpath -m "$t")"; fi
    printf 'PADDOCK_DEV_HOME=%s\nPADDOCK_DEV_TARGET_DIR=%s\n' "$h" "$t" >> "$GITHUB_ENV" || true
  fi
}

dev_isolation() {
  dev_env
  case "${1:-}" in
    acquire | release)
      [ "${RUNNER_OS:-}" != Linux ] || exit 0
      if [ "$1" = release ] && [ -n "${PADDOCK_DEV:-}" ]; then exec "$PADDOCK_DEV" ci isolation release; fi
      tools_home
      if [ "$1" = release ]; then exec bash "$root/dev" ci isolation release; fi
      bin="$(bash "$root/dev" --print-binary)" || bin=""
      if [ -n "$bin" ]; then
        PADDOCK_DEV="$bin"
        export PADDOCK_DEV
        job_setup "$bin" ci isolation acquire
      fi
      job_setup bash "$root/dev" ci isolation acquire
      ;;
    *)
      # The pinned tool when the job has one (acquire pinned it), else the wrapper.
      if [ -n "${PADDOCK_DEV:-}" ]; then exec "$PADDOCK_DEV" ci isolation "$@"; fi
      tools_home
      exec bash "$root/dev" ci isolation "$@"
      ;;
  esac
}

# job_setup <command>: runs a job's setup step (build-jobs, the isolation acquire) and never returns. When it fails the job must not go
# on: later steps that run after a failure (`if: !cancelled()`, so one run reports every failed check) would test without the
# job's slot, temp folders or core share (run 8027, crate on Windows ran its tests after ./dev could not be built). The failure
# is written to GITHUB_ENV as PADDOCK_JOB_ABORTED=1, which those steps test, and said once as an annotation.
job_setup() {
  "$@" && exit 0
  rc=$?
  echo "::error::A job setup step failed (exit $rc: $*). The job's later steps are skipped, because they would run without the slot and temp folders that step sets up. Read the error above it, fix that, and rerun the job." >&2
  if [ -n "${GITHUB_ENV:-}" ]; then echo "PADDOCK_JOB_ABORTED=1" >> "$GITHUB_ENV" || true; fi
  exit "$rc"
}

# dev_run <args>: `./dev ci <args>`: the pinned tool when the job has one, else the wrapper (which builds it in the shared tools folder).
dev_run() {
  dev_env
  if [ -n "${PADDOCK_DEV:-}" ]; then exec "$PADDOCK_DEV" ci "$@"; fi
  tools_home
  exec bash "$root/dev" ci "$@"
}

# dev_top <args>: `./dev <args>` (a top-level command), the same tool as dev_run.
dev_top() {
  dev_env
  if [ -n "${PADDOCK_DEV:-}" ]; then exec "$PADDOCK_DEV" "$@"; fi
  tools_home
  exec bash "$root/dev" "$@"
}

host_usage() {
  echo "usage: kit.sh host stable-workspace <name> | node-caches <angular-dir> <name> | host-tools | sccache-stats | build-folder <workspace> <name> | prune-build-folder <max-gb|none> [drop-bundles] | health | prune-folder <folder> <max-gb> | host-cleanup <options> | kept-clone <name> <profile> [<fresh>] | guardian-as-user" >&2
  exit 2
}

# kit_host <step> <args>: a host step in Rust or in its shell (the runner's `bash -e -o pipefail` for the inline ones it had).
kit_host() {
  step="${1:-}"
  [ -n "$step" ] || host_usage
  shift
  # Nothing to do, so no tool is fetched or built for it: a Linux container has a fixed workspace, and without sccache there are no
  # statistics.
  case "$step" in
    stable-workspace | kept-clone) [ "${RUNNER_OS:-}" != Linux ] || exit 0 ;;
    sccache-stats) command -v sccache >/dev/null 2>&1 || exit 0 ;;
  esac
  # A step with no shell twin any more (670, part 11): it always runs in Rust, a release run included.
  case "$step" in sccache-stats) kit=dev ;; esac
  if [ "$kit" = dev ]; then
    case "$step" in
      stable-workspace) dev_run stable-workspace --name "${1:?stable-workspace needs a name}" ;;
      node-caches) dev_run node-caches --angular-dir "${1-}" --name "${2:?node-caches needs a name}" ;;
      host-tools | sccache-stats | guardian-as-user) dev_run "$step" ;;
      kept-clone)
        if [ "${3:-}" = true ]; then dev_run kept-clone --name "${1:?kept-clone needs a name}" --profile "${2:?kept-clone needs a profile}" --fresh; fi
        dev_run kept-clone --name "${1:?kept-clone needs a name}" --profile "${2:?kept-clone needs a profile}"
        ;;
      build-folder | prune-folder | host-cleanup) dev_run "$step" "$@" ;;
      prune-build-folder)
        # `none`: no size cap; ./dev health judges the folder's size (decision 805), the bundles still go.
        if [ "${1:-20}" = none ]; then
          if [ "${2:-}" = true ]; then dev_run prune-build-folder --no-cap --drop-bundles; fi
          dev_run prune-build-folder --no-cap
        fi
        if [ "${2:-}" = true ]; then dev_run prune-build-folder --max-gb "${1:-20}" --drop-bundles; fi
        dev_run prune-build-folder --max-gb "${1:-20}"
        ;;
      health) dev_top health check ;;
      *) host_usage ;;
    esac
  fi
  case "$step" in
    stable-workspace) NAME="${1:?stable-workspace needs a name}" exec bash -e -o pipefail "$here/host/stable-workspace.sh" ;;
    node-caches) ANGULAR_DIR="${1-}" NAME="${2:?node-caches needs a name}" exec bash -e -o pipefail "$here/host/node-caches.sh" ;;
    host-tools) exec bash -e -o pipefail "$here/host/$step.sh" ;;
    kept-clone) NAME="${1:?kept-clone needs a name}" PROFILE="${2:?kept-clone needs a profile}" FRESH="${3:-false}" exec bash "$here/kept-clone.sh" ;;
    guardian-as-user) exec bash "$here/guardian-as-user.sh" ;;
    build-folder) exec bash "$here/build-folder.sh" "$@" ;;
    prune-folder) exec bash "$root/tools/prune-build-folders.sh" "$@" ;;
    health) echo "kit: health needs the Rust tool (PADDOCK_CI_KIT=shell or a tag run): skipped; it never fails a job." >&2; exit 0 ;;
    host-cleanup) exec bash "$root/tools/host-cleanup.sh" "$@" ;;
    prune-build-folder)
      dir="${PADDOCK_BUILD_FOLDER:-}"
      if [ -n "$dir" ] && command -v cygpath >/dev/null; then dir="$(cygpath -u "$dir")"; fi
      extra=""; if [ "${2:-}" = true ]; then extra="--drop-bundles"; fi
      exec bash "$root/tools/prune-ci-build-folder.sh" "$dir" "${1:-20}" ${extra:+"$extra"}
      ;;
    *) host_usage ;;
  esac
}

case "${1:-}" in
  which) echo "$kit" ;;
  release-path)
    # true or false on standard output (the S3 guard of setup-rust's compile-cache step reads it), the trigger on standard error.
    if why=$(release_reason); then echo "kit: release path: $why" >&2; echo true; else echo false; fi
    ;;
  host)
    shift
    kit_host "$@"
    ;;
  isolation)
    shift
    if [ "$kit" = dev ]; then dev_isolation "$@"; fi
    exec bash "$here/job-isolation.sh" "$@"
    ;;
  build-jobs)
    shift
    if [ "$kit" = dev ]; then
      dev_env
      tools_home
      job_setup bash "$root/dev" ci build-jobs "$@"
    fi
    # The script starts no tool: the Mac and Windows release legs have none built, and a ./dev call here would build it from source in this step.
    job_setup bash "$here/build-jobs.sh" "$@"
    ;;
  build-env)
    if [ "$kit" = dev ]; then dev_run build-env; fi
    exec node "$here/build-env.mjs"
    ;;
  *)
    echo "usage: kit.sh which | release-path | isolation <args> | build-jobs [<split>] | build-env | host <step> <args> | portable <what> <path>" >&2
    exit 2
    ;;
esac
