# GPUI trial on Windows (throwaway)

The Windows build and tests of the GPUI trial. This branch, `throwaway/gpui-trial-win`, never lands: its only purpose is one run of
`.gitea/workflows/gpui-trial-win.yml`, which a push of the branch starts. The trial itself lives in its own repository on the Mac.

`app/` is the trial's program and its tests of windows in memory. Paddock's own code is read from this branch: `app/shims/` holds only
manifests, and files that include the crates' own sources. `windows/` holds the shaders, the steps of the run and the text for the zip.
