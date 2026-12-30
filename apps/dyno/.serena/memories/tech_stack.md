# Tech stack

- Rust 2021 (rust-version 1.88), workspace; sysinfo 0.40, windows 0.62, starship-battery, wmi, libc, plist, rusqlite 0.40 (bundled), trash 5, postcard, serde/serde_json, thiserror, toml.
- No window until the GPUI version (roadmap 1706).
- CI: Gitea Actions `.gitea/workflows` — Linux (catthehacker/ubuntu:act-latest), `windows-latest` host runner, `macos-latest` host runner (Apple Silicon, the user's real Mac: lean jobs, main + tags only, observe-only tests).
