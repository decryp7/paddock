# shell-lock.sh: the one kernel lock of the shell scripts (decision 871 of 2026-12-22; rule 105). Sourced, never run: by ./dev (its
# toolchain install lock) and by scripts/run-latest.sh (its export lock). POSIX sh, so bash 3.2 (macOS), bash 5 and dash all read it.
#
#   shell_lock_take <file> <seconds> <default>   take an exclusive lock on <file> for this shell, on descriptor 9
#   shell_lock_drop                              close descriptor 9 (the lock goes with it)
#
# The lock is flock(2) on the open file, made through `perl` (macOS has no flock(1); Git for Windows and the CI image have perl). The
# kernel frees it when the last process that holds the descriptor ends, so a killed holder never leaves a lock behind: there is no
# record to write after the lock is taken, hence no gap in which a kill leaves a lock with no owner. (A lock made by `mkdir` and an
# owner file written afterwards had that gap: scripts/run-latest.sh switched all seven safety hooks off, and ./dev waited 900 s.)
# A child that inherits descriptor 9 keeps the lock after its parent ends; that is wanted for `rustup` and is closed with `9>&-` for
# a child that must not (a fetch). The file is made 0600 so another account can neither read nor lock it.
#
# shell_lock_take waits at most <seconds> (decimal digits, `08` is 8: perl reads the number, never shell arithmetic, which takes it for
# octal; anything else, or an empty value, is <default>). It returns
#   0  held: descriptor 9 holds the lock, call shell_lock_drop when done
#   1  busy for the whole wait: descriptor 9 is closed
#   2  cannot be used here (the file cannot be opened, or no working perl): descriptor 9 is closed and the caller goes on without a
#      lock and says so
# Call it as `shell_lock_take ... || rc=$?` under `set -e`. It must be called in the shell that keeps the lock, never in a subshell or
# a command substitution. It uses descriptor 9 and the names `_sl_*`.
shell_lock_take() {
  _sl_n=$2
  case $_sl_n in '' | *[!0-9]*) _sl_n=$3 ;; esac
  _sl_um=$(umask)
  umask 077
  # A failed redirection of the special builtin `exec` ends a non-interactive POSIX shell (dash), so the open is tried in a subshell
  # first, which absorbs that. (`command exec` is not the way: macOS's bash 3.2 corrupts its memory with it, trial 9591.)
  # A lock this shell already holds is dropped first, so taking again never waits on itself.
  exec 9>&-
  # The real `exec` is a plain command, never part of an `if` or `&&` condition: dash then drops its redirection after the test.
  _sl_ok=0
  # probe-quiet: a file that cannot be opened is the answer 2, which the caller names in its own warning
  (exec 9>>"$1") 2>/dev/null && _sl_ok=1
  if [ "$_sl_ok" = 1 ]; then exec 9>>"$1"; fi
  umask "$_sl_um"
  [ "$_sl_ok" = 1 ] || return 2
  _sl_rc=0
  # exit 1 is busy, any other failure (no perl, no flock in it) is "cannot be used here"
  # probe-quiet: both are answers, which the caller names in its own warning
  perl -MFcntl=:flock -e 'open(my $f, ">&=", 9) or exit 2;
    for (0 .. $ARGV[0] * 10) { flock($f, LOCK_EX | LOCK_NB) and exit 0; exit 2 unless $!{EWOULDBLOCK} || $!{EAGAIN}; select(undef, undef, undef, 0.1) }
    exit 1' "$_sl_n" 2>/dev/null || _sl_rc=$?
  case $_sl_rc in 0) return 0 ;; 1) ;; *) _sl_rc=2 ;; esac
  exec 9>&-
  return "$_sl_rc"
}

shell_lock_drop() {
  exec 9>&-
}
