# The steps of git-private.cmd that need more than cmd: `bash git-private.sh <step>`. The .cmd says why, in which order, and which bash runs
# which step. The first steps run before the job has its own temp folder, and the installed Git may have lost its /tmp (nightly 11848): nothing
# here may use /tmp, so no here-document and no here-string.
#
# From the .cmd: GP_ROOT (the installed Git), and from `make` on GP_PARENT (the folder of the copies), GP_NAME (the key), GP_DST (the copy),
# GP_PART (the unfinished copy, only while this run holds the lock), GP_SCOPE, GP_STARTED and GP_HOW (found or made).
#
# Exit codes: 0 done; 10 an unfinished copy is ready for its check; 20 the job goes on with the installed Git, and that was said; 21 it could
# not be put on the job's PATH; 30 a copy did not pass its check. Any other code is a failure that the .cmd tells.
#
# The owner file `paddock-git-owner` of a copy is the one declaration of its format, read by tools/paddock-dev/src/ci_isolation/git_copies.rs:
#   line 1: paddock-git-copy 1
#   then lines key=value: key (the folder's name), git_version, installed (the Git it was copied from), made_utc.
set -uo pipefail
export PATH=/usr/bin
# Change it when the edit of the fstab changes: it is part of the key.
fstab_tag='no-usertemp-1'
owner_name='paddock-git-owner'
# The free space a copy needs: 1 GB. A copy is 404 MB (9,574 files, measured on the runner), and the disk must not be full after it. A fixed
# number, not the measured size: a walk of the own Git is a walk of `/`, and it doesn't end in a useful time (run 12987).
needs_mb=1024

# Whether this bash is the one of the Git at the Windows path $1. For its own Git `cygpath -u` says `/`, so "$x/cmd/git.exe" would be
# `//cmd/git.exe`, a server on the network, and a walk of it would go through /proc. A step therefore names the files of its own Git as
# /cmd/git.exe, /usr/bin and /etc, and only after this answer. (A path with a drive letter, `-m`, is not mapped: it is the real folder.)
runs_in() { [ -n "$1" ] && [ -f /cmd/git.exe ] && [ -f /usr/bin/msys-2.0.dll ] && [ / -ef "$(cygpath -m "$1")" ]; }

now() { date -u +%Y-%m-%dT%H:%M:%SZ; }

# One warning, no unfinished copy left behind (about 400 MB), and the installed Git for the rest of the job.
use_installed() {
  case "${GP_PART:-}" in
    *'\git-'*.part-*) rm -rf -- "$(cygpath -u "${GP_PART:?}")" || echo "::warning::git-private: a part of $GP_PART is left; the clean-up removes it when it is 2 days old" ;;
  esac
  echo "::warning::git-private: the job goes on with the installed Git ($GP_ROOT), not a private copy: $1"
  printf '%s\n' "$GP_ROOT\\bin" >> "$(cygpath -u "$GITHUB_PATH")" || exit 21
  exit 20
}

# The size and time of a file.
stamp() { stat -c '%s|%Y' -- "$1"; }

# Prints the key of the installed Git, and the time in milliseconds.
key() {
  local ver dll exe cfg=none sum
  runs_in "$GP_ROOT" && ver=$(/cmd/git.exe --version) && dll=$(stamp /usr/bin/msys-2.0.dll) && exe=$(stamp /cmd/git.exe) || return 1
  # The system settings and certificates of the installed Git are part of a copy, so a change there makes a new one.
  if [ -e /etc/gitconfig ]; then cfg=$(stamp /etc/gitconfig) || return 1; fi
  sum=$(printf '%s' "$ver|$dll|$exe|$cfg|$fstab_tag" | sha256sum) || return 1
  echo "git-${sum:0:16} $(date +%s%3N)"
}

# Whether the copy names itself as ours, with this key, and has its programs.
is_whole() {
  local head
  [ -f "$1/$owner_name" ] && [ -f "$1/usr/bin/bash.exe" ] && [ -f "$1/cmd/git.exe" ] || return 1
  read -r head < "$1/$owner_name" && [ "$head" = 'paddock-git-copy 1' ] && grep -qxF "key=$GP_NAME" -- "$1/$owner_name"
}

