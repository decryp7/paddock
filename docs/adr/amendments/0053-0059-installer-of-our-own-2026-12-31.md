# Amendment to ADRs 0053 and 0059 (2026-12-31): the GPUI apps have an installer of our own

- Status: Proposed. Roadmap 1928; it takes in 1597 and the part of 1785 that is code.
- It holds for apps packed by `crates/paddock-bundle`. The installers that Tauri made stay as ADRs 0053 and 0059 say until their app moves.
- Evidence (ADR 0091): `feat/gpui-kit-bundle` a22b10896b for the installer, `feat/dyno-gpui` for the helper. The tests of the installer itself
  (`crates/paddock-bundle/tests/it/installer.rs`) run on Windows with stand-ins for the helper and for `sc`; built, not blocking on main.

## What changes in ADR 0053

- **The template is ours** (`crates/paddock-bundle/nsis/installer.nsi`), written for NSIS 3.13. The shared include and `paddock-setup.exe` stay.
- **§2.4 goes** (the reinstall marker). No installer starts an old uninstaller any more. An uninstaller that somebody starts in place (`_?=`) refuses with
  46 and removes nothing. The include keeps `PADDOCK_REINSTALL_AS_UPDATE` only for Tauri's template.
- **There is no page for the folder.** An app that is installed is updated where it stands. Another folder by `/D=` is refused then, with 49.
- **A file that can't be replaced is no success.** The installer tries for at most 5 seconds over all files together, then ends with 48 and says
  what to do.
- **What an older version brought and the new one doesn't, goes.** Each installer leaves a list, `installed-files.txt`, in the app's folder.
  `clean-files` removes only what the older list names, below the app's folder, and follows no link.
- **§5, the user at the desktop** is asked of Windows (`WTSQuerySessionInformation`) and no longer read from the shell's process, which another person's
  administrator may not open. Not known is said and never taken for "nobody".
- **§2.3, a refused first install leaves nothing** (roadmap 2048). Our template makes the app's folder only after every check, so there is no folder before a
  refusal and no `setup.log` after it. `check-dir` accepts a folder that isn't there and makes nothing. The message shows the reason that the tool gives.
- **The app is started for the person at the desktop with a copy of that person's token** (roadmap 2048). Windows starts no program with the token of one
  that runs (error 1375). When it can't be started, the last page says so and `setup.log` holds the reason.
- **§6.3, "Delete the application data"** becomes "Delete my data too", empty at first. It deletes `%LOCALAPPDATA%\<name of the app>` of the
  person at the desktop, and that person's rights do it: `remove-data` starts the installed program as that person. A silent uninstall has no box and
  keeps the data.
- **§2, the public key in `paddock-setup.exe`** comes from `PADDOCK_UPDATE_PUBKEY`, and the app reads the same name. Until now it was `PADDOCK_SETUP_UPDATE_KEY`.
- **Amendment 1, §3, points 1 and 4: no app is asked to stop in a way of its own.** The installer ends the programs with `stop-all`: a close message to
  the windows of its own session, then the forced end. `dyno-agent stop` before it is gone. It had no time limit, and it was one more way to stop.
  What it costs: at an update Dyno's agent loses the top apps of the minute that runs, and its next start doesn't find the note "stopped cleanly".
  The reason why each program survives a forced end stands here, and no longer in `survivesForcedEnd` of a `per-machine.json`. Dyno's window saves
  every change at once, except in a form that waits for Save. Its agent writes into a database that survives a crash whole. A benchmark leaves its folder, and the next start of the
  agent removes it. The helper is not in the list: it stops as a service.
- **Amendment 2 holds in the code** since the helper has its new names: `remove_data_folder` looks at the folder and the ones above it before it
  deletes anything. PowerShell, which the helper runs with all rights, is the one in Windows' own folder and takes its modules only from there.
- **Amendment 2, point 3, and §2: which check stands where.** Before a removal, `verify_chain` on the helper's data folder is enough: it asks each
  folder above for its owner and its rights too, also for the right to delete what is in it, and refuses a link. Before a folder is made,
  `verify_container` asks the folder that it is made in.
- **`paddock-setup.exe` takes its libraries only from Windows' own folder** (`/DEPENDENTLOADFLAG:0x800`, and `SetDefaultDllDirectories` for those that
  come later). The bundler refuses a package with one that doesn't.
- **`nsis.txt`** lies in the app's folder: the licences of NSIS, whose parts are in every installer.

## What changes in ADR 0059

The installer steps that an app declares for its services stand in `bundle.toml`. Dyno is the first with some: `[windows.helper]` names the program and
its service. Its helper runs from a protected copy in a folder of its own and keeps its data in `%ProgramData%\Dyno\Helper`.

- **Install and update:** when the service is there, the new program is called with `refresh` after the files are in place. Any code but 0 goes into
  `setup.log`, and the install goes on: the app runs with the older helper and offers the update again.
- **Uninstall:** the program is called with `uninstall` before the app's files go, whether the service is there or not. An uninstall that stopped
  after the service was gone is finished that way. A code other than 0 stops the uninstall, and the app that can remove the helper stays.
- **When the program can't be started** (damaged, missing, or in a folder that others can change), Windows' `sc` takes the service away, and the
  uninstall says that files of the helper may be left. It says so without a program and without a service too, because nobody knows how far an
  uninstall before it got.
