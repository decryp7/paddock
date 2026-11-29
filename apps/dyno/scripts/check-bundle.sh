#!/usr/bin/env bash
# Checks what `tauri build` produced, so a change to the bundle layout cannot ship binaries that fail to start.
#   scripts/check-bundle.sh <bundle-dir>          (e.g. target/dist/bundle)
# Linux: unpacks the .deb and checks that the helper (program, unit shipped disabled, polkit rule, maintainer scripts, --self-test) is there, and that every ELF binary's RPATH/RUNPATH holds only $ORIGIN-relative or system
#   folders (never a build directory), and that dyno-app, dyno-agent and the dyno command are present.
# macOS: checks that every Mach-O's LC_RPATH is @executable_path/@loader_path relative or a system folder, that the
#   .app seal verifies (ad-hoc is fine; a linker-signed bundle is refused by SMAppService), and that the agent and the dyno command are bundled;
#   the sidecars' code-signing identifiers (Dyno ADR 0026: they must start with net.decryptology.dyno.), then the agent measures once from the built .app (`dyno-agent once`, read-only: the real-app smoke). The hardened runtime,
#   TeamIdentifier and sidecar-start checks (Paddock rule 23) are the shared macos-verify action's, run by app-release.yml.
#   scripts/check-bundle.sh --launch-view <dyno-agent>   only the agent's launchd view, by hand in a login session (NOT MEASURED in CI, ER-60).
# app-release.yml runs it through `bundle-check` (dyno-release.yml), from the repository root.
# Windows is not checked here (no run paths); the Windows runner's tests and the installer smoke cover it.
set -euo pipefail
bundle="${1:?bundle directory}"
fail=0
err() { echo "::error::$*"; fail=1; }

