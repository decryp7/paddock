# A private copy of the installed Git for this job (Windows PowerShell 5.1; run through action.yml, which reads this file's text because
# the runner's execution policy refuses script files). Why: Git's bash keeps one mount table per copy of msys-2.0.dll and user, built
# from the TMP of the first bash that starts and kept while any bash of that Git runs; a job that ends takes the folder of that table
# with it and every other job's bash then prints "could not find /tmp" (nightly 11848). A copy of Git has its own table, and without
# the `usertemp` line of its etc\fstab its /tmp is a plain folder inside the copy. The installed Git is never changed.
#
# The key of a copy is made here only (the Rust tool reads copies through their owner file and never makes a key): the git version, the
# size and time of usr\bin\msys-2.0.dll and cmd\git.exe, and $fstabTag below (change it when the edit of the fstab changes). A copy is
# made under an exclusive lock into `<name>.part-<pid>`, checked by starting its bash and git, and renamed; it is never changed after
# that, apart from its `used` file (the time of the last job that took it) and the entries of its `tmp`.
#
# The owner file `paddock-git-owner` of a copy is the one declaration of its format, read by tools/paddock-dev/src/ci_isolation/git_copies.rs:
#   line 1: paddock-git-copy 1
#   then lines key=value: key (the folder's name), git_version, installed (the Git it was copied from), made_utc.
#
# Input: PADDOCK_GIT_SCOPE, `kept` (the copy in <runner folder>\paddock-git, shared by the jobs of the runner) or `job` (a fresh copy in
# this job's own folder, for release and signing jobs, which must not run a program that other jobs can write to: ADR 0085, ER-51).
# Output: the copy's bin first on PATH and PADDOCK_GIT_PRIVATE (its folder) for the rest of the job. A copy that cannot be made (no room,
# a failed copy, the lock not free in 5 minutes) is one warning, and the job goes on with the installed Git.
$ErrorActionPreference = 'Stop'
$scope = if ($env:PADDOCK_GIT_SCOPE) { $env:PADDOCK_GIT_SCOPE } else { 'kept' }
$fstabTag = 'no-usertemp-1'
$started = Get-Date

# The installed Git: a git.exe on PATH (or the registry's InstallPath) with usr\bin\bash.exe in its folder; never WSL's bash, never a copy of ours.
$root = $null
$found = @(Get-Command git.exe -All -ErrorAction SilentlyContinue | ForEach-Object { Split-Path (Split-Path $_.Source) })
foreach ($hive in @('HKLM:\SOFTWARE\GitForWindows', 'HKCU:\SOFTWARE\GitForWindows')) {
  $p = Get-ItemProperty -Path $hive -ErrorAction SilentlyContinue
  if ($p -and $p.InstallPath) { $found += $p.InstallPath }
}
foreach ($r in $found) {
  if ((Test-Path (Join-Path $r 'usr\bin\bash.exe')) -and -not (Test-Path (Join-Path $r 'paddock-git-owner'))) { $root = $r; break }
}
if (-not $root) {
  Write-Host '::error::git-private: Git for Windows is not installed on this runner: no git.exe on PATH or in the registry has usr\bin\bash.exe beside it. Next step: install Git for Windows.'
  exit 1
}

# UTF-8 without a BOM: a folder name outside ASCII stays itself.
function Add-Line($file, $line) { [IO.File]::AppendAllText($file, "$line`n") }

$part = $null
function Use-Installed($why) {
  # An unfinished copy of this run is not left behind (about 400 MB). One that was cut off is removed later by its name.
  if ($part -and (Test-Path $part)) { Remove-Item -LiteralPath "$dst.part-$PID" -Recurse -Force -ErrorAction SilentlyContinue }
  Write-Host "::warning::git-private: the job goes on with the installed Git ($root), not a private copy: $why"
  Add-Line $env:GITHUB_PATH (Join-Path $root 'bin')
  exit 0
}

$ownerName = 'paddock-git-owner'

function Test-Copy($dir) {
  $o = Join-Path $dir $ownerName
  if (-not (Test-Path $o)) { return $false }
  $lines = @(Get-Content $o)
  return ($lines.Count -gt 1) -and ($lines[0] -eq 'paddock-git-copy 1') -and ($lines -contains "key=$name") -and (Test-Path (Join-Path $dir 'usr\bin\bash.exe')) -and (Test-Path (Join-Path $dir 'cmd\git.exe'))
}

