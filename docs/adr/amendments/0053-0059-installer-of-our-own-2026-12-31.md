# Amendment to ADRs 0053 and 0059 (2026-12-31): the GPUI apps have an installer of our own

- Status: Proposed. Roadmap 1928; it takes in 1597 and the part of 1785 that is code.
- It holds for apps packed by `crates/paddock-bundle`. The installers that Tauri made stay as ADRs 0053 and 0059 say until their app moves.
- Evidence (ADR 0091): `feat/gpui-kit-bundle` a22b10896b. The tests of the installer itself (`crates/paddock-bundle/tests/it/installer.rs`) have run on no
  Windows yet; built, not blocking on main.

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
- **§6.3, "Delete the application data"** becomes "Delete my data too", empty at first. It deletes `%LOCALAPPDATA%\<name of the app>` of the
  person at the desktop, and that person's rights do it: `remove-data` starts the installed program as that person. A silent uninstall has no box and
  keeps the data.
- **§2, the public key in `paddock-setup.exe`** comes from `PADDOCK_UPDATE_PUBKEY`, and the app reads the same name. Until now it was `PADDOCK_SETUP_UPDATE_KEY`.
- **`nsis.txt`** lies in the app's folder: the licences of NSIS, whose parts are in every installer.

## What changes in ADR 0059

The installer steps that an app declares for its services move into `bundle.toml` together with the first app that has some. Until then no app of the
new kind has a service or a folder in `%ProgramData%`.