# A run path is acceptable when it is relative to the binary or inside a system library folder.
ok_path() {
  case "$1" in
    '$ORIGIN'*|@executable_path*|@loader_path*|/usr/lib*|/usr/local/lib*|/lib*|/System/*|/opt/homebrew/lib) return 0 ;;
    *) return 1 ;;
  esac
}

# The bundled agent's socket view, run as a launchd job the way the login service starts it. The identifier on disk is not the whole story
# (Dyno 1.0.0 had the right one and the Network page still showed only the agent's own sockets): `dyno-agent view` prints
# `identifier=… announced=… sent=… cut_down=…`. It needs the user's launchd session (gui/<uid>); the CI Mac is a LaunchDaemon with no login
# session (ADR 0120, ER-60), where this step is NOT MEASURED, never a pass: it is run by hand in the user's session before a Dyno tag
# (apps/dyno/docs/releasing.md): `scripts/check-bundle.sh --launch-view <the .app>/Contents/MacOS/dyno-agent`.
# A launchd job is its own responsible process: its output files go on the boot volume, never on an external one, where
# macOS (TCC, Removable Volumes) prompts or denies (conformance/ci/boot-volume.sh, the one rule; docs/lessons.md).
launch_view() {
  local agent="$1" view_root view label sub_err state line manager
  # The probe is the caller's own launchd context, not whether a gui/<uid> domain exists: anyone may query a domain (launchctl(1)),
  # so `print gui/<uid>` succeeds from the CI daemon whenever the user is logged in at the console, while `submit` (a legacy
  # subcommand) targets the caller's bootstrap, the daemon's, and fails there with no output (run 9420; TN2083: a daemon uses the
  # global bootstrap namespace, or its own with SessionCreate). Only a GUI login session's manager is Aqua (launchd.plist(5),
  # LimitLoadToSessionType); the login service starts the agent there.
  manager="$(launchctl managername 2>/dev/null || true)"
  if [[ "$manager" != Aqua ]] || ! launchctl print "gui/$(id -u)" > /dev/null 2>&1; then
    echo "::warning::the agent-launch step (the bundled dyno-agent view as a launchd job) is NOT MEASURED: no login session (this process's launchd manager is '${manager:-unknown}', not Aqua; launchd domain gui/$(id -u)) on this CI service runner (ER-60). Next step: run scripts/check-bundle.sh --launch-view <.app>/Contents/MacOS/dyno-agent by hand in your session before the tag."
    return 0
  fi
  view_root="$(bash "$(cd "$(dirname "$0")/../../.." && pwd)/conformance/ci/boot-volume.sh" temp "${TMPDIR:-/tmp}")" || view_root="${TMPDIR:-/tmp}"
  view="$(mktemp "${view_root%/}/dyno-view-ci.XXXXXX")"
  label="net.decryptology.dyno.checkbundle.$$"
  sub_err="$(launchctl submit -l "$label" -o "$view" -e "$view.err" -- "$agent" view 2>&1)" || { err "launchctl could not start the bundled dyno-agent view: ${sub_err:-no output}"; return 0; }
  for _ in $(seq 1 100); do [[ -s "$view" || -s "$view.err" ]] && break; sleep 0.2; done
  if [[ ! -s "$view" && ! -s "$view.err" ]]; then
    # Neither output file got a byte in 20 s: the job did not run or could not open them. Say what launchd knows.
    state="$(launchctl print "gui/$(id -u)/$label" 2>&1 | grep -E 'state =|last exit code|exit status|spawn' | tr -s ' \t' ' ' | paste -sd';' - || true)"
    state="${state:0:400}"
    err "the launchd job $label (dyno-agent view, output in $view) wrote nothing in 20 s; launchctl print: ${state:-nothing}; TMPDIR=${TMPDIR:-unset}, output folder $view_root (macOS denies a launchd job a folder on an external volume, TCC Removable Volumes: see conformance/ci/boot-volume.sh); this is not a code-signing identifier problem"
    return 0
  fi
  launchctl remove "$label" 2>/dev/null || true
  line="$(head -n 1 "$view")"
  echo "bundled agent socket view (as a launchd job): ${line:-none} $(head -c 300 "$view.err" 2>/dev/null)"
  rm -f "$view" "$view.err"
  [[ -z "$line" ]] || [[ "$line" =~ identifier=net\.decryptology\.dyno\. ]] || err "the running bundled agent reports '${line:-nothing}': its code-signing identifier is not net.decryptology.dyno.* (ADR 0026)"
  # The kernel hides other programs' sockets from a cut-down view only on macOS 27 (ADR 0026).
  if [[ "$(sw_vers -productVersion | cut -d. -f1)" -ge 27 && "$line" == *"cut_down=true"* ]]; then
    err "macOS showed the bundled agent only its own sockets even as a launchd job ('$line'): the Network page would be empty (ADR 0026)"
  fi
}

# By hand, in a login session: only the launch step, on the bundled dyno-agent given as the argument (the one the CI Mac cannot run).
if [[ "$bundle" == --launch-view ]]; then launch_view "${2:?path of the bundled dyno-agent}"; exit "$fail"; fi

case "$(uname -s)" in
  Linux)
    debs=$(find "$bundle/deb" -name '*.deb' 2>/dev/null || true)
    deb=${debs%%$'\n'*}
    [[ -n "$deb" ]] || { echo "::error::no .deb under $bundle/deb"; exit 1; }
    tree=$(mktemp -d)
    trap 'rm -rf "$tree"' EXIT
    dpkg-deb -x "$deb" "$tree"
    found_app=0 found_agent=0 found_cli=0 found_bench=0 found_gpu=0
    while IFS= read -r f; do
      case "$(basename "$f")" in dyno-app) found_app=1 ;; dyno) found_cli=1 ;; dyno-agent) found_agent=1 ;; dyno-bench) found_bench=1 ;; dyno-bench-gpu) found_gpu=1 ;; esac
      kind=$(file -b "$f" 2>/dev/null || true)
      [[ $kind == ELF* ]] || continue
      paths=$(readelf -d "$f" 2>/dev/null | sed -n 's/.*(R\(UN\)\{0,1\}PATH).*\[\(.*\)\]/\2/p')
      echo "run paths of ${f#"$tree"}: ${paths:-none}"
      IFS=: read -ra entries <<< "$paths"
      for p in "${entries[@]:-}"; do
        [[ -z "$p" ]] || ok_path "$p" || err "${f#"$tree"} has the run path $p (a build directory?)"
      done
    done < <(find "$tree" -type f -perm -u+x)
    (( found_app )) || err "the .deb has no dyno-app executable"
    (( found_agent )) || err "the .deb has no dyno-agent executable"
    (( found_cli )) || err "the .deb has no dyno (command line) executable"
    (( found_bench )) || err "the .deb has no dyno-bench executable (the benchmark runner, ADR 0030)"
    # The privileged helper (Dyno ADR 0027): the program, its unit (shipped, not enabled), the polkit rule, the maintainer scripts.
    helper="$tree/usr/bin/dyno-helper"
    [[ -x "$helper" ]] || err "the .deb has no /usr/bin/dyno-helper"
    unit="$tree/usr/lib/systemd/system/dyno-helper.service"
    [[ -f "$unit" ]] || err "the .deb has no dyno-helper.service"
    grep -q '^ExecStart="/usr/bin/dyno-helper" "serve"' "$unit" 2>/dev/null || err "dyno-helper.service does not run /usr/bin/dyno-helper serve"
    grep -q '^NoNewPrivileges=yes' "$unit" 2>/dev/null || err "dyno-helper.service lacks the sandbox (NoNewPrivileges=yes)"
    if [[ -n $(find "$tree/etc/systemd" -name 'dyno-helper*' 2>/dev/null) ]]; then err "the .deb enables the helper's unit (it ships disabled; the user's click turns it on)"; fi
    rule="$tree/usr/share/polkit-1/rules.d/50-dyno-helper.rules"
    [[ -f "$rule" ]] || err "the .deb has no polkit rule for the helper"
    grep -q 'verb") == "start"' "$rule" 2>/dev/null || err "the polkit rule does not limit itself to starting the unit"
    scripts=$(mktemp -d)
    dpkg-deb -e "$deb" "$scripts"
    for script in postinst prerm postrm; do
      [[ -x "$scripts/$script" ]] || { err "the .deb has no executable $script maintainer script"; continue; }
      sh -n "$scripts/$script" || err "$script is not valid sh"
      if command -v shellcheck >/dev/null 2>&1; then shellcheck -s sh "$scripts/$script" || err "shellcheck found problems in $script"; fi
    done
    rm -rf "$scripts"
    # Started from the extracted artifact (the release gate): the program must run here.
    if [[ -x "$helper" ]]; then "$helper" --self-test || err "the bundled dyno-helper --self-test failed"; fi
    (( found_gpu )) || err "the .deb has no dyno-bench-gpu executable (the GPU benchmark runner, ADR 0030)"
    ;;
  Darwin)
    apps=$(find "$bundle/macos" -maxdepth 1 -name '*.app' 2>/dev/null || true)
    app=${apps%%$'\n'*}
    [[ -n "$app" ]] || { echo "::error::no .app under $bundle/macos"; exit 1; }
    codesign --verify --deep --strict "$app" || err "$app does not verify (broken or missing seal)"
    codesign -dv "$app" 2>&1 | grep -E 'Signature|Identifier|flags' || true
    found_agent=0 found_cli=0 found_bench=0 found_gpu=0
    while IFS= read -r f; do
      [[ "$(basename "$f")" == dyno-agent ]] && found_agent=1
      [[ "$(basename "$f")" == dyno ]] && found_cli=1
      [[ "$(basename "$f")" == dyno-bench ]] && found_bench=1
      [[ "$(basename "$f")" == dyno-bench-gpu ]] && found_gpu=1
      kind=$(file -b "$f" 2>/dev/null || true)
      [[ $kind == *Mach-O* ]] || continue
      paths=$(otool -l "$f" | awk '/cmd LC_RPATH/ { getline; getline; print $2 }')
      echo "run paths of ${f#"$app"/}: $(echo "$paths" | paste -sd: -)"
      while IFS= read -r p; do
        [[ -z "$p" ]] || ok_path "$p" || err "${f#"$app"/} has the run path $p (a build directory?)"
      done <<< "$paths"
    done < <(find "$app/Contents" -type f -perm -u+x)
    (( found_agent )) || err "the .app has no dyno-agent executable"
    (( found_cli )) || err "the .app has no dyno (command line) executable"
    (( found_bench )) || err "the .app has no dyno-bench executable (the benchmark runner, ADR 0030)"
    [[ -x "$app/Contents/MacOS/dyno-helper" ]] || err "the .app has no dyno-helper executable (the program the one password prompt installs)"
    (( found_gpu )) || err "the .app has no dyno-bench-gpu executable (the GPU benchmark runner, ADR 0030)"
    # Dyno ADR 0026: macOS 27.2 shows a process the whole kernel socket list only when its code-signing identifier has a dot, and
    # Tauri re-signs the sidecars with `codesign --force -s -`: the identifier must come from the embedded Info.plist.
    for sidecar in dyno-agent dyno dyno-bench dyno-bench-gpu dyno-helper; do
      ident="$(codesign -dv "$app/Contents/MacOS/$sidecar" 2>&1 | sed -n 's/^Identifier=//p')"
      echo "code-signing identifier of $sidecar: ${ident:-none}"
      [[ "$ident" =~ ^net\.decryptology\.dyno\. ]] || err "$sidecar has the code-signing identifier '${ident:-none}', not net.decryptology.dyno.* (the Network page would see no sockets of other programs)"
    done
    ident="$(codesign -dv "$app/Contents/MacOS/dyno-helper" 2>&1 | sed -n 's/^Identifier=//p')"
    [[ "$ident" == net.decryptology.dyno.helper ]] || err "dyno-helper has the code-signing identifier '${ident:-none}', not net.decryptology.dyno.helper (ADR 0027)"
    # Security review F2: the helper in the bundle must be the bytes the release signed (the elevated install verifies them with the
    # family key and refuses anything else). sign-helper.mjs (the release's own signing step) wrote the hash it signed; an unsigned build (no key) has none and says so.
    signed_hash="$(cat "$(dirname "$0")/../app/src-tauri/binaries/dyno-helper.sha256" 2>/dev/null || true)"
    sig_file="$app/Contents/Resources/dyno-helper.minisig"
    if [[ -n "$signed_hash" ]]; then
      actual="$(shasum -a 256 "$app/Contents/MacOS/dyno-helper" | cut -d' ' -f1)"
      echo "dyno-helper sha256 in the bundle: $actual; signed: $signed_hash"
      [[ "$actual" == "$signed_hash" ]] || err "the bundled dyno-helper ($actual) is not the file the release signed ($signed_hash): Tauri changed it after signing, so its install would be refused"
      [[ -s "$sig_file" ]] || err "the .app has no dyno-helper.minisig in Contents/Resources"
    else
      # A release (a tag) or a build made with the updater key is meant to be installed by users: an unsigned helper there is a broken
      # release, so it fails. Pull-request and dev builds have no key and only warn.
      release=0 # "A tag run" is defined once, in is-tag-run.mjs: exit 0 is a tag, 3 is not, anything else a failure to tell
      tag_rc=0; node "$(dirname "$0")/../../../conformance/src/util/is-tag-run.mjs" || tag_rc=$?
      case "$tag_rc" in 0) release=1 ;; 3) ;; *) err "is-tag-run.mjs exited $tag_rc (0 is a tag, 3 is not): cannot tell a release from a branch. Next step: run node conformance/src/util/is-tag-run.mjs and read its error" ;; esac
      if (( release )) || [[ -n "${TAURI_UPDATER_PUBKEY:-}" ]]; then
        err "the bundled dyno-helper is not signed (the signing step (sign-helper.mjs, --pre-sign) left no signature, release=$release, updater key set=$([[ -n "${TAURI_UPDATER_PUBKEY:-}" ]] && echo yes || echo no)): turning the helper on would be refused. Next step: check that the release job passes pre-sign and the signing key reaches tauri-bundle.sh, and rebuild"
      else
        echo "::warning::the bundled dyno-helper is not signed (no signing key in this build): turning the helper on will be refused"
      fi
    fi
    if [[ -x "$app/Contents/MacOS/dyno-helper" ]]; then "$app/Contents/MacOS/dyno-helper" --self-test || err "the bundled dyno-helper --self-test failed"; fi
    agent="$app/Contents/MacOS/dyno-agent"
    if [[ -x "$agent" ]]; then
      out="$(mktemp "${TMPDIR:-/tmp}/dyno-once-ci.XXXXXX")"
      "$agent" once > "$out" || err "the bundled dyno-agent could not measure once"
      head -c 400 "$out"; echo
      rm -f "$out"
      launch_view "$agent"
    fi
    ;;
  *)
    echo "check-bundle: nothing to check on $(uname -s)"
    ;;
esac
exit "$fail"