# Starts the bash and git of a copy. No `2>&1`: under 'Stop', PowerShell 5.1 turns a redirected stderr line of a program into an error.
function Assert-Copy($dir) {
  $tmpSeen = (& (Join-Path $dir 'usr\bin\bash.exe') -c 'export PATH=/usr/bin:$PATH; cygpath -w /tmp') -join ''
  $verSeen = (& (Join-Path $dir 'cmd\git.exe') --version)
  if (($tmpSeen.TrimEnd('\') -ne (Join-Path $dir 'tmp')) -or ($verSeen -ne $ver)) { Use-Installed "the copy $dir did not pass its check (/tmp is '$tmpSeen', git says '$verSeen')" }
}

$lock = $null
try {
  $gitExe = Join-Path $root 'cmd\git.exe'
  $ver = (& $gitExe --version)
  $dll = Get-Item (Join-Path $root 'usr\bin\msys-2.0.dll')
  $exe = Get-Item $gitExe
  # The system settings and certificates of the installed Git are part of a copy, so a change there makes a new one.
  $cfg = Get-Item (Join-Path $root 'etc\gitconfig') -ErrorAction SilentlyContinue
  $text = "$ver|$($dll.Length)|$($dll.LastWriteTimeUtc.Ticks)|$($exe.Length)|$($exe.LastWriteTimeUtc.Ticks)|$($cfg.Length)|$($cfg.LastWriteTimeUtc.Ticks)|$fstabTag"
  $sha = [Security.Cryptography.SHA256]::Create()
  $name = 'git-' + ((($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($text)) | ForEach-Object { $_.ToString('x2') }) -join '').Substring(0, 16))
  # <runner folder>\paddock-git (kept), or this job's own temp folder (job), which no other job shares on any runner layout.
  # RUNNER_TEMP is <runner folder>\<work>\<job>\tmp.
  $parent = if ($scope -eq 'job') { Join-Path $env:RUNNER_TEMP 'paddock-git' } else { Join-Path (Split-Path (Split-Path (Split-Path $env:RUNNER_TEMP))) 'paddock-git' }
  $dst = Join-Path $parent $name

  New-Item -ItemType Directory -Force $parent | Out-Null
  $lockPath = Join-Path $parent ($name + '.lock')
  $deadline = (Get-Date).AddSeconds(300)
  while (-not $lock) {
    try { $lock = [IO.File]::Open($lockPath, 'OpenOrCreate', 'ReadWrite', 'None') }
    catch [IO.IOException] {
      if ((Get-Date) -gt $deadline) { Use-Installed 'the lock of the copy was not free in 5 minutes' }
      Start-Sleep -Seconds 1
    }
  }
  $how = 'found'
  if ((Test-Path $dst) -and -not (Test-Copy $dst)) {
    # A broken copy is never used: set it aside (the clean-up of tools/paddock-dev removes it by its name) and make a new one.
    [IO.Directory]::Move($dst, $dst + '.broken-' + (Get-Date -Format 'yyyyMMddHHmmss'))
  }
  if (-not (Test-Path $dst)) {
    $how = 'made'
    $size = (Get-ChildItem $root -Recurse -File -Force -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum
    $free = (New-Object IO.DriveInfo (Split-Path -Qualifier $parent)).AvailableFreeSpace
    if ($free -lt (2 * $size)) { Use-Installed "the disk has $([int]($free / 1MB)) MB free, a copy needs $([int](2 * $size / 1MB)) MB" }
    $part = $dst + '.part-' + $PID
    # The owner file comes first, so that a cut-off copy is known as ours.
    New-Item -ItemType Directory -Force $part | Out-Null
    # owner-begin (a Windows test of tools/paddock-dev runs these lines and reads the file with git_copies::owner_key)
    [IO.File]::WriteAllLines((Join-Path $part $ownerName), @('paddock-git-copy 1', "key=$name", "git_version=$ver", "installed=$root", ('made_utc=' + (Get-Date).ToUniversalTime().ToString('o'))))
    # owner-end
    robocopy $root $part /E /MT:16 /R:1 /W:1 /NFL /NDL /NJH /NJS /NP | Out-Null
    if ($LASTEXITCODE -ge 8) { Use-Installed "robocopy failed with code $LASTEXITCODE" }
    # fstab-begin (a Windows test of tools/paddock-dev runs these lines on a small copy and starts its bash)
    $fstab = Join-Path $part 'etc\fstab'
    [IO.File]::WriteAllLines($fstab, @(Get-Content $fstab | Where-Object { $_ -notmatch 'usertemp' }), [Text.Encoding]::ASCII)
    # fstab-end
    New-Item -ItemType Directory -Force (Join-Path $part 'tmp') | Out-Null
    Assert-Copy $part
    # A virus scan can hold a new file for a moment after its programs ran.
    for ($n = 1; ; $n++) {
      try { [IO.Directory]::Move($part, $dst); break } catch { if ($n -ge 5) { throw }; Start-Sleep -Seconds 1 }
    }
    $part = $null
  }
  # At every job's start, for a copy found too: this job's bash and git come from it and its /tmp lies in it.
  Assert-Copy $dst
  # Inside the lock: two jobs never write the file at once.
  [IO.File]::WriteAllText((Join-Path $dst 'used'), (Get-Date).ToUniversalTime().ToString('o'))
} catch {
  Use-Installed "making the copy failed: $($_.Exception.Message)"
} finally {
  if ($lock) { $lock.Dispose() }
}
Add-Line $env:GITHUB_PATH (Join-Path $dst 'bin')
Add-Line $env:GITHUB_ENV ('PADDOCK_GIT_PRIVATE=' + $dst)
Write-Host "git-private: $how $dst ($scope; $ver) in $([int]((Get-Date) - $started).TotalMilliseconds) ms"
