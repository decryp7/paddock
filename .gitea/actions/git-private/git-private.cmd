@echo off
setlocal EnableExtensions DisableDelayedExpansion
rem A private copy of the installed Git for this job (Windows). Why: Git's bash keeps one mount table per copy of msys-2.0.dll and user, built
rem from the TMP of the first bash that starts and kept while any bash of that Git runs; a job that ends takes the folder of that table with it,
rem and every other job's bash then prints "could not find /tmp" (nightly 11848). A copy of Git has its own table, and without the `usertemp`
rem line of its etc\fstab its /tmp is a plain folder inside the copy. The installed Git is never changed.
rem
rem This file finds Git, holds the lock and starts each step of git-private.sh. The bash of a copy is always started from here, never by the
rem installed bash: programs of two copies of msys-2.0.dll should not start each other. No PowerShell: the runner's policy refuses script files.
rem
rem The key of a copy is made here only (the Rust tool reads copies through their owner file and never makes a key): the git version, the size
rem and time of usr\bin\msys-2.0.dll, cmd\git.exe and etc\gitconfig, and the tag of the fstab edit. A copy is made under an exclusive lock into
rem `<name>.part-<number>`, a name that only the holder of the lock has, who alone may delete it. It is checked by starting its bash and git, and
rem renamed; it is never changed after that, apart from its `used` file (the time of the last job that took it) and the entries of its `tmp`.
rem
rem Input: PADDOCK_GIT_SCOPE, `kept` (the copy in <runner folder>\paddock-git, shared by the jobs of the runner) or `job` (a fresh copy in this
rem job's own folder, for release and signing jobs, which must not run a program that other jobs can write to: ADR 0085, ER-51).
rem Output: the copy's bin first on PATH and PADDOCK_GIT_PRIVATE (its folder) for the rest of the job. A copy that cannot be made (no room, a
rem failed copy, the lock not free in 5 minutes) is one warning, and the job goes on with the installed Git.
set "SYS=%SystemRoot%\System32"
set "GP_SH=%~dp0git-private.sh"
set "GP_SCOPE=%PADDOCK_GIT_SCOPE%"
if not defined GP_SCOPE set "GP_SCOPE=kept"

rem The installed Git: a git.exe on PATH (or the registry's InstallPath) with usr\bin\bash.exe in its folder; never WSL's bash, never a copy of ours.
set "GP_ROOT="
for /f "delims=" %%G in ('%SYS%\where.exe $PATH:git.exe 2^>nul') do for %%I in ("%%~dpG..") do if not defined GP_ROOT if exist "%%~fI\usr\bin\bash.exe" if not exist "%%~fI\paddock-git-owner" set "GP_ROOT=%%~fI"
for %%H in (HKLM HKCU) do for /f "tokens=2,*" %%A in ('%SYS%\reg.exe query %%H\SOFTWARE\GitForWindows /v InstallPath 2^>nul') do if not defined GP_ROOT if exist "%%~fB\usr\bin\bash.exe" if not exist "%%~fB\paddock-git-owner" set "GP_ROOT=%%~fB"
if not defined GP_ROOT (
  echo ::error::git-private: Git for Windows is not installed on this runner: no git.exe on PATH or in the registry has usr\bin\bash.exe beside it. Next step: install Git for Windows.
  exit /b 1
)
set "GP_BASH=%GP_ROOT%\usr\bin\bash.exe"

set "GP_PART="
set "GP_NAME="
rem The doubled percent signs let the cmd that starts bash fill in the paths: here a bracket in one ("Program Files (x86)") would end the list.
for /f "usebackq tokens=1,2" %%K in (`""%%GP_BASH%%" "%%GP_SH%%" key"`) do set "GP_NAME=%%K" & set "GP_STARTED=%%L"
set "GP_WHY=the installed Git could not be read, so its copy has no name"
if not defined GP_NAME goto installed

rem <runner folder>\paddock-git (kept), or this job's own temp folder (job), which no other job shares on any runner layout.
rem RUNNER_TEMP is <runner folder>\<work>\<job>\tmp.
if "%GP_SCOPE%"=="job" (
  for %%P in ("%RUNNER_TEMP%") do set "GP_PARENT=%%~fP\paddock-git"
) else (
  for %%P in ("%RUNNER_TEMP%\..\..\..") do set "GP_PARENT=%%~fP\paddock-git"
)
set "GP_DST=%GP_PARENT%\%GP_NAME%"
set "GP_WHY=the folder %GP_PARENT% could not be made"
if not exist "%GP_PARENT%\" mkdir "%GP_PARENT%"
rem Another job may have made it in between.
if not exist "%GP_PARENT%\" goto installed

rem The lock: Windows lets only one program at a time open the file for writing here, and frees it when that program ends, a killed job
rem included. The clean-up (git_copies.rs) opens the same file with no sharing. GOT says that it was opened: only then did a step run.
set "GOT="
set /a TRY=0
:try
3>&2 2>nul (
  9>>"%GP_DST%.lock" (
    set "GOT=1"
    call :locked 2>&3
  )
)
if defined GOT exit /b %RC%
set /a TRY+=1
if %TRY% lss 300 (
  %SYS%\ping.exe -n 2 127.0.0.1 >nul
  goto try
)
set "GP_WHY=the lock of the copy could not be opened in 5 minutes: another job holds it, or this account may not write it"
goto installed

rem cmd takes %RANDOM% from the clock in whole seconds, so two jobs can get the same number: only the holder of the lock has a name to delete.
:locked
set "GP_PART=%GP_DST%.part-%RANDOM%%RANDOM%"
set "GP_HOW=found"
"%GP_BASH%" "%GP_SH%" make
set "RC=%ERRORLEVEL%"
if "%RC%"=="0" goto take
if "%RC%"=="20" goto told
set "GP_WHY=making the copy ended with code %RC%"
if not "%RC%"=="10" goto installed
set "GP_HOW=made"
"%GP_PART%\usr\bin\bash.exe" "%GP_SH%" check
set "RC=%ERRORLEVEL%"
set "GP_WHY=checking the new copy ended with code %RC%"
if "%RC%"=="30" set "GP_WHY=the new copy did not pass its check"
if not "%RC%"=="0" goto installed
"%GP_BASH%" "%GP_SH%" publish
set "RC=%ERRORLEVEL%"
if "%RC%"=="20" goto told
set "GP_WHY=giving the copy its name ended with code %RC%"
if not "%RC%"=="0" goto installed
set "GP_PART="
:take
"%GP_DST%\usr\bin\bash.exe" "%GP_SH%" take
set "RC=%ERRORLEVEL%"
set "GP_WHY=taking the copy %GP_DST% ended with code %RC%"
if "%RC%"=="30" set "GP_WHY=the copy %GP_DST% did not pass its check"
if not "%RC%"=="0" goto installed
:told
set "RC=0"
exit /b 0

rem One warning and the installed Git. When its bash cannot do even that, no later step of the job could run. 21 is its own answer.
:installed
"%GP_BASH%" "%GP_SH%" installed
set "RC=%ERRORLEVEL%"
if "%RC%"=="20" goto told
if "%RC%"=="21" (
  echo ::error::git-private: the installed Git could not be put on the job's PATH. Bash gives the reason above. Next step: repair that ^(a full disk?^) and run the job again.
  set "RC=1"
  exit /b 1
)
echo ::error::git-private: the bash of the installed Git ("%GP_ROOT%") does not run. Next step: repair Git for Windows on this runner.
set "RC=1"
exit /b 1