# Under the lock: the copy is there (0), or an unfinished one is ready for its check (10).
make() {
  local parent dst part ver free rc=0 bad
  parent=$(cygpath -u "$GP_PARENT") && dst=$(cygpath -u "$GP_DST") && part=$(cygpath -u "$GP_PART") || exit 1
  if [ -e "$dst" ]; then
    is_whole "$dst" && exit 0
    # A broken copy is never used: set it aside (the clean-up of tools/paddock-dev removes it by its name) and make a new one.
    bad="$dst.broken-$(date +%Y%m%d%H%M%S)"
    mv -T -- "$dst" "$bad" || use_installed "the broken copy $GP_DST could not be set aside"
  fi
  runs_in "$GP_ROOT" || use_installed 'the bash that makes the copy is not the one of the installed Git'
  free=$(df -k --output=avail -- "$parent") && free=${free##*[!0-9]} && [ -n "$free" ] || use_installed 'the free space of the disk could not be read'
  [ "$free" -ge $((needs_mb * 1024)) ] || use_installed "the disk has $((free / 1024)) MB free, a copy needs $needs_mb MB"
  ver=$(/cmd/git.exe --version) || use_installed 'the version of the installed Git could not be read'
  if ! mkdir -- "$part"; then
    # Not made by this run, so not this run's to remove.
    GP_PART=
    use_installed "the folder for a new copy could not be made in $GP_PARENT"
  fi
  # The owner file comes first, so that a cut-off copy is known as ours.
  printf '%s\n' 'paddock-git-copy 1' "key=$GP_NAME" "git_version=$ver" "installed=$GP_ROOT" "made_utc=$(now)" > "$part/$owner_name" ||
    use_installed 'the owner file could not be written'
  # Its options start with a slash: MSYS2 must not make paths of them.
  MSYS2_ARG_CONV_EXCL='*' "$(cygpath -u "$SYSTEMROOT")/System32/robocopy.exe" "$GP_ROOT" "$GP_PART" /E /MT:16 /R:1 /W:1 /NFL /NDL /NJH /NJS /NP > /dev/null || rc=$?
  # Below 8 are robocopy's kinds of success.
  [ "$rc" -lt 8 ] || use_installed "robocopy failed with code $rc"
  # grep ends with 1 when no line is left, and that is fine here; a file that it cannot read is 2.
  rc=0
  grep -v usertemp /etc/fstab > "$part/etc/fstab" || rc=$?
  [ "$rc" -le 1 ] || use_installed 'the fstab of the copy could not be written'
  mkdir -p -- "$part/tmp" || use_installed 'the tmp folder of the copy could not be made'
  exit 10
}

# Run by the bash of the copy at $1: it is that copy's, its /tmp lies in it, and its git is the version it was made from.
passes() {
  local ver
  if ! runs_in "$1"; then
    echo "git-private: this bash does not run from the copy $1"
    return 1
  fi
  if [ ! /tmp -ef "$(cygpath -m "$1")/tmp" ]; then
    echo "git-private: /tmp of the copy $1 is '$(cygpath -w /tmp)'"
    return 1
  fi
  ver=$(/cmd/git.exe --version) || return 1
  if ! grep -qxF "git_version=$ver" "/$owner_name"; then
    echo "git-private: the git of the copy $1 says '$ver', not the version in its owner file"
    return 1
  fi
}

# A virus scan can hold a new file for a moment after its programs ran.
publish() {
  for _ in 1 2 3 4 5; do
    mv -T -- "$(cygpath -u "$GP_PART")" "$(cygpath -u "$GP_DST")" && exit 0
    sleep 1
  done
  use_installed "the finished copy could not get its name $GP_DST"
}

# Run by the bash of the copy at every job's start, for a copy found too: this job's bash and git come from it.
take() {
  passes "$GP_DST" || exit 30
  # Inside the lock: two jobs never write the file at once.
  now > /used || exit 1
  printf '%s\n' "PADDOCK_GIT_PRIVATE=$GP_DST" >> "$(cygpath -u "$GITHUB_ENV")" || exit 1
  printf '%s\n' "$GP_DST\\bin" >> "$(cygpath -u "$GITHUB_PATH")" || exit 1
  echo "git-private: $GP_HOW $GP_DST ($GP_SCOPE; $(/cmd/git.exe --version)) in $(($(date +%s%3N) - GP_STARTED)) ms"
}

case "${1:-}" in
  key) key ;;
  make) make ;;
  check) passes "$GP_PART" || exit 30 ;;
  publish) publish ;;
  take) take ;;
  installed) use_installed "$GP_WHY" ;;
  *) echo "::error::git-private: '${1:-}' is no step of git-private.sh" && exit 2 ;;
esac
