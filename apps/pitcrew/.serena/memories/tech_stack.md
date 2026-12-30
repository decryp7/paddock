# Tech stack

- Rust stable (1.88+), workspace: pitcrew-core, pitcrew-service, app/src-tauri (the app without its window).
- Service: tokio (IPC only), sysinfo (processes, metrics, disks), ureq 3 + rustls with the platform verifier,
  windows-service + windows 0.62 (Windows), nix (Unix signals), chrono (local time).
- App: keyring 4 (Credential Manager / Keychain);
  zip (diagnostics); objc2-service-management (SMAppService on macOS); winreg (taskbar theme).
- CI: Gitea Actions: Pitcrew is a leg of the monorepo `ci.yml` (paddock.ci.json); no installers until the GPUI version (roadmap 1706).
- macOS bundle: ad-hoc signed (required by SMAppService).
