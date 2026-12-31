# Writing Dyno plugins

A Dyno plugin is a small **Rust** executable that adds sensors (a plugin can add nothing else: [ADR 0021](adr/0021-monitoring-only.md)). Dyno's agent
starts it as a separate process and talks to it over Dyno's one IPC; a plugin can never take Dyno down.

- Start from [`templates/plugin`](../templates/plugin) (copy it) and read
  [`plugins/dyno-plugin-example`](../plugins/dyno-plugin-example) for a complete plugin with a sensor.
- A plugin depends on **`dyno-plugin-api` only**. Its `main` is one line: `dyno_plugin_api::serve(MyPlugin)`.

## What a plugin can contribute

| Contribution | Trait | Called | Timeout |
|---|---|---|---|
| `sensors` | `SensorProvider::sensors() -> Vec<SensorReading>` | about once a second | 2 s |

`Plugin::manifest()` names the plugin and lists its contributions; `Plugin::as_sensors()`
returns `Some(self)` when it implements them. Calls can arrive on several threads at once (a slow read does not block
sensor readings), so providers take `&self`; use a `Mutex` for state that changes.

Return a `PluginError` for an expected failure ("the folder is missing"): it is shown to the user and does not count
against the plugin. Panics, hangs and crashes do.

## plugin.toml

Every plugin ships a `plugin.toml` next to its executable:

```toml
id = "example"                     # 1–64 of a-z 0-9 - _; also the folder name
name = "Dyno example"
version = "0.1.0"
api_version = 1                    # dyno_plugin_api::API_VERSION it was built against
executable = "dyno-plugin-example" # a file name in the same folder; ".exe" is added on Windows; default: the id
contributes = ["sensors"]
```

The id, the folder name and the manifest's id must agree, and `api_version` must be the one this Dyno speaks;
otherwise the plugin is listed as failed with a message saying what to fix. Unknown keys are refused.

## Build and install

```sh
cargo build --release
```

Copy `plugin.toml` and the executable into `<Dyno data dir>/plugins/<id>/`:

- Windows: `%LOCALAPPDATA%\Paddock Dyno\agent\plugins\<id>\`
- macOS: `~/Library/Application Support/Paddock Dyno/agent/plugins/<id>/`
- Linux: `~/.local/share/paddock-dyno/agent/plugins/<id>/`

Then choose **Quit and stop measuring** in the menu of Dyno's icon and open Dyno again: the agent looks for plugins when it starts. The
plugin stands in the settings under **Plugins**.

**Settings of a plugin go into a file in its folder.** Dyno starts the plugin with that folder as the working directory. An environment
variable that you set does not reach it: Dyno passes on only a short list (`PATH`, the temporary and home folders, the language and a few
that the system needs) and adds `DYNO_PLUGIN_ID` and `DYNO_PLUGIN_DIR`.

Running a plugin by hand only prints that Dyno starts it itself.

## How Dyno runs a plugin

- **Out of process, always.** Dyno creates a private endpoint (a randomly named, owner-only, local-only named pipe
  on Windows; a socket in a fresh `0700` directory on macOS and Linux) and a 256-bit random token, starts the plugin with no
  console window and passes both on its **stdin** as one JSON line. The plugin connects and presents the token; Dyno
  checks it in constant time, checks the protocol version and that the connecting process is the one it started.
- **The lifeline.** stdin stays open; when Dyno exits or stops the plugin, stdin closes and the plugin exits. On
  Windows the plugin also runs in a job object that is killed with Dyno.
- **Memory.** A plugin may use 256 MiB. On Windows an allocation past that fails. On macOS and Linux Dyno watches the memory and stops a
  plugin that uses more.
- **The wire.** Frames of a 4-byte little-endian length and a [postcard](https://docs.rs/postcard) body, at most
  4 MiB. The body is `dyno_plugin_api::PluginMessage`: `PluginRequest` from Dyno, `PluginReply` from the plugin.
  Both enums are append-only, so adding a request does not break older plugins; anything incompatible is a new
  `API_VERSION`, refused with a message.
- **Failures are the plugin's.** A panic, a hang (killed after the timeout), an exit, garbage on the wire or a
  manifest that disagrees with `plugin.toml` is reported as an error of that plugin; every other plugin and Dyno
  keep working. Dyno restarts a failed plugin with exponential backoff (1 s, 2 s, 4 s, … up to 60 s) and
  **quarantines** it after 3 failures in 10 minutes. It then stays off until the agent starts the next time. There is no button for
  it: repair the plugin, choose **Quit and stop measuring** and open Dyno again.

## Testing a plugin

Test providers as plain Rust: they are ordinary methods. `dyno_plugin_api::handle(&plugin, request)` runs the same
dispatch `serve` uses, without a connection, so a test can send `PluginRequest`s and check the `PluginReply`s.

## Packs (tier 2, no code)

Declarative TOML packs are planned for after 1.0 (roadmap WP-15). They will carry read-only data only (known helpers); there are no cleanup, tuning or rule packs ([ADR 0021](adr/0021-monitoring-only.md)).
